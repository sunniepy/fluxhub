//! S2-D：Linux mpv 单引擎渲染（真窗口，非模拟）。
//!
//! 与 S2-A/B/C 逻辑层的关系：几何与时序仍由 `shell::hole` / `shell::passthrough`
//! 决策，本模块只负责「把结算好的物理矩形变成真窗口、把 mpv 嵌进去、把窗内
//! 真实像素读回来」。视图层不算几何，本模块也不算。
//!
//! 为什么自写 FFI：本机只有运行时 `libmpv.so.1`（mpv 0.32 / client API 2.1），
//! 无 `mpv/client.h`、无 `libmpv.so` 开发软链；`libmpv2-sys` 的预生成绑定会引用
//! 本机不存在的符号。`ffi.rs` 只声明经 `nm -D` 核实的函数。
pub mod engine;
pub mod ffi;
pub mod first_frame;
pub mod gl_egl;
pub mod monitor;
pub mod mpv;
pub mod playback;
pub mod render_api;
pub mod source;
pub mod window;

pub use engine::{
    api_version_string, EngineConfig, PlayReport, S2dEngine, SwitchReport, FIRST_FRAME_BUDGET_MS,
    WHITE_FLASH_RATIO,
};
pub use first_frame::{FirstFrameGate, FramePoll, FIRST_FRAME_TIMEOUT_MS};
pub use mpv::{Mpv, MpvEvent};
pub use playback::{
    player_engine_config, spawn_player_engine, spawn_player_engine_in_window,
    spawn_player_engine_on_surface, S2dPlayEngine,
};
/// 「什么算可播放的源」的唯一判据（本地文件 / http(s) / rtsp / rtmp / udp …）。
pub use source::{is_network_source, is_playable_source};
pub use window::{stats_from_bgrx, FrameStats, X11Window};

/// 宿主提供的原生容器窗口句柄（附着模式）。
///
/// 平台中立：Linux/X11 下是 XID，Windows 下是 HWND 指针值。用一个 `u64`
/// 承载，是为了让三个壳的 `open_attached(parent, rect, cfg)` 形状完全一致——
/// 壳层不必为窗口句柄另造一套转发 API。
///
/// 这不是「万能句柄」：`as_x11()` 只在 X11 后端有意义，非 X11 值会被明确
/// 拒绝，而不是截断后画到错误的窗口里。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NativeParent(pub u64);

impl NativeParent {
    /// X11 的 `Window` 是 32 位 XID。
    pub fn x11(xid: u32) -> Self {
        Self(xid as u64)
    }

    /// 原始值（日志、跨壳转发）。
    pub fn raw(self) -> u64 {
        self.0
    }

    /// 取 X11 XID；超出 32 位说明调用方把非 X11 句柄传给了 X11 后端。
    pub fn as_x11(self) -> Result<u32, EngineError> {
        u32::try_from(self.0).map_err(|_| {
            EngineError::X11(format!("native parent 0x{:x} is not an X11 XID", self.0))
        })
    }
}

/// S2-D 错误。区分「环境不具备」（X11/mpv 缺失）与「实跑失败」（超时/错位），
/// 前者不能当作验收通过，也不能当作产品缺陷。
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("E_S2D_X11: {0}")]
    X11(String),
    #[error("E_S2D_MPV_INIT: {0}")]
    MpvInit(String),
    #[error("E_S2D_MPV_OPTION {name}: {reason}")]
    MpvOption { name: String, reason: String },
    #[error("E_S2D_MPV_PROPERTY {name}: {reason}")]
    MpvProp { name: String, reason: String },
    #[error("E_S2D_MPV_COMMAND {cmd}: {reason}")]
    MpvCommand { cmd: String, reason: String },
    #[error("E_S2D_FIRST_FRAME_TIMEOUT: waited {waited_ms}ms, last={last:?}")]
    FirstFrameTimeout { waited_ms: u64, last: FrameStats },
    #[error("E_S2D_IO: {0}")]
    Io(String),
}
