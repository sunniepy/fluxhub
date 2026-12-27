//! 首帧门禁：后端无关的验收用例。
//!
//! 口径与 Render API / X11 两条路径一致：必须等新文件就绪、必须来自当前 epoch、
//! 必须读到真实非黑像素，并且不能超过预算。旧帧、黑帧、迟到样本都必须被拒绝。
use fluxhub::shell::pixels::{PixelStats, RgbaImage};
use fluxhub::shell::s2d::{FirstFrameGate, FramePoll};
use std::time::{Duration, Instant};

fn stats(non_black: f64) -> PixelStats {
    PixelStats {
        samples: 100,
        non_black_ratio: non_black,
        white_ratio: 0.0,
        mean_luma: 0.2,
    }
}

fn gate() -> (FirstFrameGate, Instant) {
    let base = Instant::now();
    let mut g = FirstFrameGate::new(Duration::from_secs(2));
    g.begin(7, base);
    (g, base)
}

#[test]
fn non_black_after_ready_is_accepted() {
    let (mut g, base) = gate();
    assert!(g.mark_ready(7));
    let p = g.observe(7, base + Duration::from_millis(180), stats(0.35));
    let FramePoll::Accepted { elapsed_ms, stats } = p else {
        panic!("expected accepted, got {p:?}");
    };
    assert_eq!(elapsed_ms, 180);
    assert!(stats.has_picture());
    assert!(!g.is_waiting(), "首帧接受后应退出等待");
}

#[test]
fn non_black_before_file_loaded_is_old_frame() {
    let (mut g, base) = gate();
    let p = g.observe(7, base + Duration::from_millis(2), stats(0.9));
    assert!(matches!(p, FramePoll::NotReady { elapsed_ms: 2 }));
    assert!(g.is_waiting(), "旧画面不能结束等待");
}

#[test]
fn stale_epoch_is_rejected_without_consuming_gate() {
    let (mut g, base) = gate();
    g.mark_ready(7);
    let p = g.observe(6, base + Duration::from_millis(30), stats(0.9));
    assert!(matches!(
        p,
        FramePoll::StaleEpoch {
            expected: 7,
            got: 6
        }
    ));
    assert!(g.is_waiting(), "迟到样本不能让新加载退出等待");
}

#[test]
fn old_epoch_ready_event_does_not_mark_new_load_ready() {
    let (mut g, base) = gate();
    assert!(!g.mark_ready(6));
    assert!(!g.is_ready());
    let p = g.observe(7, base + Duration::from_millis(20), stats(0.9));
    assert!(matches!(p, FramePoll::NotReady { .. }));
}

#[test]
fn black_frame_is_not_first_frame() {
    let (mut g, base) = gate();
    g.mark_ready(7);
    let p = g.observe(7, base + Duration::from_millis(40), stats(0.0));
    assert!(matches!(p, FramePoll::Black { .. }));
    let p = g.observe(7, base + Duration::from_millis(80), stats(0.4));
    assert!(p.accepted(), "黑帧之后出现真实画面必须继续接受");
}

#[test]
fn timeout_is_explicit_and_not_a_fake_success() {
    let base = Instant::now();
    let mut g = FirstFrameGate::new(Duration::from_millis(250));
    g.begin(3, base);
    g.mark_ready(3);
    let p = g.observe(3, base + Duration::from_millis(251), stats(0.0));
    assert!(matches!(p, FramePoll::TimedOut { waited_ms: 251, .. }));
    assert!(!g.is_waiting());
}

#[test]
fn abort_invalidates_late_frames() {
    let (mut g, base) = gate();
    g.abort();
    let p = g.observe(7, base + Duration::from_millis(100), stats(0.9));
    assert!(matches!(p, FramePoll::Inactive));
}

#[test]
fn switching_starts_a_fresh_epoch() {
    let base = Instant::now();
    let mut g = FirstFrameGate::new(Duration::from_secs(2));
    g.begin(1, base);
    g.mark_ready(1);
    assert!(g
        .observe(1, base + Duration::from_millis(100), stats(0.5))
        .accepted());

    g.begin(2, base + Duration::from_millis(200));
    assert!(g.is_waiting());
    assert!(!g.is_ready());
    assert!(!g.mark_ready(1));
    assert!(g.mark_ready(2));
    let p = g.observe(2, base + Duration::from_millis(360), stats(0.5));
    assert!(matches!(
        p,
        FramePoll::Accepted {
            elapsed_ms: 160,
            ..
        }
    ));
}

#[test]
fn render_api_fbo_pixels_use_same_picture_rule() {
    // 模拟 glReadPixels 的 RGBA 结果：一半黑、一半真实内容。
    let mut img = RgbaImage::filled(64, 36, [0, 0, 0, 255]).unwrap();
    for y in 0..18 {
        for x in 0..64 {
            img.set_pixel(x, y, [180, 120, 40, 255]);
        }
    }
    let s = img.stats();
    assert!(s.has_picture());
    assert!((s.non_black_ratio - 0.5).abs() < 1e-9, "got {s:?}");

    let base = Instant::now();
    let mut g = FirstFrameGate::new(Duration::from_secs(2));
    g.begin(9, base);
    g.mark_ready(9);
    assert!(g
        .observe(9, base + Duration::from_millis(220), s)
        .accepted());
}

#[test]
fn transparent_rgba_is_not_picture() {
    let img = RgbaImage::filled(32, 18, [255, 255, 255, 0]).unwrap();
    let s = img.stats();
    assert!(!s.has_picture(), "透明像素不能算首帧: {s:?}");
}

#[test]
fn sparse_grid_still_sees_real_frame() {
    // 64×36 画布，中央 x∈[4,60)、y∈[4,32) 有画面，四边留黑。
    let mut img = RgbaImage::filled(64, 36, [0, 0, 0, 255]).unwrap();
    for y in 4..32 {
        for x in 4..60 {
            img.set_pixel(x, y, [90, 140, 200, 255]);
        }
    }
    let s = img.stats_sparse(16, 9);
    assert_eq!(s.samples, 16 * 9);
    // 格心采样：x = 2,6,…,62（共 16 列，落在内容内的是 6..58 共 14 列）；
    // y = 2,6,…,34（共 9 行，落在内容内的是 6..30 共 7 行）。
    let expected = (14.0 * 7.0) / (16.0 * 9.0);
    assert!((s.non_black_ratio - expected).abs() < 1e-9, "got {s:?}");
    assert!(s.has_picture());
}

#[test]
fn sparse_grid_does_not_mistake_border_for_picture() {
    // 纯黑画面只在最外圈描白边，模拟 FBO / 截图常见的 1px 裁切边。
    let mut img = RgbaImage::filled(64, 36, [0, 0, 0, 255]).unwrap();
    for x in 0..64 {
        img.set_pixel(x, 0, [255, 255, 255, 255]);
        img.set_pixel(x, 35, [255, 255, 255, 255]);
    }
    for y in 0..36 {
        img.set_pixel(0, y, [255, 255, 255, 255]);
        img.set_pixel(63, y, [255, 255, 255, 255]);
    }
    let s = img.stats_sparse(16, 9);
    assert!(
        !s.has_picture(),
        "边框不能伪造成首帧，否则黑帧会被 1px 白边骗过: {s:?}"
    );

    // 同一帧走首帧门禁也必须判成 Black，不能 Accepted。
    let base = Instant::now();
    let mut g = FirstFrameGate::new(Duration::from_secs(2));
    g.begin(11, base);
    g.mark_ready(11);
    let p = g.observe(11, base + Duration::from_millis(150), s);
    assert!(matches!(p, FramePoll::Black { .. }), "got {p:?}");
    assert!(g.is_waiting(), "黑帧之后仍要继续等真实画面");
}
