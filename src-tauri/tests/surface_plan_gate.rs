//! 环带全扫门禁（WBS #8）：`ScanPlan` 几何、采样确定性、覆盖率审计、视频底层构造保证。
//!
//! 验收句：
//! - 四条带互不重叠，且四角只归上下带（面积精确等于 `2B(w+h)+4B²`）；
//! - 洞贴边/出界时 clip 合法，不产生负尺寸、不 panic；
//! - `B=4` 能盖住 `|Δx|+|Δy| ≤ 4` 的最坏位移并集；
//! - 洞内 64×36 网格确定性，且**漏检界随洞尺寸变化**（必须输出实测值，不许一律写 20）；
//! - 覆盖率可审计（= 四带面积 / 窗口面积），不是"大概扫了"；
//! - 视频底层由构造保证整块不透明（四角抽查即可），不靠全扫。
//!
//! 注意：`verify_transparency` 已通过 `verify_transparency_with(e, ScanMode::Banded)`
//! 接入 `ScanPlan`（WBS #7）；默认入口仍是全窗逐像素，行为未变。
use fluxhub::shell::hole::{LogicalRect, PhysicalRect};
use fluxhub::shell::pixels::RgbaImage;
use fluxhub::shell::surface::{
    verify_transparency, verify_transparency_with, CompositorCapability, ScanMode, SurfaceBackend,
    SurfaceSpec, TransparencyEvidence, TransparencyVerdict, TransparencyViolation,
};
use fluxhub::shell::surface_plan::{
    area, contains, formula_band_area, grid_covers_block, grid_sample_positions, intersect,
    min_detectable_px, ScanPlan, BAND_BOTTOM, BAND_LEFT, BAND_PX, BAND_PX_MIN, BAND_RIGHT,
    BAND_TOP, GRID_COLS, GRID_ROWS, MIN_DETECTABLE_PX_TARGET,
};

fn win() -> PhysicalRect {
    PhysicalRect {
        x: 0,
        y: 0,
        w: 1920,
        h: 1080,
    }
}

fn hole() -> PhysicalRect {
    PhysicalRect {
        x: 260,
        y: 120,
        w: 1280,
        h: 720,
    }
}

// ---------------------------------------------------------------------------
// 1. 四条带互不重叠
// ---------------------------------------------------------------------------

#[test]
fn four_bands_never_overlap() {
    for hole in [
        hole(),
        PhysicalRect {
            x: 0,
            y: 0,
            w: 640,
            h: 360,
        },
        PhysicalRect {
            x: 1919,
            y: 1079,
            w: 1,
            h: 1,
        },
        PhysicalRect {
            x: 500,
            y: 300,
            w: 913,
            h: 511,
        },
    ] {
        for b in [BAND_PX_MIN, BAND_PX] {
            let plan = ScanPlan::with_band(win(), hole, b);
            assert!(
                plan.overlapping_pairs().is_empty(),
                "B={b} 四带重叠: {:?} / {plan:?}",
                plan.overlapping_pairs()
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 2. 贴边 clip
// ---------------------------------------------------------------------------

#[test]
fn bands_clip_when_hole_touches_or_crosses_edge() {
    let cases = [
        (
            "贴左上",
            PhysicalRect {
                x: 0,
                y: 0,
                w: 640,
                h: 360,
            },
        ),
        (
            "贴右下",
            PhysicalRect {
                x: 1280,
                y: 720,
                w: 640,
                h: 360,
            },
        ),
        (
            "部分出界",
            PhysicalRect {
                x: -50,
                y: -30,
                w: 400,
                h: 240,
            },
        ),
        (
            "远超窗口",
            PhysicalRect {
                x: 100,
                y: 100,
                w: 5000,
                h: 4000,
            },
        ),
    ];
    for (why, hole) in cases {
        let plan = ScanPlan::new(win(), hole);
        for (i, b) in plan.bands.iter().enumerate() {
            assert!(b.w >= 0 && b.h >= 0, "{why}: 带 {i} 负尺寸 {b:?}");
            assert!(
                b.x >= win().x
                    && b.y >= win().y
                    && b.x + b.w <= win().x + win().w
                    && b.y + b.h <= win().y + win().h,
                "{why}: 带 {i} 未 clip 到窗口内 {b:?}"
            );
        }
        assert!(plan.overlapping_pairs().is_empty(), "{why}: 四带重叠");
        assert!(
            (0.0..=1.0).contains(&plan.coverage),
            "{why}: 覆盖率越界 {}",
            plan.coverage
        );
    }
}

// ---------------------------------------------------------------------------
// 3. 面积公式
// ---------------------------------------------------------------------------

#[test]
fn band_area_matches_formula() {
    let h = hole();
    for b in [BAND_PX_MIN, BAND_PX, 9] {
        let plan = ScanPlan::with_band(win(), h, b);
        assert_eq!(
            plan.band_area(),
            formula_band_area(h.w, h.h, b),
            "B={b} 面积必须 = 2B(w+h)+4B²"
        );
        assert_eq!(plan.band_area(), plan.expected_area());
        // 四角只归上下带：上下带各 w+2B 宽，左右带各 h 高。
        assert_eq!(plan.bands[BAND_TOP].w, h.w + 2 * b);
        assert_eq!(plan.bands[BAND_BOTTOM].w, h.w + 2 * b);
        assert_eq!(plan.bands[BAND_LEFT].h, h.h);
        assert_eq!(plan.bands[BAND_RIGHT].h, h.h);
    }
}

// ---------------------------------------------------------------------------
// 4. B=4 最坏位移覆盖
// ---------------------------------------------------------------------------

#[test]
fn b4_covers_worst_case_displacement() {
    // 约束 |Δx| + |Δw| ≤ 4 ⇒ 洞的最坏位置并集 = 曼哈顿 4-膨胀。
    // B=4 的环带必须整块罩住，否则"最坏位移下漏出桌面"无法被观测证明。
    for hole in [
        hole(),
        PhysicalRect {
            x: 20,
            y: 20,
            w: 300,
            h: 200,
        },
    ] {
        let plan = ScanPlan::with_band(win(), hole, BAND_PX_MIN);
        let mut checked = 0usize;
        for y in (hole.y - 4)..(hole.y + hole.h + 4) {
            for x in (hole.x - 4)..(hole.x + hole.w + 4) {
                if contains(hole, x, y) {
                    continue;
                }
                let dx = if x < hole.x {
                    hole.x - x
                } else if x >= hole.x + hole.w {
                    x - (hole.x + hole.w) + 1
                } else {
                    0
                };
                let dy = if y < hole.y {
                    hole.y - y
                } else if y >= hole.y + hole.h {
                    y - (hole.y + hole.h) + 1
                } else {
                    0
                };
                if dx + dy <= 4 {
                    assert!(plan.in_band(x, y), "B=4 漏覆盖 ({x},{y}) dx={dx} dy={dy}");
                    checked += 1;
                }
            }
        }
        assert!(checked > 0, "位移样本为空，测试无意义");
    }
}

// ---------------------------------------------------------------------------
// 5. 网格确定性 + 漏检界
// ---------------------------------------------------------------------------

#[test]
fn grid_detection_bound_is_deterministic_and_reported() {
    let h = hole();
    let plan = ScanPlan::new(win(), h);

    // 确定性：同输入同输出，且点数为 64×36。
    assert_eq!(
        plan.grid_points(),
        grid_sample_positions(h, (GRID_COLS, GRID_ROWS))
    );
    assert_eq!(plan.grid_points().len(), (GRID_COLS * GRID_ROWS) as usize);

    // 20×20 缺陷必检（洞 ≤1280 宽时）。
    assert!(
        plan.min_detectable_px <= MIN_DETECTABLE_PX_TARGET,
        "1280×720 漏检界应 ≤{MIN_DETECTABLE_PX_TARGET}，实测 {}",
        plan.min_detectable_px
    );
    assert!(grid_covers_block(
        h,
        plan.grid,
        PhysicalRect {
            x: h.x + 101,
            y: h.y + 77,
            w: 20,
            h: 20
        }
    ));

    // 1px 缺陷**可以**被漏：找一个相邻采样点之间的空档注入并断言漏检。
    let mut xs: Vec<i32> = plan.grid_points().iter().map(|(x, _)| *x).collect();
    xs.sort_unstable();
    xs.dedup();
    let gap = xs
        .windows(2)
        .find(|w| w[1] - w[0] > 1)
        .map(|w| (w[0], w[1]))
        .expect("网格必有间隙");
    let missed = PhysicalRect {
        x: gap.0 + 1,
        y: h.y + 1,
        w: 1,
        h: 1,
    };
    assert!(
        !grid_covers_block(h, plan.grid, missed),
        "1px 缺陷落在 ({},{}) 却声称可检，漏检界写错了",
        missed.x,
        missed.y
    );

    // 界随洞尺寸变化：大洞必须变粗，报告不许一律写 20。
    let big = PhysicalRect {
        x: 0,
        y: 0,
        w: 3840,
        h: 2160,
    };
    assert!(min_detectable_px(big, plan.grid) > MIN_DETECTABLE_PX_TARGET);
    assert_eq!(plan.min_detectable_px, min_detectable_px(h, plan.grid));
}

// ---------------------------------------------------------------------------
// 6. 覆盖率可审计
// ---------------------------------------------------------------------------

#[test]
fn coverage_is_auditable_and_consistent() {
    let h = hole();
    let plan = ScanPlan::new(win(), h);
    let expect = plan.band_area() as f64 / area(win()) as f64;
    assert!(
        (plan.coverage - expect).abs() < 1e-12,
        "覆盖率必须严格等于 四带面积/窗口面积：{} vs {}",
        plan.coverage,
        expect
    );
    // 环带只是一圈：占比应当很小，否则说明几何写错了（比如退化成了整窗）。
    assert!(
        plan.coverage > 0.0 && plan.coverage < 0.25,
        "coverage={}",
        plan.coverage
    );
    // summary 必须带出实测值（日志/报告直接可用）。
    let s = plan.summary();
    assert!(
        s.contains("环带") && s.contains("覆盖率") && s.contains("漏检界"),
        "summary={s}"
    );
    assert!(s.contains(&plan.min_detectable_px.to_string()));
}

// ---------------------------------------------------------------------------
// 7. 视频底层构造保证（四角抽查足够）
// ---------------------------------------------------------------------------

#[test]
fn video_underlay_corners_must_be_opaque() {
    // 构造保证：底层视频面整块不透明（glClearColor(0,0,0,1) 一类），
    // 因此只需四角抽查即可证明"洞下面不是桌面"。这里验抽查本身能抓到透明。
    let (w, h) = (64u32, 36u32);
    let mut img = RgbaImage::filled(w, h, [0, 0, 0, 255]).expect("构造不透明底层");
    let corners = [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)];
    for (x, y) in corners {
        assert_eq!(img.alpha(x, y), Some(255), "底层角 ({x},{y}) 必须不透明");
    }
    // 反向验证：任一角被挖透明，抽查必须发现（否则抽查形同虚设）。
    assert!(img.set_pixel(corners[2].0, corners[2].1, [0, 0, 0, 0]));
    assert_eq!(img.alpha(corners[2].0, corners[2].1), Some(0));
}

// ---------------------------------------------------------------------------
// 8. 带宽单调：B=4 的带必须被 B=5 罩住
// ---------------------------------------------------------------------------

#[test]
fn wider_band_is_a_superset() {
    let h = hole();
    let p4 = ScanPlan::with_band(win(), h, BAND_PX_MIN);
    let p5 = ScanPlan::with_band(win(), h, BAND_PX);
    for (i, small) in p4.bands.iter().enumerate() {
        let big = p5.bands[i];
        assert_eq!(
            intersect(*small, big),
            *small,
            "带 {i}: B=4 必须完全落在 B=5 内"
        );
    }
    assert!(p5.band_area() > p4.band_area());
    assert!(p5.coverage > p4.coverage);
    // 洞外 4px 处的点：B=4 的右带是半开区间 [x+w, x+w+4)，不含 +4；B=5 必须含。
    let probe = (h.x + h.w + 4, h.y + h.h / 2);
    assert!(!p4.in_band(probe.0, probe.1));
    assert!(p5.in_band(probe.0, probe.1));
}

// ---------------------------------------------------------------------------
// 9. #7 接线：verify_transparency_with(.., ScanMode::Banded)
// ---------------------------------------------------------------------------

const GW: u32 = 640;
const GH: u32 = 360;
const G_HOLE: PhysicalRect = PhysicalRect {
    x: 40,
    y: 40,
    w: 320,
    h: 180,
};
const G_UI: PhysicalRect = PhysicalRect {
    x: 400,
    y: 40,
    w: 180,
    h: 90,
};

fn g_spec() -> SurfaceSpec {
    // 逻辑 160×90 @2x = 320×180 物理，与 G_HOLE 完全对齐（错位 0）。
    SurfaceSpec {
        id: 3,
        epoch: 2,
        logical: LogicalRect {
            x: 20.0,
            y: 20.0,
            w: 160.0,
            h: 90.0,
        },
        scale: 2.0,
        backend: SurfaceBackend::GlArea,
    }
}

fn g_webview() -> RgbaImage {
    let mut img = RgbaImage::filled(GW, GH, [22, 28, 40, 255]).unwrap();
    for y in G_HOLE.y..G_HOLE.y + G_HOLE.h {
        for x in G_HOLE.x..G_HOLE.x + G_HOLE.w {
            assert!(img.set_pixel(x as u32, y as u32, [0, 0, 0, 0]));
        }
    }
    img
}

fn g_video() -> RgbaImage {
    RgbaImage::filled(G_HOLE.w as u32, G_HOLE.h as u32, [8, 8, 8, 255]).unwrap()
}

fn g_evidence<'a>(wv: &'a RgbaImage, vd: &'a RgbaImage) -> TransparencyEvidence<'a> {
    TransparencyEvidence {
        capability: CompositorCapability {
            composited: true,
            rgba_visual: true,
            webkit_alpha: true,
        },
        spec: g_spec(),
        actual: G_HOLE,
        play_epoch: 2,
        webview: wv,
        video_underlay: vd,
        opaque_regions: &[G_UI],
    }
}

#[test]
fn banded_mode_verifies_and_reports_its_own_bound() {
    let (wv, vd) = (g_webview(), g_video());
    let e = g_evidence(&wv, &vd);
    let verdict = verify_transparency_with(&e, ScanMode::Banded { band_px: BAND_PX });
    let code = verdict.code();
    let TransparencyVerdict::Verified(r) = verdict else {
        panic!("expected verified, got {verdict:?}");
    };

    assert_eq!(r.scan_mode, ScanMode::Banded { band_px: BAND_PX });
    assert!(!r.is_exhaustive(), "环带模式不许自称「整窗已验证」");
    assert_eq!(code, "OK_SURFACE_TRANSPARENCY_BANDED");
    // 覆盖率必须如实 < 1：环带 + 洞内网格 + 洞外稀疏网格 + 控件区不可能盖满整窗。
    assert!(
        r.covered_fraction > 0.0 && r.covered_fraction < 1.0,
        "coverage={}",
        r.covered_fraction
    );
    assert!(
        r.scanned_pixels < r.total_pixels,
        "{} / {}",
        r.scanned_pixels,
        r.total_pixels
    );
    assert_eq!(r.grid_samples, (GRID_COLS * GRID_ROWS) as u64);
    assert!(
        r.band_pixels > 0,
        "环带必须逐像素扫过，band_pixels={}",
        r.band_pixels
    );
    // 漏检界取实测量（洞外稀疏网格比洞内网格更粗，取二者较大者），不许写死 20。
    let window = PhysicalRect {
        x: 0,
        y: 0,
        w: GW as i32,
        h: GH as i32,
    };
    assert_eq!(
        r.min_detectable_px,
        min_detectable_px(window, (GRID_COLS, GRID_ROWS))
    );
    assert!(r.min_detectable_px <= MIN_DETECTABLE_PX_TARGET);
}

#[test]
fn banded_mode_catches_one_pixel_seam_at_hole_edge() {
    let (mut wv, vd) = (g_webview(), g_video());
    // 洞右边缘外 1px 的缝：环带内逐像素扫，必须抓到。
    let seam = (
        (G_HOLE.x + G_HOLE.w) as u32,
        (G_HOLE.y + G_HOLE.h / 2) as u32,
    );
    assert!(wv.set_pixel(seam.0, seam.1, [0, 0, 0, 0]));
    let e = g_evidence(&wv, &vd);

    let TransparencyVerdict::Failed { violations } =
        verify_transparency_with(&e, ScanMode::Banded { band_px: BAND_PX })
    else {
        panic!("环带必须逐像素抓到洞边 1px 缝");
    };
    assert!(violations
        .iter()
        .any(|v| matches!(v, TransparencyViolation::DesktopLeakOutsideHole { .. })));
}

#[test]
fn banded_mode_declares_its_blind_spots() {
    // 环带模式的两处写明的漏检界，必须由测试固定下来，而不是口头承诺：
    //   ① 洞周环带之外的整窗区域不扫（依赖不透明背景构造保证）；
    //   ② 洞内只按 64×36 网格采样，小于单元格的缺陷可被漏。
    // 因此它与全窗模式的结论不等价 —— 这正是 code() 必须区分 BANDED 的原因。
    let (mut wv, vd) = (g_webview(), g_video());
    // ① 远窗角 1px 漏光
    assert!(wv.set_pixel(GW - 3, GH - 3, [0, 0, 0, 0]));
    // ② 洞内一个未落在网格点上的 1px 不透明点
    let inside = (G_HOLE.x + 3, G_HOLE.y + 3);
    assert!(wv.set_pixel(inside.0 as u32, inside.1 as u32, [0, 0, 0, 255]));
    let e = g_evidence(&wv, &vd);
    assert!(
        !ScanPlan::with_band(
            PhysicalRect {
                x: 0,
                y: 0,
                w: GW as i32,
                h: GH as i32
            },
            G_HOLE,
            BAND_PX
        )
        .grid_points()
        .contains(&inside),
        "选点必须真的落在网格之外，否则这条测试就失去了意义"
    );

    // 全窗逐像素：两处都抓到。
    assert!(
        !verify_transparency(&e).is_verified(),
        "全窗模式必须抓到远端漏光 / 洞内不透明点"
    );

    // 环带模式：按设计不覆盖这两处，因此通过（但结论仅在声明的覆盖范围内有效）。
    let banded = verify_transparency_with(&e, ScanMode::Banded { band_px: BAND_PX });
    assert!(
        banded.is_verified(),
        "环带模式的盲区在声明范围内，这里不应期待它抓到"
    );
    assert_eq!(banded.code(), "OK_SURFACE_TRANSPARENCY_BANDED");
}

#[test]
fn banded_mode_catches_grid_sized_blob_inside_hole() {
    let (mut wv, vd) = (g_webview(), g_video());
    // 20×20 不透明块必被 5px 网格采到（与几何门禁同口径）。
    let blob = PhysicalRect {
        x: G_HOLE.x + 100,
        y: G_HOLE.y + 60,
        w: 20,
        h: 20,
    };
    for y in blob.y..blob.y + blob.h {
        for x in blob.x..blob.x + blob.w {
            assert!(wv.set_pixel(x as u32, y as u32, [0, 0, 0, 255]));
        }
    }
    let e = g_evidence(&wv, &vd);
    let TransparencyVerdict::Failed { violations } =
        verify_transparency_with(&e, ScanMode::Banded { band_px: BAND_PX })
    else {
        panic!("20×20 块必须被洞内网格采到");
    };
    assert!(violations
        .iter()
        .any(|v| matches!(v, TransparencyViolation::HoleNotTransparent { .. })));
}
