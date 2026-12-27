//! 透明洞验收门禁（纯像素证据，不需要真实桌面）。
//!
//! 这些用例不是“窗口能打开”就通过：它们要求洞区 WebView 真透明、控件真不透明、
//! 视频底层真覆盖、几何真对齐、surface epoch 真匹配、无合成器时诚实降级。
use fluxhub::shell::hole::{LogicalRect, PhysicalRect};
use fluxhub::shell::pixels::RgbaImage;
use fluxhub::shell::surface::{
    verify_transparency, CompositorCapability, SurfaceBackend, SurfaceSpec, TransparencyEvidence,
    TransparencyUnavailable, TransparencyVerdict, TransparencyViolation,
};

const W: u32 = 1280;
const H: u32 = 720;
const HOLE: PhysicalRect = PhysicalRect {
    x: 40,
    y: 40,
    w: 640,
    h: 360,
};
const CONTROLS: PhysicalRect = PhysicalRect {
    x: 720,
    y: 40,
    w: 500,
    h: 120,
};

fn capability() -> CompositorCapability {
    CompositorCapability {
        composited: true,
        rgba_visual: true,
        webkit_alpha: true,
    }
}

fn spec() -> SurfaceSpec {
    SurfaceSpec {
        id: 11,
        epoch: 4,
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

fn paint(img: &mut RgbaImage, rect: PhysicalRect, rgba: [u8; 4]) {
    for y in rect.y..rect.y + rect.h {
        for x in rect.x..rect.x + rect.w {
            assert!(
                img.set_pixel(x as u32, y as u32, rgba),
                "paint outside image at {x},{y}"
            );
        }
    }
}

/// 模拟真实 WebView：整窗不透明，只有洞区域被抠成 alpha=0。
fn webview() -> RgbaImage {
    let mut img = RgbaImage::filled(W, H, [22, 28, 40, 255]).unwrap();
    clear(&mut img, HOLE);
    img
}

fn clear(img: &mut RgbaImage, rect: PhysicalRect) {
    for y in rect.y..rect.y + rect.h {
        for x in rect.x..rect.x + rect.w {
            assert!(
                img.set_pixel(x as u32, y as u32, [0, 0, 0, 0]),
                "clear outside image"
            );
        }
    }
}

fn video() -> RgbaImage {
    let mut img = RgbaImage::filled(HOLE.w as u32, HOLE.h as u32, [8, 8, 8, 255]).unwrap();
    // 一小块亮色，证明底层是真实视频面而不是空的 alpha 容器。
    paint(
        &mut img,
        PhysicalRect {
            x: 16,
            y: 16,
            w: 64,
            h: 36,
        },
        [220, 40, 40, 255],
    );
    img
}

fn evidence<'a>(
    webview: &'a RgbaImage,
    video: &'a RgbaImage,
    controls: &'a [PhysicalRect],
) -> TransparencyEvidence<'a> {
    TransparencyEvidence {
        capability: capability(),
        spec: spec(),
        actual: HOLE,
        play_epoch: 4,
        webview,
        video_underlay: video,
        opaque_regions: controls,
    }
}

#[test]
fn transparent_hole_verifies_with_opaque_video_underlay() {
    let (wv, vd) = (webview(), video());
    let verdict = verify_transparency(&evidence(&wv, &vd, &[CONTROLS]));
    let TransparencyVerdict::Verified(report) = verdict else {
        panic!("expected verified, got {verdict:?}");
    };
    assert_eq!(report.hole_pixels, HOLE.w as u64 * HOLE.h as u64);
    assert_eq!(report.max_hole_alpha, 0);
    assert_eq!(report.min_ui_alpha, 255);
    assert_eq!(report.min_video_alpha, 255);
    assert_eq!(report.min_outside_alpha, 255);
    assert_eq!(
        report.outside_pixels,
        W as u64 * H as u64 - HOLE.w as u64 * HOLE.h as u64
    );
    assert_eq!(report.misalignment_px, 0.0);
    assert_eq!(report.surface_epoch, 4);
}

#[test]
fn no_compositor_is_unavailable_not_verified() {
    let (wv, vd) = (webview(), video());
    let mut e = evidence(&wv, &vd, &[CONTROLS]);
    e.capability.composited = false;
    let verdict = verify_transparency(&e);
    assert!(matches!(
        verdict,
        TransparencyVerdict::Unavailable(TransparencyUnavailable::NoCompositor)
    ));
    assert!(!verdict.is_verified());
    assert!(verdict
        .code()
        .starts_with("E_SURFACE_TRANSPARENCY_UNAVAILABLE"));
}

#[test]
fn missing_rgba_visual_is_unavailable() {
    let (wv, vd) = (webview(), video());
    let mut e = evidence(&wv, &vd, &[CONTROLS]);
    e.capability.rgba_visual = false;
    assert!(matches!(
        verify_transparency(&e),
        TransparencyVerdict::Unavailable(TransparencyUnavailable::NoRgbaVisual)
    ));
}

#[test]
fn opaque_webview_inside_hole_fails() {
    let (mut wv, vd) = (webview(), video());
    paint(
        &mut wv,
        PhysicalRect {
            x: 100,
            y: 100,
            w: 2,
            h: 2,
        },
        [0, 0, 0, 255],
    );
    let verdict = verify_transparency(&evidence(&wv, &vd, &[CONTROLS]));
    let TransparencyVerdict::Failed { violations } = verdict else {
        panic!("expected failure, got {verdict:?}");
    };
    assert!(violations
        .iter()
        .any(|v| matches!(v, TransparencyViolation::HoleNotTransparent { .. })));
}

#[test]
fn transparent_webview_outside_hole_leaks_desktop() {
    let (mut wv, vd) = (webview(), video());
    wv.set_pixel(1000, 600, [0, 0, 0, 0]);
    let verdict = verify_transparency(&evidence(&wv, &vd, &[CONTROLS]));
    let TransparencyVerdict::Failed { violations } = verdict else {
        panic!("expected failure, got {verdict:?}");
    };
    assert!(violations
        .iter()
        .any(|v| matches!(v, TransparencyViolation::DesktopLeakOutsideHole { .. })));
}

#[test]
fn transparent_control_region_fails() {
    let (mut wv, vd) = (webview(), video());
    wv.set_pixel(800, 80, [0, 0, 0, 0]);
    let verdict = verify_transparency(&evidence(&wv, &vd, &[CONTROLS]));
    let TransparencyVerdict::Failed { violations } = verdict else {
        panic!("expected failure, got {verdict:?}");
    };
    assert!(violations
        .iter()
        .any(|v| matches!(v, TransparencyViolation::UiNotOpaque { .. })));
}

#[test]
fn transparent_video_underlay_would_show_desktop() {
    let (wv, mut vd) = (webview(), video());
    vd.set_pixel(10, 10, [0, 0, 0, 0]);
    let verdict = verify_transparency(&evidence(&wv, &vd, &[CONTROLS]));
    let TransparencyVerdict::Failed { violations } = verdict else {
        panic!("expected failure, got {verdict:?}");
    };
    assert!(violations
        .iter()
        .any(|v| matches!(v, TransparencyViolation::VideoUnderlayTransparent { .. })));
}

#[test]
fn misalignment_over_four_pixels_fails() {
    let (wv, vd) = (webview(), video());
    let mut e = evidence(&wv, &vd, &[CONTROLS]);
    e.actual = PhysicalRect {
        x: 45,
        y: 40,
        w: HOLE.w,
        h: HOLE.h,
    };
    let verdict = verify_transparency(&e);
    let TransparencyVerdict::Failed { violations } = verdict else {
        panic!("expected failure, got {verdict:?}");
    };
    assert!(violations.iter().any(|v| matches!(
        v,
        TransparencyViolation::Misaligned { misalignment_px } if *misalignment_px > 4.0
    )));
}

#[test]
fn stale_play_epoch_fails_even_if_pixels_are_perfect() {
    let (wv, vd) = (webview(), video());
    let mut e = evidence(&wv, &vd, &[CONTROLS]);
    e.play_epoch = 3;
    let verdict = verify_transparency(&e);
    let TransparencyVerdict::Failed { violations } = verdict else {
        panic!("expected failure, got {verdict:?}");
    };
    assert!(violations.iter().any(|v| matches!(
        v,
        TransparencyViolation::EpochMismatch {
            surface_epoch: 4,
            play_epoch: 3
        }
    )));
}

#[test]
fn controls_outside_window_fail() {
    let (wv, vd) = (webview(), video());
    let outside = PhysicalRect {
        x: 1200,
        y: 40,
        w: 200,
        h: 80,
    };
    let verdict = verify_transparency(&evidence(&wv, &vd, &[outside]));
    let TransparencyVerdict::Failed { violations } = verdict else {
        panic!("expected failure, got {verdict:?}");
    };
    assert!(violations
        .iter()
        .any(|v| matches!(v, TransparencyViolation::RectOutOfBounds { .. })));
}

#[test]
fn video_geometry_must_match_hole() {
    let (wv, _) = (webview(), video());
    let wrong = RgbaImage::filled(320, 180, [0, 0, 0, 255]).unwrap();
    let verdict = verify_transparency(&evidence(&wv, &wrong, &[CONTROLS]));
    let TransparencyVerdict::Failed { violations } = verdict else {
        panic!("expected failure, got {verdict:?}");
    };
    assert!(violations
        .iter()
        .any(|v| matches!(v, TransparencyViolation::VideoGeometryMismatch { .. })));
}

#[test]
fn control_region_overlapping_hole_fails() {
    let (wv, vd) = (webview(), video());
    let overlap = PhysicalRect {
        x: 100,
        y: 100,
        w: 120,
        h: 80,
    };
    let verdict = verify_transparency(&evidence(&wv, &vd, &[overlap]));
    let TransparencyVerdict::Failed { violations } = verdict else {
        panic!("expected failure, got {verdict:?}");
    };
    assert!(violations
        .iter()
        .any(|v| matches!(v, TransparencyViolation::OpaqueRegionOverlapsHole { .. })));
}

#[test]
fn empty_control_set_cannot_pass() {
    let (wv, vd) = (webview(), video());
    let verdict = verify_transparency(&evidence(&wv, &vd, &[]));
    let TransparencyVerdict::Failed { violations } = verdict else {
        panic!("expected failure, got {verdict:?}");
    };
    assert!(violations
        .iter()
        .any(|v| matches!(v, TransparencyViolation::MissingOpaqueRegion)));
}

#[test]
fn alpha_one_is_tolerated_at_hole_edge() {
    let (mut wv, vd) = (webview(), video());
    wv.set_pixel(HOLE.x as u32, HOLE.y as u32, [0, 0, 0, 1]);
    assert!(verify_transparency(&evidence(&wv, &vd, &[CONTROLS])).is_verified());
}

#[test]
fn hidpi_uses_physical_not_css_geometry() {
    // 同一个 320×180 逻辑洞，@2x 必须是 640×360 物理洞；如果拿 CSS 尺寸验像素，
    // 只会扫到洞的左上四分之一，必须被门禁识破。
    let (wv, vd) = (webview(), video());
    let mut e = evidence(&wv, &vd, &[CONTROLS]);
    e.actual = PhysicalRect {
        x: 40,
        y: 40,
        w: 320,
        h: 180,
    };
    let verdict = verify_transparency(&e);
    let TransparencyVerdict::Failed { violations } = verdict else {
        panic!("expected failure, got {verdict:?}");
    };
    assert!(violations
        .iter()
        .any(|v| matches!(v, TransparencyViolation::Misaligned { .. })));
}
