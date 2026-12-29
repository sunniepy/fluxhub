//! 网络订阅地址播放列表导入：WinHTTP 下载 m3u/m3u8 字节 → 内核 [`from_bytes`]。
//!
//! 网络实现复用 [`crate::net_transport::download_bytes_with`]（手动逐跳重定向、超时、状态码/体积上限），
//! 解析与编码判定仍只有内核 `shell::playlist::from_bytes` 一份实现。
//! 地址由用户自己填写，允许私网/局域网 IPTV 源（与直链下载同一口径），仍只接受 http/https。

use fluxhub::shell::host_api::m3u_admission;
use fluxhub::shell::playlist::{from_bytes, MAX_BYTES};
use serde_json::Value;

use crate::net_transport::download_bytes_with;

/// `host_command` 的 `m3u_url_import`：`{ url }` → 下载 → 解析，返回与 `m3u_import` 同形。
pub fn fetch_and_import(args: &Value) -> Result<Value, String> {
    let url = args.get("url").and_then(Value::as_str).unwrap_or("").trim();
    if url.is_empty() {
        return Err("m3u_url_import: 缺少 url".into());
    }
    m3u_admission()?;
    let bytes = download_bytes_with(url, "FluxHub/1.0", MAX_BYTES as usize, true)
        .map_err(|e| format!("m3u_url_import: {e}"))?;
    if bytes.is_empty() {
        return Err("m3u_url_import: 订阅地址返回空内容".into());
    }
    fluxhub::elog!("[m3u] 订阅地址下载 {} 字节：{url}", bytes.len());
    from_bytes(url, &bytes).map(|list| list.to_json()).map_err(|e| format!("m3u_url_import: {e}"))
}

#[cfg(test)]
mod tests {
    use super::fetch_and_import;
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// 起一个只应答一次的本地 HTTP 服务，返回 http://127.0.0.1:<port>/live.m3u。
    fn serve_once(body: &'static str, status: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定本地端口");
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/x-mpegurl\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        format!("http://{addr}/live.m3u")
    }

    #[test]
    fn rejects_missing_and_bad_scheme_before_network() {
        assert!(fetch_and_import(&json!({})).is_err());
        for bad in ["ftp://example.com/live.m3u", "file:///c:/live.m3u", "http://"] {
            let err = fetch_and_import(&json!({ "url": bad })).unwrap_err();
            assert!(!err.is_empty(), "应拒绝：{bad}");
        }
    }

    #[test]
    fn fetches_and_parses_m3u_from_http_url() {
        let body = "#EXTM3U\n#EXTINF:-1 group-title=\"央视\",CCTV-1\nhttp://demo.local/1.m3u8\n#EXTINF:-1 group-title=\"卫视\",湖南卫视\nhttp://demo.local/2.m3u8\n";
        let url = serve_once(body, "200 OK");
        let out = fetch_and_import(&json!({ "url": url })).expect("应能下载并解析");
        assert_eq!(out["count"].as_u64().unwrap(), 2);
        assert_eq!(out["total"].as_u64().unwrap(), 2);
        assert_eq!(out["groups"].as_array().unwrap().len(), 2);
        assert!(out["path"].as_str().unwrap().starts_with("http://127.0.0.1:"));
    }

    #[test]
    fn reports_non_200_status() {
        let url = serve_once("not found", "404 Not Found");
        let err = fetch_and_import(&json!({ "url": url })).unwrap_err();
        assert!(err.contains("404"), "{err}");
    }
}
