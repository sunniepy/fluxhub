//! P3b R2 / D8：播放会话落盘的 Windows 壳侧薄封装。
//!
//! 落库与只读查询在共享层（`host_api::audio_session_begin/end/recent`，kv ns = `audio_session`），
//! 这里只负责「何时算一次会话的开始/结束边沿」：与 `player.rs` 的 play_open / player:eof /
//! player:error / stop / 外置结束一一对应。每个播放实例持有自己的会话 id，结束边沿只收自己那条
//! ——旧实例的迟到 eof 不会把新会话写成已结束（代次对齐）。

use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(0);

/// 会话种类（落盘字段 `kind`）：网络流 `live` / 音频文件 `audio` / 其余本地视频 `vod`。
pub fn kind_of(url: &str) -> &'static str {
    let u = url.trim().to_ascii_lowercase();
    if ["http://", "https://", "rtsp://", "rtmp://", "udp://", "rtp://"]
        .iter()
        .any(|p| u.starts_with(p))
    {
        return "live";
    }
    let path = u.split(['?', '#']).next().unwrap_or("");
    let ext = path.rsplit('.').next().unwrap_or("");
    match ext {
        "mp3" | "flac" | "wav" | "m4a" | "aac" | "ogg" | "opus" | "wma" => "audio",
        _ => "vod",
    }
}

/// 开始边沿：写入 `{id,title,url,startedAt,endedAt:null,kind}` 并返回会话 id。
/// 落库失败只记日志、返回 `None`（播放本身不受影响）。
pub fn begin(title: &str, url: &str) -> Option<String> {
    let started_at = fluxhub::kernel::now_ms();
    let seq = SEQ.fetch_add(1, Ordering::SeqCst);
    let id = format!("s-{started_at}-{seq}");
    let entry = json!({
        "id": id,
        "title": if title.trim().is_empty() { "FluxHub 播放" } else { title.trim() },
        "url": url,
        "startedAt": started_at,
        "endedAt": Value::Null,
        "kind": kind_of(url),
    });
    match crate::host_api::audio_session_begin(entry) {
        Ok(()) => Some(id),
        Err(e) => {
            fluxhub::elog!("[audio_session] begin failed: {e}");
            None
        }
    }
}

/// 结束边沿（eof / error / stop / 外置结束）：只给匹配 id 且仍未结束的会话补 `endedAt`。
pub fn end(id: Option<&str>) {
    let Some(id) = id else { return };
    if id.is_empty() {
        return;
    }
    if let Err(e) = crate::host_api::audio_session_end(id, fluxhub::kernel::now_ms() as i64) {
        fluxhub::elog!("[audio_session] end failed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_of_classifies_live_audio_and_vod() {
        assert_eq!(kind_of("http://example.invalid/live.m3u8"), "live");
        assert_eq!(kind_of("rtmp://example.invalid/app/stream"), "live");
        assert_eq!(kind_of(r"E:\music\song.mp3"), "audio");
        assert_eq!(kind_of(r"E:\music\album.FLAC?token=1"), "audio");
        assert_eq!(kind_of(r"E:\video\movie.mp4"), "vod");
        assert_eq!(kind_of("file:///C:/clip.webm#t=10"), "vod");
    }
}
