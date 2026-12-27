//! Flux Field 内容场集成门禁（规格 v0.6 §7B.2 逐条验收）。
//!
//! 只测契约内核 + 前端源码对齐，不启动 GUI、不依赖显示：
//! - 相似度三权重公式与值域（正交主题=0、同源/时长匹配生效）
//! - 8 固定扇区归属与同源聚类、扇区内 S 降序
//! - 半径 r=150+(1−S)×270 钳制吸附五档
//! - 12 次力导向仅切向微调不跨扇区、布局确定性
//! - >9 节点折叠「更多相关」置 r=420、翻页每页 ≤9
//! - 极坐标焦点 ←→45° 环绕 / ↑↓ 五档 ±1 钳制
//! - 两档降级 profile
//! - 详情弹层锚右侧翻转、F 岛几何常量
//! - 前端同构常量与文案源码对齐（禁硬编码漂移）
use fluxhub::shell::flux_field::*;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read(rel: &str) -> String {
    let p = root().join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("读不到 {}: {e}", p.display()))
}

fn node(id: &str, source: &str, theme: [f64; 3], dur: f64) -> FfNode {
    FfNode {
        id: id.into(),
        title: id.into(),
        source: source.into(),
        theme,
        duration_min: dur,
    }
}

#[test]
fn similarity_three_weights_and_range() {
    // 同主题同源时长恰好=预算 → S=1。
    let a = node("a", "s1", [1.0, 0.0, 0.0], T_BUDGET_MIN);
    let f = node("f", "s1", [1.0, 0.0, 0.0], T_BUDGET_MIN);
    assert!((similarity(&a, &f, T_BUDGET_MIN) - 1.0).abs() < 1e-9);

    // 正交主题、不同源、时长超预算 → 三项全 0 → S=0（theme_cosine 不得把正交抬到 0.5）。
    let b = node("b", "s2", [0.0, 1.0, 0.0], 120.0);
    assert!((similarity(&b, &f, T_BUDGET_MIN)).abs() < 1e-9);

    // 逐权重单独生效：同源 +0.3、时长匹配 +0.2、主题同向 +0.5。
    let same_src = node("c", "s1", [0.0, 1.0, 0.0], 120.0);
    let s = similarity(&same_src, &f, T_BUDGET_MIN);
    assert!((s - W_SAME_SOURCE).abs() < 1e-9, "同源应只加 0.3，实际 {s}");
    let same_dur = node("d", "s2", [0.0, 1.0, 0.0], T_BUDGET_MIN);
    let s = similarity(&same_dur, &f, T_BUDGET_MIN);
    assert!(
        (s - W_DURATION).abs() < 1e-9,
        "时长匹配应只加 0.2，实际 {s}"
    );
}

#[test]
fn duration_match_clamps_at_zero() {
    assert_eq!(duration_match(T_BUDGET_MIN, T_BUDGET_MIN), 1.0);
    assert_eq!(duration_match(0.0, T_BUDGET_MIN), 0.0);
    assert_eq!(duration_match(2.0 * T_BUDGET_MIN, T_BUDGET_MIN), 0.0);
    assert_eq!(duration_match(50.0, 0.0), 0.0); // 预算 0 不除零
}

#[test]
fn eight_sectors_stable_and_same_source_clusters() {
    assert_eq!(SECTOR_COUNT, 8);
    assert!((SECTOR_DEG - 45.0).abs() < 1e-9);
    for src in ["m3u", "xtream", "local", "book", "」"] {
        let s = sector_of(src);
        assert!(s < 8);
        assert_eq!(s, sector_of(src), "同来源必须稳定落同一扇区");
    }
    // 同源节点在布局中同扇区。
    let f = node("f", "m3u", [1.0, 0.0, 0.0], 20.0);
    let nodes: Vec<FfNode> = (0..3)
        .map(|i| node(&format!("n{i}"), "m3u", [1.0, 0.0, 0.0], 20.0))
        .collect();
    let laid = layout(&nodes, &f, 0, T_BUDGET_MIN);
    let sectors: Vec<usize> = laid
        .iter()
        .filter(|n| !n.folded)
        .map(|n| n.sector)
        .collect();
    assert!(sectors.windows(2).all(|w| w[0] == w[1]), "同源应聚同扇区");
}

#[test]
fn radius_clamps_and_snaps_to_five_tiers() {
    assert_eq!(RADII, [150.0, 210.0, 270.0, 330.0, 420.0]);
    assert_eq!(radius_for_similarity(1.0), 150.0);
    assert_eq!(radius_for_similarity(0.0), 420.0);
    for i in 0..=100 {
        assert!(RADII.contains(&radius_for_similarity(i as f64 / 100.0)));
    }
    // 公式 r=150+(1−S)×270（吸附前）的端点语义。
    assert!(150.0 + (1.0 - 1.0) * 270.0 == 150.0);
    assert!(150.0 + (1.0 - 0.0) * 270.0 == 420.0);
}

#[test]
fn force_12_iters_tangential_only_no_cross_sector() {
    assert_eq!(FORCE_ITERS, 12, "v0.4 固定 12 次（覆盖原 30）");
    let f = node("f", "m3u", [1.0, 0.0, 0.0], 20.0);
    // 三个不同来源分落不同扇区，验证角度不跨扇区。
    let nodes = vec![
        node("a", "m3u", [1.0, 0.0, 0.0], 20.0),
        node("b", "xtream", [1.0, 0.0, 0.0], 20.0),
        node("c", "local", [1.0, 0.0, 0.0], 20.0),
    ];
    let laid = layout(&nodes, &f, 0, T_BUDGET_MIN);
    for n in laid.iter().filter(|n| !n.folded) {
        let lo = n.sector as f64 * SECTOR_DEG;
        assert!(
            n.angle_deg >= lo && n.angle_deg <= lo + SECTOR_DEG,
            "力导向不得跨扇区"
        );
    }
    // 确定性：同输入两次完全相同。
    assert_eq!(laid, layout(&nodes, &f, 0, T_BUDGET_MIN));
}

#[test]
fn more_than_nine_folds_and_pagination() {
    let f = node("f", "s0", [1.0, 0.0, 0.0], 20.0);
    let nodes: Vec<FfNode> = (0..20)
        .map(|i| node(&format!("n{i}"), &format!("s{}", i), [1.0, 0.0, 0.0], 20.0))
        .collect();
    let p0 = layout(&nodes, &f, 0, T_BUDGET_MIN);
    let real0: Vec<&LaidNode> = p0.iter().filter(|n| !n.folded).collect();
    assert_eq!(real0.len(), MAX_NODES_PER_PAGE);
    assert_eq!(real0.len(), 9);
    let fold = p0.iter().find(|n| n.folded).expect(">9 必须有折叠节点");
    assert_eq!(fold.title, "更多相关");
    assert_eq!(fold.radius, FOLD_RADIUS);
    assert_eq!(FOLD_RADIUS, 420.0);

    let p1 = layout(&nodes, &f, 1, T_BUDGET_MIN);
    assert_eq!(p1.iter().filter(|n| !n.folded).count(), 9);
    let p2 = layout(&nodes, &f, 2, T_BUDGET_MIN);
    assert_eq!(p2.iter().filter(|n| !n.folded).count(), 2);
}

#[test]
fn polar_focus_45deg_wrap_and_five_tier_clamp() {
    let f = PolarFocus {
        sector: 0,
        radius_index: 0,
    };
    assert_eq!(focus_turn(f, false).sector, 7, "左从 0 环绕到 7");
    assert_eq!(
        focus_turn(
            PolarFocus {
                sector: 7,
                radius_index: 1
            },
            true
        )
        .sector,
        0,
        "右从 7 环绕到 0"
    );
    assert_eq!(focus_zoom(f, false).radius_index, 0, "向内钳制");
    let outer = PolarFocus {
        sector: 3,
        radius_index: 4,
    };
    assert_eq!(focus_zoom(outer, true).radius_index, 4, "向外钳制");
    assert_eq!(focus_zoom(f, true).radius(), RADII[1]);
    // 角度扇区中心 = sector×45 + 22.5。
    assert_eq!(
        PolarFocus {
            sector: 2,
            radius_index: 0
        }
        .angle_deg(),
        112.5
    );
}

#[test]
fn degrade_two_levels() {
    let full = degrade_profile(Degrade::Full);
    assert!(full.show_glow && full.show_blur && full.show_link && full.polar_focus);

    let nofx = degrade_profile(Degrade::NoFx);
    assert!(!nofx.show_glow, "档1 关外发光");
    assert!(!nofx.show_blur, "档1 关模糊");
    assert!(nofx.show_link, "档1 保留连线");
    assert!(nofx.polar_focus, "档1 保留极坐标焦点");

    let nogpu = degrade_profile(Degrade::NoGpu);
    assert!(!nogpu.show_link, "档2 去连线");
    assert_eq!(nogpu.columns, 2, "档2 两列环形列表");
    assert!(!nogpu.polar_focus, "档2 焦点退回上下/左右");
}

#[test]
fn detail_layer_anchors_and_focus_island_geometry() {
    assert_eq!(DETAIL_W, 280.0);
    assert_eq!(DETAIL_ACTIONS, ["播放", "详情", "加入队列"]);
    // 右侧放得下 → 锚右侧 +8。
    assert_eq!(detail_x(600.0, 400.0, 1000.0), 608.0);
    // 放不下 → 翻到左侧且留在视口内。
    let x = detail_x(960.0, 760.0, 1000.0);
    assert!(x < 760.0 && x >= 0.0 && x + DETAIL_W <= 1000.0);
    // F 岛几何常量。
    assert_eq!(FOCUS_PAD, 3.0);
    assert_eq!(FOCUS_CORNER, 8.0);
}

#[test]
fn frontend_mirrors_contract_constants_and_copy() {
    // 内核常量必须与前端同构文件逐字一致，防「内核算、视图画」漂移。
    let model = read("src/lib/stores/fluxFieldModel.ts");
    let view = read("src/lib/components/FluxField.svelte");

    // 检查「export const NAME = value」定义本身，而非散落的数字（满文件都是，无约束力）。
    for (name, value) in [
        ("SECTOR_COUNT", "8"),
        ("SECTOR_DEG", "45"),
        ("FORCE_ITERS", "12"),
        ("MAX_NODES_PER_PAGE", "9"),
        ("FOLD_RADIUS", "420"),
        ("DETAIL_W", "280"),
        ("T_BUDGET_MIN", "20"),
    ] {
        let needle = format!("export const {name} = {value}");
        assert!(
            model.contains(&needle),
            "fluxFieldModel.ts 缺少同构定义 `{needle}`"
        );
    }
    // 折叠文案与三动作。
    assert!(
        model.contains("更多相关") || view.contains("更多相关"),
        "缺少折叠文案"
    );
    for action in ["播放", "详情", "加入队列"] {
        assert!(
            model.contains(action) || view.contains(action),
            "缺少详情动作 {action}"
        );
    }
    // 五档半径在前端出现。
    for r in ["150", "210", "270", "330", "420"] {
        assert!(model.contains(r), "fluxFieldModel.ts 缺少半径档 {r}");
    }
    // 避让层常量与入口必须同构，且视图不得再写死 1000×1000 画布。
    for (name, value) in [
        ("NODE_H", "52"),
        ("NODE_GAP", "16"),
        ("PLACE_R0", "260"),
        ("PLACE_STEP", "68"),
        ("PLACE_RINGS", "6"),
        ("SPAN_MIN_DEG", "45"),
        ("SPAN_MAX_DEG", "135"),
        ("SPAN_STEP_DEG", "15"),
        ("ANGLE_STEP_DEG", "1.5"),
    ] {
        let needle = format!("export const {name} = {value}");
        assert!(
            model.contains(&needle),
            "fluxFieldModel.ts 缺少同构定义 `{needle}`"
        );
    }
    for f in ["layoutFit", "pageCapacity", "contentExtent", "fitScale"] {
        assert!(
            model.contains(&format!("export function {f}")),
            "模型缺少 {f}"
        );
        assert!(view.contains(&format!("{f}(")), "视图没有使用 {f}");
    }
    assert!(!view.contains("const GRAPH"), "视图不应再有固定画布 GRAPH");
}

// ── 避让放置：任意支持视口下都不许叠压 ───────────────────────────────

fn demo_nodes() -> Vec<FfNode> {
    // 复刻视图演示数据：4 个来源、13 条，其中 7 条挤在同一扇区（旧叠压现场）。
    let mut out = Vec::new();
    for (src, count) in [("m3u", 1usize), ("local", 4), ("book", 4), ("xtream", 3)] {
        for i in 0..count {
            out.push(node(
                &format!("{src}{i}"),
                src,
                [1.0, 0.0, 0.0],
                20.0 + i as f64,
            ));
        }
    }
    out
}

fn rect(n: &LaidNode) -> (f64, f64, f64, f64) {
    (
        n.x - NODE_W_MIN / 2.0,
        n.y - NODE_H / 2.0,
        n.x + NODE_W_MIN / 2.0,
        n.y + NODE_H / 2.0,
    )
}

fn gap_ok(a: &LaidNode, b: &LaidNode) -> bool {
    let (ax0, ay0, ax1, ay1) = rect(a);
    let (bx0, by0, bx1, by1) = rect(b);
    let dx = (ax0 - bx1).max(bx0 - ax1);
    let dy = (ay0 - by1).max(by0 - ay1);
    dx >= NODE_GAP - 1e-6 || dy >= NODE_GAP - 1e-6
}

#[test]
fn placement_never_overlaps_at_supported_viewports() {
    let f = node("f", "m3u", [1.0, 0.0, 0.0], 20.0);
    let nodes = demo_nodes();
    // 两档验收视口：默认窗口与最大化窗口（画布比视口略小）。
    for (cw, ch) in [(1020.0, 620.0), (1120.0, 760.0), (1300.0, 900.0)] {
        let cap = page_capacity(cw, ch);
        assert!((4..=MAX_NODES_PER_PAGE).contains(&cap));
        let pages = (nodes.len() + cap - 1) / cap;
        for page in 0..pages {
            let laid = layout_fit(&nodes, &f, page, T_BUDGET_MIN, cap);
            assert!(laid.iter().filter(|n| !n.folded).count() <= cap);
            // 连折叠节点一起判：它也是一张卡。
            for (i, a) in laid.iter().enumerate() {
                // 不压主卡。
                let (x0, y0, x1, y1) = rect(a);
                let hits_main = x0 < MAIN_W / 2.0
                    && -MAIN_W / 2.0 < x1
                    && y0 < MAIN_H / 2.0
                    && -MAIN_H / 2.0 < y1;
                assert!(!hits_main, "{} 压在主卡上", a.id);
                for b in laid.iter().skip(i + 1) {
                    assert!(gap_ok(a, b), "{} 与 {} 叠压 @ {cw}x{ch}", a.id, b.id);
                }
            }
            // 整体能缩进视口，且不会被缩到看不清。
            let (hx, hy) = content_extent(&laid);
            let s = fit_scale(hx, hy, cw, ch, 12.0);
            assert!(s > 0.3, "{cw}x{ch} 下 scale={s} 太小");
            assert!(hx * s <= cw / 2.0 && hy * s <= ch / 2.0);
        }
    }
}

#[test]
fn placement_is_deterministic_and_keeps_groups_contiguous() {
    let f = node("f", "m3u", [1.0, 0.0, 0.0], 20.0);
    let nodes = demo_nodes();
    for cap in [4usize, 6, 9] {
        let a = layout_fit(&nodes, &f, 0, T_BUDGET_MIN, cap);
        assert_eq!(
            a,
            layout_fit(&nodes, &f, 0, T_BUDGET_MIN, cap),
            "布局必须确定性"
        );
        // 同扇区节点角度应大致相邻：不许把一组拆散到圆的两侧。
        for sec in 0..SECTOR_COUNT {
            let angles: Vec<f64> = a
                .iter()
                .filter(|n| !n.folded && n.sector == sec)
                .map(|n| n.y.atan2(n.x).to_degrees().rem_euclid(360.0))
                .collect();
            if angles.len() < 2 {
                continue;
            }
            let lo = angles.iter().cloned().fold(f64::INFINITY, f64::min);
            let hi = angles.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            assert!(
                hi - lo <= SPAN_MAX_DEG + ANGLE_STEP_DEG,
                "扇区 {sec} 跨度 {:.0}° 过大",
                hi - lo
            );
        }
    }
}

#[test]
fn page_capacity_scales_with_short_side() {
    // 620 高只能放 6 张，900 高才放满 9 张——分页阈值必须随视口走。
    assert_eq!(page_capacity(1020.0, 620.0), 6);
    assert_eq!(page_capacity(1120.0, 760.0), 8);
    assert_eq!(page_capacity(1300.0, 900.0), 9);
    assert_eq!(page_capacity(320.0, 200.0), 4, "极小视口保底 4，不许 0");
    assert_eq!(page_capacity(f64::INFINITY, 900.0), 4, "非有限值不得 panic");
}
