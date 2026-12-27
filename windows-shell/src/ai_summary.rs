//! 候选 E：实时流增量摘要 / 回看索引（§13.3 / §13.5）。
//!
//! 只接 `live_bilingual` 给出的 **final 且已译出** 的定稿句，攒够 4 句后在独立线程
//! 走 `task=summary` 的 `ai_aux` 配额 + D8 命名空间缓存；结果只进 `summary` 派生域，
//! 不碰 ASS、不触发字幕重载、不在 `host_command` 同步路径。换台旧代次结果
//! 在写入前二次校验，绝不落派生域。

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::{ai_derived, live_state};

/// 攒几句出一次摘要（§13.5：每 N 句 final 段）。
pub const MIN_SEGS: usize = 4;
/// 摘要窗口上限，超出丢最旧（与内部段通道背压同口径）。
pub const WINDOW: usize = 12;
/// 摘要正文上限（字符，不是字节）。
pub const MAX_SUMMARY_CHARS: usize = 120;
/// 提示词/缓存版本：改了摘要提示或格式就升一档，旧缓存自然失效。
pub const PROMPT_VERSION: &str = "summary-v2";
const SYSTEM: &str =
    "你是直播字幕编辑。只输出一句不超过 60 字的中文摘要，不解释、不加引号、不输出 JSON。";

#[derive(Debug, Default)]
struct Inner {
    gen: u64,
    last_seq: u64,
    buf: VecDeque<String>,
    last: Option<Value>,
    last_ms: u64,
    pushed: u64,
    submitted: u64,
}

static STATE: OnceLock<Mutex<Inner>> = OnceLock::new();

fn state() -> &'static Mutex<Inner> {
    STATE.get_or_init(|| Mutex::new(Inner::default()))
}

/// 摘要键：同一组定稿句（顺序敏感）复用缓存，换句即换键；带版本，改提示词即换键。
pub fn summary_key(texts: &[String]) -> String {
    ai_derived::sha256_hex(&format!("{PROMPT_VERSION}\u{1f}{}", texts.join("\u{1f}")))
}

pub fn build_user(texts: &[String]) -> String {
    let numbered = texts
        .iter()
        .enumerate()
        .map(|(i, t)| format!("{}. {}", i + 1, t))
        .collect::<Vec<_>>()
        .join("\n");
    format!("以下是同一段直播的连续定稿字幕：\n{numbered}\n请用一句话概括这段讲了什么：")
}

/// 自由文本只进派生域，单行 + 有界，避免幻觉正文污染任何播放/EPG 结构。
pub fn clean_summary(text: &str) -> String {
    let t = text
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '`')
        .trim();
    let one_line = t.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = one_line.chars().collect();
    if chars.len() <= MAX_SUMMARY_CHARS {
        one_line
    } else {
        format!("{}…", chars[..MAX_SUMMARY_CHARS].iter().collect::<String>())
    }
}

/// 唯一编排者调用：只收 final 定稿译文，旧代次 / 重复 seq / 空文本一律拒收。
/// 攒够 N 句就取走窗口快照并交后台线程推理，主路径不等待网络。
pub fn push(gen: u64, seq: u64, text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || !live_state::gen_matches(gen) {
        return false;
    }
    let batch = {
        let mut s = state().lock().unwrap_or_else(|p| p.into_inner());
        if s.gen != gen {
            // 换台：旧缓冲与旧摘要不进新代次。
            s.gen = gen;
            s.last_seq = 0;
            s.buf.clear();
            s.last = None;
        }
        if seq <= s.last_seq {
            return false;
        }
        s.last_seq = seq;
        s.buf.push_back(t.to_string());
        while s.buf.len() > WINDOW {
            s.buf.pop_front();
        }
        s.pushed += 1;
        if s.buf.len() >= MIN_SEGS {
            s.submitted += 1;
            Some(s.buf.drain(..).collect::<Vec<_>>())
        } else {
            None
        }
    };
    if let Some(texts) = batch {
        std::thread::spawn(move || {
            let key = summary_key(&texts);
            let user = build_user(&texts);
            let n = texts.len();
            let started = Instant::now();
            match ai_derived::infer_cached(
                "summary",
                &key,
                SYSTEM,
                &user,
                ai_derived::AI_AUX_TIMEOUT_MS,
                gen,
            ) {
                out @ (ai_derived::InferOutcome::Hit(_) | ai_derived::InferOutcome::Fresh(_)) => {
                    let text = clean_summary(out.text().unwrap_or(""));
                    if text.is_empty() {
                        return;
                    }
                    let ms = started.elapsed().as_millis() as u64;
                    let value = json!({ "gen": gen, "text": text, "segCount": n, "ms": ms });
                    if ai_derived::put(ai_derived::DOMAIN_SUMMARY, &key, value.clone(), gen) {
                        let mut s = state().lock().unwrap_or_else(|p| p.into_inner());
                        if live_state::gen_matches(gen) {
                            s.last = Some(value);
                            s.last_ms = ms;
                        }
                    }
                }
                _ => { /* 无配置 / 超时 / Busy：不显示，不影响直播 */ }
            }
        });
    }
    true
}

pub fn status() -> Value {
    let s = state().lock().unwrap_or_else(|p| p.into_inner());
    json!({
        "gen": s.gen,
        "buffered": s.buf.len(),
        "minSegs": MIN_SEGS,
        "pushed": s.pushed,
        "submitted": s.submitted,
        "last": s.last,
        "lastMs": s.last_ms,
        "entries": ai_derived::list(ai_derived::DOMAIN_SUMMARY, 16),
        "derived": ai_derived::status(),
    })
}

/// 运维 / 换台兜底：清窗口与上次摘要（派生域条目留给 `ai_status` 只读）。
pub fn reset() -> Value {
    let mut s = state().lock().unwrap_or_else(|p| p.into_inner());
    s.buf.clear();
    s.last_seq = 0;
    s.last = None;
    s.last_ms = 0;
    json!({ "reset": true, "gen": live_state::current_gen() })
}

/// 供 `live_bilingual` 之外的运维入口注入段（验收用），仍走同一门禁。
pub fn submit_from_args(args: &Value) -> Result<Value, String> {
    let gen = args
        .get("gen")
        .and_then(Value::as_u64)
        .unwrap_or_else(live_state::current_gen);
    let seq = args.get("seq").and_then(Value::as_u64).unwrap_or(0);
    let text = args
        .get("text")
        .and_then(Value::as_str)
        .ok_or("ai_summary_submit: 需要 text")?;
    Ok(json!({ "accepted": push(gen, seq, text), "status": status() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 全局 `STATE` 的测试串行锁：三个状态用例都读写 `buf` / `last_seq` /
    /// `submitted` 等进程内计数，默认并发下会互相清窗、改计数。
    static STATE_TEST_LOCK: Mutex<()> = Mutex::new(());

    /// 测试专用全量清零（生产 `reset()` 只清窗口与 last，保留观测计数）。
    fn reset_state() {
        let mut s = state().lock().unwrap_or_else(|p| p.into_inner());
        *s = Inner::default();
    }

    #[test]
    fn summary_key_and_prompt_carry_order_and_count() {
        let a = vec!["甲".to_string(), "乙".to_string()];
        let b = vec!["乙".to_string(), "甲".to_string()];
        assert_ne!(summary_key(&a), summary_key(&b));
        assert_eq!(summary_key(&a), summary_key(&a));
        assert_ne!(
            summary_key(&a),
            ai_derived::sha256_hex(&a.join("\u{1f}")),
            "摘要键带提示词版本，改版本即换键"
        );
        let p = build_user(&a);
        assert!(p.contains("1. 甲") && p.contains("2. 乙"));
    }

    #[test]
    fn clean_summary_is_single_line_bounded_and_unquoted() {
        assert_eq!(clean_summary("\" 一段\n摘要 \""), "一段 摘要");
        assert_eq!(clean_summary("```json\n摘要\n```"), "摘要");
        assert_eq!(
            clean_summary(&"摘".repeat(200)).chars().count(),
            MAX_SUMMARY_CHARS + 1
        );
    }

    #[test]
    fn only_final_ordered_segments_are_buffered() {
        let _g = STATE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        reset_state();
        let gen = live_state::current_gen();
        assert!(push(gen, 1, "第一句"));
        assert!(!push(gen, 1, "重复句"), "重复 seq 拒收");
        assert!(!push(gen, 0, "乱序句"), "乱序 seq 拒收");
        assert!(!push(gen, 2, "   "), "空文本拒收");
        assert!(push(gen, 2, "第二句"));
        assert_eq!(status()["buffered"], 2);
        reset_state();
    }

    #[test]
    fn stale_generation_never_enters_summary_window() {
        let _g = STATE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        reset_state();
        let stale = live_state::current_gen().wrapping_add(11);
        assert!(!push(stale, 1, "旧代次"));
        assert_eq!(status()["buffered"], 0);
        assert_eq!(ai_derived::source_writes(), 0);
        reset_state();
    }

    #[test]
    fn threshold_drains_window_and_counts_submission() {
        let _g = STATE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        reset_state();
        let gen = live_state::current_gen();
        let before = status()["submitted"].as_u64().unwrap_or(0);
        for i in 1..=MIN_SEGS {
            assert!(push(gen, i as u64, &format!("定稿句 {i}")));
        }
        // 没有配置时后台线程只会 Unavailable；窗口必须已经取走，主路径零等待。
        assert_eq!(status()["buffered"], 0);
        assert_eq!(status()["submitted"].as_u64().unwrap_or(0), before + 1);
        reset_state();
    }

    #[test]
    fn derived_domain_is_the_only_output() {
        let src = include_str!("ai_summary.rs");
        assert!(src.contains("DOMAIN_SUMMARY"));
        // 断言字面量用分片拼装，避免被 include_str! 自检出。
        for needle in [
            format!("ass_{}", "time"),
            format!("sub-{}", "reload"),
            format!("TASK_{}", "MT"),
            format!("Segment{}", "Bus"),
        ] {
            assert!(!src.contains(&needle), "{needle} 不得出现在摘要模块");
        }
    }
}
