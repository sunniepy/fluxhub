//! 桌宠 P3（v0.11）：按住果果说话 —— 复用宿主语音识别（ASR 录音/引擎）+ 本机回环模型作答。
//!
//! 链路：
//! 桌宠页按住本体 ≥600ms（`PetApp.svelte`）→ pet-shell `pet_talk_start {seq}` → 管道 `talk_start` →
//! [`crate::asr::voice_start`] 起录（与遥控器「按住说话」同一套会话 / 看门狗 / 采集设备）；
//! 松手 → `pet_talk_stop {seq}` → 管道 `talk_stop` → 子线程 [`crate::asr::voice_stop`]（`route:false`：
//! 只取识别文本，不当遥控指令执行）→ 唐诗 / 宋词 / 儿歌 / 故事命中离线语料（R48，[`crate::pet_content`]）
//! 直出 `talk.recite`；其余走本机回环 LLM（人设「果果」，≤40 字口语）→
//! `notify("talk.reply")` → 桌宠气泡 + 本机语音念出。
//!
//! 约束：
//! - 语音原话只发本机回环端点（[`crate::ai_voice::local_cfg`]；云开关默认关也能用，绝不出网）；
//! - 识别原文不落盘（日志只记字数 / 用时 / 错误码，不记原文）；
//! - 任一失败都回 `talk.error`（起录失败）或 `talk.reply {ok:false}`（识别/模型失败），带一句
//!   口语兜底文案，绝不悬挂；
//! - 轮次用 `seq` 守卫：新一轮开始 / 页面放弃后，旧轮迟到的结果直接丢弃。

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Instant;
use tauri::AppHandle;

/// 人设与输出约束（对话系统提示，逐字锁定在探针里）。
pub const SYSTEM: &str = "你是「果果」，住在用户电脑桌面上的小桌宠，性格温柔、开朗、爱撒娇。\
用户在用语音跟你聊天（识别结果可能有错别字，按最自然的意思理解）。\
请用简体中文、口语、亲切地回应：1 到 2 句、总共不超过 40 个字；\
不要列清单、不要用 markdown、不要加引号或表情符号；\
聊天时你只能说话，不能替用户操作电脑、设闹钟、放视频或改设置；被要求代做时如实说做不到；\
不知道或不确定的事就坦白说不知道，不要编造新闻、数字或事实。\
如果上面给了刚才聊过的几句，可以自然接上，但别复述原话。";

/// D8 缓存命名空间（与 `voice` / `summary` / `epg` 并列，不复用它们的缓存键）。
pub const TASK: &str = "pet";
/// 提示词/上下文版本：改了人设、上下文拼法或记忆规则就升一档，旧缓存自然失效。
pub const PROMPT_VERSION: &str = "pet-v2";
/// 多轮记忆：最多记住最近几轮（一问一答算一轮）；只驻留内存，不落盘、不写日志原文。
pub const HISTORY_ROUNDS: usize = 3;
/// 静置多久之后忘掉上文（毫秒）：隔了很久再开口，不该突然接上旧话题。
pub const HISTORY_TTL_MS: u64 = 5 * 60 * 1000;
/// 送进模型的识别文本上限（超出截断，避免把长段独白整段喂进去）。
pub const MAX_HEARD_CHARS: usize = 120;
/// 回给桌宠的文本上限（气泡 + 语音都按短句设计；超出按标点截断并补「…」）。
pub const MAX_REPLY_CHARS: usize = 72;
/// 识别成功后的对话推理墙钟（本机 Qwen3-4B 热态约 1–2s；冷启动/超时按失败回落口语提示）。
const REPLY_TIMEOUT_MS: u32 = 8000;

/// 回给页面的口语兜底（不是识别原文，也不暴露内部错误码）。
pub const MSG_UNHEARD: &str = "我没听清呀，靠近一点再说一次好吗？";
pub const MSG_BUSY: &str = "等一下呀，果果还在听上一句呢～";
pub const MSG_EAR_NOT_READY: &str = "我的耳朵还没准备好，先去把语音识别开起来好吗？";
pub const MSG_LISTEN_FAIL: &str = "唔…我现在听不见，待会儿再跟我说好吗？";
pub const MSG_NO_MODEL: &str = "我的小脑袋还没接上本机模型，等它开起来再问我吧～";
pub const MSG_THINK_FAIL: &str = "哎呀，我刚刚想得太久没想出来…再问我一次吧？";

/// 对话状态机：`phase` 1 = 聆听中（已起录，等松手），2 = 识别/思考中（结果待回）。
#[derive(Debug, Clone)]
struct TalkState {
    seq: u64,
    phase: u8,
    asr_id: Option<u64>,
    asr_epoch: Option<u64>,
}

static TALK: Mutex<Option<TalkState>> = Mutex::new(None);

fn talk() -> std::sync::MutexGuard<'static, Option<TalkState>> {
    TALK.lock().unwrap_or_else(|p| p.into_inner())
}

/// 页面给的轮次还在进行中？（旧轮迟到的识别 / 推理结果按此丢弃。）
fn still_current(seq: u64) -> bool {
    talk().as_ref().is_some_and(|st| st.seq == seq)
}

/// 清掉已结束的轮次（只清自己那一轮，不碰更新的轮）。
fn finish(seq: u64) {
    let mut g = talk();
    if g.as_ref().is_some_and(|st| st.seq == seq) {
        *g = None;
    }
}

/// 从 ASR 错误串（`{code,message}` JSON）取稳定错误码；旧壳纯文本记 `unknown`。
pub fn err_code(raw: &str) -> String {
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v.get("code").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| "unknown".into())
}

/// 起录失败错误码 → 口语提示（页面直接显示/念出）。
pub fn start_err_text(code: &str) -> &'static str {
    match code {
        "busy" => MSG_BUSY,
        "plugin-disabled" | "no-engine" | "no-ffmpeg" | "mic-unavailable" => MSG_EAR_NOT_READY,
        _ => MSG_LISTEN_FAIL,
    }
}

/// 按字符数截断（不切坏 UTF-8）。
pub fn clip_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// 表情符号（模型偶尔不听话会带一个）：语音念不出、气泡里有噪声，净化时一律去掉。
fn is_emoji(c: char) -> bool {
    matches!(c as u32, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0xFE0F | 0x200D)
}

/// 模型输出净化成「一句/两句口语」：
/// - 只取第一行非空正文（多行 / 列表一律取首句）；
/// - 去掉 markdown 强调、代码围栏、行首列表/引用符号；
/// - 去掉「果果：」这类自报家门的前缀；
/// - 去掉外层引号；
/// - 折叠空白，超出 [`MAX_REPLY_CHARS`] 时优先在标点处截断并补「…」。
pub fn sanitize_reply(raw: &str) -> String {
    let first = raw.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let no_md: String = first
        .chars()
        .filter(|c| !matches!(c, '*' | '`' | '#') && !is_emoji(*c))
        .collect();
    let s = no_md
        .trim_start_matches(|c: char| matches!(c, '-' | '•' | '·' | '>' | ' ' | '\u{3000}' | '\t'))
        .trim();
    // 说话人前缀（「果果：」「果果:」之类）—— 模型偶尔把自己名字写进来。
    let s = ["果果：", "果果:", "小果果：", "小果果:"]
        .iter()
        .find_map(|p| s.strip_prefix(p))
        .unwrap_or(s);
    let s = s
        .trim_matches(|c: char| {
            matches!(c, '"' | '\'' | '“' | '”' | '‘' | '’' | '「' | '」' | '『' | '』' | ' ' | '\u{3000}')
        })
        .trim();
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = collapsed.chars().collect();
    if chars.len() <= MAX_REPLY_CHARS {
        return collapsed;
    }
    let head: String = chars[..MAX_REPLY_CHARS - 1].iter().collect();
    let cut = head.rfind(|c: char| {
        matches!(c, '。' | '！' | '？' | '!' | '?' | '…' | '～' | '~' | '，' | ',')
    });
    if let Some(i) = cut {
        // 标点太靠前（< 12 字）宁可直截加省略号，别把回复砍成半句。
        let before = &head[..i];
        let punct = head[i..].chars().next();
        if before.chars().count() + 1 >= 12 {
            let mut s = before.to_string();
            if let Some(c) = punct {
                s.push(c);
            }
            return s.trim().to_string();
        }
    }
    format!("{}…", head.trim_end())
}

/// 一轮对话（用户说的 + 果果答的），带时间戳用于静置过期。
#[derive(Debug, Clone)]
struct Turn {
    user: String,
    reply: String,
    at_ms: u64,
}

/// 多轮记忆：进程内环形队列（不落盘、不发日志原文），最多 [`HISTORY_ROUNDS`] 轮。
static HISTORY: Mutex<VecDeque<Turn>> = Mutex::new(VecDeque::new());

fn history_lock() -> std::sync::MutexGuard<'static, VecDeque<Turn>> {
    HISTORY.lock().unwrap_or_else(|p| p.into_inner())
}

/// 取当前仍有效的上文（旧→新）；静置超过 [`HISTORY_TTL_MS`] 就先清空再返回空。
pub fn history_snapshot(now_ms: u64) -> Vec<(String, String)> {
    let mut g = history_lock();
    if let Some(last) = g.back() {
        if now_ms.saturating_sub(last.at_ms) > HISTORY_TTL_MS {
            g.clear();
        }
    }
    g.iter().map(|t| (t.user.clone(), t.reply.clone())).collect()
}

/// 记一轮成功对话：原文/回复都按各自上限截断，超出轮数丢最旧。
fn remember(heard: &str, reply: &str, now_ms: u64) {
    let mut g = history_lock();
    if let Some(last) = g.back() {
        if now_ms.saturating_sub(last.at_ms) > HISTORY_TTL_MS {
            g.clear();
        }
    }
    g.push_back(Turn {
        user: clip_chars(heard.trim(), MAX_HEARD_CHARS),
        reply: clip_chars(reply.trim(), MAX_REPLY_CHARS),
        at_ms: now_ms,
    });
    while g.len() > HISTORY_ROUNDS {
        g.pop_front();
    }
}

/// 当前记忆轮数（只给状态/日志用，不暴露原文）。
pub fn history_len() -> usize {
    history_lock().len()
}

/// 清空多轮记忆（测试 / 运维复位用）。
#[cfg(test)]
pub fn reset_history() {
    history_lock().clear();
}

/// 对话 user 提示：有上文时把最近几轮拼进去（只读当前快照，不改记忆）。
pub fn build_user(heard: &str, history: &[(String, String)]) -> String {
    let heard = heard.trim();
    if history.is_empty() {
        return format!("用户说：「{heard}」");
    }
    let mut s = String::from("刚才聊过的几句：\n");
    for (u, r) in history {
        s.push_str(&format!("用户：{u}\n果果：{r}\n"));
    }
    s.push_str(&format!("\n现在用户说：「{heard}」"));
    s
}

/// 缓存键：命名空间 + 版本 + 归一化原话 + 上文摘要（同一句话换个上文就是另一问）。
pub fn prompt_key(heard: &str, history: &[(String, String)]) -> String {
    let mut ctx = format!("{PROMPT_VERSION}\u{1f}{}", crate::asr::norm_for_cache(heard));
    for (u, r) in history {
        ctx.push('\u{1e}');
        ctx.push_str(&crate::asr::norm_for_cache(u));
        ctx.push('\u{1d}');
        ctx.push_str(&crate::asr::norm_for_cache(r));
    }
    crate::ai_derived::sha256_hex(&format!("{TASK}\u{1f}{ctx}"))
}

/// 对话推理（阻塞）：只走本机回环模型；失败分类见 [`converse`] 的错误码。
/// 成功的一轮会记进多轮记忆（[`HISTORY_ROUNDS`] 轮 / [`HISTORY_TTL_MS`] 静置过期），
/// 下一轮把上文拼进 user 提示，所以「那你呢」这类追问能接上。
pub fn converse(heard: &str) -> Result<String, &'static str> {
    let cfg = crate::ai_voice::local_cfg();
    let now = crate::util::now_ms();
    let history = history_snapshot(now);
    let key = prompt_key(heard, &history);
    let user = build_user(heard, &history);
    let gen = crate::live_state::current_gen();
    let out = crate::ai_derived::infer_cached_with_cfg(
        &cfg,
        TASK,
        &key,
        SYSTEM,
        &user,
        REPLY_TIMEOUT_MS,
        gen,
    );
    match out {
        crate::ai_derived::InferOutcome::Hit(t) | crate::ai_derived::InferOutcome::Fresh(t) => {
            let clean = sanitize_reply(&t);
            if clean.is_empty() {
                Err("empty")
            } else {
                remember(heard, &clean, crate::util::now_ms());
                Ok(clean)
            }
        }
        crate::ai_derived::InferOutcome::Unavailable(_) => Err("unavailable"),
        crate::ai_derived::InferOutcome::Failed(_) => Err("failed"),
    }
}

/// 管道命令 `talk_start {seq}`：按住果果 → 起录（同一 ASR 会话，同一采集设备）。
pub fn on_start(app: &AppHandle, v: &Value) {
    let Some(seq) = v.get("seq").and_then(Value::as_u64) else {
        fluxhub::elog!("[pet] talk start ignored (no seq)");
        return;
    };
    // 上一轮还在录（页面超时重来 / 连按）：先取消旧会话，避免 voice_start 报 busy。
    let superseded = {
        let mut g = talk();
        let prev = g.as_ref().is_some_and(|st| st.phase == 1);
        if prev {
            *g = None;
        }
        prev
    };
    if superseded {
        let _ = crate::asr::voice_cancel(&json!({}));
        fluxhub::elog!("[pet] talk start supersede prev seq={seq}");
    }
    // R45/R70：唤醒常听可能正占着麦克风 —— 用户主动按住说话优先，让它先让出来；
    // 整个按住 / 松手识别期间都保持 talk_active，防止常听循环在长按超过 1.5s 后插队把本轮 ASR 作废。
    crate::pet_wake::talk_begin();
    match crate::asr::voice_start(app, &json!({})) {
        Ok(r) => {
            let asr_id = r.get("id").and_then(Value::as_u64);
            let asr_epoch = r.get("voiceEpoch").and_then(Value::as_u64);
            *talk() = Some(TalkState {
                seq,
                phase: 1,
                asr_id,
                asr_epoch,
            });
            fluxhub::elog!(
                "[pet] talk start seq={seq} asrId={:?} epoch={:?} engine={}",
                asr_id,
                asr_epoch,
                r.get("engine").and_then(Value::as_str).unwrap_or("?")
            );
        }
        Err(e) => {
            crate::pet_wake::talk_end();
            let code = err_code(&e);
            fluxhub::elog!("[pet] talk start failed seq={seq} code={code}");
            crate::pet_ipc::notify(
                "talk.error",
                json!({ "seq": seq, "code": code, "text": start_err_text(&code) }),
            );
        }
    }
}

/// 管道命令 `talk_stop {seq}`：松手 → 子线程停录 + 识别（只取文本）+ 本机模型作答 → `talk.reply`。
pub fn on_stop(app: &AppHandle, v: &Value) {
    let Some(seq) = v.get("seq").and_then(Value::as_u64) else {
        fluxhub::elog!("[pet] talk stop ignored (no seq)");
        return;
    };
    let (asr_id, asr_epoch) = {
        let mut g = talk();
        let Some(st) = g.as_mut() else {
            crate::pet_wake::talk_end();
            fluxhub::elog!("[pet] talk stop ignored (no session) seq={seq}");
            return;
        };
        if st.seq != seq || st.phase != 1 {
            fluxhub::elog!("[pet] talk stop ignored (stale) seq={seq} cur={}", st.seq);
            return;
        }
        st.phase = 2;
        (st.asr_id, st.asr_epoch)
    };
    let started = Instant::now();
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("pet-talk".into())
        .spawn(move || {
            let mut args = json!({ "route": false });
            if let Some(id) = asr_id {
                args["id"] = json!(id);
            }
            if let Some(ep) = asr_epoch {
                args["voiceEpoch"] = json!(ep);
            }
            let heard = match crate::asr::voice_stop(&app, &args) {
                Ok(r) => {
                    let recognized = r.get("recognized").and_then(Value::as_bool).unwrap_or(false);
                    let text = r
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if !recognized || text.is_empty() {
                        let code = r
                            .get("code")
                            .and_then(Value::as_str)
                            .unwrap_or("unrecognized")
                            .to_string();
                        deliver(seq, false, &code, MSG_UNHEARD, 0, started);
                        return;
                    }
                    text
                }
                Err(e) => {
                    let code = err_code(&e);
                    fluxhub::elog!("[pet] talk stop failed seq={seq} code={code}");
                    deliver(seq, false, &code, MSG_LISTEN_FAIL, 0, started);
                    return;
                }
            };
            // 页面已放弃 / 开了新一轮：不再白花一次推理。
            if !still_current(seq) {
                fluxhub::elog!("[pet] talk stale before infer seq={seq}");
                return;
            }
            let clipped = clip_chars(&heard, MAX_HEARD_CHARS);
            let heard_chars = clipped.chars().count();
            // R48：唐诗 / 宋词 / 儿歌 / 故事走离线语料直出，不白花一次模型推理，也不改人设记忆。
            if let Some(piece) = crate::pet_content::answer(&clipped) {
                deliver_recite(seq, &piece, heard_chars, started);
                return;
            }
            match converse(&clipped) {
                Ok(reply) => deliver(seq, true, "ok", &reply, heard_chars, started),
                Err(code) => {
                    let msg = if code == "unavailable" {
                        MSG_NO_MODEL
                    } else {
                        MSG_THINK_FAIL
                    };
                    deliver(seq, false, code, msg, heard_chars, started);
                }
            }
        });
    if spawned.is_err() {
        fluxhub::elog!("[pet] talk thread spawn failed seq={seq}");
        deliver(seq, false, "internal", MSG_LISTEN_FAIL, 0, started);
    }
}

/// R48：离线语料直出 —— `talk.recite {seq, kind, label, title, author, dynasty, lines}`；
/// 旧轮（被新轮顶掉）直接丢弃；不改人设记忆，日志只记类别 / 字数 / 段数（不落正文）。
fn deliver_recite(seq: u64, piece: &crate::pet_content::Piece, heard_chars: usize, started: Instant) {
    if !still_current(seq) {
        fluxhub::elog!("[pet] talk recite dropped (stale) seq={seq} kind={}", piece.kind.key());
        return;
    }
    finish(seq);
    // R50/R70：先挂朗读静默窗口，再放唤醒循环恢复（顺序反了会有「静默还没挂上、常听已开麦」的窄缝）。
    crate::pet_wake::hold_quiet(crate::pet_content::recite_wait_ms(piece.chars()));
    crate::pet_wake::talk_end();
    crate::pet_ipc::notify("talk.recite", crate::pet_content::recite_event(piece, seq));
    fluxhub::elog!(
        "[pet] talk recite seq={seq} kind={} chars={} lines={} heardChars={heard_chars} turns={} ms={}",
        piece.kind.key(),
        piece.chars(),
        piece.lines.len(),
        history_len(),
        started.elapsed().as_millis()
    );
}

/// 回推本轮话语并收尾：`talk.reply {seq, ok, code, text}`；旧轮（被新轮顶掉）直接丢弃。
fn deliver(seq: u64, ok: bool, code: &str, text: &str, heard_chars: usize, started: Instant) {
    if !still_current(seq) {
        fluxhub::elog!("[pet] talk reply dropped (stale) seq={seq} code={code}");
        return;
    }
    finish(seq);
    // R51/R70：回复 / 兜底也要外放 —— 同样让唤醒常听保持静默；先挂静默再放行唤醒循环。
    crate::pet_wake::hold_quiet(crate::pet_content::recite_wait_ms(text.chars().count()));
    crate::pet_wake::talk_end();
    crate::pet_ipc::notify(
        "talk.reply",
        json!({ "seq": seq, "ok": ok, "code": code, "text": text }),
    );
    fluxhub::elog!(
        "[pet] talk reply seq={seq} ok={} code={code} chars={} heardChars={heard_chars} turns={} ms={}",
        if ok { 1 } else { 0 },
        text.chars().count(),
        history_len(),
        started.elapsed().as_millis()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_prompt_pins_persona_and_limits() {
        assert!(SYSTEM.contains("果果"), "人设名必须是果果");
        assert!(SYSTEM.contains("40 个字"), "输出长度上限写进提示");
        assert!(SYSTEM.contains("简体中文"), "语种约束写进提示");
        assert!(SYSTEM.contains("不能替用户操作电脑"), "不能谎称代做操作（不能设闹钟/放视频）");
        assert_eq!(TASK, "pet");
    }

    #[test]
    fn sanitize_strips_markdown_prefix_and_quotes() {
        assert_eq!(
            sanitize_reply("**果果：** 「你好呀！今天也要开心哦～」\n- 第二行不要"),
            "你好呀！今天也要开心哦～"
        );
        assert_eq!(sanitize_reply("  “好呀~”  "), "好呀~");
        assert_eq!(sanitize_reply("你好呀！😊"), "你好呀！", "表情符号不进气泡/语音");
        assert_eq!(sanitize_reply("- 我在呢，\n坐好啦"), "我在呢，");
        assert_eq!(sanitize_reply("\n\n   "), "");
    }

    #[test]
    fn sanitize_truncates_long_reply_at_punctuation() {
        let long = format!("今天天气真的很好呀，{}", "我们可以一起出去玩很久很久".repeat(8));
        let out = sanitize_reply(&long);
        assert!(out.chars().count() <= MAX_REPLY_CHARS, "len={}", out.chars().count());
        assert!(
            out.ends_with('，') || out.ends_with('…') || out.ends_with('。'),
            "截断应落在标点或省略号: {out}"
        );
        // 没有标点的长串：直截补省略号。
        let plain = sanitize_reply(&"啊".repeat(200));
        assert_eq!(plain.chars().count(), MAX_REPLY_CHARS);
        assert!(plain.ends_with('…'));
    }

    #[test]
    fn clip_chars_never_splits_utf8() {
        assert_eq!(clip_chars("你好世界", 3), "你好世");
        assert_eq!(clip_chars("abc", 10), "abc");
        assert_eq!(clip_chars("", 5), "");
    }

    #[test]
    fn err_code_reads_voice_fail_json_and_falls_back() {
        assert_eq!(err_code("{\"code\":\"busy\",\"message\":\"已在录音中\"}"), "busy");
        assert_eq!(err_code("未找到 FFmpeg"), "unknown");
        assert_eq!(err_code(""), "unknown");
    }

    #[test]
    fn start_err_text_maps_codes_to_spoken_lines() {
        assert_eq!(start_err_text("busy"), MSG_BUSY);
        assert_eq!(start_err_text("plugin-disabled"), MSG_EAR_NOT_READY);
        assert_eq!(start_err_text("no-engine"), MSG_EAR_NOT_READY);
        assert_eq!(start_err_text("no-ffmpeg"), MSG_EAR_NOT_READY);
        assert_eq!(start_err_text("mic-unavailable"), MSG_EAR_NOT_READY);
        assert_eq!(start_err_text("weird"), MSG_LISTEN_FAIL);
    }

    static HISTORY_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn prompt_key_is_normalized_and_namespaced() {
        let a = prompt_key("今天 天气 怎么样", &[]);
        let b = prompt_key("今天　天气　怎么样", &[]);
        assert_eq!(a, b, "全角空白归一后同键");
        assert_ne!(a, prompt_key("今天天气好吗", &[]));
        assert!(PROMPT_VERSION.starts_with("pet-v"), "缓存键带版本，改提示词即换键");
    }

    #[test]
    fn build_user_without_history_is_plain_and_with_history_is_contextual() {
        let plain = build_user("你好呀", &[]);
        assert_eq!(plain, "用户说：「你好呀」");
        let hist = vec![
            ("我今天有点累".to_string(), "那早点休息呀".to_string()),
            ("陪我聊会儿".to_string(), "好呀我陪你".to_string()),
        ];
        let ctx = build_user("你喜欢什么", &hist);
        assert!(ctx.starts_with("刚才聊过的几句："));
        assert!(ctx.contains("用户：我今天有点累\n果果：那早点休息呀"));
        assert!(ctx.contains("用户：陪我聊会儿\n果果：好呀我陪你"));
        assert!(ctx.ends_with("现在用户说：「你喜欢什么」"));
        // 同一句话上文不同 → 缓存键不同，不会拿旧上下文的答案复用。
        assert_ne!(prompt_key("你喜欢什么", &[]), prompt_key("你喜欢什么", &hist));
        assert_ne!(prompt_key("你喜欢什么", &hist), prompt_key("你喜欢什么", &hist[..1]));
    }

    #[test]
    fn history_keeps_latest_rounds_and_drops_oldest() {
        let _g = HISTORY_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        reset_history();
        for i in 1..=(HISTORY_ROUNDS + 2) {
            remember(&format!("问{i}"), &format!("答{i}"), 1_000);
        }
        let snap = history_snapshot(1_500);
        assert_eq!(snap.len(), HISTORY_ROUNDS, "只留最近几轮");
        assert_eq!(snap[0].0, "问3", "最旧的被丢掉");
        assert_eq!(snap[HISTORY_ROUNDS - 1].1, format!("答{}", HISTORY_ROUNDS + 2));
        assert_eq!(history_len(), HISTORY_ROUNDS);
        reset_history();
        assert!(history_snapshot(1_500).is_empty());
    }

    #[test]
    fn history_expires_after_idle_ttl() {
        let _g = HISTORY_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        reset_history();
        remember("在吗", "在呀", 10_000);
        assert_eq!(history_snapshot(10_000 + HISTORY_TTL_MS).len(), 1, "恰好到点仍算有效");
        assert!(history_snapshot(10_000 + HISTORY_TTL_MS + 1).is_empty(), "静置超时忘掉上文");
        assert_eq!(history_len(), 0, "过期清空后记忆归零");
        // 过期后再记一轮：从新的一轮重新开始，不把旧上文带回来。
        remember("新话题", "好呀", 10_000 + HISTORY_TTL_MS + 2);
        let snap = history_snapshot(10_000 + HISTORY_TTL_MS + 10);
        assert_eq!(snap, vec![("新话题".to_string(), "好呀".to_string())]);
        reset_history();
    }

    /// 真机链路（`#[ignore]`）：需本机 llama-server 在 127.0.0.1:8080 跑 Qwen3-4B。
    /// 运行：`cargo test --offline pet_talk::tests::live_local_model_answers -- --ignored --nocapture`
    #[test]
    #[ignore = "live: 需要本机 llama-server 在 127.0.0.1:8080 运行（Qwen3-4B）"]
    fn live_local_model_answers() {
        reset_history();
        let reply = converse("你好呀，你今天开心吗？").expect("本机模型应能作答");
        println!("reply={reply}");
        assert!(!reply.is_empty());
        assert!(reply.chars().count() <= MAX_REPLY_CHARS);
    }

    /// 真机链路（`#[ignore]`）：多轮记忆——第二轮追问要能接上第一轮说的内容。
    /// 运行：`cargo test --offline pet_talk::tests::live_local_model_remembers -- --ignored --nocapture`
    #[test]
    #[ignore = "live: 需要本机 llama-server 在 127.0.0.1:8080 运行（Qwen3-4B）"]
    fn live_local_model_remembers_previous_turn() {
        reset_history();
        let first = converse("我最喜欢吃草莓，记住了吗？").expect("第一轮应能作答");
        assert_eq!(history_len(), 1, "成功一轮即入记忆");
        let second = converse("我最喜欢吃什么？").expect("第二轮应能作答");
        println!("first={first}\nsecond={second}\nturns={}", history_len());
        assert!(
            second.contains("草莓"),
            "多轮上下文应让第二轮答出上一轮说过的草莓：{second}"
        );
        assert_eq!(history_len(), 2);
        reset_history();
    }
}
