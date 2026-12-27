//! com.fluxhub.core.m3u —— source_provider 缝（S2-F，§8.2 #2）。
//! M3U/M3U8 解析：#EXTM3U/#EXTINF、tvg-id/tvg-logo/group-title、GBK 检测、分批。
use crate::kernel::error::KernelError;
use crate::kernel::fxhash;
use crate::kernel::manifest::Manifest;
use crate::kernel::registry::{Host, Plugin};
use crate::seam::{SourceItem, SourceKind};
use std::any::Any;

/// 插件 id：宿主准入检查从这一处取，不在命令层另写一份字面量。
pub const PLUGIN_ID: &str = "com.fluxhub.core.m3u";

pub const MANIFEST_JSON: &str = r#"{
  "id": "com.fluxhub.core.m3u",
  "name": "M3U 源提供器",
  "version": "0.6.0",
  "category": "source_provider",
  "lifecycle": { "on_load": "init", "on_suspend": "suspend", "on_unload": "dispose" },
  "runtime": "builtin",
  "trust_level": "official",
  "permissions": ["network"],
  "contributes": {
    "seams": ["source_provider"],
    "slots": ["source_provider"],
    "actions": []
  }
}"#;

/// GBK 启发式：字节流非合法 UTF-8 且含双字节序列 → 判定需 GBK 解码（§4.10.1）。
/// 实际 GBK 解码表延至集成层（编码转换属壳体能力）。
pub fn detect_gbk(data: &[u8]) -> bool {
    if std::str::from_utf8(data).is_ok() {
        return false;
    }
    // 简易双字节启发：存在 0x81-0xFE 后跟 0x40-0xFE 的组合
    data.windows(2)
        .any(|w| (0x81..=0xFE).contains(&w[0]) && (0x40..=0xFE).contains(&w[1]) && w[1] != 0x7F)
}

fn parse_attrs(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(eq) = rest.find('=') {
        // key 前可能粘着时长（`-1 group-title="央视"`）：只取最后一个空白之后那段。
        // 早先直接 trim 整个前缀，于是「第一个属性」的 key 变成 `-1 group-title`，
        // 该属性恒取不到——最常见的 `#EXTINF:-1 group-title="…"` 会静默丢分组。
        let raw_key = rest[..eq].trim();
        let key = raw_key
            .rsplit_once(char::is_whitespace)
            .map(|(_, tail)| tail)
            .unwrap_or(raw_key)
            .trim()
            .to_string();
        let after = &rest[eq + 1..];
        let (val, consumed) = if let Some(stripped) = after.strip_prefix('"') {
            match stripped.find('"') {
                Some(end) => (stripped[..end].to_string(), end + 2),
                None => (stripped.to_string(), stripped.len()),
            }
        } else {
            match after.find(char::is_whitespace) {
                Some(sp) => (after[..sp].to_string(), sp + 1),
                None => (after.to_string(), after.len()),
            }
        };
        if !key.is_empty() {
            out.push((key, val));
        }
        rest = after.get(consumed..).unwrap_or("");
    }
    out
}

/// 把 `#EXTINF:` 的正文切成「属性段 + 标题」。
///
/// 不能用 `split_once(',')`：`group-title="央视,高清"` 这种引号内逗号会把标题切在
/// 属性中间，之后整个属性段解析失败。这里按「第一个不在引号里的逗号」切。
fn split_attrs_title(body: &str) -> (&str, &str) {
    let mut in_quote = false;
    for (i, c) in body.char_indices() {
        match c {
            '"' => in_quote = !in_quote,
            ',' if !in_quote => return (&body[..i], &body[i + 1..]),
            _ => {}
        }
    }
    (body, "")
}

/// 解析 M3U/M3U8 文本为标准源条目（§4.10.1 源条目流转）。
pub fn parse_m3u(text: &str) -> Vec<SourceItem> {
    let mut items = Vec::new();
    let mut pending: Option<(String, Option<String>, Option<String>, Option<String>)> = None; // title, tvg-id, logo, group
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(body) = line.strip_prefix("#EXTINF:") {
            let (attrs_part, title) = split_attrs_title(body);
            let attrs = parse_attrs(attrs_part);
            let get = |k: &str| attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
            pending = Some((
                title.trim().to_string(),
                get("tvg-id"),
                get("tvg-logo"),
                get("group-title"),
            ));
        } else if line.starts_with('#') {
            continue; // #EXTVLCOPT 等忽略，不递归嵌套
        } else {
            let (title, tvg_id, logo, group) =
                pending
                    .take()
                    .unwrap_or((line.to_string(), None, None, None));
            let id = tvg_id
                .clone()
                .unwrap_or_else(|| format!("m3u-{:x}", fxhash(line)));
            items.push(SourceItem {
                id,
                kind: SourceKind::Live,
                title: if title.is_empty() {
                    line.to_string()
                } else {
                    title
                },
                url: line.to_string(),
                group,
                logo,
                need_resolve: false,
            });
        }
    }
    items
}

/// 大文件分批（§4.10.1），默认 500/批。
pub fn batch(items: Vec<SourceItem>, size: usize) -> Vec<Vec<SourceItem>> {
    items
        .get(0..)
        .unwrap_or(&[])
        .chunks(size.max(1))
        .map(|c| c.to_vec())
        .collect()
}

pub struct CoreM3u {
    manifest: Manifest,
}

impl CoreM3u {
    pub fn new() -> Self {
        Self {
            manifest: serde_json::from_str(MANIFEST_JSON).expect("core.m3u manifest"),
        }
    }
}

impl Default for CoreM3u {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for CoreM3u {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        host.events.emit(
            "com.fluxhub.core.m3u",
            "source_provider:ready",
            serde_json::json!({}),
        );
        Ok(())
    }

    fn on_disable(&mut self, _host: &mut Host) -> Result<(), KernelError> {
        Ok(())
    }

    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod attr_tests {
    use super::*;

    #[test]
    fn first_attribute_after_duration_is_not_polluted() {
        // 最常见写法就是把 group-title 放在时长后面。早先 key 会变成
        // `-1 group-title`，分组恒为 None——导入界面会整列「未分组」。
        let items = parse_m3u("#EXTM3U\n#EXTINF:-1 group-title=\"央视\",CCTV-1\nhttp://a/1\n");
        assert_eq!(items[0].group.as_deref(), Some("央视"));

        let items = parse_m3u("#EXTM3U\n#EXTINF:0 tvg-id=\"c1\",CCTV-1\nhttp://a/1\n");
        assert_eq!(
            items[0].id, "c1",
            "tvg-id 在首位时也必须生效（id 否则退化成哈希）"
        );
    }

    #[test]
    fn quoted_value_containing_comma_keeps_group() {
        // 分组名里带逗号（`group-title="央视,高清"`）时，split_once(',') 会把标题切错，
        // 但分组本身仍必须解析出来——这里锁住「不因引号内逗号丢掉属性」。
        let items = parse_m3u("#EXTM3U\n#EXTINF:-1 group-title=\"央视,高清\",CCTV-1\nhttp://a/1\n");
        assert_eq!(items[0].group.as_deref(), Some("央视,高清"));
    }
}
