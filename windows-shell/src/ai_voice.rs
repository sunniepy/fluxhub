//! 候选 C：语音意图语义兜底（设计 §13.3 C / §13.5 验收）。
//!
//! 规则优先：`normalize_voice` 命中直接返回动作（**零推理、零模型调用**）。
//! 只有规则返回 `None` 的识别文本才进入本模块，在后台线程里走：
//! - 只读**本机回环**配置（`com.acme.translate` 若指向 127.0.0.1/localhost 优先，
//!   否则用 `backend_router` 本地通道默认配置）——语音原话发不到公网端点；
//! - D8 命名空间 `task=voice` 的缓存键 + D4 单主缓存 + D7 `ai_aux` 配额（不占 `mt`）；
//! - 模型必须输出**严格 JSON** `{"action":"<白名单 id>","confidence":0..1}`：
//!   白名单 = `normalize_voice` 规则能产出的动作全集（去掉 `voice_trigger`），
//!   置信度来源 = 模型自报 `confidence`，低于 [`MIN_CONFIDENCE`] 视为不可信；
//!   非枚举 / 缺字段 / 多字段 / 非 JSON / 低置信一律回落 `VoiceDegraded`，**不产生任何 Action**。
//! - 采纳的结果经白名单事件 `voice.intent` 下发（带代次校验），前端只执行白名单 actionId。
//! - 推理绝不在 `host_command` 同步路径里等待：`request` 只入队并立刻返回。

use fluxhub::kernel::input::action::Action;
use fluxhub::plugins::s7_ai_chain::normalize_voice;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use tauri::AppHandle;

use crate::translate_online::CloudCfg;
use crate::{ai_derived, backend_router, engine, live_state, translate_online};

/// D8 缓存命名空间 + `cacheByTask` 分区名。
pub const TASK: &str = "voice";
/// 采纳的语义动作下发给前端的事件 topic（`live_state::LIVE_TOPICS` 白名单内）。
pub const TOPIC_INTENT: &str = "voice.intent";
/// 语义兜底允许产出的动作 id 全集 = `normalize_voice` 规则可产出的动作（去掉 `voice_trigger`）。
pub const ALLOWED_IDS: &[&str] = &[
    "volume_up",
    "volume_down",
    "confirm",
    "back",
    "menu",
    "home",
    "page_next",
    "page_prev",
    "focus_reset",
    "nav_up",
    "nav_down",
    "nav_left",
    "nav_right",
    "x.fluxhub.player.play_pause",
    "x.fluxhub.player.fullscreen",
];
/// 模型自报置信度下限（含）。缺字段 / 非数值 / 越界 / 低于阈值 → `VoiceDegraded`。
pub const MIN_CONFIDENCE: f64 = 0.75;
/// 送入模型的识别文本上限（字符）：整段独白不送模型，直接降级。
pub const MAX_TEXT_CHARS: usize = 200;

const SYSTEM: &str = "你是播放设备的语音指令解析器。把用户的话映射为下列动作 id 之一：\n\
volume_up 调大音量；volume_down 调小音量；confirm 确认；back 返回；menu 菜单；home 主页；\n\
page_next 下一个/下一页/下一频道；page_prev 上一个/上一页/上一频道；focus_reset 重置焦点；\n\
nav_up 上；nav_down 下；nav_left 左；nav_right 右；\n\
x.fluxhub.player.play_pause 播放/暂停/继续；x.fluxhub.player.fullscreen 全屏切换。\n\
只输出一个 JSON 对象，格式为 {\"action\":\"<动作 id>\",\"confidence\":<0 到 1 的小数>}；\
无法确定时输出 {\"action\":null,\"confidence\":0}。不要输出其它字段，不要解释。";

#[derive(Debug, Default)]
struct Inner {
    /// 在途键 → 捕获代次（同键同代次不重复推理）。
    pending: HashMap<String, u64>,
    last: Option<Value>,
    last_degraded: Option<Value>,
    rule_hits: u64,
    requests: u64,
    pending_hits: u64,
    accepted: u64,
    degraded: u64,
    stale: u64,
}

static STATE: OnceLock<Mutex<Inner>> = OnceLock::new();

fn state() -> &'static Mutex<Inner> {
    STATE.get_or_init(|| Mutex::new(Inner::default()))
}

/// 语义兜底的结果。
#[derive(Debug, Clone, PartialEq)]
pub enum SemanticOutcome {
    /// 规则命中：不调用推理（兜底防线，正常调用方在规则命中时不会进本模块）。
    RuleHit(String),
    /// 白名单枚举 + 置信度达标：唯一允许产生 Action 的分支。
    Accepted {
        action_id: String,
        confidence: f64,
        cached: bool,
    },
    /// VoiceDegraded：非枚举 / 低置信 / 解析失败 / 无本机配置 / 超时 / 旧代次。
    Degraded { reason: String },
}

/// 语义缓存键：识别文本做宽度/空白归一化（复用 `asr::norm_for_cache`）后再哈希；
/// 带提示词版本，改 SYSTEM 或白名单后旧缓存失效。
pub const PROMPT_VERSION: &str = "voice-v2";
pub fn semantic_key(text: &str) -> String {
    ai_derived::sha256_hex(&format!(
        "voice\u{1f}{PROMPT_VERSION}\u{1f}{}",
        crate::asr::norm_for_cache(text)
    ))
}

/// P0-A：在途去重键 = 语义缓存键 + 语音会话令牌（`voiceId` / `voiceEpoch`）。
/// 同一句话在不同语音轮（不同 id 或纪元）里是两次独立请求，不能互相去重掉；
/// 无令牌（运维/文件入口）用 `-` 占位，行为与旧版一致。
fn inflight_key(cache_key: &str, voice_id: Option<u64>, voice_epoch: Option<u64>) -> String {
    let id = voice_id
        .map(|v| v.to_string())
        .unwrap_or_else(|| "-".into());
    let epoch = voice_epoch
        .map(|v| v.to_string())
        .unwrap_or_else(|| "-".into());
    format!("{cache_key}#{id}#{epoch}")
}

/// P0-A：令牌是否仍有效 —— 换台代次未变；带令牌时还要求两个独立源都没变：
/// 语音纪元未被 `voice_cancel` / `shutdown` 递增、没有新一轮起录（`id` 仍是最新轮）。
/// 无令牌（运维/文件入口传 null）只校验换台代次，保持旧行为。
fn voice_token_ok(voice_id: Option<u64>, voice_epoch: Option<u64>, gen: u64) -> bool {
    if !live_state::gen_matches(gen) {
        return false;
    }
    if let Some(epoch) = voice_epoch {
        if epoch != crate::asr::voice_epoch() {
            return false;
        }
    }
    if let Some(id) = voice_id {
        if id != crate::asr::last_voice_id() {
            return false;
        }
    }
    true
}

pub fn build_user(text: &str) -> String {
    format!("用户说：「{}」", text.trim())
}

/// 严格解析模型输出：只收 `{"action": "<ALLOWED_IDS 内>", "confidence": 0..=1}`，
/// 多字段 / 缺字段 / 非枚举 / 低置信一律 Err（交给调用方降级，绝不构造 Action）。
pub fn parse_semantic_reply(raw: &str) -> Result<(Action, f64), String> {
    let t = raw
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let v: Value = serde_json::from_str(t).map_err(|_| "bad-json".to_string())?;
    let obj = v.as_object().ok_or_else(|| "bad-json".to_string())?;
    if obj.keys().any(|k| k != "action" && k != "confidence") {
        return Err("extra-field".into());
    }
    let action_id = obj
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| "non-enum".to_string())?;
    if !ALLOWED_IDS.contains(&action_id) {
        return Err("non-enum".into());
    }
    // 白名单之内仍要过内核命名空间校验（`Action::parse`），不绕过动作契约。
    let action = Action::parse(action_id).map_err(|_| "non-enum".to_string())?;
    let conf = obj
        .get("confidence")
        .ok_or_else(|| "missing-confidence".to_string())?
        .as_f64()
        .filter(|c| c.is_finite())
        .ok_or_else(|| "bad-confidence".to_string())?;
    if !(0.0..=1.0).contains(&conf) {
        return Err("bad-confidence".into());
    }
    if conf < MIN_CONFIDENCE {
        return Err("low-confidence".into());
    }
    Ok((action, conf))
}

/// 纯逻辑 + 可注入推理（单测无网络）：规则命中零推理；旧代次 / 过长文本零推理；
/// 只有严格白名单回复才返回 `Accepted`，其余全部 `Degraded`。
pub fn resolve_with<F>(text: &str, gen: u64, infer: F) -> SemanticOutcome
where
    F: FnOnce(&str, &str) -> ai_derived::InferOutcome,
{
    let t = text.trim();
    if t.is_empty() {
        return SemanticOutcome::Degraded {
            reason: "empty".into(),
        };
    }
    if let Some(a) = normalize_voice(t) {
        return SemanticOutcome::RuleHit(a.as_id().to_string());
    }
    if t.chars().count() > MAX_TEXT_CHARS {
        return SemanticOutcome::Degraded {
            reason: "too-long".into(),
        };
    }
    if !live_state::gen_matches(gen) {
        return SemanticOutcome::Degraded {
            reason: "stale-gen".into(),
        };
    }
    let key = semantic_key(t);
    let user = build_user(t);
    let (raw, cached) = match infer(&key, &user) {
        ai_derived::InferOutcome::Hit(s) => (s, true),
        ai_derived::InferOutcome::Fresh(s) => (s, false),
        ai_derived::InferOutcome::Unavailable(r) => {
            return SemanticOutcome::Degraded {
                reason: format!("unavailable:{r}"),
            };
        }
        ai_derived::InferOutcome::Failed(e) => {
            return SemanticOutcome::Degraded {
                reason: format!("failed:{e}"),
            };
        }
    };
    match parse_semantic_reply(&raw) {
        Ok((action, confidence)) => SemanticOutcome::Accepted {
            action_id: action.as_id().to_string(),
            confidence,
            cached,
        },
        Err(reason) => SemanticOutcome::Degraded { reason },
    }
}

/// 把结果记账并决定是否允许下发：只有 `Accepted` 且代次 / 语音令牌仍是当前值才返回事件载荷。
/// 旧代次 / 令牌失效 / 降级 / 规则命中一律返回 `None`（不下发、不产生 Action）。
fn commit(
    text: &str,
    gen: u64,
    voice_id: Option<u64>,
    voice_epoch: Option<u64>,
    outcome: SemanticOutcome,
) -> Option<Value> {
    let mut s = state().lock().unwrap_or_else(|p| p.into_inner());
    if let SemanticOutcome::RuleHit(_) = outcome {
        // 规则命中本不该调用本模块（调用方已先走 normalize_voice）；仅记数，不推理。
        s.rule_hits += 1;
        return None;
    }
    if !voice_token_ok(voice_id, voice_epoch, gen) {
        // 换台 / 取消 / 新一轮：只记 stale，绝不把旧动作下发到新频道或新语音轮。
        s.stale += 1;
        s.last_degraded = Some(json!({
            "text": text.trim(),
            "reason": "stale-voice",
            "gen": gen,
            "voiceId": voice_id,
            "voiceEpoch": voice_epoch,
        }));
        return None;
    }
    match outcome {
        SemanticOutcome::Accepted {
            action_id,
            confidence,
            cached,
        } => {
            s.accepted += 1;
            let payload = json!({
                "text": text.trim(),
                "actionId": action_id,
                "confidence": confidence,
                "cached": cached,
                "source": "semantic",
                "gen": gen,
                "voiceId": voice_id,
                "voiceEpoch": voice_epoch,
            });
            s.last = Some(payload.clone());
            s.last_degraded = None;
            Some(payload)
        }
        SemanticOutcome::Degraded { reason } => {
            s.degraded += 1;
            s.last_degraded = Some(json!({
                "text": text.trim(),
                "reason": reason,
                "gen": gen,
                "voiceId": voice_id,
                "voiceEpoch": voice_epoch,
            }));
            None
        }
        SemanticOutcome::RuleHit(_) => None,
    }
}

/// 本机回环端点判定（`127.0.0.1` / `localhost`；IPv6 字面量按 `parse_http_url` 规则拒收）。
pub fn is_loopback_endpoint(endpoint: &str) -> bool {
    match crate::net_transport::parse_http_url(endpoint) {
        Ok(u) => u.host.eq_ignore_ascii_case("localhost") || u.host == "127.0.0.1",
        Err(_) => false,
    }
}

/// 候选 C 的模型配置：只用本机回环模型（语音原话不发公网）。
/// `com.acme.translate` 配的是本机 openai 兼容端点时优先（用户自己的本机指令模型）；
/// 否则用调度层本地通道（8080 Qwen3-4B 单实例，`prod().local_cfg()`，翻译与
/// 语音语义/桌宠对话共用）。
pub fn local_cfg() -> CloudCfg {
    if let Some(c) = translate_online::load_cfg() {
        if c.provider == "openai" && is_loopback_endpoint(&c.endpoint) {
            return c;
        }
    }
    backend_router::prod().local_cfg()
}

fn local_infer(key: &str, user: &str, gen: u64) -> ai_derived::InferOutcome {
    let cfg = local_cfg();
    ai_derived::infer_cached_with_cfg(
        &cfg,
        TASK,
        key,
        SYSTEM,
        user,
        ai_derived::AI_AUX_TIMEOUT_MS,
        gen,
    )
}

/// 异步入口（ASR 规则未命中时调用）：只入队 + 起后台线程，**立刻返回**是否进入语义解析。
/// 相同归一化文本在同一代次、同一语音会话令牌（`voice_id` / `voice_epoch`）内已在途时去重
/// （返回 `true`，不重复推理）。令牌为 `None` 时（运维/文件入口）行为与旧版一致。
pub fn request(
    app: &AppHandle,
    text: &str,
    voice_id: Option<u64>,
    voice_epoch: Option<u64>,
) -> bool {
    let t = text.trim();
    if t.is_empty() || t.chars().count() > MAX_TEXT_CHARS {
        return false;
    }
    if normalize_voice(t).is_some() {
        return false; // 规则命中绝不触发推理
    }
    let gen = live_state::current_gen();
    let key = inflight_key(&semantic_key(t), voice_id, voice_epoch);
    {
        let mut s = state().lock().unwrap_or_else(|p| p.into_inner());
        if s.pending.get(&key).is_some_and(|g| *g == gen) {
            s.pending_hits += 1;
            return true;
        }
        s.pending.insert(key.clone(), gen);
        s.requests += 1;
    }
    let app = app.clone();
    let owned = t.to_string();
    std::thread::spawn(move || {
        // P0-A：推理前先验令牌（取消 / 新一轮 / 换台后不再浪费一次推理）。
        let outcome = if voice_token_ok(voice_id, voice_epoch, gen) {
            resolve_with(&owned, gen, |k, u| local_infer(k, u, gen))
        } else {
            SemanticOutcome::Degraded {
                reason: "stale-voice".into(),
            }
        };
        if let Some(payload) = commit(&owned, gen, voice_id, voice_epoch, outcome) {
            // commit 与 emit 之间再验一次（取消晚到）：失败只记 stale，绝不下发旧动作。
            if voice_token_ok(voice_id, voice_epoch, gen)
                && engine::emit_live_state_for(&app, TOPIC_INTENT, payload.clone(), gen)
            {
                fluxhub::elog!(
                    "[voice] 语义兜底命中 action={} confidence={} cached={} voiceId={:?} text={}",
                    payload["actionId"].as_str().unwrap_or(""),
                    payload["confidence"],
                    payload["cached"],
                    voice_id,
                    owned.chars().take(40).collect::<String>()
                );
            } else {
                // 判完令牌/代次到 emit 之间被换台或取消：宁可丢弃也不把旧动作下发。
                let mut s = state().lock().unwrap_or_else(|p| p.into_inner());
                s.stale += 1;
                s.last = None;
            }
        } else {
            let s = state().lock().unwrap_or_else(|p| p.into_inner());
            if let Some(d) = &s.last_degraded {
                fluxhub::elog!(
                    "[voice] 语义兜底降级 reason={} text={}",
                    d["reason"].as_str().unwrap_or(""),
                    owned.chars().take(40).collect::<String>()
                );
            }
        }
        let mut s = state().lock().unwrap_or_else(|p| p.into_inner());
        s.pending.remove(&key);
    });
    true
}

/// 运维/验收入口（`ai_voice_request { text }`）：异步触发，不等待模型；规则命中直接回报。
/// P0-A：运维文本入口不带语音会话令牌（传 null），保持旧行为（只校验换台代次）。
pub fn request_from_args(app: &AppHandle, args: &Value) -> Result<Value, String> {
    let text = args
        .get("text")
        .and_then(Value::as_str)
        .ok_or("ai_voice_request: 需要 text")?;
    let t = text.trim();
    if t.is_empty() {
        return Err("ai_voice_request: text 为空".into());
    }
    if let Some(a) = normalize_voice(t) {
        return Ok(json!({
            "pending": false,
            "ruleHit": a.as_id(),
            "task": TASK,
            "status": status(),
        }));
    }
    let pending = request(app, t, None, None);
    Ok(json!({
        "pending": pending,
        "ruleHit": Value::Null,
        "task": TASK,
        "status": status(),
    }))
}

pub fn status() -> Value {
    let s = state().lock().unwrap_or_else(|p| p.into_inner());
    json!({
        "task": TASK,
        "ruleHits": s.rule_hits,
        "requests": s.requests,
        "pending": s.pending.len(),
        "pendingHits": s.pending_hits,
        "accepted": s.accepted,
        "degraded": s.degraded,
        "stale": s.stale,
        "last": s.last,
        "lastDegraded": s.last_degraded,
        "allowed": ALLOWED_IDS,
        "minConfidence": MIN_CONFIDENCE,
    })
}

/// 运维 / 单测清理：清空在途占位、最近结果与计数。
#[cfg_attr(not(test), allow(dead_code))]
pub fn reset() -> Value {
    let mut s = state().lock().unwrap_or_else(|p| p.into_inner());
    *s = Inner::default();
    json!({ "reset": true, "task": TASK })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 全局 `state()`（计数 / pending / last）的测试串行锁：`commit` / `status` / `reset`
    /// 都读写它，并发跑会互相改计数。锁序固定：先 `asr::VOICE_TEST_LOCK`（若需要），再本锁。
    static STATE_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn gen() -> u64 {
        live_state::current_gen()
    }

    #[test]
    fn rule_hit_never_calls_inference() {
        let before = ai_derived::inferences();
        for (text, want) in [
            ("下一个", "page_next"),
            ("返回", "back"),
            ("请 音量加 一点", "volume_up"),
            ("播放", "x.fluxhub.player.play_pause"),
            ("全屏", "x.fluxhub.player.fullscreen"),
            ("上", "nav_up"),
        ] {
            let out = resolve_with(text, gen(), |_, _| panic!("规则命中不得调用推理：{text}"));
            assert_eq!(out, SemanticOutcome::RuleHit(want.to_string()), "{text}");
        }
        assert_eq!(ai_derived::inferences(), before, "规则命中路径零推理");
    }

    #[test]
    fn allowed_ids_cover_every_rule_action_and_parse() {
        let samples = [
            "确认",
            "确定",
            "ok",
            "返回",
            "后退",
            "菜单",
            "主页",
            "首页",
            "下一页",
            "下一个",
            "上一页",
            "上一个",
            "大声",
            "小声",
            "音量加",
            "音量减",
            "语音",
            "搜索",
            "重置焦点",
            "播放",
            "暂停",
            "继续",
            "全屏",
            "上",
            "下",
            "左",
            "右",
        ];
        for s in samples {
            let id = normalize_voice(s)
                .unwrap_or_else(|| panic!("规则应命中：{s}"))
                .as_id()
                .to_string();
            if id == "voice_trigger" {
                assert!(
                    !ALLOWED_IDS.contains(&id.as_str()),
                    "触发语音自身不得作为语义兜底结果"
                );
                continue;
            }
            assert!(
                ALLOWED_IDS.contains(&id.as_str()),
                "规则动作 {id}（{s}）必须在语义白名单里"
            );
            assert!(
                Action::parse(&id).is_ok(),
                "白名单 id 必须是合法 Action：{id}"
            );
        }
        for id in ALLOWED_IDS {
            assert!(Action::parse(id).is_ok(), "白名单 id 不合法：{id}");
        }
    }

    #[test]
    fn parse_semantic_reply_is_strict_whitelist_json() {
        let (a, c) = parse_semantic_reply(r#"{"action":"volume_down","confidence":0.92}"#).unwrap();
        assert_eq!(a, Action::parse("volume_down").unwrap());
        assert!((c - 0.92).abs() < 1e-9);
        let (a, _) = parse_semantic_reply(
            "```json\n{\"action\":\"x.fluxhub.player.play_pause\",\"confidence\":0.8}\n```",
        )
        .unwrap();
        assert_eq!(a.as_id(), "x.fluxhub.player.play_pause");
        // 边界：confidence 恰好等于阈值允许
        assert!(parse_semantic_reply(r#"{"action":"back","confidence":0.75}"#).is_ok());

        for (raw, want) in [
            (
                r#"{"action":"set_volume_arbitrary","confidence":0.99}"#,
                "non-enum",
            ),
            (
                r#"{"action":"x.evil.plugin.cmd","confidence":0.99}"#,
                "non-enum",
            ),
            (
                r#"{"action":"voice_trigger","confidence":0.99}"#,
                "non-enum",
            ),
            (r#"{"action":null,"confidence":0}"#, "non-enum"),
            (r#"{"action":123,"confidence":0.9}"#, "non-enum"),
            (r#"{"action":"volume_down"}"#, "missing-confidence"),
            (
                r#"{"action":"volume_down","confidence":0.5}"#,
                "low-confidence",
            ),
            (
                r#"{"action":"volume_down","confidence":"high"}"#,
                "bad-confidence",
            ),
            (
                r#"{"action":"volume_down","confidence":1.5}"#,
                "bad-confidence",
            ),
            (
                r#"{"action":"volume_down","confidence":0.9,"extra":1}"#,
                "extra-field",
            ),
            (r#"not json"#, "bad-json"),
            ("[1,2,3]", "bad-json"),
        ] {
            assert_eq!(parse_semantic_reply(raw).unwrap_err(), want, "{raw}");
        }
    }

    #[test]
    fn non_enum_reply_degrades_without_action() {
        let _g = STATE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let out = resolve_with("把音量调小一点", gen(), |key, user| {
            assert_eq!(key, semantic_key("把音量调小一点"));
            assert!(user.contains("把音量调小一点"));
            ai_derived::InferOutcome::Fresh(
                r#"{"action":"set_volume_arbitrary","confidence":0.99}"#.into(),
            )
        });
        assert_eq!(
            out,
            SemanticOutcome::Degraded {
                reason: "non-enum".into()
            }
        );
        assert_eq!(
            commit("把音量调小一点", gen(), None, None, out),
            None,
            "降级不产生事件/动作"
        );
    }

    #[test]
    fn accepted_fresh_and_cached_and_failures_map_to_expected_outcomes() {
        let fresh = resolve_with("声音小一点", gen(), |_, _| {
            ai_derived::InferOutcome::Fresh(r#"{"action":"volume_down","confidence":0.9}"#.into())
        });
        assert_eq!(
            fresh,
            SemanticOutcome::Accepted {
                action_id: "volume_down".into(),
                confidence: 0.9,
                cached: false
            }
        );
        let hit = resolve_with("声音小一点", gen(), |_, _| {
            ai_derived::InferOutcome::Hit(r#"{"action":"volume_down","confidence":0.9}"#.into())
        });
        assert_eq!(
            hit,
            SemanticOutcome::Accepted {
                action_id: "volume_down".into(),
                confidence: 0.9,
                cached: true
            }
        );
        let failed = resolve_with("声音小一点", gen(), |_, _| {
            ai_derived::InferOutcome::Failed("timeout".into())
        });
        assert!(
            matches!(failed, SemanticOutcome::Degraded { ref reason } if reason.contains("failed:timeout"))
        );
        let unavail = resolve_with("声音小一点", gen(), |_, _| {
            ai_derived::InferOutcome::Unavailable("no-config".into())
        });
        assert_eq!(
            unavail,
            SemanticOutcome::Degraded {
                reason: "unavailable:no-config".into()
            }
        );
    }

    #[test]
    fn stale_generation_and_overlong_text_never_infer() {
        let stale = gen().wrapping_add(13);
        let out = resolve_with("把音量调小一点", stale, |_, _| {
            panic!("旧代次不得推理")
        });
        assert_eq!(
            out,
            SemanticOutcome::Degraded {
                reason: "stale-gen".into()
            }
        );

        let long = format!("请把音量调小{}", "啊".repeat(MAX_TEXT_CHARS));
        let out = resolve_with(&long, gen(), |_, _| panic!("过长文本不得推理"));
        assert_eq!(
            out,
            SemanticOutcome::Degraded {
                reason: "too-long".into()
            }
        );

        let empty = resolve_with("   ", gen(), |_, _| panic!("空文本不得推理"));
        assert!(matches!(empty, SemanticOutcome::Degraded { ref reason } if reason == "empty"));
    }

    #[test]
    fn semantic_key_is_normalized_and_namespaced() {
        let a = semantic_key("把 音量 调小");
        let b = semantic_key("把　音量　调小");
        assert_eq!(a, b, "全角空白/宽度归一化后同键");
        assert_ne!(a, semantic_key("把音量调大"));
        let cfg = backend_router::default_local_cfg();
        let voice = backend_router::cache_key_task(TASK, &a, "ai", "ai", "ai-derived", &cfg);
        let summary = backend_router::cache_key_task("summary", &a, "ai", "ai", "ai-derived", &cfg);
        let mt = backend_router::cache_key("把 音量 调小", "en", "zh", "local-hymt3", &cfg);
        assert_ne!(voice, summary, "task=voice 与 summary 各占 D8 命名空间");
        assert_ne!(voice, mt, "voice 缓存键不占用 mt 键");
        assert_eq!(backend_router::task_of_key(&voice), TASK);
    }

    #[test]
    fn commit_delivers_once_and_drops_stale_or_degraded() {
        let _g = STATE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _ = reset();
        let g = gen();
        let payload = commit(
            "把音量调小一点",
            g,
            None,
            None,
            SemanticOutcome::Accepted {
                action_id: "volume_down".into(),
                confidence: 0.9,
                cached: false,
            },
        )
        .expect("当前代次 Accepted 必须允许下发");
        assert_eq!(payload["actionId"], "volume_down");
        assert_eq!(payload["source"], "semantic");
        assert_eq!(payload["gen"], g);
        assert!(
            payload["voiceId"].is_null(),
            "运维/文件入口无令牌：载荷 voiceId 为 null"
        );
        assert!(payload["voiceEpoch"].is_null());
        assert_eq!(status()["accepted"], 1);

        assert_eq!(
            commit(
                "旧代次",
                g.wrapping_add(1),
                None,
                None,
                SemanticOutcome::Accepted {
                    action_id: "page_next".into(),
                    confidence: 0.9,
                    cached: false
                },
            ),
            None,
            "旧代次 Accepted 不得下发"
        );
        assert_eq!(status()["stale"], 1);
        assert_eq!(
            commit(
                "非枚举",
                g,
                None,
                None,
                SemanticOutcome::Degraded {
                    reason: "non-enum".into()
                },
            ),
            None
        );
        assert_eq!(status()["degraded"], 1);
        assert_eq!(
            status()["lastDegraded"]["reason"],
            "non-enum",
            "降级覆盖最近降级原因，不清已采纳结果"
        );
        assert_eq!(status()["last"]["actionId"], "volume_down");
        let _ = reset();
    }

    /// P0-A：语音令牌（voiceId/voiceEpoch）在 commit 前复核——
    /// 取消（纪元递增）/ 新一轮起录（id 变化）后旧语义结果只记 stale，绝不下发；
    /// 运维入口传 null 令牌仍按旧行为下发（只校验换台代次）。
    #[test]
    fn voice_token_gates_semantic_delivery() {
        let _g = crate::asr::VOICE_TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let _s = STATE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _ = reset();
        let g = gen();
        let accepted = |id: &str| SemanticOutcome::Accepted {
            action_id: id.into(),
            confidence: 0.9,
            cached: false,
        };
        // ① 有效令牌（当前轮 id + 当前纪元）→ 允许下发，载荷带 voiceId/voiceEpoch
        let (id, epoch) = crate::asr::test_begin_voice_round();
        let p = commit(
            "把音量调小一点",
            g,
            Some(id),
            Some(epoch),
            accepted("volume_down"),
        )
        .expect("当前轮令牌允许下发");
        assert_eq!(p["actionId"], "volume_down");
        assert_eq!(p["voiceId"], id);
        assert_eq!(p["voiceEpoch"], epoch);
        assert_eq!(status()["accepted"], 1);

        // ② 新一轮起录（id 变了，纪元不变）→ 旧 id 的结果不得下发
        let (id2, epoch2) = crate::asr::test_begin_voice_round();
        assert_eq!(epoch2, epoch, "voice_start 不递增纪元");
        assert_eq!(
            commit(
                "把音量调小一点",
                g,
                Some(id),
                Some(epoch),
                accepted("volume_down")
            ),
            None,
            "新一轮起录后旧 id 的语义结果必须丢弃"
        );
        assert_eq!(status()["stale"], 1);
        assert_eq!(status()["lastDegraded"]["reason"], "stale-voice");
        assert!(
            commit(
                "把音量调小一点",
                g,
                Some(id2),
                Some(epoch),
                accepted("volume_down")
            )
            .is_some(),
            "当前轮令牌仍可下发"
        );

        // ③ 取消（voice_cancel 递增独立纪元）→ 在途语义兜底只记 stale，不下发
        let _ = crate::asr::bump_voice_epoch();
        assert_eq!(
            commit(
                "把音量调小一点",
                g,
                Some(id2),
                Some(epoch),
                accepted("volume_down")
            ),
            None,
            "取消后迟到语义结果不得下发"
        );
        assert_eq!(status()["stale"], 2);

        // ④ 运维/旧入口无令牌 → 只校验换台代次，保持旧行为
        assert!(
            commit("把音量调小一点", g, None, None, accepted("volume_down")).is_some(),
            "无令牌入口保持旧行为"
        );
        assert_eq!(
            commit(
                "把音量调小一点",
                g.wrapping_add(1),
                None,
                None,
                accepted("volume_down")
            ),
            None,
            "无令牌入口换台后仍丢弃"
        );
        let _ = reset();
    }

    /// P0-A：在途去重键必须纳入 voiceId / voiceEpoch（不同轮同一句话不互相吞掉）。
    #[test]
    fn inflight_key_includes_voice_id_and_epoch() {
        let k = semantic_key("把音量调小一点");
        assert_ne!(
            inflight_key(&k, Some(1), Some(0)),
            inflight_key(&k, Some(2), Some(0)),
            "不同 id 不同键"
        );
        assert_ne!(
            inflight_key(&k, Some(1), Some(0)),
            inflight_key(&k, Some(1), Some(1)),
            "不同纪元不同键"
        );
        assert_ne!(
            inflight_key(&k, None, None),
            inflight_key(&k, Some(1), Some(0)),
            "无令牌与带令牌不互相去重"
        );
        assert_eq!(
            inflight_key(&k, Some(1), Some(0)),
            inflight_key(&k, Some(1), Some(0)),
            "同令牌同键才去重"
        );
        assert_eq!(inflight_key(&k, None, None), format!("{k}#-#-"));
    }

    #[test]
    fn local_cfg_only_ever_points_at_loopback() {
        assert!(is_loopback_endpoint(
            "http://127.0.0.1:8080/v1/chat/completions"
        ));
        assert!(is_loopback_endpoint(
            "http://localhost:8080/v1/chat/completions"
        ));
        assert!(!is_loopback_endpoint(
            "https://api.siliconflow.cn/v1/chat/completions"
        ));
        assert!(!is_loopback_endpoint(
            "http://192.168.1.5:8080/v1/chat/completions"
        ));
        assert!(!is_loopback_endpoint("not a url"));
        let cfg = local_cfg();
        assert!(
            is_loopback_endpoint(&cfg.endpoint),
            "语义兜底只能走本机回环：{}",
            cfg.endpoint
        );
        assert_eq!(cfg.provider, "openai");
    }

    #[test]
    fn module_reuses_ai_aux_bucket_and_whitelisted_topic_only() {
        let src = include_str!("ai_voice.rs");
        assert!(
            src.contains("infer_cached_with_cfg"),
            "推理必须复用派生底座唯一出口"
        );
        assert!(
            src.contains("ai_derived::AI_AUX_TIMEOUT_MS"),
            "超时预算与其它派生任务同口径"
        );
        assert!(src.contains("emit_live_state_for") && src.contains("TOPIC_INTENT"));
        // 候选 C 不走自建网络请求、不碰播放/字幕/派生域结构：只借道 D4 缓存与 D7 配额。
        for forbidden in [
            format!("post_json{}", "_deadline"),
            format!("TASK_{}", "MT"),
            format!("DOMAIN_{}", "SUMMARY"),
            format!("DOMAIN_{}", "EPG"),
            format!("ass_{}", "time"),
            format!("sub-{}", "reload"),
        ] {
            assert!(
                !src.contains(&forbidden),
                "{forbidden} 不得出现在语音兜底模块"
            );
        }
    }

    /// 真机自检（需本机 llama-server 在 8080 且配置指向其中）；`cargo test -- --ignored`。
    #[test]
    #[ignore]
    fn semantic_voice_fallback_live_local_llama() {
        let g = gen();
        let mut seen = Vec::new();
        for text in ["把音量调小一点", "声音太大了，小一点"] {
            let out = resolve_with(text, g, |k, u| local_infer(k, u, g));
            eprintln!("[ai_voice live] {text} → {out:?}");
            match &out {
                SemanticOutcome::Accepted {
                    action_id,
                    confidence,
                    ..
                } => {
                    assert!(
                        ALLOWED_IDS.contains(&action_id.as_str()),
                        "非白名单：{action_id}"
                    );
                    assert!(*confidence >= MIN_CONFIDENCE);
                    seen.push(action_id.clone());
                }
                other => panic!("本机模型未输出可采纳枚举：{text} → {other:?}"),
            }
        }
        assert!(
            seen.iter().all(|a| a == "volume_down"),
            "两句调小音量都应解析为 volume_down：{seen:?}"
        );
        // 二次命中 task=voice 缓存：不再触发新推理。
        let inf = ai_derived::inferences();
        let again = resolve_with("把音量调小一点", g, |k, u| local_infer(k, u, g));
        eprintln!("[ai_voice live] 二次 → {again:?}");
        assert!(
            matches!(again, SemanticOutcome::Accepted { ref cached, .. } if *cached),
            "{again:?}"
        );
        assert_eq!(ai_derived::inferences(), inf, "二次命中缓存零推理");
    }
}
