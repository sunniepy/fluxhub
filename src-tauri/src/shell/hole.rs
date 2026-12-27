//! S2-B：洞矩形同步（§8.2 S2-B 行）。
//! 验收：DPI 换算正确、错位 ≤4px、无桌面透出；B→A 洞底 0ms / alpha=1（O6）。
//! 视图层只渲染，不算几何——本模块是唯一决策源。
use serde::Serialize;

/// 逻辑矩形（CSS px，与 WebView 布局坐标同系）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// 物理矩形（设备 px，喂给原生洞窗口）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// DPI 换算：四舍五入，不截断（截断会造成 1px 桌面透出缝）。
pub fn to_physical(r: &LogicalRect, scale: f64) -> PhysicalRect {
    debug_assert!(scale > 0.0, "scale must be positive");
    PhysicalRect {
        x: (r.x * scale).round() as i32,
        y: (r.y * scale).round() as i32,
        w: (r.w * scale).round() as i32,
        h: (r.h * scale).round() as i32,
    }
}

/// 错位度量：两矩形四角最大距离（物理 px）。
pub fn misalignment_px(a: &PhysicalRect, b: &PhysicalRect) -> f64 {
    let corners = |r: &PhysicalRect| {
        [
            (r.x as f64, r.y as f64),
            ((r.x + r.w) as f64, r.y as f64),
            (r.x as f64, (r.y + r.h) as f64),
            ((r.x + r.w) as f64, (r.y + r.h) as f64),
        ]
    };
    let (ca, cb) = (corners(a), corners(b));
    ca.iter()
        .zip(cb.iter())
        .map(|((ax, ay), (bx, by))| ((ax - bx).powi(2) + (ay - by).powi(2)).sqrt())
        .fold(0.0_f64, f64::max)
}

/// 门禁：错位 ≤4px（S2-B 验收句）。
pub fn misalignment_ok(a: &PhysicalRect, b: &PhysicalRect) -> bool {
    misalignment_px(a, b) <= 4.0
}

/// 洞底 alpha=1 不变量（O6：B→A 洞底 0ms / alpha=1 / 不丢焦点）。
pub const HOLE_BOTTOM_ALPHA: f64 = 1.0;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HoleContract {
    pub rect: PhysicalRect,
    pub bottom_alpha: f64,
}

impl HoleContract {
    pub fn new(r: &LogicalRect, scale: f64) -> Self {
        Self {
            rect: to_physical(r, scale),
            bottom_alpha: HOLE_BOTTOM_ALPHA,
        }
    }
}

/// 2 帧解锁状态机：几何变化后必须连续 2 帧（RAF tick）稳定才允许重锁洞，
/// 防止布局抖动期把洞贴到中间态（无桌面透出）。
#[derive(Debug, Clone, PartialEq)]
pub enum FrameSync {
    /// 已锁定（洞与布局一致）。
    Locked { rect: LogicalRect },
    /// 重同步中：剩余稳定帧数（2 → 1 → 0 重锁）。
    Resyncing {
        target: LogicalRect,
        stable_frames: u32,
    },
}
pub const UNLOCK_FRAMES: u32 = 2;

impl FrameSync {
    pub fn locked_at(rect: LogicalRect) -> Self {
        Self::Locked { rect }
    }

    /// 布局报告新矩形。与锁定态相同 → 忽略；不同 → 进入重同步。
    pub fn report(&mut self, rect: LogicalRect) {
        *self = match self {
            FrameSync::Locked { rect: cur } if cur == &rect => self.clone(),
            _ => FrameSync::Resyncing {
                target: rect,
                stable_frames: 0,
            },
        };
    }

    /// 渲染帧 tick：当帧与目标一致计 1 稳定帧；满 2 帧重锁。
    /// 当帧仍是旧布局（切换过渡中）不计数，也不改 target——
    /// target 由 `report()` 唯一决定。
    pub fn tick(&mut self, current: LogicalRect) {
        if let FrameSync::Resyncing {
            target,
            stable_frames,
        } = self.clone()
        {
            if current == target {
                let n = stable_frames + 1;
                if n >= UNLOCK_FRAMES {
                    *self = FrameSync::Locked { rect: target };
                } else {
                    *self = FrameSync::Resyncing {
                        target,
                        stable_frames: n,
                    };
                }
            }
        }
    }

    pub fn is_locked(&self) -> bool {
        matches!(self, FrameSync::Locked { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpi_conversion_rounds_not_truncates() {
        let r = LogicalRect {
            x: 100.4,
            y: 20.6,
            w: 800.0,
            h: 450.0,
        };
        let p = to_physical(&r, 1.25);
        assert_eq!(
            p,
            PhysicalRect {
                x: 126,
                y: 26,
                w: 1000,
                h: 563
            }
        ); // 100.4*1.25=125.5→126
    }

    #[test]
    fn dpi_scale_2_double_precision() {
        let r = LogicalRect {
            x: 0.0,
            y: 0.0,
            w: 640.0,
            h: 360.0,
        };
        assert_eq!(
            to_physical(&r, 2.0),
            PhysicalRect {
                x: 0,
                y: 0,
                w: 1280,
                h: 720
            }
        );
    }

    #[test]
    fn misalignment_gate_4px() {
        let a = PhysicalRect {
            x: 100,
            y: 100,
            w: 800,
            h: 450,
        };
        let b3 = PhysicalRect {
            x: 103,
            y: 100,
            w: 800,
            h: 450,
        }; // 3px 平移
        assert!(misalignment_ok(&a, &b3));
        let b5 = PhysicalRect {
            x: 105,
            y: 100,
            w: 800,
            h: 450,
        }; // 5px 平移
        assert!(!misalignment_ok(&a, &b5));
    }

    #[test]
    fn hole_bottom_alpha_is_one() {
        let c = HoleContract::new(
            &LogicalRect {
                x: 0.0,
                y: 0.0,
                w: 1280.0,
                h: 720.0,
            },
            2.0,
        );
        assert_eq!(c.bottom_alpha, 1.0);
    }

    #[test]
    fn frame_sync_requires_two_stable_frames() {
        let old = LogicalRect {
            x: 0.0,
            y: 0.0,
            w: 1280.0,
            h: 720.0,
        };
        let new = LogicalRect {
            x: 0.0,
            y: 0.0,
            w: 1280.0,
            h: 600.0,
        };
        let mut fs = FrameSync::locked_at(old);
        fs.report(new);
        assert!(!fs.is_locked());
        fs.tick(old); // 目标尚未稳定（仍在画旧布局）
        assert!(!fs.is_locked());
        fs.tick(new);
        assert!(!fs.is_locked(), "1 stable frame is not enough");
        fs.tick(new);
        assert!(fs.is_locked(), "2 stable frames must relock");
    }

    #[test]
    fn frame_sync_recounts_on_layout_jitter() {
        let old = LogicalRect {
            x: 0.0,
            y: 0.0,
            w: 1000.0,
            h: 600.0,
        };
        let mid = LogicalRect {
            x: 0.0,
            y: 0.0,
            w: 1100.0,
            h: 600.0,
        };
        let fin = LogicalRect {
            x: 0.0,
            y: 0.0,
            w: 1280.0,
            h: 600.0,
        };
        let mut fs = FrameSync::locked_at(old);
        fs.report(fin);
        fs.tick(fin); // 1 帧
        fs.report(mid); // 抖动
        fs.tick(mid); // 重计 1
        fs.tick(mid); // 重计 2 → 锁
        assert!(fs.is_locked());
    }
}
