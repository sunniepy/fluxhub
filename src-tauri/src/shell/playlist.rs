//! 播放列表导入（m3u / m3u8）：读盘 → 判编码 → 解析 → 分组统计。
//!
//! 为什么单独成模块：解析器已经有唯一实现（`plugins::core_m3u::parse_m3u`），
//! 这里只做「字节 → 文本」和「文件 → 结构化结果」两件宿主侧的事，
//! 不再复制任何 EXTINF 解析逻辑。命令层 `host_api::m3u_import` 只负责包 JSON。
//!
//! 编码策略（`decode`）：
//! - 合法 UTF-8（含 BOM）→ 直接用，`encoding="utf-8"`；
//! - 非法 UTF-8 且命中 GBK 双字节启发 → 先用纯 Rust `encoding_rs` 转
//!   GB18030→UTF-8（Windows 没有 iconv，不能因此乱码），失败再试系统 iconv；
//!   成功则 `encoding="gb18030"`。**失败绝不沉默**：降到有损解码并把
//!   `warning` 写清「标题可能乱码」；
//! - 其它 → 有损解码 + 警告。
//!
//! 中文 IPTV 列表大量是 GBK。`encoding_rs` 是纯 Rust 实现，离线构建同样可用；
//! iconv 只作为兼容回退。两条路都失败时行为可解释（有警告），不是「静默乱码」。
use crate::plugins::core_m3u::{detect_gbk, parse_m3u};
use crate::seam::SourceItem;

/// 单个播放列表文件上限。IPTV 列表常见 1–5 MiB，16 MiB 足够，且能挡住误选的巨型文件。
pub const MAX_BYTES: u64 = 16 * 1024 * 1024;
/// 回给前端的条目上限。超出部分截断但如实报 `total` / `truncated`。
pub const MAX_ITEMS: usize = 5000;
/// 未标注 group-title 的条目归到这一组（前端按同一字符串过滤）。
pub const UNGROUPED: &str = "未分组";

/// 一次导入的结果。字段与前端 `ImportResult` 一一对应。
#[derive(Debug, Clone, PartialEq)]
pub struct Playlist {
    pub path: String,
    pub encoding: &'static str,
    pub gbk_detected: bool,
    pub warning: Option<String>,
    pub total: usize,
    pub items: Vec<SourceItem>,
    /// (组名, 条目数)，按条目数降序；同数按名字升序，保证输出稳定。
    pub groups: Vec<(String, usize)>,
}

impl Playlist {
    pub fn truncated(&self) -> bool {
        self.total > self.items.len()
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "path": self.path,
            "encoding": self.encoding,
            "gbkDetected": self.gbk_detected,
            "warning": self.warning,
            "count": self.items.len(),
            "total": self.total,
            "truncated": self.truncated(),
            "groups": self
                .groups
                .iter()
                .map(|(name, count)| serde_json::json!({ "name": name, "count": count }))
                .collect::<Vec<_>>(),
            "items": self
                .items
                .iter()
                .enumerate()
                .map(|(index, item)| serde_json::json!({
                    "index": index,
                    "id": item.id,
                    "kind": item.kind.as_str(),
                    "title": item.title,
                    "url": item.url,
                    "group": item.group.clone().unwrap_or_else(|| UNGROUPED.to_string()),
                    "logo": item.logo,
                }))
                .collect::<Vec<_>>(),
        })
    }
}

/// 读取并解析一个本地播放列表文件。
///
/// 错误信息面向用户：调用方（命令层）会整条回给前端显示，所以写清「哪一步、哪个路径」。
pub fn import_path(path: &str) -> Result<Playlist, String> {
    let path = path.trim();
    if path.is_empty() {
        return Err("路径为空".into());
    }
    let expanded = expand_tilde(path);
    let path = expanded.as_str();
    let meta = std::fs::metadata(path).map_err(|e| format!("读不到 {path}：{e}"))?;
    if meta.is_dir() {
        return Err(format!("{path} 是目录，不是播放列表文件"));
    }
    if meta.len() > MAX_BYTES {
        return Err(format!(
            "文件 {} MiB，超过上限 {} MiB",
            meta.len() / (1024 * 1024),
            MAX_BYTES / (1024 * 1024)
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("读取 {path} 失败：{e}"))?;
    from_bytes(path, &bytes)
}

/// 前 5 行里是否有 `#EXTM3U` 头。
///
/// 规范允许头行带属性（`#EXTM3U x-tvg-url="…" url-tvg="…"` 是 IPTV 列表的常见写法），
/// 所以只比较 `#EXTM3U` 这个 token 并要求后面是行尾或空白，不做整行相等——
/// 早先 `eq_ignore_ascii_case("#EXTM3U")` 会把带属性的合法头误判成「缺少头」。
fn has_extm3u_header(text: &str) -> bool {
    text.lines().take(5).any(|line| {
        let l = line.trim_start();
        match l.get(..7) {
            Some(head) if head.eq_ignore_ascii_case("#EXTM3U") => {
                l[7..].chars().next().is_none_or(|c| c.is_whitespace())
            }
            _ => false,
        }
    })
}

/// 字节 → 结果。与 `import_path` 分开，测试不必落盘（除读盘本身那条）。
pub fn from_bytes(path: &str, bytes: &[u8]) -> Result<Playlist, String> {
    // 上限放在字节入口统一守：path 分支已在 import_path 查过 meta.len()，
    // 这里再查一次是双保险；base64（拖拽）分支只走这里，必须挡住超大文件。
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!(
            "文件 {} MiB，超过上限 {} MiB",
            bytes.len() / (1024 * 1024),
            MAX_BYTES / (1024 * 1024)
        ));
    }
    let (text, encoding, gbk_detected, mut warning) = decode(bytes);
    let mut items = parse_m3u(&text);
    if items.is_empty() {
        return Err(
            "没有解析到任何条目：文件里没有可播放的地址行（确认是 m3u/m3u8，不是纯文本列表）"
                .into(),
        );
    }
    // 缺 #EXTM3U 头仍可解析（很多导出工具省略），但要说出来——顺序/分组可能不可靠。
    if !has_extm3u_header(&text) {
        let extra = "文件缺少 #EXTM3U 头，已按逐行地址尽力解析";
        warning = Some(match warning {
            Some(w) => format!("{w}；{extra}"),
            None => extra.to_string(),
        });
    }
    let total = items.len();
    items.truncate(MAX_ITEMS);
    Ok(Playlist {
        path: path.to_string(),
        encoding,
        gbk_detected,
        warning,
        total,
        groups: group_counts(&items),
        items,
    })
}

/// 解码 data URL 里的 base64 载荷（拖拽导入用）。
///
/// 为什么手写而不加 crate：本项目离线构建，不为几十行逻辑拉依赖。只接受标准
/// base64 字母表（前端 `FileReader.readAsDataURL` 产出的就是它），忽略空白/换行；
/// 去掉末尾 `=` 填充。非法字符或长度不是 4 的倍数即报错——静默跳过会让半份
/// 播放列表被当成完整文件导入，是最坏的失败方式。
pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !clean.len().is_multiple_of(4) {
        return Err(format!("base64 长度非法：{}（应为 4 的倍数）", clean.len()));
    }
    // 去掉末尾 `=` 填充（末尾连续 1–2 个）。
    let mut body_len = clean.len();
    while body_len > 0 && clean[body_len - 1] == b'=' {
        body_len -= 1;
    }
    if body_len == 0 {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(body_len * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for (i, &b) in clean[..body_len].iter().enumerate() {
        let v = val(b).ok_or_else(|| format!("base64 第 {i} 位含非法字符"))? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1u32 << bits) - 1;
        }
    }
    Ok(out)
}

/// 只展开开头的 `~/`：前端是手输路径，用户写 `~/list.m3u` 很自然，
/// 但 `std::fs` 不认识 `~`，不展开就会报「读不到」，看着像路径写错了。
fn expand_tilde(path: &str) -> String {
    let rest = match path.strip_prefix("~/") {
        Some(r) => r,
        None => return path.to_string(),
    };
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() => format!("{home}/{rest}"),
        _ => path.to_string(),
    }
}

/// 分组统计：`None` 组归 `未分组`；条目数降序，同数按名字升序（输出稳定，便于测试）。
pub fn group_counts(items: &[SourceItem]) -> Vec<(String, usize)> {
    let mut map: Vec<(String, usize)> = Vec::new();
    for item in items {
        let name = item.group.clone().unwrap_or_else(|| UNGROUPED.to_string());
        match map.iter_mut().find(|(n, _)| *n == name) {
            Some((_, c)) => *c += 1,
            None => map.push((name, 1)),
        }
    }
    map.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    map
}

/// 字节 → (文本, 编码名, 是否检出 GBK, 警告)。
pub fn decode(bytes: &[u8]) -> (String, &'static str, bool, Option<String>) {
    // UTF-8 BOM：Windows 记事本常见，留着会让首行 `#EXTM3U` 匹配失败。
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if let Ok(text) = std::str::from_utf8(body) {
        return (text.to_string(), "utf-8", false, None);
    }
    if detect_gbk(body) {
        if let Some(text) = gbk_to_utf8(body) {
            return (text, "gb18030", true, None);
        }
        return (
            String::from_utf8_lossy(body).to_string(),
            "lossy",
            true,
            Some("检测到 GBK 编码，但转码失败，标题可能乱码".into()),
        );
    }
    (
        String::from_utf8_lossy(body).to_string(),
        "lossy",
        false,
        Some("文件既不是 UTF-8 也不像 GBK，已按有损方式解码，可能乱码".into()),
    )
}

/// GB18030 → UTF-8：纯 Rust 优先，系统 iconv 兜底。
fn gbk_to_utf8(bytes: &[u8]) -> Option<String> {
    let (text, _, had_errors) = encoding_rs::GB18030.decode(bytes);
    if !had_errors {
        return Some(text.into_owned());
    }
    iconv_to_utf8(bytes)
}

/// 用系统 `iconv` 把 GB18030 转成 UTF-8。非 unix 平台直接返回 `None`。
fn iconv_to_utf8(bytes: &[u8]) -> Option<String> {
    #[cfg(not(unix))]
    {
        let _ = bytes;
        None
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut child = Command::new("iconv")
            .args(["-f", "GB18030", "-t", "UTF-8"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        {
            // 写完立刻 drop 掉 stdin，否则 iconv 会一直等 EOF。
            let mut stdin = child.stdin.take()?;
            stdin.write_all(bytes).ok()?;
        }
        let out = child.wait_with_output().ok()?;
        if !out.status.success() {
            return None;
        }
        String::from_utf8(out.stdout).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// 「央视一套」的 GB18030 字节（写死，测试不依赖任何外部转码工具）。
    const GBK_YANGSHI: &[u8] = &[0xd1, 0xeb, 0xca, 0xd3, 0xd2, 0xbb, 0xcc, 0xd7];

    #[test]
    fn base64_roundtrip_and_rejection() {
        // 标准 base64 往返（含填充），以及和 from_bytes 串起来的拖拽通路。
        assert_eq!(decode_base64("").unwrap(), Vec::<u8>::new());
        assert_eq!(decode_base64("QQ==").unwrap(), b"A");
        assert_eq!(decode_base64("QUI=").unwrap(), b"AB");
        assert_eq!(decode_base64("QUJD").unwrap(), b"ABC");
        // 空白/换行应被忽略（data URL 有时带折行）。
        assert_eq!(decode_base64("QU\nJD ").unwrap(), b"ABC");
        // 非法字符、长度非 4 倍数都要报错，不能静默截断。
        assert!(decode_base64("QUJ").is_err(), "长度非 4 倍数必须报错");
        assert!(decode_base64("QUJ!").is_err(), "非法字符必须报错");
        // 拖拽通路：把 UTF-8 列表编码成 base64 再解回来，from_bytes 能正常解析。
        let encoded = "I0VYVE0zVQo="; // "#EXTM3U\n" 的 base64（无条目，仅验解码链）
        assert_eq!(decode_base64(encoded).unwrap(), b"#EXTM3U\n");
    }

    const UTF8_LIST: &str = "#EXTM3U\n\
        #EXTINF:-1 tvg-id=\"cctv1\" group-title=\"央视\",CCTV-1 综合\n\
        http://example.com/cctv1.m3u8\n\
        #EXTINF:-1 group-title=\"央视\",央视一套\n\
        http://example.com/ys1.m3u8\n\
        #EXTINF:-1,无分组频道\n\
        http://example.com/plain.m3u8\n";

    fn tmp_path(name: &str) -> std::path::PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("fluxhub-m3u-{}-{name}", std::process::id()));
        p
    }

    #[test]
    fn utf8_bom_is_stripped_before_parsing() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(UTF8_LIST.as_bytes());
        let p = from_bytes("/tmp/x.m3u", &bytes).expect("应解析成功");
        assert_eq!(p.encoding, "utf-8");
        assert!(!p.gbk_detected);
        assert_eq!(p.total, 3);
        assert_eq!(p.items[0].title, "CCTV-1 综合");
        assert!(
            p.warning.is_none(),
            "带 BOM 的 UTF-8 不应有警告：{:?}",
            p.warning
        );
    }

    #[test]
    fn gbk_playlist_is_transcoded_not_garble() {
        let mut bytes = b"#EXTM3U\n#EXTINF:-1 group-title=\"".to_vec();
        bytes.extend_from_slice(GBK_YANGSHI);
        bytes.extend_from_slice(b"\",");
        bytes.extend_from_slice(GBK_YANGSHI);
        bytes.extend_from_slice(b"\nhttp://example.com/ys.m3u8\n");
        let p = from_bytes("/tmp/gbk.m3u", &bytes).expect("GBK 列表应能导入");
        assert!(p.gbk_detected, "应检出 GBK");
        if gbk_to_utf8(GBK_YANGSHI).is_some() {
            assert_eq!(p.encoding, "gb18030", "有转码能力时必须转码");
            assert!(p.warning.is_none(), "转码成功不该有警告：{:?}", p.warning);
            assert_eq!(
                p.items[0].title, "央视一套",
                "标题必须是可读中文，不能是乱码"
            );
            assert_eq!(p.items[0].group.as_deref(), Some("央视一套"));
        } else {
            // 两条转码路都失败时不假装成功：降级为有损解码，且必须带警告。
            assert_eq!(p.encoding, "lossy");
            assert!(p.warning.unwrap_or_default().contains("转码失败"));
        }
    }

    #[test]
    fn extm3u_header_with_attributes_is_not_reported_missing() {
        // 真实 IPTV 列表常见写法：头行带 x-tvg-url / url-tvg 属性。
        let list = "#EXTM3U x-tvg-url=\"http://epg.example/e1.xml.gz\" url-tvg=\"http://epg.example/e1.xml.gz\"\n\
            #EXTINF:-1 group-title=\"央视\",CCTV-1 综合\n\
            http://example.com/cctv1.m3u8\n";
        let p = from_bytes("/tmp/attrs.m3u", list.as_bytes()).expect("应解析成功");
        assert_eq!(p.total, 1);
        assert!(
            p.warning.is_none(),
            "带属性的 #EXTM3U 头不该报缺头：{:?}",
            p.warning
        );
        assert!(has_extm3u_header("  #extm3u\n"), "大小写与行首空白应容忍");
        assert!(
            !has_extm3u_header("#EXTM3U8\nhttp://a/1\n"),
            "前缀相同但不是一个 token"
        );
        assert!(!has_extm3u_header("#EXTM3UX x-tvg-url=\"a\"\n"));
    }

    #[test]
    fn missing_extm3u_header_adds_warning_but_still_parses() {
        let p = from_bytes("/tmp/plain.m3u", b"http://a/1.m3u8\nhttp://a/2.m3u8\n").unwrap();
        assert_eq!(p.total, 2);
        assert!(p.warning.unwrap_or_default().contains("#EXTM3U"));
    }

    #[test]
    fn empty_or_text_only_file_is_an_error_not_an_empty_list() {
        let e = from_bytes("/tmp/e.m3u", b"#EXTM3U\n#EXTINF:-1,only title\n").unwrap_err();
        assert!(e.contains("没有解析到任何条目"), "错误要说清原因：{e}");
    }

    #[test]
    fn groups_are_counted_and_ungrouped_is_named() {
        let p = from_bytes("/tmp/g.m3u", UTF8_LIST.as_bytes()).unwrap();
        assert_eq!(
            p.groups,
            vec![("央视".to_string(), 2), (UNGROUPED.to_string(), 1)],
            "分组统计与顺序（降序 + 同名升序）"
        );
        let json = p.to_json();
        assert_eq!(json["items"][2]["group"], UNGROUPED);
        assert_eq!(json["count"], 3);
        assert_eq!(json["truncated"], false);
    }

    #[test]
    fn items_are_truncated_but_total_is_reported() {
        let mut text = String::from("#EXTM3U\n");
        for i in 0..(MAX_ITEMS + 10) {
            text.push_str(&format!("#EXTINF:-1,t{i}\nhttp://a/{i}\n"));
        }
        let p = from_bytes("/tmp/big.m3u", text.as_bytes()).unwrap();
        assert_eq!(p.total, MAX_ITEMS + 10);
        assert_eq!(p.items.len(), MAX_ITEMS);
        assert!(p.truncated());
        assert_eq!(p.to_json()["truncated"], true);
    }

    #[test]
    fn directory_and_oversize_are_rejected_with_reasons() {
        let dir = std::env::temp_dir();
        let e = import_path(dir.to_str().unwrap()).unwrap_err();
        assert!(e.contains("是目录"), "{e}");

        // set_len 造一个超大稀疏文件：不实际写 16 MiB，几毫秒。
        let big = tmp_path("big.m3u");
        let f = std::fs::File::create(&big).unwrap();
        f.set_len(MAX_BYTES + 1).unwrap();
        drop(f);
        let e = import_path(big.to_str().unwrap()).unwrap_err();
        assert!(e.contains("超过上限"), "{e}");
        let _ = std::fs::remove_file(&big);
    }

    #[test]
    fn import_path_reads_a_real_file() {
        let p = tmp_path("real.m3u");
        let mut f = std::fs::File::create(&p).unwrap();
        f.write_all(UTF8_LIST.as_bytes()).unwrap();
        f.flush().unwrap();
        drop(f);
        let r = import_path(p.to_str().unwrap()).unwrap();
        assert_eq!(r.total, 3);
        assert_eq!(r.path, p.to_str().unwrap());
        let _ = std::fs::remove_file(&p);
    }
}
