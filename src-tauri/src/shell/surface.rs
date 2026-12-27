//! 透明洞验收：Surface 世代、几何、WebView alpha 与视频底层不透明度的客观门禁。
//!
//! 设计前提（与壳体架构一致）：
//! - 视频面是独立的 `VideoSurface`，由 GLArea（首选）或 X11 嵌入（降级）承载；
//! - WebView 是覆盖层，洞区域 alpha=0，控件区域 alpha=1；
//! - 洞下面是**不透明的视频层**，不是桌面；
//! - 逻辑矩形只用于布局，物理矩形用于原生 surface 和像素验收。
//!
//! 本模块不创建窗口，也不读屏幕；它只接收真实截图/FBO 回读的证据并给出
//! `Verified / Unavailable / Failed` 三态。无合成器时必须是 `Unavailable`，
//! 不能返回一个“看起来通过”的 bool。
use super::hole::{misalignment_px, to_physical, LogicalRect, PhysicalRect};
use super::pixels::{RgbaImage, ALPHA_OPAQUE_MIN, ALPHA_TRANSPARENT_MAX};
use super::surface_plan::ScanPlan;
use serde::Serialize;

/// 洞与视频面的最大允许错位（物理 px，与 S2-B 同口径）。
pub const SURFACE_MISALIGNMENT_MAX_PX: f64 = 4.0;
/// 单次验收最多保留的违规样本，避免坏图像把报告撑爆。
pub const MAX_VIOLATIONS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum SurfaceBackend {
    /// 首选：libmpv Render API 渲染到 GTK GLArea。
    GlArea,
    /// 降级：X11 `wid` / GtkSocket 嵌入。
    X11Embedded,
}

/// 一个原生视频面的身份与几何。
///
/// `epoch` 在窗口重建、surface 重建、播放会话重建时递增。迟到的旧矩形或旧
/// 播放请求必须被拒绝，不能靠“时间上刚好还没关”侥幸通过。
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct SurfaceSpec {
    pub id: u64,
    pub epoch: u64,
    pub logical: LogicalRect,
    pub scale: f64,
    pub backend: SurfaceBackend,
}

impl SurfaceSpec {
    /// 逻辑布局 → 原生物理矩形。四舍五入，避免截断造成 1px 桌面缝。
    pub fn physical(&self) -> PhysicalRect {
        to_physical(&self.logical, self.scale.max(0.01))
    }

    /// 播放请求是否属于当前 surface 世代。
    pub fn accepts_play_epoch(&self, play_epoch: u64) -> bool {
        self.epoch == play_epoch
    }
}

/// 宿主启动时探测到的透明合成能力。任何一项为 false 都不能宣称透明叠加可用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CompositorCapability {
    pub composited: bool,
    pub rgba_visual: bool,
    pub webkit_alpha: bool,
}

impl CompositorCapability {
    pub fn unsupported_reason(&self) -> Option<TransparencyUnavailable> {
        if !self.composited {
            return Some(TransparencyUnavailable::NoCompositor);
        }
        if !self.rgba_visual {
            return Some(TransparencyUnavailable::NoRgbaVisual);
        }
        if !self.webkit_alpha {
            return Some(TransparencyUnavailable::WebKitAlphaUnsupported);
        }
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum TransparencyUnavailable {
    NoCompositor,
    NoRgbaVisual,
    WebKitAlphaUnsupported,
}

impl TransparencyUnavailable {
    pub fn code(self) -> &'static str {
        match self {
            Self::NoCompositor => "E_SURFACE_TRANSPARENCY_UNAVAILABLE: no compositing manager",
            Self::NoRgbaVisual => "E_SURFACE_TRANSPARENCY_UNAVAILABLE: no RGBA visual",
            Self::WebKitAlphaUnsupported => {
                "E_SURFACE_TRANSPARENCY_UNAVAILABLE: WebKit alpha unsupported"
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum TransparencyViolation {
    EpochMismatch {
        surface_epoch: u64,
        play_epoch: u64,
    },
    Misaligned {
        misalignment_px: f64,
    },
    MissingOpaqueRegion,
    RectOutOfBounds {
        region: &'static str,
    },
    BadHoleSize,
    VideoGeometryMismatch {
        expected_w: u32,
        expected_h: u32,
        actual_w: u32,
        actual_h: u32,
    },
    HoleNotTransparent {
        x: u32,
        y: u32,
        alpha: u8,
    },
    UiNotOpaque {
        x: u32,
        y: u32,
        alpha: u8,
        region: usize,
    },
    VideoUnderlayTransparent {
        x: u32,
        y: u32,
        alpha: u8,
    },
    /// 洞外 WebView 仍然透出桌面。除洞以外，窗口必须由不透明内容覆盖。
    DesktopLeakOutsideHole {
        x: u32,
        y: u32,
        alpha: u8,
    },
    /// 实际覆盖率低于扫描计划给出的覆盖率：计划里说该扫的没扫。
    ScanCoverageShortfall {
        required: f64,
        actual: f64,
    },
    OpaqueRegionOverlapsHole {
        region: usize,
    },
}

/// 一次透明洞验收的全部证据。
///
/// - `webview` 是整窗截图（含 alpha），尺寸应与窗口物理尺寸一致；
/// - `video_underlay` 是洞大小（`actual.w × actual.h`）的视频面回读；
/// - `opaque_regions` 是必须完全不透明的控件区域（物理坐标，窗口本地）。
pub struct TransparencyEvidence<'a> {
    pub capability: CompositorCapability,
    pub spec: SurfaceSpec,
    pub actual: PhysicalRect,
    pub play_epoch: u64,
    pub webview: &'a RgbaImage,
    pub video_underlay: &'a RgbaImage,
    pub opaque_regions: &'a [PhysicalRect],
}

/// 扫描模式：决定「哪些像素必须被检查」，以及报告的漏检界。
///
/// 两种模式都不是「随便扫扫」：报告必须带出实际扫描像素数、覆盖率与漏检界，
/// 让「验了什么、没验什么」可审计。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
pub enum ScanMode {
    /// 默认：逐像素全窗扫描。最强（漏检界 1px），但说不清扫的是哪一圈。
    #[default]
    FullWindow,
    /// 环带全扫：洞内固定网格 + 洞周 `band_px` 宽环带逐像素 + 控件区逐像素。
    /// 洞内漏检界随洞尺寸变化，由 [`TransparencyReport::min_detectable_px`] 输出。
    Banded { band_px: i32 },
}

impl ScanMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::FullWindow => "full-window",
            Self::Banded { .. } => "banded",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TransparencyReport {
    pub surface_id: u64,
    pub surface_epoch: u64,
    pub backend: SurfaceBackend,
    pub misalignment_px: f64,
    pub scan_mode: ScanMode,
    /// 实际检查过的 WebView 像素数（去重后）。
    pub scanned_pixels: u64,
    /// 整窗像素数。
    pub total_pixels: u64,
    /// `scanned_pixels / total_pixels`。环带模式必然 < 1，必须如实报出。
    pub covered_fraction: f64,
    /// 洞内网格采样点数（全窗模式为 0）。
    pub grid_samples: u64,
    /// 本次验收的漏检界（px）：全窗模式恒为 1；环带模式取网格最大单元格边长。
    pub min_detectable_px: u32,
    pub hole_pixels: u64,
    pub outside_pixels: u64,
    /// 环带内逐像素扫描的像素数（不含洞外稀疏网格点）。
    pub band_pixels: u64,
    pub ui_pixels: u64,
    pub video_pixels: u64,
    pub max_hole_alpha: u8,
    pub min_outside_alpha: u8,
    pub min_ui_alpha: u8,
    pub min_video_alpha: u8,
}

impl TransparencyReport {
    /// 报告是否可以被当作「整窗逐像素已验证」引用。
    pub fn is_exhaustive(&self) -> bool {
        self.scan_mode == ScanMode::FullWindow
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum TransparencyVerdict {
    Verified(TransparencyReport),
    Unavailable(TransparencyUnavailable),
    Failed {
        violations: Vec<TransparencyViolation>,
    },
}

impl TransparencyVerdict {
    pub fn is_verified(&self) -> bool {
        matches!(self, Self::Verified(_))
    }

    pub fn code(&self) -> &'static str {
        match self {
            // 环带模式的「通过」必须与整窗逐像素区分，避免被当成同等级证据引用。
            Self::Verified(r) if r.is_exhaustive() => "OK_SURFACE_TRANSPARENCY",
            Self::Verified(_) => "OK_SURFACE_TRANSPARENCY_BANDED",
            Self::Unavailable(r) => r.code(),
            Self::Failed { .. } => "E_SURFACE_TRANSPARENCY_FAILED",
        }
    }
}

/// 覆盖掩码：精确统计「真正检查过哪些像素」，避免重复扫描把覆盖率算虚。
struct Coverage {
    w: u32,
    h: u32,
    bits: Vec<bool>,
    scanned: u64,
}

impl Coverage {
    fn new(w: u32, h: u32) -> Self {
        Self {
            w,
            h,
            bits: vec![false; w as usize * h as usize],
            scanned: 0,
        }
    }

    fn mark(&mut self, x: u32, y: u32) {
        if x >= self.w || y >= self.h {
            return;
        }
        let i = y as usize * self.w as usize + x as usize;
        if !self.bits[i] {
            self.bits[i] = true;
            self.scanned += 1;
        }
    }

    fn mark_rect(&mut self, r: PhysicalRect) {
        let x0 = r.x.max(0).min(self.w as i32);
        let y0 = r.y.max(0).min(self.h as i32);
        let x1 = (r.x + r.w.max(0)).max(0).min(self.w as i32);
        let y1 = (r.y + r.h.max(0)).max(0).min(self.h as i32);
        for y in y0..y1 {
            for x in x0..x1 {
                self.mark(x as u32, y as u32);
            }
        }
    }

    fn total(&self) -> u64 {
        self.w as u64 * self.h as u64
    }
}

/// 透明洞验收主入口（默认全窗逐像素，与历史行为完全一致）。
pub fn verify_transparency(e: &TransparencyEvidence<'_>) -> TransparencyVerdict {
    verify_transparency_with(e, ScanMode::FullWindow)
}

/// 带扫描模式的验收。`Banded` 走 [`ScanPlan`]：洞周环带逐像素、洞内固定网格、
/// 控件区逐像素，并把覆盖率与漏检界写进报告（不谎称整窗已验证）。
pub fn verify_transparency_with(
    e: &TransparencyEvidence<'_>,
    mode: ScanMode,
) -> TransparencyVerdict {
    if let Some(reason) = e.capability.unsupported_reason() {
        return TransparencyVerdict::Unavailable(reason);
    }

    let requested = e.spec.physical();
    let misalign = misalignment_px(&requested, &e.actual);
    let mut v = Vec::new();

    if !e.spec.accepts_play_epoch(e.play_epoch) {
        v.push(TransparencyViolation::EpochMismatch {
            surface_epoch: e.spec.epoch,
            play_epoch: e.play_epoch,
        });
    }
    if misalign > SURFACE_MISALIGNMENT_MAX_PX {
        v.push(TransparencyViolation::Misaligned {
            misalignment_px: misalign,
        });
    }
    if requested.w <= 0 || requested.h <= 0 || e.actual.w <= 0 || e.actual.h <= 0 {
        v.push(TransparencyViolation::BadHoleSize);
    }
    if e.opaque_regions.is_empty() {
        v.push(TransparencyViolation::MissingOpaqueRegion);
    }

    let (win_w, win_h) = (e.webview.width(), e.webview.height());
    let window_rect = PhysicalRect {
        x: 0,
        y: 0,
        w: win_w as i32,
        h: win_h as i32,
    };
    let plan = match mode {
        ScanMode::FullWindow => None,
        ScanMode::Banded { band_px } => Some(ScanPlan::with_band(window_rect, e.actual, band_px)),
    };

    let mut report = TransparencyReport {
        surface_id: e.spec.id,
        surface_epoch: e.spec.epoch,
        backend: e.spec.backend,
        misalignment_px: misalign,
        scan_mode: mode,
        scanned_pixels: 0,
        total_pixels: win_w as u64 * win_h as u64,
        covered_fraction: 0.0,
        grid_samples: 0,
        // 全窗模式逐像素，漏检界就是 1px；环带模式稍后由 ScanPlan 覆盖为实测值。
        min_detectable_px: 1,
        hole_pixels: 0,
        outside_pixels: 0,
        band_pixels: 0,
        ui_pixels: 0,
        video_pixels: 0,
        max_hole_alpha: 0,
        min_outside_alpha: u8::MAX,
        min_ui_alpha: u8::MAX,
        min_video_alpha: u8::MAX,
    };

    // 视频底层必须与洞同尺寸，且整块不透明；否则透明洞会直接透出桌面。
    if e.video_underlay.width() != e.actual.w.max(0) as u32
        || e.video_underlay.height() != e.actual.h.max(0) as u32
    {
        v.push(TransparencyViolation::VideoGeometryMismatch {
            expected_w: e.actual.w.max(0) as u32,
            expected_h: e.actual.h.max(0) as u32,
            actual_w: e.video_underlay.width(),
            actual_h: e.video_underlay.height(),
        });
    } else if let Some(p) = plan.as_ref() {
        // 环带模式：底层不透明由构造保证（`glClearColor(0,0,0,1)` 一类），
        // 四角 + 洞内网格抽查即可；一旦抽查发现透明即判失败，不放宽。
        scan_video_underlay_sampled(e.video_underlay, e.actual, p, &mut report, &mut v);
    } else {
        scan_video_underlay(e.video_underlay, &mut report, &mut v);
    }

    let mut cov = plan.as_ref().map(|_| Coverage::new(win_w, win_h));

    // WebView 洞区域必须透明。扫描 actual 而不是 requested：错位已在上面判定，
    // 这里验的是“视频实际占据的区域上方确实没有不透明 WebView”。
    if !rect_inside(e.webview, e.actual) {
        v.push(TransparencyViolation::RectOutOfBounds {
            region: "webview/hole",
        });
    } else if let Some(p) = plan.as_ref() {
        let pts = p.grid_points();
        report.grid_samples = pts.len() as u64;
        report.min_detectable_px = report.min_detectable_px.max(p.min_detectable_px);
        for (x, y) in pts {
            if let Some(c) = cov.as_mut() {
                if x >= 0 && y >= 0 {
                    c.mark(x as u32, y as u32);
                }
            }
            scan_hole_point(e.webview, x, y, &mut report, &mut v);
        }
    } else {
        scan_hole_alpha(e.webview, e.actual, &mut report, &mut v);
    }

    // 洞外不允许再透出桌面。全窗模式扫整窗；环带模式两层：
    // ① 洞周环带逐像素（跨子系统一致性只能靠观测证明的那一圈，不许稀疏）；
    // ② 环带之外的整窗用**固定步长稀疏网格**兜一遍大块漏光，并把步长写进漏检界。
    match plan.as_ref() {
        None => scan_outside_alpha(e.webview, e.actual, &mut report, &mut v),
        Some(p) => {
            for band in p.bands {
                if let Some(c) = cov.as_mut() {
                    c.mark_rect(band);
                }
                let before = report.outside_pixels;
                scan_band_alpha(e.webview, band, &mut report, &mut v);
                report.band_pixels += report.outside_pixels - before;
            }

            // 整窗固定网格：步长与洞内网格同口径，缺陷检出界随报告输出。
            let coarse = super::surface_plan::min_detectable_px(window_rect, p.grid);
            report.min_detectable_px = report.min_detectable_px.max(coarse);
            for (x, y) in super::surface_plan::grid_sample_positions(window_rect, p.grid) {
                // 洞内采样点由洞内网格负责（口径不同，不在这里重复计）。
                if super::surface_plan::contains(e.actual, x, y) {
                    continue;
                }
                if x < 0 || y < 0 {
                    continue;
                }
                if let Some(c) = cov.as_mut() {
                    c.mark(x as u32, y as u32);
                }
                scan_outside_point(e.webview, x as u32, y as u32, &mut report, &mut v);
            }
        }
    }

    // 控件区域必须不透明，且不能与洞相交（相交意味着控件会把视频盖住）。
    for (idx, region) in e.opaque_regions.iter().enumerate() {
        if overlaps(*region, e.actual) {
            v.push(TransparencyViolation::OpaqueRegionOverlapsHole { region: idx });
            continue;
        }
        if !rect_inside(e.webview, *region) {
            v.push(TransparencyViolation::RectOutOfBounds {
                region: "webview/controls",
            });
            continue;
        }
        if let Some(c) = cov.as_mut() {
            c.mark_rect(*region);
        }
        scan_ui_alpha(e.webview, *region, idx, &mut report, &mut v);
    }

    // 没有扫到控件像素时，不能把“未验证”当成“通过”。
    if report.ui_pixels == 0 {
        v.push(TransparencyViolation::MissingOpaqueRegion);
    }

    match cov {
        Some(c) => {
            report.scanned_pixels = c.scanned;
            report.total_pixels = c.total();
            report.covered_fraction = if report.total_pixels > 0 {
                c.scanned as f64 / report.total_pixels as f64
            } else {
                0.0
            };
            // 红线：实际覆盖率低于计划覆盖率必须判失败 —— 未验证 ≠ 通过。
            if let Some(p) = plan.as_ref() {
                if report.covered_fraction + 1e-9 < p.coverage {
                    v.push(TransparencyViolation::ScanCoverageShortfall {
                        required: p.coverage,
                        actual: report.covered_fraction,
                    });
                }
            }
        }
        None => {
            report.scanned_pixels = report.total_pixels;
            report.covered_fraction = 1.0;
        }
    }

    if v.is_empty() {
        TransparencyVerdict::Verified(report)
    } else {
        v.truncate(MAX_VIOLATIONS);
        TransparencyVerdict::Failed { violations: v }
    }
}

fn scan_video_underlay(
    img: &RgbaImage,
    report: &mut TransparencyReport,
    v: &mut Vec<TransparencyViolation>,
) {
    for y in 0..img.height() {
        for x in 0..img.width() {
            let alpha = img.alpha(x, y).unwrap_or(0);
            report.video_pixels += 1;
            report.min_video_alpha = report.min_video_alpha.min(alpha);
            if alpha < ALPHA_OPAQUE_MIN {
                v.push(TransparencyViolation::VideoUnderlayTransparent { x, y, alpha });
                if v.len() >= MAX_VIOLATIONS {
                    return;
                }
            }
        }
    }
}

fn sample_underlay(
    img: &RgbaImage,
    x: u32,
    y: u32,
    report: &mut TransparencyReport,
    v: &mut Vec<TransparencyViolation>,
) {
    let alpha = img.alpha(x, y).unwrap_or(0);
    report.video_pixels += 1;
    report.min_video_alpha = report.min_video_alpha.min(alpha);
    if alpha < ALPHA_OPAQUE_MIN {
        v.push(TransparencyViolation::VideoUnderlayTransparent { x, y, alpha });
    }
}

/// 环带模式的视频底层抽查：四角 + 洞内固定网格（构造保证 + 抽查，不做无意义全扫）。
fn scan_video_underlay_sampled(
    img: &RgbaImage,
    actual: PhysicalRect,
    plan: &ScanPlan,
    report: &mut TransparencyReport,
    v: &mut Vec<TransparencyViolation>,
) {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return;
    }
    for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
        sample_underlay(img, x, y, report, v);
    }
    for (gx, gy) in plan.grid_points() {
        let (lx, ly) = (gx - actual.x, gy - actual.y);
        if lx < 0 || ly < 0 {
            continue;
        }
        let (lx, ly) = (lx as u32, ly as u32);
        if lx < w && ly < h {
            sample_underlay(img, lx, ly, report, v);
        }
    }
}

fn scan_hole_point(
    img: &RgbaImage,
    x: i32,
    y: i32,
    report: &mut TransparencyReport,
    v: &mut Vec<TransparencyViolation>,
) {
    if x < 0 || y < 0 {
        return;
    }
    let (x, y) = (x as u32, y as u32);
    let alpha = img.alpha(x, y).unwrap_or(255);
    report.hole_pixels += 1;
    report.max_hole_alpha = report.max_hole_alpha.max(alpha);
    if alpha > ALPHA_TRANSPARENT_MAX {
        v.push(TransparencyViolation::HoleNotTransparent { x, y, alpha });
    }
}

/// 环带内的像素：band 已由 [`ScanPlan`] clip 到窗口内，且与洞不重叠。
fn scan_band_alpha(
    img: &RgbaImage,
    band: PhysicalRect,
    report: &mut TransparencyReport,
    v: &mut Vec<TransparencyViolation>,
) {
    let x0 = band.x.max(0) as u32;
    let y0 = band.y.max(0) as u32;
    let x1 = (band.x + band.w.max(0)).max(0) as u32;
    let y1 = (band.y + band.h.max(0)).max(0) as u32;
    for y in y0..y1 {
        for x in x0..x1 {
            let alpha = img.alpha(x, y).unwrap_or(255);
            report.outside_pixels += 1;
            report.min_outside_alpha = report.min_outside_alpha.min(alpha);
            if alpha < ALPHA_OPAQUE_MIN {
                v.push(TransparencyViolation::DesktopLeakOutsideHole { x, y, alpha });
                if v.len() >= MAX_VIOLATIONS {
                    return;
                }
            }
        }
    }
}

/// 洞外稀疏网格上的单个点：必须不透明（漏检界由调用方写进报告）。
fn scan_outside_point(
    img: &RgbaImage,
    x: u32,
    y: u32,
    report: &mut TransparencyReport,
    v: &mut Vec<TransparencyViolation>,
) {
    let alpha = img.alpha(x, y).unwrap_or(255);
    report.outside_pixels += 1;
    report.min_outside_alpha = report.min_outside_alpha.min(alpha);
    if alpha < ALPHA_OPAQUE_MIN {
        v.push(TransparencyViolation::DesktopLeakOutsideHole { x, y, alpha });
    }
}

fn scan_hole_alpha(
    img: &RgbaImage,
    rect: PhysicalRect,
    report: &mut TransparencyReport,
    v: &mut Vec<TransparencyViolation>,
) {
    let x0 = rect.x.max(0) as u32;
    let y0 = rect.y.max(0) as u32;
    let x1 = (rect.x + rect.w).max(0) as u32;
    let y1 = (rect.y + rect.h).max(0) as u32;
    for y in y0..y1 {
        for x in x0..x1 {
            let alpha = img.alpha(x, y).unwrap_or(255);
            report.hole_pixels += 1;
            report.max_hole_alpha = report.max_hole_alpha.max(alpha);
            if alpha > ALPHA_TRANSPARENT_MAX {
                v.push(TransparencyViolation::HoleNotTransparent { x, y, alpha });
                if v.len() >= MAX_VIOLATIONS {
                    return;
                }
            }
        }
    }
}

fn scan_ui_alpha(
    img: &RgbaImage,
    rect: PhysicalRect,
    region: usize,
    report: &mut TransparencyReport,
    v: &mut Vec<TransparencyViolation>,
) {
    let x0 = rect.x.max(0) as u32;
    let y0 = rect.y.max(0) as u32;
    let x1 = (rect.x + rect.w).max(0) as u32;
    let y1 = (rect.y + rect.h).max(0) as u32;
    for y in y0..y1 {
        for x in x0..x1 {
            let alpha = img.alpha(x, y).unwrap_or(255);
            report.ui_pixels += 1;
            report.min_ui_alpha = report.min_ui_alpha.min(alpha);
            if alpha < ALPHA_OPAQUE_MIN {
                v.push(TransparencyViolation::UiNotOpaque {
                    x,
                    y,
                    alpha,
                    region,
                });
                if v.len() >= MAX_VIOLATIONS {
                    return;
                }
            }
        }
    }
}

fn scan_outside_alpha(
    img: &RgbaImage,
    hole: PhysicalRect,
    report: &mut TransparencyReport,
    v: &mut Vec<TransparencyViolation>,
) {
    for y in 0..img.height() {
        for x in 0..img.width() {
            if point_in_rect(x, y, hole) {
                continue;
            }
            let alpha = img.alpha(x, y).unwrap_or(255);
            report.outside_pixels += 1;
            report.min_outside_alpha = report.min_outside_alpha.min(alpha);
            if alpha < ALPHA_OPAQUE_MIN {
                v.push(TransparencyViolation::DesktopLeakOutsideHole { x, y, alpha });
                if v.len() >= MAX_VIOLATIONS {
                    return;
                }
            }
        }
    }
}

fn point_in_rect(x: u32, y: u32, r: PhysicalRect) -> bool {
    x >= r.x.max(0) as u32
        && y >= r.y.max(0) as u32
        && x < (r.x + r.w).max(0) as u32
        && y < (r.y + r.h).max(0) as u32
}

fn rect_inside(img: &RgbaImage, r: PhysicalRect) -> bool {
    r.x >= 0
        && r.y >= 0
        && r.w > 0
        && r.h > 0
        && (r.x as i64 + r.w as i64) <= img.width() as i64
        && (r.y as i64 + r.h as i64) <= img.height() as i64
}

fn overlaps(a: PhysicalRect, b: PhysicalRect) -> bool {
    a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> SurfaceSpec {
        SurfaceSpec {
            id: 7,
            epoch: 3,
            logical: LogicalRect {
                x: 20.0,
                y: 20.0,
                w: 320.0,
                h: 180.0,
            },
            scale: 2.0,
            backend: SurfaceBackend::GlArea,
        }
    }

    #[test]
    fn epoch_only_matches_same_generation() {
        let s = spec();
        assert!(s.accepts_play_epoch(3));
        assert!(!s.accepts_play_epoch(2));
    }

    #[test]
    fn physical_uses_scale_not_css_size() {
        assert_eq!(
            spec().physical(),
            PhysicalRect {
                x: 40,
                y: 40,
                w: 640,
                h: 360
            }
        );
    }
}
