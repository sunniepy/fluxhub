//! 环带全扫：透明洞四周「只能靠观测证明」那一圈的几何与采样计划（WBS #6）。
//!
//! 为什么需要它：透明洞的合法性只有两条路——
//! 1. **构造保证**：视频底层整块不透明（`glClearColor(0,0,0,1)` 之类），可构造，不需要扫；
//! 2. **观测证明**：洞边缘「WebView alpha=0」与「视频面几何」的跨子系统一致性，
//!    无法构造证明，只能扫。
//!
//! 而全窗逐像素扫里视频底层占 ~97%，只扫环带的性能收益 ≈0 —— 所以本模块的目的
//! **不是提速**，而是把「该扫的那一圈」定义清楚：四条互不重叠的带、固定的洞内
//! 网格、可审计的覆盖率与**明确写出来的漏检界**。原来那种「整窗无差别全扫」既
//! 说不清扫了哪、也说不清能漏什么。
//!
//! 边界：只算几何，不读像素、不建窗口（与 `surface.rs` 同一边界）。
use super::hole::PhysicalRect;

/// 环带默认宽度（物理 px）。约束是 `|Δx| + |Δw| ≤ 4`，理论下界 4，取 5 给舍入留 1。
pub const BAND_PX: i32 = 5;
/// 理论下界：错位与尺寸抖动同源，`|Δx|+|Δw| ≤ 4`。
pub const BAND_PX_MIN: i32 = 4;
/// 洞内固定网格（列 × 行）。固定而非随机，才能给确定性的漏检界。
pub const GRID_COLS: u32 = 64;
pub const GRID_ROWS: u32 = 36;
/// 常见洞尺寸（≤1280 宽）下的漏检界：20 px。
pub const MIN_DETECTABLE_PX_TARGET: u32 = 20;

/// 四带的槽位顺序（固定，便于日志与测试断言）。
pub const BAND_TOP: usize = 0;
pub const BAND_BOTTOM: usize = 1;
pub const BAND_LEFT: usize = 2;
pub const BAND_RIGHT: usize = 3;

/// 求交，并保证**结果恒落在 `b` 内**——调用方依赖这条不变量断言「带已 clip 到窗口」。
///
/// 不相交时返回锚在 `b` 内的零面积矩形，而不是保留 `a` 的越界坐标（否则
/// 「空矩形」的 `y + h` 仍可能在窗口外，让 clip 断言形同虚设）。
pub fn intersect(a: PhysicalRect, b: PhysicalRect) -> PhysicalRect {
    let a_end_x = a.x + a.w.max(0);
    let a_end_y = a.y + a.h.max(0);
    let b_end_x = b.x + b.w.max(0);
    let b_end_y = b.y + b.h.max(0);

    // a 完全落在 b 内（含退化矩形）→ 原样返回，保持幂等与「带宽单调」断言成立。
    if a.x >= b.x && a.y >= b.y && a_end_x <= b_end_x && a_end_y <= b_end_y {
        return PhysicalRect {
            x: a.x,
            y: a.y,
            w: a.w.max(0),
            h: a.h.max(0),
        };
    }

    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = a_end_x.min(b_end_x);
    let y1 = a_end_y.min(b_end_y);
    if x1 <= x0 || y1 <= y0 {
        return PhysicalRect {
            x: x0.clamp(b.x, b_end_x),
            y: y0.clamp(b.y, b_end_y),
            w: 0,
            h: 0,
        };
    }
    PhysicalRect {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    }
}

pub fn area(r: PhysicalRect) -> i64 {
    (r.w.max(0) as i64) * (r.h.max(0) as i64)
}

pub fn contains(r: PhysicalRect, x: i32, y: i32) -> bool {
    r.w > 0 && r.h > 0 && x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
}

/// 四带面积的理论值：`2B(w+h) + 4B²`（上下带宽 `w+2B`，左右带高 `h`，四角只归上下带）。
pub fn formula_band_area(hole_w: i32, hole_h: i32, band_px: i32) -> i64 {
    let b = band_px.max(0) as i64;
    2 * b * (hole_w.max(0) as i64 + hole_h.max(0) as i64) + 4 * b * b
}

/// 洞内网格的第 `i` 个采样坐标（单元格中心，整数运算，确定性）。
fn grid_coord(origin: i32, len: i32, i: u32, n: u32) -> i32 {
    // 单元格中心：origin + (2i+1)*len/(2n)
    origin + (((2 * i as i64 + 1) * len as i64) / (2 * n as i64)) as i32
}

/// 洞内 64×36 网格的全部采样点（行优先）。同输入必同输出，用于覆盖审计。
pub fn grid_sample_positions(rect: PhysicalRect, grid: (u32, u32)) -> Vec<(i32, i32)> {
    let (cols, rows) = grid;
    if cols == 0 || rows == 0 || rect.w <= 0 || rect.h <= 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity((cols * rows) as usize);
    for j in 0..rows {
        let y = grid_coord(rect.y, rect.h, j, rows);
        for i in 0..cols {
            out.push((grid_coord(rect.x, rect.w, i, cols), y));
        }
    }
    out
}

/// 一个 `bw × bh` 的缺陷块是否会被网格采到。
pub fn grid_covers_block(rect: PhysicalRect, grid: (u32, u32), block: PhysicalRect) -> bool {
    grid_sample_positions(rect, grid)
        .into_iter()
        .any(|(x, y)| contains(block, x, y))
}

/// 网格的**真实**漏检界：最大单元格边长。洞越大界越粗——
/// 所以必须随计划输出实测值，不许一律写 20。
pub fn min_detectable_px(rect: PhysicalRect, grid: (u32, u32)) -> u32 {
    let (cols, rows) = grid;
    if cols == 0 || rows == 0 {
        return u32::MAX;
    }
    let cw = (rect.w.max(1) as i64 + cols as i64 - 1) / cols as i64;
    let ch = (rect.h.max(1) as i64 + rows as i64 - 1) / rows as i64;
    cw.max(ch).max(1) as u32
}

/// 透明洞外围的扫描计划：四条带（已 clip 到窗口）+ 洞内网格 + 覆盖率与漏检界。
///
/// 四条带互不重叠，且**四角只归上下带**：上/下带宽 `hole.w + 2B`，左/右带宽 `hole.h`。
#[derive(Debug, Clone, PartialEq)]
pub struct ScanPlan {
    /// 窗口矩形（clip 边界）。
    pub window: PhysicalRect,
    /// 洞的物理矩形（视频实际占据的区域）。
    pub hole: PhysicalRect,
    /// 环带宽度 B。
    pub band_px: i32,
    /// 四带，顺序见 [`BAND_TOP`] / [`BAND_BOTTOM`] / [`BAND_LEFT`] / [`BAND_RIGHT`]。
    pub bands: [PhysicalRect; 4],
    /// 洞内采样网格。
    pub grid: (u32, u32),
    /// 覆盖率 = 四带面积 / 窗口面积（可审计，不是"大概扫了"）。
    pub coverage: f64,
    /// 网格的实测漏检界（最大单元格边长）。
    pub min_detectable_px: u32,
}

impl ScanPlan {
    /// 以默认带宽 [`BAND_PX`] 构造。
    pub fn new(window: PhysicalRect, hole: PhysicalRect) -> Self {
        Self::with_band(window, hole, BAND_PX)
    }

    pub fn with_band(window: PhysicalRect, hole: PhysicalRect, band_px: i32) -> Self {
        let b = band_px.max(0);
        let hx = hole.x;
        let hy = hole.y;
        let hw = hole.w.max(0);
        let hh = hole.h.max(0);

        // 上下带横向各外扩 B（覆盖两个角），左右带只占洞的垂直区段。
        let top = PhysicalRect {
            x: hx - b,
            y: hy - b,
            w: hw + 2 * b,
            h: b,
        };
        let bottom = PhysicalRect {
            x: hx - b,
            y: hy + hh,
            w: hw + 2 * b,
            h: b,
        };
        let left = PhysicalRect {
            x: hx - b,
            y: hy,
            w: b,
            h: hh,
        };
        let right = PhysicalRect {
            x: hx + hw,
            y: hy,
            w: b,
            h: hh,
        };

        let bands = [
            intersect(top, window),
            intersect(bottom, window),
            intersect(left, window),
            intersect(right, window),
        ];

        let band_area: i64 = bands.iter().map(|r| area(*r)).sum();
        let win_area = area(window);
        let coverage = if win_area > 0 {
            band_area as f64 / win_area as f64
        } else {
            0.0
        };

        let grid = (GRID_COLS, GRID_ROWS);
        Self {
            window,
            hole,
            band_px: b,
            bands,
            grid,
            coverage,
            min_detectable_px: min_detectable_px(hole, grid),
        }
    }

    /// 四带总面积。
    pub fn band_area(&self) -> i64 {
        self.bands.iter().map(|r| area(*r)).sum()
    }

    /// 某点是否落在任一带内。
    pub fn in_band(&self, x: i32, y: i32) -> bool {
        self.bands.iter().any(|r| contains(*r, x, y))
    }

    /// 洞内网格采样点。
    pub fn grid_points(&self) -> Vec<(i32, i32)> {
        grid_sample_positions(self.hole, self.grid)
    }

    /// 理论面积（仅当洞完全在窗口内时与 [`Self::band_area`] 相等）。
    pub fn expected_area(&self) -> i64 {
        formula_band_area(self.hole.w, self.hole.h, self.band_px)
    }

    /// 四带两两是否重叠（不变量：必须恒为空）。
    pub fn overlapping_pairs(&self) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        for i in 0..4 {
            for j in (i + 1)..4 {
                if area(intersect(self.bands[i], self.bands[j])) > 0 {
                    out.push((i, j));
                }
            }
        }
        out
    }

    /// 一句话诊断，进日志/报告。
    pub fn summary(&self) -> String {
        format!(
            "环带 B={} 面积 {}px² 覆盖率 {:.4} 洞内网格 {}×{} 漏检界 {}px",
            self.band_px,
            self.band_area(),
            self.coverage,
            self.grid.0,
            self.grid.1,
            self.min_detectable_px
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn b4_worst_case_displacement_fully_covered() {
        // 洞可能位移 (Δx, Δy) 且 |Δx|+|Δy| ≤ 4（错位与尺寸抖动同源）。
        // 这些位移的并集 = 洞的曼哈顿 4-膨胀；B=4 的环带必须整块罩住它，
        // 否则「最坏位移下漏出桌面」无法被观测证明。
        let h = hole();
        let plan = ScanPlan::with_band(win(), h, BAND_PX_MIN);
        for y in (h.y - 4)..(h.y + h.h + 4) {
            for x in (h.x - 4)..(h.x + h.w + 4) {
                if contains(h, x, y) {
                    continue;
                }
                // 到洞的曼哈顿距离
                let dx = if x < h.x {
                    h.x - x
                } else if x >= h.x + h.w {
                    x - (h.x + h.w) + 1
                } else {
                    0
                };
                let dy = if y < h.y {
                    h.y - y
                } else if y >= h.y + h.h {
                    y - (h.y + h.h) + 1
                } else {
                    0
                };
                if dx.abs() + dy.abs() <= 4 {
                    assert!(
                        plan.in_band(x, y),
                        "B=4 漏覆盖位移点 ({x},{y})，dx={dx} dy={dy}"
                    );
                }
            }
        }
    }

    #[test]
    fn bands_clip_when_hole_touches_edge() {
        // 洞贴边 / 部分出界：必须 clip 成合法矩形，不许负宽高或 panic。
        for hole in [
            PhysicalRect {
                x: 0,
                y: 0,
                w: 640,
                h: 360,
            }, // 贴左上角
            PhysicalRect {
                x: 1280,
                y: 720,
                w: 640,
                h: 360,
            }, // 贴右下角
            PhysicalRect {
                x: -50,
                y: -30,
                w: 400,
                h: 240,
            }, // 部分出界
            PhysicalRect {
                x: 100,
                y: 100,
                w: 5000,
                h: 4000,
            }, // 超出窗口
        ] {
            let plan = ScanPlan::new(win(), hole);
            for (i, b) in plan.bands.iter().enumerate() {
                assert!(b.w >= 0 && b.h >= 0, "带 {i} 出现负尺寸: {b:?}");
                assert!(
                    b.x >= win().x
                        && b.y >= win().y
                        && b.x + b.w <= win().x + win().w
                        && b.y + b.h <= win().y + win().h,
                    "带 {i} 未被 clip 到窗口内: {b:?}"
                );
            }
            assert!(
                plan.overlapping_pairs().is_empty(),
                "四带不许重叠: {plan:?}"
            );
            assert!(plan.coverage >= 0.0 && plan.coverage <= 1.0);
        }
    }

    #[test]
    fn band_area_equals_formula() {
        // 洞完全在窗口内时，四带面积必须精确等于 2B(w+h) + 4B²。
        let h = hole();
        for b in [BAND_PX_MIN, BAND_PX] {
            let plan = ScanPlan::with_band(win(), h, b);
            assert_eq!(
                plan.band_area(),
                formula_band_area(h.w, h.h, b),
                "B={b} 面积必须等于 2B(w+h)+4B²"
            );
            assert_eq!(plan.band_area(), plan.expected_area());
            // 覆盖率高但远小于 1：环带确实只是一圈。
            assert!(
                plan.coverage > 0.0 && plan.coverage < 0.5,
                "coverage={}",
                plan.coverage
            );
        }
    }

    #[test]
    fn one_px_seam_is_inside_band() {
        // 洞边缘外 1px 的缝必须落在环带内（环带内逐像素全扫，1px 可检）。
        let h = hole();
        let plan = ScanPlan::new(win(), h);
        let cy = h.y + h.h / 2;
        let cx = h.x + h.w / 2;
        for (x, y, why) in [
            (h.x + h.w, cy, "右边缘外 1px"),
            (h.x - 1, cy, "左边缘外 1px"),
            (cx, h.y + h.h, "下边缘外 1px"),
            (cx, h.y - 1, "上边缘外 1px"),
        ] {
            assert!(plan.in_band(x, y), "{why} ({x},{y}) 必须落在环带内");
        }
        // 而洞外 1px 再往外 B 之外就不归环带管了（显式写清边界，避免"以为扫了"）。
        let far = h.x + h.w + plan.band_px + 1;
        assert!(!plan.in_band(far, cy), "环带之外不应被声称覆盖");
    }

    #[test]
    fn grid_is_deterministic_and_detection_bound_is_reported() {
        // 网格确定性：同输入同输出；20×20 缺陷在 ≤1280 宽的洞上必被采到；
        // 1px 缺陷**可以**被漏（这是写明的界，不是缺陷）。
        let h = hole();
        let plan = ScanPlan::new(win(), h);
        assert_eq!(plan.grid_points(), plan.grid_points(), "网格必须确定性");
        assert_eq!(plan.grid_points().len(), (GRID_COLS * GRID_ROWS) as usize);
        assert!(
            plan.min_detectable_px <= MIN_DETECTABLE_PX_TARGET,
            "1280×720 洞的漏检界应 ≤ {MIN_DETECTABLE_PX_TARGET}，实测 {}",
            plan.min_detectable_px
        );
        // 20×20 块必检：随便挑一个不与网格错开的块。
        let block = PhysicalRect {
            x: h.x + 100,
            y: h.y + 100,
            w: 20,
            h: 20,
        };
        assert!(
            grid_covers_block(h, plan.grid, block),
            "20×20 缺陷必须被网格采到"
        );

        // 更大的洞界会变粗——这正是必须输出实测值、不许一律写 20 的原因。
        let big = PhysicalRect {
            x: 0,
            y: 0,
            w: 3840,
            h: 2160,
        };
        assert!(min_detectable_px(big, plan.grid) > MIN_DETECTABLE_PX_TARGET);
    }
}
