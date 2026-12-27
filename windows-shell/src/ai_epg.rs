//! 候选 A：EPG 语义整理与看点摘要（§13.3 / §13.5）。
//!
//! 只读 `epg_channels` / `epg_query` 投影，结果只写 [`ai_derived`] 的 `epg` 派生域；
//! 源表写入口（`epg_import` / `epg_clear` / `plugin_config_set`）在本模块一次也不出现，
//! 可用 `source_domain_is_read_only` 机检。无配置 / 超时 / 解析失败一律不显示，
//! 原始 EPG 面板照常工作。

use fluxhub::shell::host_api::{self, HostShell};
use serde_json::{json, Value};

use crate::{ai_derived, live_state};

const SYSTEM: &str = "你是电视节目单编辑。只输出一句话看点，不解释、不加引号、不输出 JSON。";
const MAX_CHARS: usize = 60;
/// 提示词/缓存版本：改了看点提示或归一口径就升一档，旧派生项与旧持久缓存自然失效。
pub const PROMPT_VERSION: &str = "epg-v2";

/// 节目身份：频道 + (版本/标题/起止时刻) 哈希。标题或提示词版本变化即换 key，旧派生项失效。
pub fn program_key(channel_id: &str, title: &str, start_ms: i64, stop_ms: i64) -> String {
    let hash = ai_derived::sha256_hex(&format!(
        "{PROMPT_VERSION}|{title}|{start_ms}|{stop_ms}"
    ));
    format!("{channel_id}:{}", &hash[..16])
}

/// 前端回显用的复合键：与 `EpgGrid.key()` 同一口径。
pub fn view_key(channel_id: &str, start_ms: i64) -> String {
    format!("{channel_id}:{start_ms}")
}

pub fn build_user(channel_name: &str, title: &str, start_ms: i64, stop_ms: i64) -> String {
    let mins = ((stop_ms - start_ms) / 60_000).max(1);
    format!(
        "频道：{channel_name}\n节目：{title}\n时长：{mins} 分钟\n请用不超过 30 个汉字概括这个节目的看点："
    )
}

/// 模型自由文本只进派生域，且做长度/换行/引号清洗，避免幻觉正文污染网格块。
pub fn clean_highlight(text: &str) -> String {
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
    if chars.len() <= MAX_CHARS {
        one_line
    } else {
        format!("{}…", chars[..MAX_CHARS].iter().collect::<String>())
    }
}

fn read_projection(name: &str, args: &Value) -> Result<Value, String> {
    let reply = host_api::dispatch_shared(HostShell::WindowsTauri, name, args)
        .ok_or_else(|| format!("ai_epg_enrich: 共享层不支持 {name}"))?;
    if !reply.ok {
        return Err(reply.error.unwrap_or_else(|| format!("{name} 失败")));
    }
    Ok(reply.result)
}

/// 主入口：默认只处理当天前 24 条，逐节目走 D8 命名空间缓存 + D7 `ai_aux` 桶。
/// 二次调用同一批节目零推理（缓存命中），换台旧代次结果一律不写派生域。
pub fn enrich(args: &Value) -> Result<Value, String> {
    let Some(day) = args.get("day_start_ms").and_then(Value::as_i64) else {
        return Err("ai_epg_enrich: 需要整数 day_start_ms".into());
    };
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(24)
        .clamp(1, 200) as usize;
    let gen = live_state::current_gen();

    let channels = read_projection("epg_channels", &json!({}))?;
    let programmes = read_projection("epg_query", &json!({ "day_start_ms": day }))?;
    let mut names = std::collections::HashMap::new();
    if let Some(list) = channels.get("channels").and_then(Value::as_array) {
        for c in list {
            if let (Some(id), Some(name)) = (
                c.get("id").and_then(Value::as_str),
                c.get("name").and_then(Value::as_str),
            ) {
                names.insert(id.to_string(), name.to_string());
            }
        }
    }
    let list = programmes
        .get("programmes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut scanned = 0usize;
    let mut cached = 0usize;
    let mut fresh = 0usize;
    let mut unavailable = 0usize;
    let mut failed = 0usize;
    let mut items = Vec::new();
    for p in list.iter().take(limit) {
        let (Some(ch), Some(title)) = (
            p.get("channel_id").and_then(Value::as_str),
            p.get("title").and_then(Value::as_str),
        ) else {
            continue;
        };
        let (Some(start), Some(stop)) = (
            p.get("start_ms").and_then(Value::as_i64),
            p.get("stop_ms").and_then(Value::as_i64),
        ) else {
            continue;
        };
        if title.trim().is_empty() {
            continue;
        }
        scanned += 1;
        let key = program_key(ch, title, start, stop);
        let text = if let Some(hit) = ai_derived::get(ai_derived::DOMAIN_EPG, &key) {
            cached += 1;
            hit.get("highlight")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        } else {
            let ch_name = names.get(ch).map(String::as_str).unwrap_or(ch);
            let user = build_user(ch_name, title, start, stop);
            match ai_derived::infer_cached(
                "epg",
                &key,
                SYSTEM,
                &user,
                ai_derived::AI_AUX_TIMEOUT_MS,
                gen,
            ) {
                out @ (ai_derived::InferOutcome::Hit(_) | ai_derived::InferOutcome::Fresh(_)) => {
                    let h = clean_highlight(out.text().unwrap_or(""));
                    if !h.is_empty() {
                        if out.is_fresh() {
                            fresh += 1;
                        } else {
                            cached += 1;
                        }
                        let _ = ai_derived::put(
                            ai_derived::DOMAIN_EPG,
                            &key,
                            json!({
                                "channelId": ch,
                                "title": title,
                                "startMs": start,
                                "highlight": h,
                            }),
                            gen,
                        );
                        h
                    } else {
                        failed += 1;
                        continue;
                    }
                }
                ai_derived::InferOutcome::Unavailable(_) => {
                    unavailable += 1;
                    continue;
                }
                ai_derived::InferOutcome::Failed(_) => {
                    failed += 1;
                    continue;
                }
            }
        };
        items.push(json!({
            "viewKey": view_key(ch, start),
            "key": key,
            "highlight": text,
        }));
    }
    Ok(json!({
        "dayStartMs": day,
        "gen": gen,
        "scanned": scanned,
        "cached": cached,
        "fresh": fresh,
        "unavailable": unavailable,
        "failed": failed,
        "items": items,
        "derived": ai_derived::status(),
    }))
}

/// 只读派生域列表；`epg_status` 不触发任何推理。
pub fn status(args: &Value) -> Value {
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(64)
        .clamp(1, 512) as usize;
    json!({
        "derived": ai_derived::status(),
        "items": ai_derived::list(ai_derived::DOMAIN_EPG, limit),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_key_is_stable_and_changes_with_program_identity() {
        let a = program_key("cctv1", "午间新闻", 1000, 2000);
        assert_eq!(a, program_key("cctv1", "午间新闻", 1000, 2000));
        assert_ne!(a, program_key("cctv1", "晚间新闻", 1000, 2000));
        assert_ne!(a, program_key("bjtv", "午间新闻", 1000, 2000));
        assert!(a.starts_with("cctv1:"));
        assert_eq!(view_key("cctv1", 1000), "cctv1:1000");
    }

    #[test]
    fn clean_highlight_is_single_line_bounded_and_unquoted() {
        assert_eq!(clean_highlight("\" 一场\n好戏 \""), "一场 好戏");
        assert_eq!(clean_highlight("```json\n看点\n```"), "看点");
        assert_eq!(clean_highlight("").len(), 0);
        let long = clean_highlight(&"看".repeat(120));
        assert_eq!(long.chars().count(), MAX_CHARS + 1);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn build_user_carries_channel_title_and_minutes() {
        let s = build_user("CCTV-5", "体育现场", 0, 1_800_000);
        assert!(s.contains("CCTV-5") && s.contains("体育现场") && s.contains("30 分钟"));
    }

    #[test]
    fn derived_domain_hit_is_zero_extra_inference() {
        let gen = live_state::current_gen();
        let key = program_key("test-epg", "二次命中", 123, 456);
        let before = ai_derived::inferences();
        assert!(ai_derived::put(
            ai_derived::DOMAIN_EPG,
            &key,
            json!({"highlight": "已整理"}),
            gen
        ));
        let v = ai_derived::get(ai_derived::DOMAIN_EPG, &key).unwrap();
        assert_eq!(v["highlight"], "已整理");
        assert_eq!(ai_derived::inferences(), before, "派生域命中零推理");
        let _ = ai_derived::clear(ai_derived::DOMAIN_EPG);
    }

    #[test]
    fn stale_gen_never_writes_derived_epg() {
        let stale = live_state::current_gen().wrapping_add(7);
        assert!(!ai_derived::put(
            ai_derived::DOMAIN_EPG,
            "stale-epg",
            json!({"highlight": "x"}),
            stale
        ));
        assert_eq!(ai_derived::source_writes(), 0);
    }

    #[test]
    fn source_domain_is_read_only() {
        let src = include_str!("ai_epg.rs");
        assert!(src.contains("epg_channels") && src.contains("epg_query"));
        // 字符串分片拼装，避免断言自身的字面量被 include_str! 检出。
        for forbidden in [
            format!("{}{}", "epg", "_import"),
            format!("{}{}", "epg", "_clear"),
            format!("{}{}", "plugin", "_config_set"),
        ] {
            assert!(
                !src.contains(&format!("\"{forbidden}\"")),
                "{forbidden} 不得出现在派生模块"
            );
        }
    }
}
