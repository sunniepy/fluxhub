//! S4-E 单/双列列表与焦点导航（§7B.3 / §12.8）。
//!
//! 视图层只渲染，几何与时序在这里结算：`double` 列数恒 2、卡宽=(W−g)/2，
//! i→(r,c) 换算、上下跨行左右换列、clamp/wrap 越界、上/下 1/3 边缘区才滚动居中。
//! 与 `kernel::input::feedback` 的滚动判定共用同一口径（EDGE_ZONE=1/3，容差 8px）。
use crate::kernel::input::feedback::{CENTER_TOLERANCE_PX, EDGE_ZONE};
use crate::kernel::storage::Storage;
use crate::seam::source::SourceBrand;
use serde::{Deserialize, Serialize};

pub const STATE_KEY: &str = "list.layout";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ListLayout {
    Single,
    Double,
}

impl ListLayout {
    pub fn as_str(self) -> &'static str {
        match self {
            ListLayout::Single => "single",
            ListLayout::Double => "double",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "single" => Some(Self::Single),
            "double" => Some(Self::Double),
            _ => None,
        }
    }
    /// 默认按源：直播(M3U/XTream)=single、本地/书籍/图集/点播=double（§7B.3）。
    pub fn default_for(brand: SourceBrand) -> Self {
        match brand {
            SourceBrand::M3u | SourceBrand::Xtream => Self::Single,
            SourceBrand::TvBox | SourceBrand::LibreTv | SourceBrand::Local => Self::Double,
        }
    }
    pub fn columns(self) -> u32 {
        match self {
            ListLayout::Single => 1,
            ListLayout::Double => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EdgeBehavior {
    Clamp,
    Wrap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavDir {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy)]
pub struct Breakpoint {
    pub min_width: f64,
    pub gap: f64,
}

/// 断点 g = 24/16/16/12/8（由宽到窄匹配第一个命中的）。
pub const BREAKPOINTS: &[Breakpoint] = &[
    Breakpoint {
        min_width: 1600.0,
        gap: 24.0,
    },
    Breakpoint {
        min_width: 1280.0,
        gap: 16.0,
    },
    Breakpoint {
        min_width: 1024.0,
        gap: 16.0,
    },
    Breakpoint {
        min_width: 768.0,
        gap: 12.0,
    },
    Breakpoint {
        min_width: 0.0,
        gap: 8.0,
    },
];

pub fn gap_for(width: f64) -> f64 {
    BREAKPOINTS
        .iter()
        .find(|b| width >= b.min_width)
        .map(|b| b.gap)
        .unwrap_or(8.0)
}

pub fn card_width(container_w: f64, gap: f64) -> f64 {
    (container_w - gap) / 2.0
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl CardRect {
    pub fn center_y(&self) -> f64 {
        self.y + self.h / 2.0
    }
}

pub struct LayoutState {
    pub layout: ListLayout,
    pub edge: EdgeBehavior,
    pub len: usize,
    pub focus: usize,
    pub container_w: f64,
    pub viewport_h: f64,
    pub card_h: f64,
    /// 列表上方固定内容（顶栏/搜索区）高度，参与焦点居中的坐标换算。
    pub content_top: f64,
    pub scroll_y: f64,
    pub gap: f64,
    pub nav_steps: usize,
    pub max_center_offset_px: f64,
}

impl LayoutState {
    pub fn new(
        layout: ListLayout,
        len: usize,
        container_w: f64,
        viewport_h: f64,
        card_h: f64,
    ) -> Self {
        let mut s = Self {
            layout,
            edge: EdgeBehavior::Clamp,
            len,
            focus: 0,
            container_w,
            viewport_h,
            card_h,
            content_top: 0.0,
            scroll_y: 0.0,
            gap: gap_for(container_w),
            nav_steps: 0,
            max_center_offset_px: 0.0,
        };
        s.ensure_visible(); // 首个焦点无条件居中
        s
    }

    /// 设置内容上边距后重新居中（首个焦点也要居中，否则顶部内容滚不出负偏移）。
    pub fn set_content_top(&mut self, top: f64) {
        self.content_top = top;
        self.scroll_y = 0.0;
        self.focus = 0;
        self.nav_steps = 0;
        self.max_center_offset_px = 0.0;
        self.ensure_visible();
    }

    pub fn set_layout(&mut self, layout: ListLayout) {
        self.layout = layout;
        self.focus = 0;
        self.scroll_y = 0.0;
        self.nav_steps = 0;
        self.max_center_offset_px = 0.0;
        self.ensure_visible();
    }

    /// 持久化 `state_set key=list.layout`（规格 §7B.3）；用内核 storage 的 state 域。
    pub fn persist(&self, storage: &Storage) -> Result<(), String> {
        storage
            .ns_set("state", STATE_KEY, self.layout.as_str())
            .map_err(|e| e.to_string())
    }

    pub fn restore(
        storage: &Storage,
        layout: ListLayout,
        len: usize,
        w: f64,
        h: f64,
        card_h: f64,
    ) -> Self {
        let mut s = Self::new(layout, len, w, h, card_h);
        if let Ok(Some(v)) = storage.ns_get("state", STATE_KEY) {
            if let Some(l) = ListLayout::parse(&v) {
                s.set_layout(l);
            }
        }
        s
    }

    pub fn row_col(&self, i: usize) -> (usize, usize) {
        match self.layout {
            ListLayout::Single => (i, 0),
            ListLayout::Double => (i / 2, i % 2),
        }
    }

    pub fn rect_of(&self, i: usize) -> CardRect {
        let (r, c) = self.row_col(i);
        let y = self.content_top + r as f64 * self.card_h;
        match self.layout {
            ListLayout::Single => CardRect {
                x: 0.0,
                y,
                w: self.container_w,
                h: self.card_h,
            },
            ListLayout::Double => {
                let cw = card_width(self.container_w, self.gap);
                CardRect {
                    x: c as f64 * (cw + self.gap),
                    y,
                    w: cw,
                    h: self.card_h,
                }
            }
        }
    }

    /// 上下跨行 ±2、左右换列 ±1；single 只有 ±1，左右不动。
    pub fn nav(&mut self, dir: NavDir) -> usize {
        let step: i64 = match (self.layout, dir) {
            (ListLayout::Double, NavDir::Down) => 2,
            (ListLayout::Double, NavDir::Up) => -2,
            (ListLayout::Double, NavDir::Right) => 1,
            (ListLayout::Double, NavDir::Left) => -1,
            (ListLayout::Single, NavDir::Down) => 1,
            (ListLayout::Single, NavDir::Up) => -1,
            (ListLayout::Single, NavDir::Left | NavDir::Right) => 0,
        };
        if step == 0 {
            return self.focus;
        }
        let len = self.len.max(1) as i64;
        let raw = self.focus as i64 + step;
        self.focus = if raw < 0 || raw >= len {
            match self.edge {
                EdgeBehavior::Clamp => self.focus, // 首末越界 focusId 不变
                EdgeBehavior::Wrap => raw.rem_euclid(len) as usize,
            }
        } else {
            raw as usize
        };
        self.nav_steps += 1;
        self.ensure_visible();
        let off = self.focus_center_offset();
        if off > self.max_center_offset_px {
            self.max_center_offset_px = off;
        }
        self.focus
    }

    /// 焦点进上/下 1/3 边缘区才滚动居中，中间 1/3 不动。
    pub fn ensure_visible(&mut self) -> bool {
        if self.len == 0 {
            return false;
        }
        let cy = self.rect_of(self.focus).center_y();
        let local = cy - self.scroll_y;
        let top = self.viewport_h * EDGE_ZONE;
        let bottom = self.viewport_h * (1.0 - EDGE_ZONE);
        if local < top || local > bottom {
            self.scroll_y = (cy - self.viewport_h / 2.0).max(0.0);
            return true;
        }
        false
    }

    pub fn focus_center_offset(&self) -> f64 {
        if self.len == 0 {
            return 0.0;
        }
        (self.rect_of(self.focus).center_y() - self.scroll_y - self.viewport_h / 2.0).abs()
    }

    pub fn within_tolerance(&self) -> bool {
        self.max_center_offset_px <= CENTER_TOLERANCE_PX
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gap_breakpoints_are_exact() {
        assert_eq!(gap_for(1920.0), 24.0);
        assert_eq!(gap_for(1280.0), 16.0);
        assert_eq!(gap_for(1024.0), 16.0);
        assert_eq!(gap_for(800.0), 12.0);
        assert_eq!(gap_for(600.0), 8.0);
    }
}
