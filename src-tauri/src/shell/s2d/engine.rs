//! S2-D 编排：洞窗口 + libmpv 单引擎。
//!
//! 验收句（§8.2 S2-D / §9.6）落点：
//! - 首帧 ≤2s：`play()` 返回 `first_frame_ms`，以「窗口真实出现非黑像素」为终点，
//!   不是 mpv 自报的 file-loaded。
//! - 切台不闪：`switch()` 采样过渡期 `max_white_ratio`，白闪是纯白像素，客观可测。
//! - 洞对齐 ≤4px：`misalignment_px` 取服务器真实几何与布局目标的差。
//! - 无桌面透出：窗口 depth 必须 24（无 alpha），黑底先铺再 map。
//! - HEVC 硬解：`hwdec_current` 读运行时实况，不做「宣称支持」。
use super::render_api::{
    capability_of, probe_host_facts, render_params_for_init, render_params_for_init_x11,
    try_vo_libmpv, GlBindings, RenderApiSurface, EMBEDDED_MPV_OPTIONS,
};
use super::window::{FrameStats, X11Window};
use super::{is_playable_source, EngineError, Mpv, NativeParent};
use crate::seam::play::TrackView;
use crate::seam::render_surface::{
    select_backend, FboTarget, RenderBackend, RenderDegradeReason, RenderPolicy, RenderProbe,
    RenderSurface,
};
use crate::shell::hole::PhysicalRect;
use crate::shell::hwdec::{classify_current, HwDecProbe, HwDecState};
use std::time::{Duration, Instant};
use x11rb::protocol::xproto::EventMask;

/// 首帧预算（S2-D 验收句：首帧 ≤2s）。
pub const FIRST_FRAME_BUDGET_MS: u64 = 2000;

/// 白闪判定阈值：整窗 ≥95% 像素为纯白才算「白闪」。
/// 画面里本来就有白色内容（字幕、UI、测试图）不算，避免误判。
pub const WHITE_FLASH_RATIO: f64 = 0.95;

/// 等窗口落定的预算：WM 的 reparent + 装饰通常 100ms 内完成，给到 800ms。
/// 超时不报错（Xvfb 上没有 WM，天然立即落定；真机偶发慢也只是错位数字难看）。
pub const SETTLE_PATIENCE_MS: u64 = 800;

#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// 视频输出驱动。产品默认 `gpu`；无 GL 的 headless 环境可退 `x11`。
    pub vo: String,
    /// 硬解策略。`auto-safe` 是 mpv 推荐值：有可用设备才启用。
    pub hwdec: String,
    pub title: String,
    /// 音频链路开关。S2-D 首片只验视频（`false`）；player 插件接 S2-E 时置 `true`，
    /// 无音频设备的 headless 环境 mpv 会自动退 null ao，不会因此起不来。
    pub audio: bool,
    /// 渲染面选路策略（规格 D4 主路径 = render API → FBO）。
    /// 默认 `PreferRenderApi`；能力探测不齐时**显式降级 wid 并上报原因**，
    /// 不静默、不谎报。用 `ForceWid` 可在无 GL 的验收环境强制回退。
    pub render_policy: RenderPolicy,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            // mpv 支持 vo 回退列表：先试 GPU（有 GL 的桌面），失败自动退 x11（XImage）。
            // 这样无 GPU 的机器不需要外部改配置也能出画，且不会静默黑屏。
            vo: "gpu,x11".into(),
            hwdec: "auto-safe".into(),
            title: "FluxHub".into(),
            audio: false,
            render_policy: RenderPolicy::default(),
        }
    }
}

/// 一次播放的可测结果。
#[derive(Debug, Clone)]
pub struct PlayReport {
    pub requested_rect: PhysicalRect,
    pub actual_rect: PhysicalRect,
    pub misalignment_px: f64,
    pub depth: u8,
    pub api_version: String,
    /// 从 loadfile 到窗口出现非黑像素的毫秒数。
    pub first_frame_ms: u64,
    /// 首帧像素统计（非黑占比应显著 > 0）。
    pub first_frame: FrameStats,
    /// 出帧前窗口是否纯黑（黑底先铺、无白闪）。
    pub pre_frame: FrameStats,
    pub hwdec_requested: String,
    pub hwdec_current: String,
    /// 本机硬解设备节点探测结果。让「为什么是软解」写在报告里，而不是靠猜。
    pub hwdec_probe: HwDecProbe,
    /// 实际生效的 vo（mpv 可能从 gpu 回退到 x11）。
    pub vo_current: Option<String>,
    /// 实际生效的渲染后端（规格 D4 主路径应为 render_api_fbo）。
    pub render_backend: RenderBackend,
    /// 未走主路径时的可读降级原因；`None` = 主路径可用。
    pub render_degrade: Option<RenderDegradeReason>,
    /// 选路时的能力事实，供诊断「为什么降级」而不是靠猜。
    pub render_probe: RenderProbe,
    pub video_format: Option<String>,
    pub video_size: Option<(i64, i64)>,
    pub dropped_frames: Option<i64>,
}

impl PlayReport {
    pub fn first_frame_ok(&self) -> bool {
        self.first_frame_ms <= FIRST_FRAME_BUDGET_MS
    }
    pub fn no_white_flash(&self) -> bool {
        self.pre_frame.white_ratio <= 1e-4 && self.first_frame.non_black_ratio > 0.02
    }
    pub fn hole_aligned(&self) -> bool {
        self.misalignment_px <= 4.0
    }
    /// 硬解是否真的启用。判据只有一条：`hwdec-current` 是明确的后端名。
    ///
    /// `auto-safe` / `auto` 是请求值，不算启用；无设备的机器上它们会落在 `no`。
    pub fn hardware_decoding(&self) -> bool {
        self.hwdec_state().is_hardware()
    }

    /// 实况分类（软解 / 硬解 + 后端名 / 未知）。
    pub fn hwdec_state(&self) -> HwDecState {
        classify_current(&self.hwdec_current)
    }

    /// 之所以没能硬解的可读原因：设备节点缺失，还是设备在但后端没起来。
    pub fn hwdec_reason(&self) -> String {
        if self.hardware_decoding() {
            return format!("硬解已生效：{}", self.hwdec_current);
        }
        if self.hwdec_probe.device_present() {
            format!(
                "软解：{}，但后端未初始化（驱动/权限/格式不支持）",
                self.hwdec_probe.summary()
            )
        } else {
            format!("软解：{}", self.hwdec_probe.summary())
        }
    }
}

/// 切台结果：过渡期白闪与重新出帧耗时。
#[derive(Debug, Clone)]
pub struct SwitchReport {
    pub first_frame_ms: u64,
    /// 过渡期采样到的最大纯白像素占比（白闪客观指标）。
    pub max_white_ratio: f64,
    pub samples: u32,
    pub final_frame: FrameStats,
}

impl SwitchReport {
    /// 过渡期未出现整窗白闪。
    pub fn no_flash(&self) -> bool {
        self.max_white_ratio < WHITE_FLASH_RATIO
    }
}

/// 单引擎播放器：一个 X11 洞窗口 + 一个 mpv 实例，切台复用实例（不重建 vo）。
///
/// 字段顺序即 Drop 顺序：**mpv 必须先销毁**（它会 Unmap/Release 自己嵌入的窗口），
/// 窗口后销毁。反了会触发 X BadWindow。
pub struct S2dEngine {
    /// 规格 D4 主路径的渲染面：仅在宿主注入真 `GlBindings` 且能力齐备时存在。
    /// **必须声明在 `mpv` 之前**：Rust 按声明顺序 drop，render context 要先于
    /// mpv 句柄释放（先 `mpv_render_context_free`，再 `mpv_terminate_destroy`），
    /// 否则 mpv 会在已释放的 context 上收尾。
    render_surface: Option<RenderApiSurface<Box<dyn GlBindings>>>,
    mpv: Mpv,
    win: X11Window,
    cfg: EngineConfig,
    /// 本次实例的渲染面选路结论（能力事实 + 是否降级 + 原因）。
    /// 纯数据，放最后不影响上述 Drop 顺序硬契约。
    render_probe: RenderProbe,
    /// 持续渲染失败只报一次，避免事件泵每 50ms 刷同一行错误。
    render_error_logged: bool,
}

impl S2dEngine {
    /// 起窗 + 初始化 mpv（`wid` 必须在 initialize 之前设）。
    ///
    /// 旧模式：自建窗口挂在 X11 root 下，坐标是屏幕绝对；Drop 后窗口从 root 消失。
    pub fn open(rect: PhysicalRect, cfg: EngineConfig) -> Result<Self, EngineError> {
        // 只订阅曝光/结构事件，避免事件队列被无谓事件灌满。
        let win = X11Window::open(rect, &cfg.title, EventMask::EXPOSURE)?;
        Self::from_window(win, cfg)
    }

    /// 附着模式：把视频窗口嵌进宿主提供的原生容器（GtkSocket / Qt widget / HWND）。
    ///
    /// 与 `open` 的差异只在**窗口归属与坐标系**，播放链路、首帧判定、像素验收
    /// 完全一致：
    /// - 窗口 reparent 到 `parent`，坐标是容器本地 `(0,0)`，几何随宿主布局走；
    /// - `Drop` 只销毁自建视频窗口，**不销毁 `parent`**（生命周期归宿主）。
    ///
    /// 这样 Qt6 壳把自己的 `winId`、Linux WebKit 壳把 GtkSocket 的视频 XID 传进来，
    /// 就能共用同一个播放内核；Windows 壳照同一签名接 `HWND` 即可。
    ///
    /// **生命周期硬契约**：宿主销毁容器窗口前必须先 `drop` 本引擎。反过来会让
    /// mpv 在 Drop 时 unmap 一个已随容器一起消失的 vo 子窗口，触发 X BadWindow
    /// （Xlib 默认错误处理会直接终止进程）。容器的所有权始终归宿主。
    pub fn open_attached(
        parent: NativeParent,
        rect: PhysicalRect,
        cfg: EngineConfig,
    ) -> Result<Self, EngineError> {
        let xid = parent.as_x11()?;
        let win = X11Window::open_attached(xid, rect, &cfg.title, EventMask::EXPOSURE)?;
        Self::from_window(win, cfg)
    }

    /// 内嵌模式：在宿主容器（主窗口客户区）的指定偏移处开视频子窗口。
    ///
    /// 与 `open_attached` 的差异只有「位置由我们给」：`rect.x/y` 是相对宿主客户区
    /// 的偏移，用于把画面放进页面里的「视频区」。其余（渲染选路、首帧判定、
    /// 像素回读、Drop 不销毁宿主）与附着模式完全一致。
    pub fn open_child(
        parent: NativeParent,
        rect: PhysicalRect,
        cfg: EngineConfig,
    ) -> Result<Self, EngineError> {
        let xid = parent.as_x11()?;
        let win = X11Window::open_child(xid, rect, &cfg.title, EventMask::EXPOSURE)?;
        Self::from_window(win, cfg)
    }

    /// 两种模式共用的初始化（规格 D4 主路径 = render API → FBO）。    ///
    /// 先做能力探测与选路：
    /// - 能力齐备 → **`vo=libmpv` + 不设 wid**，mpv 不再自建窗口，由宿主
    ///   `RenderApiSurface` 把帧画进 FBO，UI 只做覆盖层（两层不共 surface，R8）；
    /// - 能力不齐（本机无 `/dev/dri`、mpv 0.32 不接受 `vo=libmpv` 等）→
    ///   **显式降级 wid**，并保留原有 opts 与 `GetImage` 验收链路一字不改，
    ///   所以既有 425 个测试在本机行为完全不变。降级原因写进 `render_probe`，
    ///   不静默、不谎报。
    fn from_window(win: X11Window, cfg: EngineConfig) -> Result<Self, EngineError> {
        let mut probe = Self::probe_render(&cfg);
        // 选路结论必须落日志（stderr）：真机排障时这是唯一能区分
        // 「主路径生效」与「静默降级 wid」的证据，不靠猜。
        crate::elog!(
            "[fluxhub] render route: {} | client_api={} symbols={} gl={} vo_libmpv={}",
            probe.summary(),
            probe.capability.client_api_version,
            probe.capability.render_symbols_present,
            probe.capability.gl_context_available,
            probe.capability.vo_libmpv_accepted
        );
        let wid = win.wid();
        let audio = if cfg.audio { "auto" } else { "no" };
        let use_render_api = probe.uses_render_api();

        // 两条路径共用的运行参数。wid 路径保持 S2-D 既有配置，主路径再覆盖 hwdec。
        let common: Vec<(&str, &str)> = vec![
            ("audio", audio),
            ("terminal", "no"),
            ("input-default-bindings", "no"),
            ("osc", "no"),
            ("osd-level", "0"),
            ("msg-level", "all=warn"),
            ("idle", "yes"),
            ("keep-open", "no"),
        ];
        let mut main_opts = EMBEDDED_MPV_OPTIONS.to_vec();
        main_opts.extend(common.iter().copied());
        // mpv 后设覆盖先设：产品配置优先于 EMBEDDED 里的 auto-safe。
        main_opts.push(("hwdec", cfg.hwdec.as_str()));
        // wid 嵌入路径的 vo 不能带 gpu：vo=gpu 会在宿主窗口上建 EGL surface，
        // 帧进的是 GPU 后台缓冲，宿主 `XGetImage` 读回来是 BadMatch/全黑，首帧判定
        // 必然失败（真机 :0 实测：`E_S2D_X11 get_image ... error_kind: Match`，
        // 强制 `vo=x11` 后首帧 345ms、hwdec=vaapi-copy、0 丢帧）。
        // 也就是说「有 GL」时主路径该走 render API（vo=libmpv + FBO），wid 只做无 GL 兜底，
        // 兜底里再要 GPU 输出等于把像素判据废掉。见 docs/decode-chain.md §5。
        let wid_vo = wid_embedded_vo(&cfg.vo);
        if wid_vo != cfg.vo {
            crate::elog!(
                "[fluxhub] wid 嵌入路径把 vo={} 收敛为 {}：GPU 输出的帧 XGetImage 读不回来，首帧/像素判据会失效",
                cfg.vo,
                wid_vo
            );
        }
        let mut wid_opts = vec![("vo", wid_vo), ("hwdec", cfg.hwdec.as_str())];
        wid_opts.extend(common.iter().copied());

        let mut render_surface: Option<RenderApiSurface<Box<dyn GlBindings>>> = None;
        let mpv: Mpv;
        if use_render_api {
            // 组合根负责真后端注入，调用方（webview / fluxhub bin）不必各接一遍。
            // 任何一步失败都必须回退 wid：vo=libmpv 的 mpv 已无法现场改回 wid，
            // 唯一正确的办法是同步 drop 后按 wid 选项重建。
            match super::gl_egl::EglGl::new(wid, win.visual_id()) {
                Ok(gl) => match Mpv::new(None, &main_opts) {
                    Ok(m) => {
                        let x11_display = gl.x11_display();
                        let mut surface =
                            RenderApiSurface::new(Box::new(gl) as Box<dyn GlBindings>);
                        let mut init = super::gl_egl::init_params();
                        let mut params = render_params_for_init_x11(&mut init, x11_display);
                        match surface.install_with_context(m.as_ptr(), &mut params) {
                            Ok(()) => {
                                mpv = m;
                                render_surface = Some(surface);
                            }
                            Err(e) => {
                                crate::elog!("[fluxhub] render context 安装失败，回退 wid：{e}");
                                drop(surface);
                                drop(m);
                                probe = select_backend(
                                    probe.capability.clone(),
                                    RenderPolicy::ForceWid,
                                );
                                crate::elog!(
                                    "[fluxhub] render route: {}（宿主初始化失败回退）",
                                    probe.summary()
                                );
                                mpv = Mpv::new(Some(wid), &wid_opts)?;
                            }
                        }
                    }
                    Err(e) => {
                        crate::elog!("[fluxhub] libmpv 主路径创建失败，回退 wid：{e}");
                        probe = select_backend(probe.capability.clone(), RenderPolicy::ForceWid);
                        crate::elog!(
                            "[fluxhub] render route: {}（宿主初始化失败回退）",
                            probe.summary()
                        );
                        mpv = Mpv::new(Some(wid), &wid_opts)?;
                    }
                },
                Err(e) => {
                    crate::elog!("[fluxhub] EGL window surface 创建失败，回退 wid：{e}");
                    probe = select_backend(probe.capability.clone(), RenderPolicy::ForceWid);
                    crate::elog!(
                        "[fluxhub] render route: {}（宿主初始化失败回退）",
                        probe.summary()
                    );
                    mpv = Mpv::new(Some(wid), &wid_opts)?;
                }
            }
        } else {
            // 关键：主路径不设 wid（mpv 不自建窗口）；降级路径才把句柄交给 vo。
            mpv = Mpv::new(Some(wid), &wid_opts)?;
        }
        Ok(Self {
            render_surface,
            mpv,
            win,
            cfg,
            render_probe: probe,
            render_error_logged: false,
        })
    }

    /// 宿主注入真 GL 后端并安装 render context（规格 D4 主路径的生产入口）。
    ///
    /// 只有选路结论是 `RenderApiFbo` 时才接受注入；wid 降级路径注入会被明确拒绝
    /// （避免"明明降级了还建 context"的错配）。创建失败如实返回错误，不静默。
    /// 本机无 `/dev/dri` → `uses_render_api()` 为 false，此方法必然拒绝，
    /// 既有 wid 路径行为一字不变。
    pub fn attach_render_backend(
        &mut self,
        gl: Box<dyn GlBindings>,
        init: *mut super::render_api::OpenGlInitParams,
    ) -> Result<(), crate::seam::render_surface::RenderError> {
        use crate::seam::render_surface::RenderError;
        if !self.render_probe.uses_render_api() {
            return Err(RenderError::HostGlUnavailable(
                "选路已降级 wid，拒绝安装 render context".into(),
            ));
        }
        let mut surface = RenderApiSurface::new(gl);
        let mut params = render_params_for_init(init);
        surface.install_with_context(self.mpv.as_ptr(), &mut params)?;
        self.render_surface = Some(surface);
        Ok(())
    }

    /// 主路径是否已装好 render context（供报告/门禁读取，不猜）。
    pub fn render_context_installed(&self) -> bool {
        self.render_surface
            .as_ref()
            .map(|s| s.has_render_context())
            .unwrap_or(false)
    }

    /// 能力探测 → 选路。纯事实驱动，结论唯一；本机无 GL 时必然降级 wid。
    fn probe_render(cfg: &EngineConfig) -> RenderProbe {
        let facts = probe_host_facts(Mpv::api_version() as u32, try_vo_libmpv());
        select_backend(capability_of(&facts), cfg.render_policy)
    }

    /// 本次实例的渲染面选路结论（供门禁/报告读取，不猜）。
    pub fn render_probe(&self) -> &RenderProbe {
        &self.render_probe
    }

    pub fn window(&self) -> &X11Window {
        &self.win
    }

    pub fn config(&self) -> &EngineConfig {
        &self.cfg
    }

    /// 当前窗内像素（外部采样用）。
    pub fn snapshot(&self) -> Result<FrameStats, EngineError> {
        self.win.snapshot()
    }

    /// 导出当前窗内实拍（BGRX 原始字节 + 尺寸）。用于把「真窗口真的出了画」留证。
    pub fn capture(&self) -> Result<(u16, u16, Vec<u8>), EngineError> {
        let (w, h, _, data) = self.win.capture()?;
        Ok((w, h, data))
    }

    /// 当前解码格式（如 `h264` / `hevc`），未出帧返回 None。
    pub fn video_format(&self) -> Option<String> {
        self.mpv.get_property("video-format")
    }

    /// 当前实际硬解后端（`no` = 软解；`vaapi` / `vdpau` / `nvdec` 等 = 真硬解）。
    pub fn hwdec_current(&self) -> String {
        self.mpv.get_property("hwdec-current").unwrap_or_default()
    }

    /// 当前实际视频输出驱动（如 `gpu` / `x11`）。
    pub fn vo_current(&self) -> Option<String> {
        self.mpv.get_property("current-vo")
    }

    /// 当前实际音频输出后端（`null` = 无声卡降级；`pulse` / `alsa` = 真出声）。
    pub fn ao_current(&self) -> Option<String> {
        self.mpv.get_property("current-ao")
    }

    /// 当前音频编码名（如 `aac`）。
    pub fn audio_codec(&self) -> Option<String> {
        self.mpv.get_property("audio-codec-name")
    }

    /// 音频已播到的位置（秒）。
    ///
    /// 为什么需要它：`current-ao=pulse` 只证明**会话建起来了**，证明不了样本真被消费
    /// （sink 被静音、设备被独占、ao 卡在 underrun 都会这样）。`audio-pts` 是音频时钟，
    /// 播 N 秒后 > 0 才说明播放器确实在往 ao 送 PCM。
    pub fn audio_pts(&self) -> Option<f64> {
        self.mpv
            .get_property("audio-pts")
            .and_then(|s| s.parse::<f64>().ok())
    }

    /// 可选音轨 + 字幕轨全集（控制条下拉用）。
    ///
    /// 走标量属性而不是 `track-list` 节点：`Mpv::get_property` 是字符串通道，
    /// 节点类属性读不出来；`track-list/count` + `track-list/N/<field>` 每条都是
    /// 标量，语义等价且不需要另开 node API。
    ///
    /// 读不到的字段一律留空而不是填占位串——控制条按 `label()` 逐级退化，
    /// 界面上不会出现「None」这种内部词。
    pub fn tracks(&self) -> Vec<TrackView> {
        let count: i64 = self
            .mpv
            .get_property("track-list/count")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let mut out = Vec::new();
        for i in 0..count.max(0) {
            let kind = self
                .mpv
                .get_property(&format!("track-list/{i}/type"))
                .unwrap_or_default();
            if kind != "audio" && kind != "sub" {
                continue;
            }
            let id = self
                .mpv
                .get_property(&format!("track-list/{i}/id"))
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let lang = self
                .mpv
                .get_property(&format!("track-list/{i}/lang"))
                .unwrap_or_default();
            let title = self
                .mpv
                .get_property(&format!("track-list/{i}/title"))
                .unwrap_or_default();
            let selected = self
                .mpv
                .get_property(&format!("track-list/{i}/selected"))
                .as_deref()
                == Some("yes");
            out.push(TrackView {
                kind,
                id,
                lang,
                title,
                selected,
            });
        }
        out
    }

    /// 切轨。`id <= 0` 表示关闭该类（mpv 的 `aid`/`sid` 接受 `no`）。
    ///
    /// 用 `set_property_string` 而不是 `set audio <id>` 命令：属性写入失败会
    /// 返回错误码，命令只回成功/失败字符串，前者能带出具体拒绝原因。
    pub fn select_track(&self, kind: &str, id: i64) -> Result<(), EngineError> {
        let prop = match kind {
            "audio" => "aid",
            "sub" => "sid",
            other => {
                return Err(EngineError::MpvProp {
                    name: "aid/sid".into(),
                    reason: format!("unknown track kind: {other}"),
                })
            }
        };
        let value = if id <= 0 {
            "no".to_string()
        } else {
            id.to_string()
        };
        self.mpv.set_property_string(prop, &value)
    }

    /// 窗内像素统计（`snapshot` 的别名：避免与 `PlayEngine::snapshot` 语义混淆）。
    pub fn frame_stats(&self) -> Result<FrameStats, EngineError> {
        self.win.snapshot()
    }

    /// 取一条 mpv 事件（`timeout_secs`=0 非阻塞），同时驱动主路径持续渲染。
    ///
    /// mpv 的 update_callback 只置标志，真正 `render + report_swap + present`
    /// 必须发生在宿主线程；事件泵是唯一稳定的驱动点，不能指望 mpv 自己画。
    pub fn next_event(&mut self, timeout_secs: f64) -> super::MpvEvent {
        let ev = self.mpv.wait_event(timeout_secs);
        if self.render_surface.is_some() && !self.render_error_logged {
            // 先取尺寸再可变借用 surface，避免借用冲突。
            let size = self.video_size_now();
            if let Some(target) = self.render_target(size) {
                if let Some(surface) = self.render_surface.as_mut() {
                    if let Err(e) = surface.render_if_updated(&target) {
                        crate::elog!("[fluxhub] 持续渲染失败（已停绘）：{e}");
                        self.render_error_logged = true;
                    }
                }
            }
        }
        ev
    }

    /// 改播放区几何（窗口缩放时调用），返回 X 服务器上的真实几何。
    ///
    /// 三条链路要一起动，漏一条就是「拖一下窗口画面就错位/被裁」：
    /// 1. **X 窗口**：`X11Window::resize` 发 `configure_window` 并回读真值；
    /// 2. **主路径 FBO**：`next_event` 每帧用 `framebuffer_size()`（真查 EGL drawable）
    ///    重算目标，所以即使这一帧没有 mpv 事件也会跟随；这里再显式 `surface.resize()`
    ///    一次，把尺寸写进渲染面的审计字段，避免「日志里还是旧尺寸」这种记录失真；
    /// 3. **wid 路径**：mpv 的 vo 子窗口由 mpv 自己响应 `ConfigureNotify` 重配，不碰。
    ///
    /// 注意返回值是**回读值**：有 WM 的桌面上 WM 可能拒绝（最小/最大尺寸、平铺），
    /// 调用方必须按返回值判断是否真的变成了想要的大小。
    pub fn resize(&mut self, rect: PhysicalRect) -> Result<PhysicalRect, EngineError> {
        let actual = self.win.resize(rect)?;
        if let Some(surface) = self.render_surface.as_mut() {
            surface.resize(actual.w.max(1), actual.h.max(1));
        }
        Ok(actual)
    }

    /// 清黑洞窗口（切台前调用，避免把上一帧当成新首帧）。
    pub fn clear_frame(&self) -> Result<(), EngineError> {
        self.win.clear_black()
    }

    /// 只下发 loadfile、不等出帧（player 插件按帧率轮询首帧，不阻塞命令线程）。
    pub fn loadfile_now(&mut self, path: &str) -> Result<(), EngineError> {
        if !is_playable_source(path) {
            return Err(EngineError::Io(format!(
                "media not found: {path}（既不是存在的本地文件，也不是可识别的网络源）"
            )));
        }
        // 非阻塞入口同样是真机排障现场：`fluxhub_ui` 和换台都走这里，
        // 没有这两行就无法区分「loadfile 命令没发出去」和「发了但 mpv 不出画」。
        if trace_play() {
            crate::elog!("[play-trace] loadfile_now {path}");
        }
        let r = self.mpv.command(&format!("loadfile {}", quote(path)));
        if trace_play() {
            match &r {
                Ok(()) => crate::elog!("[play-trace] loadfile_now returned ok"),
                Err(e) => crate::elog!("[play-trace] loadfile_now failed: {e}"),
            }
        }
        r
    }

    pub fn stop(&self) -> Result<(), EngineError> {
        self.mpv.command("stop")
    }

    pub fn set_paused(&self, paused: bool) -> Result<(), EngineError> {
        self.mpv
            .set_property_string("pause", if paused { "yes" } else { "no" })
    }

    pub fn paused(&self) -> bool {
        self.mpv.get_property("pause").as_deref() == Some("yes")
    }

    /// 绝对跳转（毫秒）。
    pub fn seek_abs(&self, ms: i64) -> Result<(), EngineError> {
        self.mpv
            .command(&format!("seek {:.3} absolute", ms as f64 / 1000.0))
    }

    /// 相对跳转（毫秒，可负）。
    pub fn seek_rel(&self, ms: i64) -> Result<(), EngineError> {
        self.mpv
            .command(&format!("seek {:.3} relative", ms as f64 / 1000.0))
    }

    pub fn set_volume(&self, v: i32) -> Result<(), EngineError> {
        self.mpv
            .set_property_string("volume", &v.clamp(0, 100).to_string())
    }

    pub fn volume(&self) -> i32 {
        self.get_f64("volume").unwrap_or(100.0).round() as i32
    }

    pub fn set_muted(&self, m: bool) -> Result<(), EngineError> {
        self.mpv
            .set_property_string("mute", if m { "yes" } else { "no" })
    }

    pub fn muted(&self) -> bool {
        self.mpv.get_property("mute").as_deref() == Some("yes")
    }

    pub fn set_speed(&self, s: f32) -> Result<(), EngineError> {
        self.mpv
            .set_property_string("speed", &format!("{:.3}", s.clamp(0.25, 4.0)))
    }

    pub fn speed(&self) -> f32 {
        self.get_f64("speed").unwrap_or(1.0) as f32
    }

    pub fn position_ms(&self) -> i64 {
        (self.get_f64("time-pos").unwrap_or(0.0) * 1000.0) as i64
    }

    pub fn duration_ms(&self) -> i64 {
        (self.get_f64("duration").unwrap_or(0.0) * 1000.0) as i64
    }

    pub fn eof_reached(&self) -> bool {
        self.mpv.get_property("eof-reached").as_deref() == Some("yes")
    }

    pub fn dropped_frames(&self) -> i64 {
        self.mpv
            .get_property("frame-drop-count")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    }

    fn get_f64(&self, name: &str) -> Option<f64> {
        self.mpv.get_property(name).and_then(|v| v.parse().ok())
    }

    /// 播放一个文件，直到窗口出现非黑像素或超时。
    pub fn play(&mut self, path: &str, timeout_ms: u64) -> Result<PlayReport, EngineError> {
        if !is_playable_source(path) {
            return Err(EngineError::Io(format!(
                "media not found: {path}（既不是存在的本地文件，也不是可识别的网络源）"
            )));
        }
        let trace = trace_play();
        // 先等窗口在屏幕上落定：WM 的 reparent/装饰是异步的，真机 :0 实测首帧瞬间
        // 可能读到 frame 还在 (0,0) 的中间态（错位报 818px）。等完再取像素，
        // 错位与首帧才是同一时刻的事实。
        let settled = self.win.wait_settled(SETTLE_PATIENCE_MS);
        if trace {
            crate::elog!("[play-trace] window settled, misalignment={settled:.2}px");
        }
        // 出帧前快照：必须是黑底（无白闪、无桌面透出）。
        if trace {
            crate::elog!("[play-trace] snapshot before loadfile");
        }
        let pre_frame = self.win.snapshot()?;

        let t0 = Instant::now();
        if trace {
            crate::elog!("[play-trace] loadfile {path}");
        }
        self.mpv.command(&format!("loadfile {}", quote(path)))?;
        if trace {
            crate::elog!("[play-trace] loadfile returned; wait first frame");
        }
        let first_frame = self.wait_first_pixels(t0, timeout_ms)?;

        let report = PlayReport {
            requested_rect: self.win.requested_rect(),
            actual_rect: self.win.geometry()?,
            misalignment_px: self.win.misalignment()?,
            depth: self.win.depth(),
            api_version: api_version_string(),
            first_frame_ms: t0.elapsed().as_millis() as u64,
            first_frame,
            pre_frame,
            hwdec_requested: self.cfg.hwdec.clone(),
            hwdec_current: self.mpv.get_property("hwdec-current").unwrap_or_default(),
            hwdec_probe: HwDecProbe::run(),
            vo_current: self.mpv.get_property("current-vo"),
            render_backend: self.render_probe.selected,
            render_degrade: self.render_probe.degrade.clone(),
            render_probe: self.render_probe.clone(),
            video_format: self.mpv.get_property("video-format"),
            video_size: self
                .mpv
                .get_property("width")
                .zip(self.mpv.get_property("height"))
                .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))),
            dropped_frames: self
                .mpv
                .get_property("frame-drop-count")
                .and_then(|v| v.parse().ok()),
        };
        Ok(report)
    }

    /// 切台：同一个 mpv 实例换源，采样过渡期白闪。
    pub fn switch(&mut self, path: &str, timeout_ms: u64) -> Result<SwitchReport, EngineError> {
        if !is_playable_source(path) {
            return Err(EngineError::Io(format!(
                "media not found: {path}（既不是存在的本地文件，也不是可识别的网络源）"
            )));
        }
        let t0 = Instant::now();
        self.mpv.command(&format!("loadfile {}", quote(path)))?;
        let mut samples = 0u32;
        let mut max_white = 0f64;
        let mut final_frame = FrameStats::default();
        let mut new_frame_at: Option<Instant> = None;
        while (t0.elapsed().as_millis() as u64) < timeout_ms {
            // 抽干事件队列，避免 mpv 因队列满阻塞。
            while !matches!(self.mpv.wait_event(0.0), super::MpvEvent::None) {}
            let s = self.win.snapshot()?;
            max_white = max_white.max(s.white_ratio);
            final_frame = s;
            samples += 1;
            // 过渡期会先黑一下（新源解码中）；重新出现非黑即视为新帧上屏，
            // 但继续采 80ms，把淡入期也覆盖进白闪统计。
            if new_frame_at.is_none() && !s.is_black() && t0.elapsed().as_millis() >= 30 {
                new_frame_at = Some(Instant::now());
            }
            if let Some(t) = new_frame_at {
                if t.elapsed().as_millis() >= 80 {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        if new_frame_at.is_none() {
            return Err(EngineError::FirstFrameTimeout {
                waited_ms: t0.elapsed().as_millis() as u64,
                last: final_frame,
            });
        }
        Ok(SwitchReport {
            first_frame_ms: t0.elapsed().as_millis() as u64,
            max_white_ratio: max_white,
            samples,
            final_frame,
        })
    }

    fn wait_first_pixels(
        &mut self,
        t0: Instant,
        timeout_ms: u64,
    ) -> Result<FrameStats, EngineError> {
        let mut format_seen = false;
        let trace = trace_play();
        let mut last_log = Instant::now();
        let mut first = true;
        loop {
            let log_detail = first;
            if trace && (first || last_log.elapsed() >= Duration::from_secs(1)) {
                crate::elog!(
                    "[play-trace] poll elapsed={}ms format_seen={format_seen}",
                    t0.elapsed().as_millis()
                );
                last_log = Instant::now();
            }
            first = false;
            if trace && log_detail {
                crate::elog!("[play-trace] wait_event");
            }
            while !matches!(self.mpv.wait_event(0.0), super::MpvEvent::None) {}
            if trace && log_detail {
                crate::elog!("[play-trace] get video-format");
            }
            if self.mpv.get_property("video-format").is_some() {
                format_seen = true;
            }
            // 主路径：mpv 不自建窗口，窗内像素永远黑；首帧以 render API 回读为准。
            // 先取尺寸（不可变借用结束）再可变借用 surface，避免借用冲突。
            let video_size = if self.render_surface.is_some() && format_seen {
                self.video_size_now()
            } else {
                None
            };
            let target = self.render_target(video_size);
            if trace && log_detail {
                crate::elog!("[play-trace] render target={target:?}");
            }
            if let Some(surface) = self.render_surface.as_mut() {
                if let Some(target) = target {
                    if let Ok(ticket) = surface.render_frame(&target) {
                        if ticket.pixels_read_back {
                            // render_frame 内部已 render → report_swap → present，这里不再重复上报。
                            return Ok(FrameStats {
                                non_black_ratio: 1.0,
                                white_ratio: 0.0,
                                ..FrameStats::default()
                            });
                        }
                    }
                }
            } else {
                if trace && log_detail {
                    crate::elog!("[play-trace] X11 snapshot");
                }
                let last = self.win.snapshot()?;
                // 出帧判定：有画面（非黑）且视频参数已就绪，二者同时成立才算数。
                if format_seen && !last.is_black() {
                    return Ok(last);
                }
            }
            let el = t0.elapsed().as_millis() as u64;
            if el >= timeout_ms {
                // 主路径已选中但没有任何 GL 后端被注入：mpv 既不自建窗口（force-window=no、
                // 无 wid）也不画 FBO，画面必然全黑。把这条"已知缺口"写进日志，
                // 避免被误判成解码/媒体故障。
                if self.render_surface.is_none() && self.render_probe.uses_render_api() {
                    crate::elog!(
                        "[fluxhub] render route: 主路径已选中但未注入 GlBindings —— 无 FBO 可画，画面必黑（缺口 A2：attach_render_backend 无宿主调用者）"
                    );
                }
                let last = self.win.snapshot()?;
                return Err(EngineError::FirstFrameTimeout {
                    waited_ms: el,
                    last,
                });
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    }

    /// 解码后的真实视频尺寸（`width`/`height` 属性，出帧后才稳定）。
    /// render API 的 FBO 尺寸必须等于真实 drawable，而不是视频尺寸。
    /// EGL 默认 framebuffer 跟随 X11 窗口；视频尺寸只用于没有固定 drawable 的后端。
    fn render_target(&self, video: Option<(i64, i64)>) -> Option<FboTarget> {
        let drawable = self
            .render_surface
            .as_ref()
            .and_then(|s| s.framebuffer_size());
        let (w, h) = match drawable {
            Some((w, h)) => (i64::from(w), i64::from(h)),
            None => video?,
        };
        if w <= 0 || h <= 0 {
            return None;
        }
        Some(FboTarget {
            fbo: 0,
            w: w.clamp(1, 7680) as i32,
            h: h.clamp(1, 4320) as i32,
            internal_format: 0,
            flip_y: true,
        })
    }

    /// 当前主路径的 FBO 目标尺寸（无主路径时为 None）。
    ///
    /// 验收用：resize 之后这里必须跟随新几何。返回的是**下一帧将要用的目标**，
    /// 与 `render_target()` 同一来源（优先真查 EGL drawable），不是缓存的旧值。
    pub fn render_target_size(&self) -> Option<(i32, i32)> {
        let video = self.video_size_now();
        self.render_target(video).map(|t| (t.w, t.h))
    }

    fn video_size_now(&self) -> Option<(i64, i64)> {
        self.mpv
            .get_property("width")
            .zip(self.mpv.get_property("height"))
            .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
    }
}

/// runtime client API 版本，形如 `2.1`。
pub fn api_version_string() -> String {
    let v = Mpv::api_version();
    format!("{}.{}", v >> 16, v & 0xffff)
}

/// 播放阶段排障日志是否开启。
///
/// **默认开启**：真机黑屏时，唯一能区分「卡在 loadfile / mpv 事件泵 / 属性读取 /
/// X11 快照 / 渲染调用」的证据就是这些 `[play-trace]` 行。默认关闭等于每次都要
/// 重新编译或靠人记得加环境变量，事故现场永远缺这段。日志量是「首轮 + 每秒一行」，
/// 不随帧率放大。
///
/// 需要安静时设 `FLUXHUB_TRACE_PLAY=0`（也接受 `off` / `false` / `no`）。
fn trace_play() -> bool {
    let raw = std::env::var("FLUXHUB_TRACE_PLAY").ok();
    trace_play_from(raw.as_deref())
}

/// wid 嵌入路径实际使用的 vo：**凡是带 gpu 的取值都收敛成 `x11`**。
///
/// 为什么不是「保留用户的 vo 选择」：`vo=gpu` 在宿主窗口上建的是 EGL surface，
/// 帧留在 GPU 后台缓冲里，宿主用 `XGetImage` 读回来会拿到 `BadMatch` 或全黑——
/// 真机 `:0` 实测（`error_kind: Match`，窗口 id 就是宿主窗口）。而首帧判定、
/// 透明洞对齐、像素证据全建立在 `XGetImage` 上，等于判据被废掉。
/// 有 GL 的机器应当走主路径（`vo=libmpv` + FBO），wid 只是无 GL 兜底；
/// 兜底里再要 GPU 输出是自相矛盾的，所以这里收敛并打日志（不静默）。
fn wid_embedded_vo(requested: &str) -> &str {
    if requested.to_ascii_lowercase().contains("gpu") {
        "x11"
    } else {
        requested
    }
}

/// `trace_play` 的纯函数内核，便于不起环境变量也能测。
fn trace_play_from(raw: Option<&str>) -> bool {
    match raw {
        None => true,
        Some(v) => !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        ),
    }
}

/// mpv 命令字符串参数转义（反斜杠与双引号）。
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod wid_vo_gate {
    use super::{wid_embedded_vo, EngineConfig};

    #[test]
    fn wid_path_never_uses_a_gpu_vo() {
        // 判据：wid 嵌入路径上任何带 gpu 的取值都会被收敛成 x11。
        // 背景：真机 :0 上 vo=gpu 让 XGetImage 报 BadMatch，首帧判定必然失败
        // （docs/decode-chain.md §5 有实测与复现步骤）。
        for requested in ["gpu", "gpu,x11", "GPU", "gpu-next", "gpu,x11,xv"] {
            assert_eq!(wid_embedded_vo(requested), "x11", "{requested} 必须收敛");
        }
    }

    #[test]
    fn wid_path_keeps_an_explicit_software_vo() {
        // 排障/验收时显式指定的软输出后端原样保留，不做二次猜测。
        for requested in ["x11", "xv", "sdl", "null"] {
            assert_eq!(wid_embedded_vo(requested), requested);
        }
    }

    #[test]
    fn product_default_is_still_the_gpu_preferred_list() {
        // `EngineConfig::default().vo` 是「请求值」，仍保持 gpu 优先；
        // 收敛只发生在 wid 嵌入路径的落地选项上（render_api_gate 另有一条锁默认值）。
        assert_eq!(EngineConfig::default().vo, "gpu,x11");
        assert_eq!(wid_embedded_vo(&EngineConfig::default().vo), "x11");
    }
}

#[cfg(test)]
mod trace_gate {
    use super::trace_play_from;

    #[test]
    fn trace_is_on_by_default() {
        // 不设环境变量时必须开着：真机黑屏的时候没人会记得先加变量。
        assert!(trace_play_from(None), "排障日志必须默认开启");
    }

    #[test]
    fn trace_can_be_switched_off_explicitly() {
        for off in ["0", "off", "OFF", "false", "False", "no", " 0 "] {
            assert!(!trace_play_from(Some(off)), "{off:?} 应关闭排障日志");
        }
    }

    #[test]
    fn any_other_value_keeps_trace_on() {
        // 老用法 FLUXHUB_TRACE_PLAY=1 仍然有效，拼错的值也按「开」处理——
        // 排障信息宁可多打，不可静默丢。
        for on in ["1", "yes", "true", "on", "anything", ""] {
            assert!(trace_play_from(Some(on)), "{on:?} 不应关掉排障日志");
        }
    }
}
