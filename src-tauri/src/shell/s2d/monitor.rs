//! 多显示器摆放：**按「鼠标所在那块屏」居中**，不是按整屏并集居中。
//!
//! 为什么必须这么做：X 的 root 窗口是**所有显示器的并集**。双屏并排时并集是
//! 3840×1080，按它居中算出来的窗口正好落在两块屏的接缝上——一半画面在这块屏、
//! 一半在那块屏，用户看到的是「播放器被劈成两半」。这不是渲染问题（窗口是一个
//! 可绘制对象，像素读回来是完整的），是**摆放策略**问题。
//!
//! 判据可验性：RandR 1.5 的 monitor 列表能给出每块屏的矩形（含 `xrandr --setmonitor`
//! 造的虚拟屏），所以「落在哪块屏里」可以只用矩形包含关系判定，不需要真两物理屏。
use crate::shell::hole::PhysicalRect;

/// 把 `w`×`h` 的窗口居中放进 `area`，并保证不超出该区域。
///
/// 纯函数：不连 X，便于单测（多屏的坐标空间就是几个矩形，没什么比断言更可靠）。
pub fn center_in(area: PhysicalRect, w: i32, h: i32) -> PhysicalRect {
    let w = w.clamp(1, area.w.max(1));
    let h = h.clamp(1, area.h.max(1));
    PhysicalRect {
        x: area.x + (area.w - w) / 2,
        y: area.y + (area.h - h) / 2,
        w,
        h,
    }
}

/// 点 `(x, y)` 落在哪个矩形里（含边界；半开区间，避免两块屏共边时算两个）。
pub fn rect_contains(r: &PhysicalRect, x: i32, y: i32) -> bool {
    x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}

/// 从一堆显示器里挑一块：包含指针的那块；多块都包含时取**面积最小**的
/// （`xrandr --setmonitor` 造的虚拟屏会和整屏 monitor 重叠，小的是更具体的那块）。
/// 指针不在任何一块里（多屏之间的缝隙/脏坐标）→ 退回 `primary` → 再退回第一块。
pub fn pick_monitor(
    monitors: &[(PhysicalRect, bool)],
    pointer: Option<(i32, i32)>,
) -> Option<PhysicalRect> {
    if monitors.is_empty() {
        return None;
    }
    if let Some((px, py)) = pointer {
        let mut best: Option<PhysicalRect> = None;
        for (r, _) in monitors {
            if rect_contains(r, px, py) {
                let better = best.map_or(true, |b| r.w * r.h < b.w * b.h);
                if better {
                    best = Some(*r);
                }
            }
        }
        if let Some(r) = best {
            return Some(r);
        }
    }
    monitors
        .iter()
        .find(|(_, primary)| *primary)
        .map(|(r, _)| *r)
        .or_else(|| monitors.first().map(|(r, _)| *r))
}

#[cfg(target_os = "linux")]
mod x11 {
    use super::pick_monitor;
    use crate::shell::hole::PhysicalRect;
    use x11rb::connection::Connection;
    use x11rb::protocol::randr::ConnectionExt as _;
    use x11rb::protocol::xproto::ConnectionExt as _;

    /// 查 RandR 1.5 的 monitor 列表 + 指针位置，返回当前该用的显示器矩形。
    ///
    /// 失败（老 X server 没有 RandR 1.5 / 只有一块屏但没声明 monitor）一律返回 `None`，
    /// 调用方退回整屏——多屏摆放是优化，不该让播放起不来。
    pub fn pointer_monitor() -> Option<PhysicalRect> {
        let (conn, n) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots.get(n)?.root;
        // GetMonitors 是 RandR 1.5 才有的请求：低于 1.5 的服务器直接放弃，
        // 退回「按整屏摆放」——多屏摆放是优化，不该让播放起不来。
        let ver = conn.randr_query_version(1, 5).ok()?.reply().ok()?;
        if (ver.major_version, ver.minor_version) < (1, 5) {
            return None;
        }
        let monitors = conn.randr_get_monitors(root, true).ok()?.reply().ok()?;
        let list: Vec<(PhysicalRect, bool)> = monitors
            .monitors
            .iter()
            .map(|m| {
                (
                    PhysicalRect {
                        x: m.x as i32,
                        y: m.y as i32,
                        w: m.width as i32,
                        h: m.height as i32,
                    },
                    m.primary,
                )
            })
            .collect();
        let pointer = conn
            .query_pointer(root)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|p| (p.root_x as i32, p.root_y as i32));
        pick_monitor(&list, pointer)
    }
}

#[cfg(target_os = "linux")]
pub use x11::pointer_monitor;

#[cfg(not(target_os = "linux"))]
pub fn pointer_monitor() -> Option<PhysicalRect> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: i32, y: i32, w: i32, h: i32) -> PhysicalRect {
        PhysicalRect { x, y, w, h }
    }

    #[test]
    fn centers_inside_one_monitor() {
        let got = center_in(r(0, 0, 1920, 1080), 1280, 720);
        assert_eq!(got, r(320, 180, 1280, 720));
    }

    #[test]
    fn second_monitor_uses_its_own_origin() {
        // 右屏从 x=1920 开始：居中必须落在右屏里，不能跨到左屏。
        let area = r(1920, 0, 1920, 1080);
        let got = center_in(area, 1280, 720);
        assert_eq!(got, r(2240, 180, 1280, 720));
        assert!(got.x >= area.x && got.x + got.w <= area.x + area.w);
    }

    #[test]
    fn oversized_window_is_clamped_to_the_monitor() {
        // 4K 素材放到 1080p 屏上：不能撑破屏（否则右边/下边会被裁掉）。
        let got = center_in(r(0, 0, 1920, 1080), 3840, 2160);
        assert_eq!(got, r(0, 0, 1920, 1080));
    }

    #[test]
    fn picks_the_monitor_under_the_pointer() {
        let mons = vec![(r(0, 0, 1920, 1080), true), (r(1920, 0, 1920, 1080), false)];
        assert_eq!(
            pick_monitor(&mons, Some((2500, 500))),
            Some(r(1920, 0, 1920, 1080))
        );
        assert_eq!(
            pick_monitor(&mons, Some((10, 10))),
            Some(r(0, 0, 1920, 1080))
        );
    }

    #[test]
    fn overlapping_virtual_monitor_prefers_the_smallest() {
        // `xrandr --setmonitor` 造的双屏会与「整屏 monitor」重叠：要选更具体的小块。
        let mons = vec![
            (r(0, 0, 2880, 1920), true),
            (r(0, 0, 1440, 1920), false),
            (r(1440, 0, 1440, 1920), false),
        ];
        assert_eq!(
            pick_monitor(&mons, Some((2000, 900))),
            Some(r(1440, 0, 1440, 1920))
        );
        assert_eq!(
            pick_monitor(&mons, Some((200, 900))),
            Some(r(0, 0, 1440, 1920))
        );
    }

    #[test]
    fn falls_back_to_primary_then_first_when_pointer_is_outside() {
        let mons = vec![(r(0, 0, 100, 100), false), (r(500, 0, 100, 100), true)];
        assert_eq!(pick_monitor(&mons, None), Some(r(500, 0, 100, 100)));
        assert_eq!(
            pick_monitor(&mons, Some((-50, -50))),
            Some(r(500, 0, 100, 100))
        );
        assert_eq!(pick_monitor(&[], None), None);
    }
}
