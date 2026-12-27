//! EPG 地址导入：WinHTTP 下载 XMLTV（`.xml` / `.xml.gz`）→ 内核 [`epg_import_bytes`]。
//!
//! 网络实现已收敛到 [`crate::net_transport::download_bytes`]（`net_transport` 双入口的
//! **字节入口**——保留 gzip 原始字节，与直播源爬取的文本入口严格分家，见 master §3.2）。
//! 这里只负责取参数、调内核导入，五处行为（AUTOMATIC_PROXY / REDIRECT_POLICY_ALWAYS /
//! 超时 / status==200 / Vec<u8>）原样保留在 `download_bytes` 里。
//!
//! 解压（flate2）与 UTF-8/GB18030 编码判定仍在内核 `epg_import_bytes`：三壳共用一份。
//! 调用发生在 `host_command(async)` 的工作线程上，不占 UI 线程。

use fluxhub::shell::host_api::{epg_import_bytes, HostReply};
use serde_json::Value;

use crate::net_transport::{download_bytes, EPG_MAX_DOWNLOAD};

/// `host_command` 的 `epg_fetch`：`{ url }` → 下载 → 内核导入，返回与 `epg_import` 同形。
pub fn fetch_and_import(args: &Value) -> Result<Value, String> {
    let url = args.get("url").and_then(Value::as_str).unwrap_or("").trim();
    if url.is_empty() {
        return Err("epg_fetch: 缺少 url".into());
    }
    let bytes = download_bytes(url, "FluxHub/1.0", EPG_MAX_DOWNLOAD)?;
    fluxhub::elog!("[epg] 地址下载 {} 字节：{url}", bytes.len());
    let reply: HostReply = epg_import_bytes(&bytes, url);
    if reply.ok {
        Ok(reply.result)
    } else {
        Err(reply.error.unwrap_or_else(|| "epg_import 失败".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::fetch_and_import;
    use crate::net_transport::{download_bytes, parse_http_url, EPG_MAX_DOWNLOAD};
    use fluxhub::shell::host_api::epg_import_bytes;

    #[test]
    fn parse_url_accepts_http_https_and_defaults() {
        let u = parse_http_url("http://epg.51zmt.top:8000/e1.xml.gz").unwrap();
        assert!(!u.secure);
        assert_eq!(u.host, "epg.51zmt.top");
        assert_eq!(u.port, 8000);
        assert_eq!(u.path, "/e1.xml.gz");

        let u = parse_http_url("HTTPS://dl.51zmt.top/dl/e1.xml.gz?v=2#top").unwrap();
        assert!(u.secure);
        assert_eq!(u.port, 443);
        assert_eq!(u.path, "/dl/e1.xml.gz?v=2");

        let u = parse_http_url("http://example.com").unwrap();
        assert_eq!(u.port, 80);
        assert_eq!(u.path, "/");
    }

    #[test]
    fn parse_url_rejects_bad_input() {
        for bad in [
            "",
            "ftp://example.com/e1.xml",
            "C:\\epg\\e1.xml",
            "http://",
            "https:///e1.xml",
            "http://host:0/e1.xml",
            "http://host:99999/e1.xml",
            "http://user:pw@host/e1.xml",
            "http://[::1]/e1.xml",
            "http://host/e1 .xml",
        ] {
            assert!(parse_http_url(bad).is_err(), "应拒绝：{bad}");
        }
    }

    #[test]
    fn fetch_rejects_private_and_bad_scheme_before_network() {
        assert!(fetch_and_import(&serde_json::json!({})).is_err());
        // SSRF 门禁：内网地址在发请求前就被拒（download_bytes 的第一行）。
        for bad in [
            "http://127.0.0.1/epg.xml",
            "http://192.168.1.1/epg.xml",
            "file:///c:/e1.xml",
        ] {
            let err = download_bytes(bad, "FluxHub/1.0", EPG_MAX_DOWNLOAD).unwrap_err();
            assert!(
                err.contains("拒绝") || err.contains("不支持") || err.contains("http"),
                "应被 SSRF 门禁拒绝：{bad} → {err}"
            );
        }
    }

    #[test]
    fn epg_import_bytes_still_decodes_gzip_from_bytes_entry() {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?><tv>
<channel id="c1"><display-name>CCTV-1</display-name></channel>
<programme start="20261217000000 +0800" stop="20261217010000 +0800" channel="c1"><title>测试节目</title></programme>
</tv>"#;
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(xml.as_bytes()).unwrap();
        let gz = enc.finish().unwrap();
        assert_eq!(&gz[..2], &[0x1f, 0x8b]);
        let reply = epg_import_bytes(&gz, "unit-test.xml.gz");
        assert!(reply.ok, "{:?}", reply.error);
        assert!(reply.result["stored"].as_u64().unwrap() >= 1);
    }

    /// 真机网络链路：51zmt 的 `http://…:8000/e1.xml.gz` 会 301 到 https，验证
    /// WinHTTP 下载（重定向 + 系统代理）拿到的确实是 gzip，且内核能解压并解析入库。
    /// 依赖外网，默认跳过：`cargo test --offline -- --ignored`。
    #[test]
    #[ignore = "需要外网访问 epg.51zmt.top"]
    fn fetch_real_epg_is_gzip() {
        let bytes = download_bytes(
            "http://epg.51zmt.top:8000/e1.xml.gz",
            "FluxHub/1.0",
            EPG_MAX_DOWNLOAD,
        )
        .expect("下载 51zmt EPG 失败");
        assert!(bytes.len() > 100_000, "下载太小：{} 字节", bytes.len());
        assert_eq!(&bytes[..2], &[0x1f, 0x8b], "应拿到 gzip 原始字节");
        let reply = epg_import_bytes(&bytes, "e1.xml.gz");
        assert!(reply.ok, "{:?}", reply.error);
        let stored = reply.result["stored"].as_u64().unwrap();
        let channels = reply.result["channels"].as_u64().unwrap();
        assert!(stored > 1000, "节目数异常：{stored}");
        assert!(channels > 100, "频道数异常：{channels}");
    }
}
