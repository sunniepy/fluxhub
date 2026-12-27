//! 候选 D：多 ASR 候选并发仲裁（设计 §13.3 D / §13.5 验收）。
//!
//! 把「SenseVoice 主 → Fun-ASR-Nano 托底」的串行链改为**并发候选 + 内核 `arbitrate`**：
//! - 壳层并起两个引擎（[`race`]），候选交给 `fluxhub::plugins::s7_ai_chain::arbitrate`
//!   按 `(confidence ↓, time_ms ↑, plugin_id ↑)` 取**唯一**胜者（确定性总序，不在此重写排序）；
//! - 缺口：SenseVoice 不直接给置信度。[`estimate_confidence`] 用**确定性规则**估计：
//!   引擎先验沿用 0.6.51 起的静态值（SenseVoice 88 / Nano 84 / whisper 80）+ 输出质量惩罚
//!   （空 → 0；无有效字符 −60；循环/退化重复 −45）。干净输出仍是 88 > 84，主引擎优先不变；
//!   SenseVoice 输出退化时 43 < 84，由干净的 Nano 反超（真机夹具见 `asr.rs` ignored 用例）；
//! - 延迟保护：主引擎高置信（≥ [`FAST_ACCEPT_MIN`]）时只给次引擎 [`DUAL_GRACE`] 宽限，
//!   超时按单候选快通（不让语音键从 SenseVoice 的 ~0.9s 退化到等 Nano 的 ~2.3s）；
//!   主引擎失败/低置信时阻塞等次引擎完成，托底语义保持；
//! - 换台：候选收集后由调用方传入**最终**代次校验结果（`LIVE_GEN` 唯一代次源）；
//!   不匹配 → [`Verdict::Stale`]，**全部候选丢弃**、不返回文本/动作；
//! - 只做 ASR 候选决策与只读计数，不写播放/EPG/插件配置，不改内核 seam / manifest。

use fluxhub::kernel::device_profile::InputMode;
use fluxhub::plugins::s7_ai_chain::{arbitrate, AsrCandidate};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const ENGINE_SENSEVOICE: &str = "funasr-sensevoice";
pub const ENGINE_NANO: &str = "funasr-nano";
pub const ENGINE_WHISPER: &str = "whisper";

/// 候选的 `plugin_id`：`arbitrate` 的第三顺位（同置信度、同耗时）按字典序兜底，
/// `com.acme.asr.nano` < `com.acme.asr.sensevoice`（确定性唯一，不靠候选顺序）。
pub const PLUGIN_ID_SENSEVOICE: &str = "com.acme.asr.sensevoice";
pub const PLUGIN_ID_NANO: &str = "com.acme.asr.nano";

/// 一次引擎调用在仲裁里的身份（引擎名 + plugin_id）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineSpec {
    pub engine: &'static str,
    pub plugin_id: &'static str,
}

pub const SENSEVOICE: EngineSpec = EngineSpec {
    engine: ENGINE_SENSEVOICE,
    plugin_id: PLUGIN_ID_SENSEVOICE,
};
pub const NANO: EngineSpec = EngineSpec {
    engine: ENGINE_NANO,
    plugin_id: PLUGIN_ID_NANO,
};

/// 引擎先验（沿用 0.6.51 静态置信度：SenseVoice 88 / Nano 84 / whisper 80）。
pub const PRIOR_SENSEVOICE: u32 = 88;
pub const PRIOR_NANO: u32 = 84;
pub const PRIOR_WHISPER: u32 = 80;
pub const PRIOR_DEFAULT: u32 = 70;
/// 无有效字符（纯标点/符号）扣分。
pub const PENALTY_NO_CONTENT: u32 = 60;
/// 循环/退化重复（ASR 幻觉典型形态）扣分；大于先验差（88−84=4），使干净 Nano 能反超。
pub const PENALTY_LOOP: u32 = 45;
/// 主引擎快通阈值（含）：达到即可不等慢次引擎（SenseVoice 干净 88 ≥ 80）。
pub const FAST_ACCEPT_MIN: u32 = 80;
/// 主引擎快通后等待次引擎的宽限。
pub const DUAL_GRACE: Duration = Duration::from_millis(250);

pub fn prior_for(engine: &str) -> u32 {
    match engine {
        ENGINE_SENSEVOICE => PRIOR_SENSEVOICE,
        ENGINE_NANO => PRIOR_NANO,
        ENGINE_WHISPER => PRIOR_WHISPER,
        _ => PRIOR_DEFAULT,
    }
}

/// 退化重复（循环幻觉）规则判定：去空白后任意周期 p∈[1,12] 的字符复现率 ≥ 80%
/// （且长度 ≥ 8），或 ≥5 个空白词里同一个词占 ≥ 50%。正常短句/单字命令不误伤。
pub fn is_degenerate_repetition(text: &str) -> bool {
    let compact: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.len() >= 8 {
        let max_p = 12.min(compact.len() / 3);
        for p in 1..=max_p {
            let same = (p..compact.len())
                .filter(|&i| compact[i] == compact[i - p])
                .count();
            if (same as f32) >= 0.8 * ((compact.len() - p) as f32) {
                return true;
            }
        }
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() >= 5 {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for w in &words {
            *counts.entry(*w).or_insert(0) += 1;
        }
        if counts.values().any(|&n| n * 2 >= words.len()) {
            return true;
        }
    }
    false
}

/// 确定性规则置信度（0..=100）：
/// - 空 / 纯空白 → 0；
/// - 无任何字母数字（纯标点/控制符）→ 先验 −[`PENALTY_NO_CONTENT`]；
/// - 退化重复 → 先验 −[`PENALTY_LOOP`]；
/// - 其它 → 引擎先验（干净 SenseVoice 88 / Nano 84 / whisper 80）。
pub fn estimate_confidence(engine: &str, text: &str) -> u32 {
    let t = text.trim();
    if t.is_empty() {
        return 0;
    }
    let prior = prior_for(engine);
    if !t.chars().any(|c| c.is_alphanumeric()) {
        return prior.saturating_sub(PENALTY_NO_CONTENT);
    }
    if is_degenerate_repetition(t) {
        return prior.saturating_sub(PENALTY_LOOP);
    }
    prior.min(100)
}

/// 一次引擎调用的候选结果（成功或失败 + 自身耗时）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub spec: EngineSpec,
    pub result: Result<String, String>,
    pub elapsed_ms: u64,
}

impl Outcome {
    #[cfg(test)]
    pub fn ok(spec: EngineSpec, text: &str, elapsed_ms: u64) -> Self {
        Self {
            spec,
            result: Ok(text.to_string()),
            elapsed_ms,
        }
    }
    pub fn err(spec: EngineSpec, msg: &str, elapsed_ms: u64) -> Self {
        Self {
            spec,
            result: Err(msg.to_string()),
            elapsed_ms,
        }
    }
}

/// 仲裁结论：唯一胜者 / 全失败 / 换台丢弃。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Winner {
        engine: &'static str,
        plugin_id: String,
        text: String,
        confidence: u32,
        time_ms: u64,
        /// 参与仲裁的候选数（2 = 两引擎都有候选；1 = 单候选/快通）。
        considered: usize,
    },
    Failed {
        reason: String,
    },
    Stale,
}

/// 纯裁决：把成功候选映射成 `AsrCandidate` 后**只**交给内核 `arbitrate` 选唯一胜者
/// （`InputMode::All`，两引擎都是全局可用能力）。`gen_ok` 为候选收集完成后的最终代次判定：
/// 不匹配 → 全部候选丢弃。无副作用、可独立单测。
pub fn arbitrate_outcomes(outcomes: &[Outcome], gen_ok: bool) -> Verdict {
    if !gen_ok {
        return Verdict::Stale;
    }
    let mut cands: Vec<AsrCandidate> = Vec::new();
    let mut meta: Vec<EngineSpec> = Vec::new();
    let mut errs: Vec<String> = Vec::new();
    for o in outcomes {
        match &o.result {
            Ok(text) => {
                let confidence = estimate_confidence(o.spec.engine, text);
                cands.push(AsrCandidate {
                    plugin_id: o.spec.plugin_id.to_string(),
                    text: text.clone(),
                    confidence,
                    time_ms: o.elapsed_ms,
                    input_mode: InputMode::All,
                });
                meta.push(o.spec);
            }
            Err(e) => errs.push(format!("{}: {e}", o.spec.engine)),
        }
    }
    if cands.is_empty() {
        return Verdict::Failed {
            reason: errs.join("；"),
        };
    }
    // 候选非空时内核 `arbitrate` 必返回 Some（确定性总序）；仅作防御性兜底，不回退自写排序。
    let Some(idx) = arbitrate(&cands, InputMode::All) else {
        return Verdict::Failed {
            reason: "仲裁无胜者（候选非空但 arbitrate 返回 None）".into(),
        };
    };
    let c = &cands[idx];
    Verdict::Winner {
        engine: meta[idx].engine,
        plugin_id: c.plugin_id.clone(),
        text: c.text.clone(),
        confidence: c.confidence,
        time_ms: c.time_ms,
        considered: cands.len(),
    }
}

fn spawn_worker<F>(name: &str, spec: EngineSpec, f: F) -> mpsc::Receiver<Outcome>
where
    F: FnOnce() -> Result<String, String> + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    match std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            let t0 = Instant::now();
            let result = f();
            let _ = tx.send(Outcome {
                spec,
                result,
                elapsed_ms: t0.elapsed().as_millis() as u64,
            });
        }) {
        Ok(_) => rx,
        Err(e) => {
            let (tx2, rx2) = mpsc::channel();
            let _ = tx2.send(Outcome::err(spec, &format!("启动工作线程失败：{e}"), 0));
            rx2
        }
    }
}

fn recv_outcome(rx: &mpsc::Receiver<Outcome>, spec: EngineSpec) -> Outcome {
    rx.recv()
        .unwrap_or_else(|_| Outcome::err(spec, "工作线程提前退出", 0))
}

/// 并发启动主/次引擎并收集候选（不含代次判定与状态记账）。
/// - 主引擎成功且规则置信度 ≥ [`FAST_ACCEPT_MIN`] → 只等次引擎 `grace`，超时按单候选快通
///   （返回 `fast_accepted = true`；次引擎线程自行收尾，结果丢弃）；
/// - 否则阻塞等次引擎完成，两候选一起返回（由 [`arbitrate_outcomes`] 决定唯一胜者）。
pub fn race<F1, F2>(
    primary: EngineSpec,
    primary_call: F1,
    secondary: EngineSpec,
    secondary_call: F2,
    grace: Duration,
) -> (Vec<Outcome>, bool)
where
    F1: FnOnce() -> Result<String, String> + Send + 'static,
    F2: FnOnce() -> Result<String, String> + Send + 'static,
{
    let primary_rx = spawn_worker("fluxhub-asr-primary", primary, primary_call);
    let secondary_rx = spawn_worker("fluxhub-asr-secondary", secondary, secondary_call);

    let primary_out = recv_outcome(&primary_rx, primary);
    let primary_fast = match &primary_out.result {
        Ok(t) => !t.trim().is_empty() && estimate_confidence(primary.engine, t) >= FAST_ACCEPT_MIN,
        Err(_) => false,
    };
    if primary_fast {
        match secondary_rx.recv_timeout(grace) {
            Ok(sec) => return (vec![primary_out, sec], false),
            Err(mpsc::RecvTimeoutError::Timeout) => return (vec![primary_out], true),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return (
                    vec![primary_out, Outcome::err(secondary, "工作线程提前退出", 0)],
                    false,
                );
            }
        }
    }
    let secondary_out = recv_outcome(&secondary_rx, secondary);
    (vec![primary_out, secondary_out], false)
}

// ---------------------------------------------------------------------------
// 可观测状态（只读计数 + 最近一次）
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct Inner {
    total: u64,
    dual: u64,
    single: u64,
    fast_accepted: u64,
    sensevoice_wins: u64,
    nano_wins: u64,
    other_wins: u64,
    failed: u64,
    stale_discarded: u64,
    last: Option<Value>,
    last_stale: Option<Value>,
    last_failed: Option<Value>,
}

static STATE: OnceLock<Mutex<Inner>> = OnceLock::new();

fn state() -> &'static Mutex<Inner> {
    STATE.get_or_init(|| Mutex::new(Inner::default()))
}

fn trunc(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn candidates_json(outcomes: &[Outcome]) -> Value {
    Value::Array(
        outcomes
            .iter()
            .map(|o| match &o.result {
                Ok(t) => json!({
                    "engine": o.spec.engine,
                    "ok": true,
                    "confidence": estimate_confidence(o.spec.engine, t),
                    "timeMs": o.elapsed_ms,
                    "text": trunc(t, 60),
                }),
                Err(e) => json!({
                    "engine": o.spec.engine,
                    "ok": false,
                    "error": trunc(e, 120),
                    "timeMs": o.elapsed_ms,
                }),
            })
            .collect(),
    )
}

/// 记录一次仲裁结果（纯函数 [`arbitrate_outcomes`] 的记账外壳），返回本次 `last*` 快照。
pub fn record(verdict: &Verdict, fast_accepted: bool, outcomes: &[Outcome]) -> Value {
    let mut s = state().lock().unwrap_or_else(|p| p.into_inner());
    s.total = s.total.saturating_add(1);
    match verdict {
        Verdict::Winner {
            engine,
            plugin_id,
            text,
            confidence,
            time_ms,
            considered,
        } => {
            if *considered >= 2 {
                s.dual = s.dual.saturating_add(1);
            } else {
                s.single = s.single.saturating_add(1);
            }
            if fast_accepted {
                s.fast_accepted = s.fast_accepted.saturating_add(1);
            }
            match *engine {
                ENGINE_SENSEVOICE => s.sensevoice_wins = s.sensevoice_wins.saturating_add(1),
                ENGINE_NANO => s.nano_wins = s.nano_wins.saturating_add(1),
                _ => s.other_wins = s.other_wins.saturating_add(1),
            }
            let v = json!({
                "engine": engine,
                "pluginId": plugin_id,
                "text": trunc(text, 60),
                "confidence": confidence,
                "timeMs": time_ms,
                "considered": considered,
                "fastAccepted": fast_accepted,
                "candidates": candidates_json(outcomes),
            });
            s.last = Some(v.clone());
            v
        }
        Verdict::Stale => {
            s.stale_discarded = s.stale_discarded.saturating_add(1);
            let v = json!({
                "discarded": outcomes.len(),
                "fastAccepted": fast_accepted,
                "candidates": candidates_json(outcomes),
            });
            s.last_stale = Some(v.clone());
            v
        }
        Verdict::Failed { reason } => {
            s.failed = s.failed.saturating_add(1);
            let v =
                json!({ "reason": trunc(reason, 200), "candidates": candidates_json(outcomes) });
            s.last_failed = Some(v.clone());
            v
        }
    }
}

/// `asr_arbitrate_status`：候选 D 只读状态（计数 + 最近一次胜者/丢弃/失败 + 规则参数）。
pub fn status() -> Value {
    let s = state().lock().unwrap_or_else(|p| p.into_inner());
    json!({
        "total": s.total,
        "dual": s.dual,
        "single": s.single,
        "fastAccepted": s.fast_accepted,
        "sensevoiceWins": s.sensevoice_wins,
        "nanoWins": s.nano_wins,
        "otherWins": s.other_wins,
        "failed": s.failed,
        "staleDiscarded": s.stale_discarded,
        "last": s.last,
        "lastStale": s.last_stale,
        "lastFailed": s.last_failed,
        "enginePrior": {
            ENGINE_SENSEVOICE: PRIOR_SENSEVOICE,
            ENGINE_NANO: PRIOR_NANO,
            ENGINE_WHISPER: PRIOR_WHISPER,
            "other": PRIOR_DEFAULT,
        },
        "penaltyLoop": PENALTY_LOOP,
        "penaltyNoContent": PENALTY_NO_CONTENT,
        "fastAcceptMin": FAST_ACCEPT_MIN,
        "graceMs": DUAL_GRACE.as_millis() as u64,
    })
}

/// 清零计数（测试与运维复位）。
pub fn reset() -> Value {
    {
        let mut s = state().lock().unwrap_or_else(|p| p.into_inner());
        *s = Inner::default();
    }
    status()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confidence_priors_preserve_legacy_values_for_clean_text() {
        assert_eq!(estimate_confidence(ENGINE_SENSEVOICE, "打开播放"), 88);
        assert_eq!(estimate_confidence(ENGINE_NANO, "打开播放"), 84);
        assert_eq!(estimate_confidence(ENGINE_WHISPER, "打开播放"), 80);
        assert_eq!(
            estimate_confidence(ENGINE_SENSEVOICE, "欢迎收听今天的节目。"),
            88
        );
        assert_eq!(estimate_confidence(ENGINE_SENSEVOICE, "   "), 0);
        assert_eq!(estimate_confidence(ENGINE_NANO, ""), 0);
        assert_eq!(prior_for("other-engine"), PRIOR_DEFAULT);
    }

    #[test]
    fn repetition_rules_catch_loops_but_not_normal_speech() {
        for bad in [
            "好的好的好的好的好的好的",
            "啊啊啊啊啊啊啊啊啊啊",
            "thank you thank you thank you thank you",
            "no no no no no no",
        ] {
            assert!(is_degenerate_repetition(bad), "应判退化重复：{bad}");
        }
        for good in [
            "欢迎大家来体验达摩院推出的语音识别模型。",
            "把音量调小一点",
            "打开播放",
            "Good morning, everyone.",
            "上",
        ] {
            assert!(!is_degenerate_repetition(good), "正常语音不得误伤：{good}");
        }
        // 退化重复扣 45：SenseVoice 88→43、Nano 84→39；纯标点扣 60：88→28。
        assert_eq!(
            estimate_confidence(ENGINE_SENSEVOICE, "好的好的好的好的好的好的"),
            43
        );
        assert_eq!(
            estimate_confidence(ENGINE_NANO, "好的好的好的好的好的好的"),
            39
        );
        assert_eq!(estimate_confidence(ENGINE_SENSEVOICE, "……！？？"), 28);
    }

    #[test]
    fn arbitrate_picks_unique_winner_by_kernel_order() {
        // 两候选都干净：SenseVoice 88 > Nano 84
        let both = vec![
            Outcome::ok(SENSEVOICE, "打开播放", 850),
            Outcome::ok(NANO, "打开播放", 2300),
        ];
        match arbitrate_outcomes(&both, true) {
            Verdict::Winner {
                engine,
                confidence,
                considered,
                ..
            } => {
                assert_eq!(engine, ENGINE_SENSEVOICE);
                assert_eq!(confidence, 88);
                assert_eq!(considered, 2);
            }
            v => panic!("应由 SenseVoice 胜出：{v:?}"),
        }
        // 与候选传入顺序无关（内核总序确定性）：结果逐字段一致
        let rev = vec![both[1].clone(), both[0].clone()];
        assert_eq!(
            arbitrate_outcomes(&both, true),
            arbitrate_outcomes(&rev, true)
        );
        // SenseVoice 退化 43 < 干净 Nano 84 → Nano 反超
        let degraded = vec![
            Outcome::ok(SENSEVOICE, "好的好的好的好的好的好的", 900),
            Outcome::ok(NANO, "打开播放", 2200),
        ];
        match arbitrate_outcomes(&degraded, true) {
            Verdict::Winner {
                engine, confidence, ..
            } => {
                assert_eq!(engine, ENGINE_NANO);
                assert_eq!(confidence, 84);
            }
            v => panic!("退化主引擎应被干净次引擎反超：{v:?}"),
        }
        // 同先验、同耗时 → plugin_id↑ 字典序（com.acme.asr.a < com.acme.asr.b）
        let a = EngineSpec {
            engine: "a",
            plugin_id: "com.acme.asr.b",
        };
        let b = EngineSpec {
            engine: "b",
            plugin_id: "com.acme.asr.a",
        };
        let tie = vec![
            Outcome {
                spec: a,
                result: Ok("打开播放".into()),
                elapsed_ms: 500,
            },
            Outcome {
                spec: b,
                result: Ok("打开播放".into()),
                elapsed_ms: 500,
            },
        ];
        match arbitrate_outcomes(&tie, true) {
            Verdict::Winner {
                plugin_id, engine, ..
            } => {
                assert_eq!(plugin_id, "com.acme.asr.a", "plugin_id↑ 字典序兜底");
                assert_eq!(engine, "b");
            }
            v => panic!("{v:?}"),
        }
        // 同先验、不同耗时 → time_ms↑ 早者胜
        let x = EngineSpec {
            engine: "x",
            plugin_id: "com.acme.asr.x",
        };
        let y = EngineSpec {
            engine: "y",
            plugin_id: "com.acme.asr.y",
        };
        let slow_fast = vec![
            Outcome {
                spec: x,
                result: Ok("打开播放".into()),
                elapsed_ms: 900,
            },
            Outcome {
                spec: y,
                result: Ok("打开播放".into()),
                elapsed_ms: 120,
            },
        ];
        match arbitrate_outcomes(&slow_fast, true) {
            Verdict::Winner { engine, .. } => assert_eq!(engine, "y", "time_ms↑ 早者胜"),
            v => panic!("{v:?}"),
        }
    }

    #[test]
    fn single_empty_and_failed_candidates_are_explicit() {
        // 主失败 → 单候选胜出（托底）
        let one = vec![
            Outcome::err(SENSEVOICE, "exit 1", 30),
            Outcome::ok(NANO, "打开播放", 2100),
        ];
        match arbitrate_outcomes(&one, true) {
            Verdict::Winner {
                engine, considered, ..
            } => {
                assert_eq!(engine, ENGINE_NANO);
                assert_eq!(considered, 1);
            }
            v => panic!("{v:?}"),
        }
        // 全失败 → Failed 带两引擎原因
        let none = vec![
            Outcome::err(SENSEVOICE, "e1", 30),
            Outcome::err(NANO, "e2", 40),
        ];
        match arbitrate_outcomes(&none, true) {
            Verdict::Failed { reason } => {
                assert!(reason.contains("e1") && reason.contains("e2"), "{reason}");
            }
            v => panic!("{v:?}"),
        }
        // 空串候选 0 分，输给非空候选
        let empty_vs_ok = vec![
            Outcome::ok(SENSEVOICE, "", 100),
            Outcome::ok(NANO, "打开播放", 300),
        ];
        match arbitrate_outcomes(&empty_vs_ok, true) {
            Verdict::Winner {
                engine, confidence, ..
            } => {
                assert_eq!(engine, ENGINE_NANO);
                assert_eq!(confidence, 84);
            }
            v => panic!("{v:?}"),
        }
        // 仅空串：也由仲裁给出唯一（空）结果，置信度 0
        let only_empty = vec![Outcome::ok(SENSEVOICE, "", 100)];
        match arbitrate_outcomes(&only_empty, true) {
            Verdict::Winner {
                text, confidence, ..
            } => {
                assert!(text.is_empty());
                assert_eq!(confidence, 0);
            }
            v => panic!("{v:?}"),
        }
    }

    #[test]
    fn stale_generation_discards_every_candidate() {
        let both = vec![
            Outcome::ok(SENSEVOICE, "打开播放", 850),
            Outcome::ok(NANO, "打开播放", 2300),
        ];
        assert_eq!(
            arbitrate_outcomes(&both, false),
            Verdict::Stale,
            "换台后即使有胜者也全部丢弃"
        );
        assert_eq!(arbitrate_outcomes(&[], false), Verdict::Stale);
    }

    #[test]
    fn race_runs_both_engines_concurrently_and_collects_two_candidates() {
        let (p_tx, p_rx) = mpsc::channel::<()>();
        let (s_tx, s_rx) = mpsc::channel::<()>();
        let p = move || {
            let _ = p_tx.send(());
            s_rx.recv_timeout(Duration::from_secs(2))
                .map_err(|_| "未并发".to_string())?;
            Ok("打开播放".to_string())
        };
        let s = move || {
            let _ = s_tx.send(());
            p_rx.recv_timeout(Duration::from_secs(2))
                .map_err(|_| "未并发".to_string())?;
            Ok("打开播放".to_string())
        };
        let (outcomes, fast) = race(SENSEVOICE, p, NANO, s, Duration::from_millis(200));
        assert!(!fast, "两候选都在宽限内到达时不走快通");
        assert_eq!(outcomes.len(), 2);
        assert!(
            outcomes
                .iter()
                .all(|o| o.result.as_ref().map(|s| s.as_str()) == Ok("打开播放")),
            "两引擎必须同时在跑（互相等到对方启动）：{outcomes:?}"
        );
        let v = arbitrate_outcomes(&outcomes, true);
        assert!(
            matches!(
                v,
                Verdict::Winner {
                    engine: ENGINE_SENSEVOICE,
                    considered: 2,
                    ..
                }
            ),
            "两候选只出一个胜者：{v:?}"
        );
    }

    #[test]
    fn race_fast_accepts_clean_primary_without_waiting_for_slow_secondary() {
        let primary = || Ok("打开播放".to_string());
        let secondary = move || {
            std::thread::sleep(Duration::from_millis(400));
            Ok("打开播放".to_string())
        };
        let t0 = Instant::now();
        let (outcomes, fast) = race(
            SENSEVOICE,
            primary,
            NANO,
            secondary,
            Duration::from_millis(30),
        );
        let waited = t0.elapsed();
        assert!(fast, "主引擎干净高置信（88 ≥ 80）→ 快通");
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].spec, SENSEVOICE);
        assert!(
            waited < Duration::from_millis(250),
            "不能等慢次引擎（实际 {waited:?}）"
        );
    }

    #[test]
    fn race_waits_for_secondary_when_primary_fails_or_is_low_confidence() {
        let primary = || Err("exit 1".to_string());
        let secondary = move || {
            std::thread::sleep(Duration::from_millis(60));
            Ok("打开播放".to_string())
        };
        let (outcomes, fast) = race(
            SENSEVOICE,
            primary,
            NANO,
            secondary,
            Duration::from_millis(10),
        );
        assert!(!fast);
        assert_eq!(outcomes.len(), 2);
        match arbitrate_outcomes(&outcomes, true) {
            Verdict::Winner { engine, .. } => {
                assert_eq!(engine, ENGINE_NANO, "主失败时等次引擎并胜出")
            }
            v => panic!("{v:?}"),
        }
        // 主引擎输出退化（置信度 43 < 80）同样不得快通，等次引擎后由仲裁反超
        let primary = || Ok("好的好的好的好的好的好的".to_string());
        let secondary = move || Ok("打开播放".to_string());
        let (outcomes, fast) = race(
            SENSEVOICE,
            primary,
            NANO,
            secondary,
            Duration::from_millis(10),
        );
        assert!(!fast, "低置信主引擎不得快通");
        assert_eq!(outcomes.len(), 2);
        match arbitrate_outcomes(&outcomes, true) {
            Verdict::Winner {
                engine, confidence, ..
            } => {
                assert_eq!(engine, ENGINE_NANO);
                assert_eq!(confidence, 84);
            }
            v => panic!("退化主引擎应被干净次引擎反超：{v:?}"),
        }
    }

    #[test]
    fn record_and_status_count_outcomes() {
        let _ = reset();
        let both = vec![
            Outcome::ok(SENSEVOICE, "打开播放", 850),
            Outcome::ok(NANO, "打开播放", 2300),
        ];
        record(&arbitrate_outcomes(&both, true), false, &both);
        let degraded = vec![
            Outcome::ok(SENSEVOICE, "好的好的好的好的好的好的", 900),
            Outcome::ok(NANO, "打开播放", 2200),
        ];
        record(&arbitrate_outcomes(&degraded, true), false, &degraded);
        let fast = vec![Outcome::ok(SENSEVOICE, "打开播放", 850)];
        record(&arbitrate_outcomes(&fast, true), true, &fast);
        record(&arbitrate_outcomes(&both, false), false, &both);
        record(
            &arbitrate_outcomes(&[Outcome::err(NANO, "exit", 5)], true),
            false,
            &[],
        );
        let s = status();
        assert_eq!(s["total"], 5);
        assert_eq!(s["dual"], 2);
        assert_eq!(s["single"], 1);
        assert_eq!(s["fastAccepted"], 1);
        assert_eq!(s["sensevoiceWins"], 2);
        assert_eq!(s["nanoWins"], 1);
        assert_eq!(s["failed"], 1);
        assert_eq!(s["staleDiscarded"], 1);
        assert_eq!(s["last"]["engine"], ENGINE_SENSEVOICE);
        assert_eq!(s["last"]["fastAccepted"], true);
        assert_eq!(s["last"]["candidates"].as_array().map(|a| a.len()), Some(1));
        assert!(s["lastStale"]["discarded"].is_number());
        assert!(s["lastFailed"]["reason"].is_string());
        assert_eq!(s["graceMs"], 250);
        let r = reset();
        assert_eq!(r["total"], 0);
        assert_eq!(r["sensevoiceWins"], 0);
    }

    #[test]
    fn module_reuses_kernel_arbitrate_and_never_reimplements_order() {
        let src = include_str!("asr_arbiter.rs");
        assert!(src.contains("use fluxhub::plugins::s7_ai_chain::{arbitrate, AsrCandidate};"));
        assert!(
            src.contains("arbitrate(&cands, InputMode::All)"),
            "必须复用内核确定性仲裁"
        );
        // 禁项用运行时拼接，避免 include_str! 命中本断言字面量自身。
        let sort_token = format!(".{}", "sort_by");
        assert!(!src.contains(&sort_token), "不得在壳层重写排序/仲裁规则");
        let net_token = format!("post{}", "_json");
        assert!(!src.contains(&net_token), "候选 D 不自行发起网络请求");
    }
}
