//! `render_surface` 缝（规格 D4 / §7.5 / 设计 PDF 20.3 / §8.3）：视频渲染面契约。
//!
//! 为什么独立成缝：规格 D4 白纸黑字要求「Linux = libmpv render API 绘入 FBO
//! （底层）+ 透明 WebEngineView（上层），**两层分层、不共 surface**」，PDF 20.3
//! 又把「视频不走 WebView、独立原生 surface、UI 只做覆盖层」列为 P0 工程债。
//! mpv 官方 `client.h` 也明确：`wid` 嵌入 "can cause various issues, especially
//! with GUI toolkits"，推荐改走 render API。
//!
//! 本模块只定义「渲染面能做什么」的**类型化契约与选路**，不含任何 GL/EGL/X11
//! 调用（D0：内核不认识具体平台）。真正的 `mpv_render_context_*` 封装在
//! `shell::s2d::render_api`，插件/契约层都不感知。
//!
//! 与 `seam::play` 的关系：`play_engine` 管「播什么、怎么控」，`render_surface`
//! 管「画到哪、什么时候算画完」。两者正交，可分别替换 provider。

use serde::Serialize;

/// 渲染后端。主路径是 [`RenderBackend::RenderApiFbo`]；`WidEmbedded` 只在
/// 能力探测判定不齐备时作为**显式降级**使用，且必须带可读原因（不静默黑屏）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum RenderBackend {
    /// libmpv render API → 宿主 FBO。视频与 UI 两个 surface，不共层。
    RenderApiFbo,
    /// `mpv --wid` 把 vo 嵌进原生窗口。成熟设计里的问题路线，仅作降级。
    WidEmbedded,
}

impl RenderBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            RenderBackend::RenderApiFbo => "render_api_fbo",
            RenderBackend::WidEmbedded => "wid_embedded",
        }
    }

    /// 是否需要宿主提供 GL/FBO 上下文（决定初始化顺序红线）。
    pub fn needs_host_gl(self) -> bool {
        matches!(self, RenderBackend::RenderApiFbo)
    }

    /// 是否与 WebView 共用 surface——规格 R8 禁止。恒为 false。
    pub fn shares_ui_surface(self) -> bool {
        false
    }
}

/// 宿主选路策略。`PreferRenderApi` 是产品默认；`ForceWid` 给无 GL 的
/// headless/验收环境或用户显式回退用（不把它伪装成"探测结果"）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
pub enum RenderPolicy {
    #[default]
    PreferRenderApi,
    ForceWid,
}

/// 一次能力探测拿到的**原始事实**。语义边界（沿用 `hwdec::HwDecProbe` 的教训）：
/// 符号存在 ≠ 上下文能建；节点存在 ≠ 能出画。这里只报查到的事实，
/// 「能不能真的渲染」由运行时 `attach` 回答，不提供 `available()` 这种会撒谎的推断。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RenderCapability {
    /// `mpv_client_api_version()` 的高 16 位 major / 低 16 位 minor，如 1.107。
    pub client_api_version: u32,
    /// `mpv_render_context_create` 等符号是否经 `nm -D` 核实存在。
    pub render_symbols_present: bool,
    /// 宿主能否提供 GL/EGL 上下文（本机无 `/dev/dri` → false）。
    pub gl_context_available: bool,
    /// mpv 是否接受 `vo=libmpv`（render API 嵌入模式的必要选项）。
    pub vo_libmpv_accepted: bool,
}

/// 为什么没走 render API。每一条都能独立证伪，写进报告而不是靠猜。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum RenderDegradeReason {
    /// 探测或策略明确要求回退到 wid（headless / 用户指定）。
    ExplicitWidPolicy,
    /// 本机 libmpv 未导出 render context 符号（老版本裁剪包）。
    RenderSymbolsMissing,
    /// 没有可用的**硬件** GL/EGL 上下文（无 `/dev/dri`、驱动未就绪，或只有软件回退）。
    ///
    /// 注意这是两种情况的合并：真建不起上下文，和建起来了但只有 llvmpipe/swrast。
    /// 后者按策略拒绝（软件渲染不能算 GPU 主路径），所以文案要把「怎么放开」也说清，
    /// 否则真机上看到"无上下文"会去查驱动，而实际是策略拦的。
    NoGlContext,
    /// mpv 不接受 `vo=libmpv`，render API 无法进入嵌入模式。
    VoLibmpvUnsupported,
    /// client API 太老，render API 契约不可用（门槛见 [`MIN_RENDER_API_VERSION`]）。
    ClientApiTooOld,
}

impl RenderDegradeReason {
    pub fn label(&self) -> String {
        match self {
            RenderDegradeReason::ExplicitWidPolicy => "策略指定 wid 回退".into(),
            RenderDegradeReason::RenderSymbolsMissing => "libmpv 缺少 render API 符号".into(),
            RenderDegradeReason::NoGlContext => {
                "无可用硬件 GL 上下文，FBO 不可用（软件渲染需 FLUXHUB_ALLOW_SOFTWARE_GL=1）".into()
            }
            RenderDegradeReason::VoLibmpvUnsupported => "mpv 不接受 vo=libmpv".into(),
            RenderDegradeReason::ClientApiTooOld => "client API 版本过旧".into(),
        }
    }
}

/// render API 需要的最低 client API 版本。mpv 0.29 引入 render.h，
/// 取 1.107（本机实测值）作门槛：低于它不猜 ABI，直接降级。
pub const MIN_RENDER_API_VERSION: u32 = (1 << 16) | 107;

/// 一次选路的完整结论：选了谁、为什么降级、能力事实是什么。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RenderProbe {
    pub capability: RenderCapability,
    pub selected: RenderBackend,
    /// 降级原因；`None` 表示主路径可用（不是"没测"）。
    pub degrade: Option<RenderDegradeReason>,
}

impl RenderProbe {
    /// 是否走规格 D4 的主路径。
    pub fn uses_render_api(&self) -> bool {
        self.selected == RenderBackend::RenderApiFbo
    }

    /// 一句话诊断，直接进报告/日志。异常组合（主路径却带降级原因）
    /// 单独醒目报出，而不是被通用分支吞掉。
    pub fn summary(&self) -> String {
        match (&self.selected, &self.degrade) {
            (RenderBackend::RenderApiFbo, None) => "render API → FBO（两层不共 surface）".into(),
            (RenderBackend::RenderApiFbo, Some(r)) => {
                format!("异常：主路径却标记降级 {}", r.label())
            }
            (RenderBackend::WidEmbedded, Some(r)) => {
                format!(
                    "降级 {}: {}",
                    RenderBackend::WidEmbedded.as_str(),
                    r.label()
                )
            }
            (RenderBackend::WidEmbedded, None) => "wid 嵌入（无降级原因记录，属异常）".into(),
        }
    }
}

/// 选路。**纯函数**：给定能力事实与策略，结论唯一，可脱离硬件验证。
///
/// 判据顺序即降级链顺序（规格 §4.3「遇实例缺失 continue 而非中断」）：
/// 策略 → 版本 → 符号 → `vo=libmpv` → GL 上下文。先命中的先如实上报，
/// 不用 `&&` 一把梭把多个原因糊成一句"不可用"。
pub fn select_backend(cap: RenderCapability, policy: RenderPolicy) -> RenderProbe {
    let degrade = if policy == RenderPolicy::ForceWid {
        Some(RenderDegradeReason::ExplicitWidPolicy)
    } else if cap.client_api_version < MIN_RENDER_API_VERSION {
        Some(RenderDegradeReason::ClientApiTooOld)
    } else if !cap.render_symbols_present {
        Some(RenderDegradeReason::RenderSymbolsMissing)
    } else if !cap.vo_libmpv_accepted {
        Some(RenderDegradeReason::VoLibmpvUnsupported)
    } else if !cap.gl_context_available {
        Some(RenderDegradeReason::NoGlContext)
    } else {
        None
    };
    RenderProbe {
        capability: cap,
        selected: if degrade.is_none() {
            RenderBackend::RenderApiFbo
        } else {
            RenderBackend::WidEmbedded
        },
        degrade,
    }
}

/// FBO 绘制目标（render API 的 `mpv_opengl_fbo` 参数形状，平台中立）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FboTarget {
    pub fbo: i32,
    pub w: i32,
    pub h: i32,
    /// GL 内部格式；0 = mpv 自选（GL_RGBA8 路径）。
    pub internal_format: i32,
    pub flip_y: bool,
}

impl FboTarget {
    /// 尺寸钳制。设计 PDF/实战文的教训：像素回读不能按容器 16:9 硬算，
    /// 且分辨率要有上限，否则 4K 全帧走 IPC 会打爆；渲染目标本身仍需按
    /// 真实画面块尺寸同步。这里只做合法性校验，不做缩放。
    pub fn valid(&self) -> bool {
        self.fbo >= 0 && self.w > 0 && self.h > 0 && self.w <= 7680 && self.h <= 4320
    }
}

/// 渲染面契约。实现体在壳体（`render_api.rs` / 现有 wid 引擎），
/// 插件只经 `seam::play` 下命令，不直接碰这里（D0）。
pub trait RenderSurface {
    fn backend(&self) -> RenderBackend;
    /// 画一帧到目标 FBO。未 install render context 时必须返回错误，
    /// 不能返回"画好了"——实战文四条红线之一。
    fn render_frame(&mut self, target: &FboTarget) -> Result<FrameTicket, RenderError>;
    fn report_swap(&self);
    fn resize(&mut self, w: i32, h: i32);
}

/// 一帧的回执。不是"mpv 自报 file-loaded"，而是宿主真的提交了一次绘制。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FrameTicket {
    pub width: i32,
    pub height: i32,
    /// 是否触发了像素回读（首帧验收用稀疏网格，不必每帧全帧回读）。
    pub pixels_read_back: bool,
}

/// 渲染面错误。区分「环境不具备」与「实跑失败」，与 `EngineError` 同构。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum RenderError {
    /// render context 尚未安装就 draw（红线①）。
    ContextNotInstalled,
    /// 宿主 GL/FBO 不可用。
    HostGlUnavailable(String),
    /// FBO 参数非法。
    InvalidTarget(String),
    /// mpv render API 返回负码。
    Api(i32),
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RenderError::ContextNotInstalled => write!(f, "render context 未安装，禁止 draw"),
            RenderError::HostGlUnavailable(s) => write!(f, "宿主 GL 不可用：{s}"),
            RenderError::InvalidTarget(s) => write!(f, "FBO 参数非法：{s}"),
            RenderError::Api(rc) => write!(f, "mpv render API 返回 {rc}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full_capability() -> RenderCapability {
        RenderCapability {
            client_api_version: (1 << 16) | 107,
            render_symbols_present: true,
            gl_context_available: true,
            vo_libmpv_accepted: true,
        }
    }

    #[test]
    fn full_capability_uses_render_api_as_primary() {
        let p = select_backend(full_capability(), RenderPolicy::PreferRenderApi);
        assert!(p.uses_render_api());
        assert_eq!(p.degrade, None);
        assert!(p.selected.needs_host_gl());
    }

    #[test]
    fn two_surfaces_never_shared_even_on_fallback() {
        // R8：两层分层、不共 surface 是硬约束，降级也不许违反。
        assert!(!RenderBackend::RenderApiFbo.shares_ui_surface());
        assert!(!RenderBackend::WidEmbedded.shares_ui_surface());
    }

    #[test]
    fn missing_gl_degrades_explicitly_not_silently() {
        let mut cap = full_capability();
        cap.gl_context_available = false;
        let p = select_backend(cap, RenderPolicy::PreferRenderApi);
        assert_eq!(p.selected, RenderBackend::WidEmbedded);
        assert_eq!(p.degrade, Some(RenderDegradeReason::NoGlContext));
        assert!(p.summary().contains("FBO 不可用"));
    }

    #[test]
    fn degrade_chain_reports_first_real_cause() {
        let mut cap = full_capability();
        cap.client_api_version = (1 << 16) | 100;
        cap.render_symbols_present = false;
        let p = select_backend(cap, RenderPolicy::PreferRenderApi);
        assert_eq!(p.degrade, Some(RenderDegradeReason::ClientApiTooOld));

        let mut cap2 = full_capability();
        cap2.render_symbols_present = false;
        let p2 = select_backend(cap2, RenderPolicy::PreferRenderApi);
        assert_eq!(p2.degrade, Some(RenderDegradeReason::RenderSymbolsMissing));
    }

    #[test]
    fn force_wid_is_reported_as_policy_not_as_probe_failure() {
        let p = select_backend(full_capability(), RenderPolicy::ForceWid);
        assert_eq!(p.selected, RenderBackend::WidEmbedded);
        assert_eq!(p.degrade, Some(RenderDegradeReason::ExplicitWidPolicy));
    }

    #[test]
    fn force_wid_does_not_lie_about_capability() {
        // 能力齐备但策略强制回退：capability 仍如实保留，不许把事实改写成"不可用"。
        let cap = full_capability();
        let p = select_backend(cap.clone(), RenderPolicy::ForceWid);
        assert_eq!(p.capability, cap);
        assert!(p.capability.gl_context_available);
    }

    #[test]
    fn vo_libmpv_unsupported_degrades() {
        let mut cap = full_capability();
        cap.vo_libmpv_accepted = false;
        let p = select_backend(cap, RenderPolicy::PreferRenderApi);
        assert_eq!(p.degrade, Some(RenderDegradeReason::VoLibmpvUnsupported));
    }

    #[test]
    fn fbo_target_rejects_invalid_geometry() {
        let good = FboTarget {
            fbo: 1,
            w: 1920,
            h: 1080,
            internal_format: 0,
            flip_y: true,
        };
        assert!(good.valid());
        for bad in [
            FboTarget { w: 0, ..good },
            FboTarget { h: -1, ..good },
            FboTarget { fbo: -1, ..good },
            FboTarget { w: 8000, ..good },
        ] {
            assert!(!bad.valid());
        }
    }

    #[test]
    fn default_policy_is_render_api_first() {
        assert_eq!(RenderPolicy::default(), RenderPolicy::PreferRenderApi);
    }
}
