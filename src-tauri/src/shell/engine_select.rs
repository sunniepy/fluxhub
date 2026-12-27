//! S4-F 长尾源引擎选择（§5 `play_engine` 降级链 / O4 feature gate / R3）。
//!
//! 口径（2026-12-15 收敛）：**单引擎 mpv**。原先「UDP 组播 / RTSP / 老旧容器优先 libVLC」
//! 的分支已取消——mpv 底层是 FFmpeg，这些长尾源本来就能处理，不再声明 libVLC，也不再
//! 有 `long-tail-vlc` feature。FFmpeg 后端仍按 O4 只声明不链接，因此没有可切换的降级引擎。

use crate::shell::degrade::FatalKind;
use serde::Serialize;

/// 老旧容器扩展名（仅用于 `plan.reason` 的口径标注，不再改选引擎）。
pub const LEGACY_EXTS: &[&str] = &[
    "avi", "wmv", "mpg", "mpeg", "vob", "rmvb", "asf", "3gp", "mkv2",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum EngineId {
    Mpv,
    Ffmpeg,
}

impl EngineId {
    pub fn as_str(self) -> &'static str {
        match self {
            EngineId::Mpv => "mpv",
            EngineId::Ffmpeg => "ffmpeg",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EnginePlan {
    pub primary: EngineId,
    pub fallback: Vec<EngineId>,
    pub reason: &'static str,
}

/// 所有源都走 mpv：长尾协议（udp/rtp/rtsp/mms）与老旧容器由 mpv 的 FFmpeg 解复用/解码覆盖。
pub fn plan(url: &str) -> EnginePlan {
    let ext = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let reason = if LEGACY_EXTS.contains(&ext.as_str()) {
        "mpv covers legacy containers via ffmpeg"
    } else {
        "mpv covers http/hls/file/long-tail protocols"
    };
    EnginePlan {
        primary: EngineId::Mpv,
        fallback: vec![EngineId::Ffmpeg],
        reason,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EngineChoice {
    pub engine: EngineId,
    pub plan: EnginePlan,
    /// 是否需要 S2-E A 档恢复层（当前单引擎下不会触发，保留字段兼容旧调用方）。
    pub degraded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum EngineSelectError {
    /// 没有任何可用引擎（预留给未来多引擎；当前 mpv 恒可用）。
    NoEngine { reason: String, fatal: String },
}

pub struct EngineRegistry;

impl EngineRegistry {
    pub fn new() -> Self {
        Self
    }

    /// 默认构造：单引擎 mpv，无运行时库探测。
    pub fn from_system() -> Self {
        Self
    }

    pub fn select(&self, url: &str) -> Result<EngineChoice, EngineSelectError> {
        let p = plan(url);
        match p.primary {
            EngineId::Mpv => Ok(EngineChoice {
                engine: EngineId::Mpv,
                plan: p,
                degraded: false,
            }),
            EngineId::Ffmpeg => Err(EngineSelectError::NoEngine {
                reason: "ffmpeg soft-decode is declared but not linked".into(),
                fatal: FatalKind::DecodeFailed.text().to_string(),
            }),
        }
    }

    /// 降级链：FFmpeg 只声明不链接（O4），当前没有可切换的降级引擎。
    pub fn fallback_chain(&self, _url: &str) -> Vec<EngineId> {
        Vec::new()
    }
}

impl Default for EngineRegistry {
    fn default() -> Self {
        Self::new()
    }
}
