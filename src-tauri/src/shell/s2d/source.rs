//! 「什么算可播放的源」的唯一判据。
//!
//! 这里曾经散着四处 `Path::new(x).exists()`：`loadfile_now` / `play` / `switch` / webview。
//! 对本地文件没问题，但 IPTV 的输入是 `http(s)/rtsp/rtmp/udp` URL —— 对 URL 做存在性
//! 检查**永远为假**，于是合法源被报成 `media not found`：真实 m3u8 验收就死在这一句上，
//! 而报错信息还指向「文件不存在」，把排查引到完全错误的方向。
//!
//! 判据收成一处：谁要判源都调这里。可达性、编解码支持这些**不在这里判** ——
//! 那要真去连、真去解，交给 mpv 报错才准确（这里只排除「明显不是源」的输入）。

/// 认得出来的网络源前缀（小写比较）。
///
/// `file://` 也列进来：mpv 接受它，而 `Path::exists()` 对 `file:///x/y` 是假。
const NETWORK_SCHEMES: [&str; 10] = [
    "http://", "https://", "rtsp://", "rtsps://", "rtmp://", "rtmps://", "udp://", "rtp://",
    "mms://", "file://",
];

/// 是否网络源（按前缀识别，不做任何网络 IO）。
pub fn is_network_source(src: &str) -> bool {
    let s = src.trim().to_ascii_lowercase();
    NETWORK_SCHEMES.iter().any(|p| s.starts_with(p))
}

/// 可播放 = 非空 且（网络源 或 本地存在的文件）。
///
/// 注意这里**不**判断「能不能连通」：离线时 URL 依然算可播放，
/// 由 mpv 在 loadfile 阶段给出真实错误，比预检更准也更省一次请求。
pub fn is_playable_source(src: &str) -> bool {
    let s = src.trim();
    !s.is_empty() && (is_network_source(s) || std::path::Path::new(s).exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_schemes_are_playable_even_though_no_file_exists() {
        for src in [
            "http://example.com/a.m3u8",
            "HTTPS://EXAMPLE.COM/a.m3u8",
            "  rtsp://10.0.0.2:554/live  ",
            "rtmp://host/live",
            "udp://239.0.0.1:1234",
            "file:///tmp/a.mkv",
        ] {
            assert!(is_network_source(src), "{src} 应识别为网络源");
            assert!(
                is_playable_source(src),
                "{src} 应判为可播放（存在性检查对 URL 永远为假）"
            );
        }
    }

    #[test]
    fn local_file_still_needs_to_exist() {
        assert!(!is_playable_source("/tmp/definitely-not-here-12345.mkv"));
        let me = std::env::current_exe().expect("current_exe");
        assert!(
            is_playable_source(&me.to_string_lossy()),
            "存在的本地文件应判为可播放"
        );
    }

    #[test]
    fn blank_input_is_not_playable() {
        assert!(!is_playable_source(""));
        assert!(!is_playable_source("   "));
        assert!(!is_network_source(""));
    }
}
