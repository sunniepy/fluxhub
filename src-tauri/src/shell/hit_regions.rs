//! 点击穿透区域的共享解析与几何求解。
//!
//! 契约：`regions` 是窗口内容区（CSS 逻辑像素）里的矩形覆盖清单；空数组表示
//! 清空覆盖、窗口整块捕获输入。列表里的矩形是增量覆盖：
//! - `passthrough: true`：从窗口输入捕获区里挖掉这块（点击穿透）；
//! - `passthrough: false`：在挖掉的区域内补回可点击的捕获岛。
//!
//! 求解结果 `capture_rects` 是「窗口仍需捕获输入」的设备像素矩形集合；没有
//! 实现窗口输入形状的壳只能如实返回 `applied: false`，不能假报已应用。
//! 把逻辑坐标换算成设备像素、裁剪到窗口边界、补集与捕获岛覆盖都在这里做，
//! 各壳只负责把结果交给自己的窗口形状 API。

use serde_json::Value;

/// 防御异常清单导致网格爆炸；正常页面一次上报的交互说明远小于这个数。
pub const MAX_REGIONS: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub struct HitRegion {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub passthrough: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Clone, Copy)]
struct IntRect {
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
}

impl IntRect {
    fn covers(&self, x1: i32, y1: i32, x2: i32, y2: i32) -> bool {
        self.x1 <= x1 && x2 <= self.x2 && self.y1 <= y1 && y2 <= self.y2
    }
}

fn finite_number(obj: &Value, key: &str, index: usize) -> Result<f64, String> {
    obj.get(key)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("set_hit_regions: regions[{index}].rect.{key} 必须是有限数字"))
}

/// 解析并校验 `{ regions: HitRegion[] }`。`passthrough` 缺省按 false 处理，
/// 但显式传了非布尔值会报错，避免前端把值写成字符串却被静默当成捕获区。
pub fn parse(args: &Value) -> Result<Vec<HitRegion>, String> {
    let regions = args
        .get("regions")
        .and_then(Value::as_array)
        .ok_or_else(|| "set_hit_regions: regions 必须是数组".to_string())?;
    if regions.len() > MAX_REGIONS {
        return Err(format!(
            "set_hit_regions: regions 最多 {MAX_REGIONS} 项，收到 {}",
            regions.len()
        ));
    }
    let mut out = Vec::with_capacity(regions.len());
    for (index, item) in regions.iter().enumerate() {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| format!("set_hit_regions: regions[{index}].id 必须是非空字符串"))?
            .to_string();
        let rect = item
            .get("rect")
            .filter(|v| v.is_object())
            .ok_or_else(|| format!("set_hit_regions: regions[{index}].rect 必须是对象"))?;
        let x = finite_number(rect, "x", index)?;
        let y = finite_number(rect, "y", index)?;
        let width = finite_number(rect, "width", index)?;
        let height = finite_number(rect, "height", index)?;
        if width <= 0.0 || height <= 0.0 {
            return Err(format!(
                "set_hit_regions: regions[{index}].rect 宽高必须大于 0"
            ));
        }
        let passthrough = match item.get("passthrough") {
            None => false,
            Some(v) => v.as_bool().ok_or_else(|| {
                format!("set_hit_regions: regions[{index}].passthrough 必须是布尔值")
            })?,
        };
        out.push(HitRegion {
            id,
            x,
            y,
            width,
            height,
            passthrough,
        });
    }
    Ok(out)
}

fn to_int_rect(region: &HitRegion, scale: f64, client_w: i32, client_h: i32) -> Option<IntRect> {
    let x1 = (region.x * scale).round() as i32;
    let y1 = (region.y * scale).round() as i32;
    let x2 = ((region.x + region.width) * scale).round() as i32;
    let y2 = ((region.y + region.height) * scale).round() as i32;
    let x1 = x1.clamp(0, client_w);
    let y1 = y1.clamp(0, client_h);
    let x2 = x2.clamp(0, client_w);
    let y2 = y2.clamp(0, client_h);
    (x2 > x1 && y2 > y1).then_some(IntRect { x1, y1, x2, y2 })
}

/// 求窗口仍应捕获输入的区域（设备像素）。`scale` 非法时回退 1.0。
pub fn capture_rects(
    client_w: i32,
    client_h: i32,
    scale: f64,
    regions: &[HitRegion],
) -> Vec<CaptureRect> {
    let cw = client_w.max(0);
    let ch = client_h.max(0);
    if cw == 0 || ch == 0 {
        return Vec::new();
    }
    let full = CaptureRect {
        x: 0,
        y: 0,
        w: cw,
        h: ch,
    };
    if regions.is_empty() {
        return vec![full];
    }
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let mut holes = Vec::new();
    let mut islands = Vec::new();
    for region in regions {
        if let Some(rect) = to_int_rect(region, scale, cw, ch) {
            if region.passthrough {
                holes.push(rect);
            } else {
                islands.push(rect);
            }
        }
    }
    // 没有任何穿透洞时，捕获岛不会改变整窗捕获的结果。
    if holes.is_empty() {
        return vec![full];
    }

    let mut xs = vec![0, cw];
    let mut ys = vec![0, ch];
    for rect in holes.iter().chain(islands.iter()) {
        xs.push(rect.x1);
        xs.push(rect.x2);
        ys.push(rect.y1);
        ys.push(rect.y2);
    }
    xs.sort_unstable();
    xs.dedup();
    ys.sort_unstable();
    ys.dedup();

    struct OpenRun {
        x1: i32,
        x2: i32,
        y1: i32,
        y2: i32,
    }
    let mut open: Vec<OpenRun> = Vec::new();
    let mut out: Vec<CaptureRect> = Vec::new();
    for y_pair in ys.windows(2) {
        let (y1, y2) = (y_pair[0], y_pair[1]);
        if y2 <= y1 {
            continue;
        }
        let mut runs: Vec<(i32, i32)> = Vec::new();
        let mut run_start: Option<i32> = None;
        for x_pair in xs.windows(2) {
            let (x1, x2) = (x_pair[0], x_pair[1]);
            if x2 <= x1 {
                continue;
            }
            let hole = holes.iter().any(|r| r.covers(x1, y1, x2, y2));
            let island = islands.iter().any(|r| r.covers(x1, y1, x2, y2));
            let capture = island || !hole;
            match (capture, run_start) {
                (true, None) => run_start = Some(x1),
                (false, Some(start)) => {
                    runs.push((start, x1));
                    run_start = None;
                }
                _ => {}
            }
        }
        if let Some(start) = run_start {
            runs.push((start, cw));
        }

        let mut next_open = Vec::new();
        for mut run in open.drain(..) {
            if let Some(pos) = runs
                .iter()
                .position(|(x1, x2)| *x1 == run.x1 && *x2 == run.x2)
            {
                runs.remove(pos);
                run.y2 = y2;
                next_open.push(run);
            } else {
                out.push(CaptureRect {
                    x: run.x1,
                    y: run.y1,
                    w: run.x2 - run.x1,
                    h: run.y2 - run.y1,
                });
            }
        }
        for (x1, x2) in runs {
            next_open.push(OpenRun {
                x1,
                x2,
                y1,
                y2,
            });
        }
        open = next_open;
    }
    for run in open {
        out.push(CaptureRect {
            x: run.x1,
            y: run.y1,
            w: run.x2 - run.x1,
            h: run.y2 - run.y1,
        });
    }
    out.sort_unstable_by_key(|r| (r.y, r.x));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn region(id: &str, x: f64, y: f64, width: f64, height: f64, passthrough: bool) -> HitRegion {
        HitRegion {
            id: id.into(),
            x,
            y,
            width,
            height,
            passthrough,
        }
    }

    fn area(rects: &[CaptureRect]) -> i64 {
        rects.iter().map(|r| r.w as i64 * r.h as i64).sum()
    }

    #[test]
    fn parse_accepts_valid_regions_and_defaults_passthrough_false() {
        let parsed = parse(&json!({
            "regions": [
                { "id": "osd", "rect": { "x": 1, "y": 2, "width": 30, "height": 40 }, "passthrough": true },
                { "id": "btn", "rect": { "x": 5, "y": 6, "width": 7, "height": 8 } }
            ]
        }))
        .unwrap();
        assert_eq!(parsed.len(), 2);
        assert!(parsed[0].passthrough);
        assert!(!parsed[1].passthrough);
        assert_eq!(parsed[1].height, 8.0);
    }

    #[test]
    fn parse_rejects_bad_shapes() {
        for bad in [
            json!({}),
            json!({ "regions": "x" }),
            json!({ "regions": [{ "rect": { "x": 0, "y": 0, "width": 1, "height": 1 } }] }),
            json!({ "regions": [{ "id": " ", "rect": { "x": 0, "y": 0, "width": 1, "height": 1 } }] }),
            json!({ "regions": [{ "id": "a", "rect": { "x": 0, "y": 0, "width": 0, "height": 1 } }] }),
            json!({ "regions": [{ "id": "a", "rect": { "x": 0, "y": 0, "width": 1, "height": 1 }, "passthrough": "yes" }] }),
        ] {
            assert!(parse(&bad).is_err(), "should reject {bad}");
        }
    }

    #[test]
    fn empty_list_means_full_window_capture() {
        let rects = capture_rects(800, 600, 1.0, &[]);
        assert_eq!(
            rects,
            vec![CaptureRect {
                x: 0,
                y: 0,
                w: 800,
                h: 600
            }]
        );
    }

    #[test]
    fn passthrough_hole_is_cut_out_and_island_is_restored() {
        let regions = [
            region("hole", 100.0, 100.0, 200.0, 100.0, true),
            region("island", 150.0, 120.0, 50.0, 40.0, false),
        ];
        let rects = capture_rects(500, 400, 1.0, &regions);
        // 500*400 = 200000；挖掉 200*100=20000；补回 50*40=2000。
        assert_eq!(area(&rects), 200_000 - 20_000 + 2_000);
        // 捕获岛内部不再被挖掉。
        assert!(rects.iter().any(|r| r.x <= 160 && r.y <= 130 && r.x + r.w >= 190 && r.y + r.h >= 150));
    }

    #[test]
    fn scale_and_clamping_are_applied() {
        let regions = [region("edge", -10.0, -10.0, 60.0, 60.0, true)];
        let rects = capture_rects(200, 200, 2.0, &regions);
        // 逻辑 (0..50, 0..50) → 设备 (0..100, 0..100) 被挖掉。
        assert_eq!(area(&rects), 40_000 - 10_000);
        assert!(rects.iter().all(|r| r.x >= 0 && r.y >= 0 && r.x + r.w <= 200 && r.y + r.h <= 200));
    }

    #[test]
    fn capture_island_outside_holes_is_a_noop() {
        let regions = [
            region("hole", 0.0, 0.0, 100.0, 100.0, true),
            region("island", 120.0, 0.0, 50.0, 50.0, false),
        ];
        let rects = capture_rects(300, 300, 1.0, &regions);
        assert_eq!(area(&rects), 90_000 - 10_000);
    }

    #[test]
    fn fully_passthrough_client_can_yield_no_capture_rects() {
        let regions = [region("all", 0.0, 0.0, 300.0, 200.0, true)];
        assert!(capture_rects(300, 200, 1.0, &regions).is_empty());
    }
}