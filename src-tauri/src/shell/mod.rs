//! 壳体层（S2 六切片）。
//!
//! - `bridge` / `hole` / `passthrough` / `s2f`：可测逻辑层，壳体契约与几何/时序
//!   状态机，视图层只渲染、不算几何；验收句落 `tests/shell_gate.rs`、`tests/s2f_gate.rs`。
//! - `s2d`：**真窗口实现**。x11rb 建洞窗口 + 自写最小 libmpv FFI，把逻辑层结算的
//!   物理矩形变成真窗口，并读回窗内真实像素做首帧/白闪判定（`tests/s2d_gate.rs`）。
//! - `degrade`：S2-E A/B 两档降级。几何 + 时序状态机同一处结算
//!   （`tests/s2e_gate.rs`）。
//! - `engine_select`（S4-F）：单引擎 mpv 的选路与降级链口径（libVLC 已取消，O4）。
pub mod bridge;
pub mod capi;
/// Chrono Rail 时间轴主界面契约内核（§7B.1）：几何/焦点/意图队列纯函数。
pub mod chrono;
/// 崩溃上报契约内核（S11 收口项 C）：记录形状 / 脱敏 / 去重 / 轮转 / 人话总结。
/// 纯函数 + 跨平台落盘，不装钩子。
pub mod crash;
/// panic hook 与致命信号处理器。处理器内只允许 async-signal-safe 调用，
/// 因此单独成文件，和 `crash.rs` 的契约层隔开。
#[cfg(unix)]
pub mod crash_hook;
pub mod degrade;
pub mod engine_select;
pub mod flux_field;
pub mod hit_regions;
pub mod hole;
pub mod host_api;
pub mod hwdec;
/// 可选本机目录源（`FLUXHUB_LOCAL_REPO_DIR`）：只给未上架侧载插件提供仓库式安装/更新入口。
pub mod local_repo;
pub mod market;
/// 本地静态插件仓库：编译期嵌入 `build/fxp/*.fxp`，供市场列目录与 `.fxp` 九步安装取包。
pub mod market_repo;
pub mod passthrough;
pub mod pixels;
/// 内置播放器：视频面嵌进主窗口的视频区，控制条由页面画（与 `webview` 同一壳）。
#[cfg(all(target_os = "linux", feature = "platform-linux"))]
pub mod player_window;
/// 播放列表导入（m3u/m3u8）：读盘 / 判编码（GBK 走 iconv）/ 复用 core.m3u 解析。
pub mod playlist;
/// 遥控器接入：DOM 按键 → 动作 id。键表来自已启用插件的 `device_profiles`，
/// 策略层（短/长按、50ms 去抖、16ms 帧桶）复用 `kernel::input`。
pub mod remote;
/// X11 洞窗口 + libmpv 真窗口后端。只在 `platform-linux` 下编译：
/// Windows/Qt6 壳链接本库时不需要它，也不该被迫接受 x11rb 依赖。
#[cfg(feature = "platform-linux")]
pub mod s2d;
pub mod s2f;
pub mod state_memory;
pub mod surface;
/// 环带全扫（WBS #6）：透明洞四周扫描几何 + 洞内网格 + 覆盖率审计。
pub mod surface_plan;
pub mod theme;
/// S0 Linux WebKit 壳（Svelte bundle + HostBridge）。
#[cfg(all(target_os = "linux", feature = "platform-linux"))]
pub mod webview;
