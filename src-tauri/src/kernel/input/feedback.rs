//! S3 第 ④ 层「反馈层」的**视图侧**（§7A.8 五层调度 / §7A.9 三输入状态语汇 / §7A.13 令牌）。
//!
//! 之前 S3 只做到第 ③ 层：`policy` 决定哪些动作送业务、`tri_state` 把三个 ID 钉死，
//! 但「用户看见什么」还缺一环。这里补的就是那一环，三条硬规则：
//!
//! 1. **三套视觉分离**：鼠标＝hover 浮态 + 悬浮提示（禁用变灰不响应）；
//!    键盘＝执行动作不改光标、可选短暂 toast + 快捷键提示条；
//!    遥控＝焦点环 + 焦点平滑移动 + 面板跟随滚动，焦点不能进禁用控件。
//! 2. **同一时刻只有一个有效焦点环**：环只按 `focusId` 画，且仅
//!    `focus_ring_visible(mode, ring_enabled)` 为真、节点不是洞时画一条。
//!    hover 与 focus 可以同时存在，但 hover 只改衬底/气泡，绝不画第二个环。
//! 3. **视图层只渲染、不算几何**：本模块把几何/时序全部结算成可序列化的
//!    `FeedbackOp`（供双壳体共用同一 Svelte bundle 直接绘制），
//!    前端不参与「该滚多少」「该不该画环」的判断。
//!
//! 时间戳一律由调用方注入（u64 ms），状态机确定性可测。
use super::action::SourceMark;
use super::tri_state::focus_ring_visible;
use crate::kernel::device_profile::InputMode;
use serde::Serialize;
use std::collections::BTreeMap;

// ---------------------------------------------------------------------------
// 规格常量（§7A.13 动效/令牌、§7A.4 控制条、§12.8 面板滚动）
// ---------------------------------------------------------------------------

/// hover 淡入 H（§7A.13 动效表 / §7A.4 hover 120ms）。
pub const HOVER_IN_MS: u64 = 120;
/// 焦点移动 F（平滑移动 160ms，缓动 E=cubic-bezier(.2,.8,.2,1)）。
pub const FOCUS_MOVE_MS: u64 = 160;
/// 鼠标怠速 2s 后控制条淡出。
pub const BAR_IDLE_MS: u64 = 2000;
/// 淡出 300ms。
pub const BAR_FADE_MS: u64 = 300;
/// 键盘 toast 停留时长。
pub const TOAST_MS: u64 = 1200;
/// 交互岛衬底：默认 .72 / hover·焦点共用 .88（§7A.4 数值纠偏③，双通道揭示信号）。
pub const ISLAND_ALPHA_DEFAULT: f32 = 0.72;
pub const ISLAND_ALPHA_ACTIVE: f32 = 0.88;
/// 焦点环：2px Acc、3px offset(F岛) / 2px(F板)、右上 8px 直角角标；禁 scale/双层阴影。
pub const RING_PX: u8 = 2;
pub const PAD_ISLAND_PX: u8 = 3;
pub const PAD_PANEL_PX: u8 = 2;
pub const CORNER_PX: u8 = 8;
/// 面板滚动：焦点进视口上/下 1/3 边缘区才滚动居中，中间 1/3 不动。
pub const EDGE_ZONE: f64 = 1.0 / 3.0;
/// 连续 20 次导航后焦点中心距视口中心容差（§12.8 / §9.7）。
pub const CENTER_TOLERANCE_PX: f64 = 8.0;

// ---------------------------------------------------------------------------
// 视图节点表（由前端视图层注册，反馈层只消费）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ViewRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl ViewRect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }
    pub fn center(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    /// 焦点平滑移动的逐帧插值（位置与尺寸一起动，尺寸不变时不产生形变）。
    pub fn lerp(from: ViewRect, to: ViewRect, t: f64) -> ViewRect {
        let f = |a: f64, b: f64| a + (b - a) * t;
        ViewRect {
            x: f(from.x, to.x),
            y: f(from.y, to.y),
            w: f(from.w, to.w),
            h: f(from.h, to.h),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum NodeRole {
    /// 交互岛（控制条/字幕/时间轴）——F岛环、洞内唯一可画环的地方。
    Island,
    /// 面板/列表卡——F板环。
    Panel,
    /// 视频洞：洞非焦点节点，洞内不画焦点环（§7A.9）。
    Hole,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ViewNode {
    pub id: String,
    pub rect: ViewRect,
    pub role: NodeRole,
    pub disabled: bool,
    pub tooltip: Option<String>,
    /// 导航顺序（BFS 序号），用于跳过禁用控件。
    pub order: u32,
}

impl ViewNode {
    pub fn island(id: &str, order: u32, rect: ViewRect, tooltip: Option<&str>) -> Self {
        Self {
            id: id.to_string(),
            rect,
            role: NodeRole::Island,
            disabled: false,
            tooltip: tooltip.map(|s| s.to_string()),
            order,
        }
    }
    pub fn panel(id: &str, order: u32, rect: ViewRect) -> Self {
        Self {
            id: id.to_string(),
            rect,
            role: NodeRole::Panel,
            disabled: false,
            tooltip: None,
            order,
        }
    }
    /// 洞不参与导航排序：order 放末尾，避免与交互岛的 order 撞键。
    pub fn hole(id: &str, rect: ViewRect) -> Self {
        Self {
            id: id.to_string(),
            rect,
            role: NodeRole::Hole,
            disabled: false,
            tooltip: None,
            order: u32::MAX,
        }
    }
    pub fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum FeedbackMode {
    Remote,
    Keyboard,
    Pointer,
    Touch,
}

/// 来源 → 三输入状态语汇（§7A.9）。新增设备只改这张表。
pub fn mode_for(source: SourceMark) -> FeedbackMode {
    match source {
        SourceMark::Mouse | SourceMark::Trackpad => FeedbackMode::Pointer,
        SourceMark::Touch => FeedbackMode::Touch,
        SourceMark::Keypad => FeedbackMode::Keyboard,
        SourceMark::RemoteG23Pro
        | SourceMark::Gamepad
        | SourceMark::Serial
        | SourceMark::HttpRemote
        | SourceMark::VoiceAsr => FeedbackMode::Remote,
    }
}

// ---------------------------------------------------------------------------
// 视图指令（唯一输出，前端按此绘制）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum BarState {
    /// 遥控模式常显，不走 2s 淡出。
    AlwaysVisible,
    /// hover 120ms 淡入。
    FadingIn,
    Idle,
    /// 鼠标态怠速 2s 后 300ms 淡出。
    FadingOut,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum FeedbackOp {
    /// 鼠标浮态：衬底 .72→.88、图标 T2→T1 双通道；tooltip 为悬浮提示。
    Hover {
        id: String,
        alpha: f32,
        tooltip: Option<String>,
        fade_ms: u64,
    },
    /// 禁用控件：变灰且不响应（无 tooltip、不提亮）。
    Disabled { id: String },
    /// 唯一焦点环（F岛/F板）。字段里没有 scale / 双层阴影 —— 规格明禁。
    FocusRing {
        id: String,
        island: bool,
        rect: ViewRect,
        ring_px: u8,
        pad_px: u8,
        corner_px: u8,
    },
    /// 焦点平滑移动：progress 由 160ms 缓动结算，前端只按 rect 画。
    FocusMove {
        from: ViewRect,
        to: ViewRect,
        progress: f32,
        duration_ms: u64,
    },
    /// 面板跟随滚动：只在焦点进入上/下 1/3 边缘区时给新 scroll_y。
    PanelScroll {
        scroll_y: f64,
        center_offset_px: f64,
    },
    /// 键盘态短暂 toast（执行动作不改光标）。
    Toast { text: String, show_ms: u64 },
    /// 快捷键提示条：外接键盘显示；触屏优先无 hover。
    HotkeyHint { visible: bool, keys: Vec<String> },
    /// 控制条显隐（遥控常显 / 鼠标 2s→300ms 淡出 / hover 120ms 淡入）。
    ControlBar {
        state: BarState,
        alpha: f32,
        fade_ms: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FeedbackFrame {
    pub ops: Vec<FeedbackOp>,
    /// 本帧有效焦点环数量：恒 0 或 1（门禁断言）。
    pub focus_ring_count: usize,
    /// 焦点中心距视口中心偏移（连续 20 次导航需 ≤8px）。
    pub focus_center_offset_px: f64,
}

/// §7A.8 快捷键提示表（与 normalize 的键表同源，此处只做展示）。
pub const HOTKEY_HINTS: &[&str] = &[
    "Space 播放/暂停",
    "M 静音",
    "←/→ 快退/快进",
    "N/P 上/下源",
    "F 全屏",
    "Ctrl+Space 语音搜索",
    "T 翻译开关",
    "Ctrl+O 打开文件",
    "H 帮助朗读",
];

/// cubic-bezier(.2,.8,.2,1)：先按 x 牛顿迭代解 t，再取 y。
/// 前端 CSS 用同一条曲线，这里结算出逐帧 progress，视图层只画不重算。
pub fn ease_focus(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    let (p1x, p1y, p2x, p2y) = (0.2, 0.8, 0.2, 1.0);
    let bez = |t: f64, a: f64, b: f64| -> f64 {
        3.0 * (1.0 - t) * (1.0 - t) * t * a + 3.0 * (1.0 - t) * t * t * b + t * t * t
    };
    let mut t = x;
    for _ in 0..12 {
        // d/dt B(t) = 3(1-t)^2 p1 + 6(1-t)t (p2-p1) + 3t^2 (1-p2)
        let d = 3.0 * (1.0 - t) * (1.0 - t) * p1x
            + 6.0 * (1.0 - t) * t * (p2x - p1x)
            + 3.0 * t * t * (1.0 - p2x);
        if d.abs() < 1e-9 {
            break;
        }
        t = (t - (bez(t, p1x, p2x) - x) / d).clamp(0.0, 1.0);
    }
    bez(t, p1y, p2y)
}

// ---------------------------------------------------------------------------
// 反馈层状态机
// ---------------------------------------------------------------------------

pub struct FeedbackLayer {
    mode: FeedbackMode,
    /// 焦点环开关 + 输入模式（沿用三态模块唯一的判定函数，不另立口径）。
    input_mode: InputMode,
    ring_enabled: bool,
    nodes: BTreeMap<u32, ViewNode>,
    focus_id: Option<String>,
    focus_from: Option<ViewRect>,
    focus_to: Option<ViewRect>,
    move_start_ms: u64,
    hover_id: Option<String>,
    hover_since_ms: u64,
    viewport_h: f64,
    scroll_y: f64,
    /// 待下发的滚动指令（只有焦点进边缘区才会置位，中间 1/3 不发）。
    scroll_pending: Option<f64>,
    bar_last_activity_ms: u64,
    /// 鼠标态淡出触发次数（遥控模式恒 0，§9.7 可测量项）。
    fade_out_events: u32,
    bar_was_fading_out: bool,
    toast: Option<(String, u64)>,
}

impl FeedbackLayer {
    pub fn new(source: SourceMark, input_mode: InputMode, ring_enabled: bool, now: u64) -> Self {
        Self {
            mode: mode_for(source),
            input_mode,
            ring_enabled,
            nodes: BTreeMap::new(),
            focus_id: None,
            focus_from: None,
            focus_to: None,
            move_start_ms: now,
            hover_id: None,
            hover_since_ms: now,
            viewport_h: 720.0,
            scroll_y: 0.0,
            scroll_pending: None,
            bar_last_activity_ms: now,
            fade_out_events: 0,
            bar_was_fading_out: false,
            toast: None,
        }
    }

    pub fn mode(&self) -> FeedbackMode {
        self.mode
    }

    pub fn set_mode(&mut self, source: SourceMark) {
        self.mode = mode_for(source);
    }

    pub fn set_ring_enabled(&mut self, on: bool) {
        self.ring_enabled = on;
    }

    pub fn set_viewport(&mut self, height: f64) {
        self.viewport_h = height.max(1.0);
    }

    pub fn fade_out_events(&self) -> u32 {
        self.fade_out_events
    }

    pub fn scroll_y(&self) -> f64 {
        self.scroll_y
    }

    /// 注册节点：order 冲突时自动顺延，绝不静默覆盖（洞与交互岛可能都从 0 起编号）。
    pub fn register(&mut self, mut node: ViewNode) {
        let mut key = node.order;
        while self.nodes.contains_key(&key) {
            key = key.wrapping_add(1);
        }
        node.order = key;
        self.nodes.insert(key, node);
    }

    pub fn node(&self, id: &str) -> Option<&ViewNode> {
        self.nodes.values().find(|n| n.id == id)
    }

    /// 焦点目标：由业务层导航后写入（反馈层不改 `focusId`，只读）。
    pub fn set_focus_target(&mut self, id: &str, now: u64) {
        // 先把节点数据拷出来，释放 self 的不可变借用再写字段（否则 E0506）。
        let Some((rect, disabled, role)) = self.node(id).map(|n| (n.rect, n.disabled, n.role))
        else {
            return;
        };
        if disabled || role == NodeRole::Hole {
            return; // 焦点无法移入禁用控件 / 洞非焦点节点
        }
        if self.focus_id.as_deref() == Some(id) {
            return;
        }
        let first_focus = self.focus_id.is_none();
        let from = self.focus_rect(now);
        self.focus_from = Some(from);
        self.focus_to = Some(rect);
        self.move_start_ms = now;
        self.focus_id = Some(id.to_string());
        if first_focus {
            // 首个焦点（列表打开/回到播放页）无条件居中：内容顶部还没滚动过，
            // 不先居中，后续「边缘区才滚」会把第一次导航留在半屏位置。
            self.scroll_y = (rect.center().1 - self.viewport_h / 2.0).max(0.0);
            self.scroll_pending = Some(self.scroll_y);
        } else {
            self.follow_scroll(rect);
        }
    }

    /// 按导航顺序找下一个可聚焦节点，跳过禁用控件与洞（§7A.9）。
    pub fn focus_next(&self, step: i32) -> Option<String> {
        let focusable: Vec<&ViewNode> = self
            .nodes
            .values()
            .filter(|n| !n.disabled && n.role != NodeRole::Hole)
            .collect();
        if focusable.is_empty() {
            return None;
        }
        let cur = self
            .focus_id
            .as_deref()
            .and_then(|id| focusable.iter().position(|n| n.id == id))
            .unwrap_or(0) as i32;
        let len = focusable.len() as i32;
        let next = (cur + step).rem_euclid(len);
        Some(focusable[next as usize].id.clone())
    }

    /// 面板跟随滚动：焦点进上/下 1/3 边缘区才滚动居中，中间 1/3 不动。
    fn follow_scroll(&mut self, rect: ViewRect) {
        let (_, cy) = rect.center();
        let local = cy - self.scroll_y;
        let top = self.viewport_h * EDGE_ZONE;
        let bottom = self.viewport_h * (1.0 - EDGE_ZONE);
        if local < top || local > bottom {
            self.scroll_y = (cy - self.viewport_h / 2.0).max(0.0);
            self.scroll_pending = Some(self.scroll_y);
        }
    }

    /// 指针移动：写 hover 起点（禁用控件不进浮态）。
    pub fn on_pointer_move(&mut self, id: &str, now: u64) {
        if self.mode == FeedbackMode::Remote || self.mode == FeedbackMode::Keyboard {
            return; // 键盘执行动作不改光标；遥控态无 hover
        }
        if self.hover_id.as_deref() != Some(id) {
            self.hover_id = Some(id.to_string());
            self.hover_since_ms = now;
        }
        self.bar_last_activity_ms = now;
    }

    pub fn on_pointer_leave(&mut self) {
        self.hover_id = None;
    }

    /// 控制条活动（鼠标移动/按键）：重置怠速起点。
    pub fn on_activity(&mut self, now: u64) {
        self.bar_last_activity_ms = now;
    }

    /// 业务动作通知：键盘态给短暂 toast，导航不弹 toast；**不改 hover**。
    pub fn note_action(&mut self, action_id: &str, now: u64) {
        self.on_activity(now);
        if self.mode == FeedbackMode::Keyboard && !action_id.starts_with("nav_") {
            self.toast = Some((action_id.to_string(), now));
        }
    }

    /// 当前焦点环几何（平滑插值后的当帧矩形）。
    pub fn focus_rect(&self, now: u64) -> ViewRect {
        let Some(to) = self.focus_to else {
            return ViewRect::new(0.0, 0.0, 0.0, 0.0);
        };
        let Some(from) = self.focus_from else {
            return to;
        };
        let elapsed = now.saturating_sub(self.move_start_ms);
        if elapsed >= FOCUS_MOVE_MS {
            return to;
        }
        ViewRect::lerp(from, to, ease_focus(elapsed as f64 / FOCUS_MOVE_MS as f64))
    }

    /// 焦点中心距视口中心偏移（用目标矩形判定，避免动画期间抖动）。
    pub fn focus_center_offset(&self) -> f64 {
        match self.focus_to {
            Some(r) => (r.center().1 - self.scroll_y - self.viewport_h / 2.0).abs(),
            None => 0.0,
        }
    }

    /// 结算一帧视图指令。`focus_id`/`hover_id` 由三态容器传入，反馈层只读。
    pub fn render(
        &mut self,
        tri_focus: Option<&str>,
        tri_hover: Option<&str>,
        now: u64,
    ) -> FeedbackFrame {
        self.record_fade_out(now);
        let mut ops = Vec::new();

        // —— ① 鼠标：hover 浮态 + 悬浮提示 / 禁用变灰不响应 ——
        // 三套视觉分离：遥控/键盘态不画 hover；触屏优先无 hover（§7A.9）。
        if self.mode == FeedbackMode::Pointer {
            if let Some(hid) = tri_hover {
                if let Some(node) = self.node(hid) {
                    if node.disabled {
                        ops.push(FeedbackOp::Disabled {
                            id: hid.to_string(),
                        });
                    } else {
                        let active = now.saturating_sub(self.hover_since_ms) >= HOVER_IN_MS;
                        ops.push(FeedbackOp::Hover {
                            id: hid.to_string(),
                            alpha: if active {
                                ISLAND_ALPHA_ACTIVE
                            } else {
                                ISLAND_ALPHA_DEFAULT
                            },
                            tooltip: if active { node.tooltip.clone() } else { None },
                            fade_ms: HOVER_IN_MS,
                        });
                    }
                }
            }
        }

        // —— ② 遥控/键盘：唯一焦点环（洞不画、pointer/touch 不画、开关关掉不画）——
        let ring_allowed = self.mode != FeedbackMode::Pointer
            && self.mode != FeedbackMode::Touch
            && focus_ring_visible(self.input_mode, self.ring_enabled);
        let mut focus_ring_count = 0usize;
        if ring_allowed {
            if let Some(fid) = tri_focus {
                if let Some(node) = self.node(fid) {
                    if node.role != NodeRole::Hole && !node.disabled {
                        let island = node.role == NodeRole::Island;
                        ops.push(FeedbackOp::FocusRing {
                            id: fid.to_string(),
                            island,
                            rect: self.focus_rect(now),
                            ring_px: RING_PX,
                            pad_px: if island { PAD_ISLAND_PX } else { PAD_PANEL_PX },
                            corner_px: CORNER_PX,
                        });
                        focus_ring_count = 1;
                    }
                }
            }
        }

        // —— ③ 焦点平滑移动（有起点才发指令）——
        if let (Some(from), Some(to)) = (self.focus_from, self.focus_to) {
            let elapsed = now.saturating_sub(self.move_start_ms);
            if elapsed < FOCUS_MOVE_MS {
                ops.push(FeedbackOp::FocusMove {
                    from,
                    to,
                    progress: ease_focus(elapsed as f64 / FOCUS_MOVE_MS as f64) as f32,
                    duration_ms: FOCUS_MOVE_MS,
                });
            }
        }

        // —— ④ 面板跟随滚动：只有焦点进上/下 1/3 边缘区才置位，中间 1/3 不发指令 ——
        if let Some(y) = self.scroll_pending.take() {
            ops.push(FeedbackOp::PanelScroll {
                scroll_y: y,
                center_offset_px: 0.0,
            });
        }

        // —— ⑤ 键盘：短暂 toast + 快捷键提示条 ——
        if self.mode == FeedbackMode::Keyboard {
            if let Some((text, t0)) = &self.toast {
                if now.saturating_sub(*t0) < TOAST_MS {
                    ops.push(FeedbackOp::Toast {
                        text: text.clone(),
                        show_ms: TOAST_MS,
                    });
                }
            }
            ops.push(FeedbackOp::HotkeyHint {
                visible: true,
                keys: HOTKEY_HINTS.iter().map(|s| s.to_string()).collect(),
            });
        } else {
            ops.push(FeedbackOp::HotkeyHint {
                visible: false,
                keys: Vec::new(),
            });
        }

        // —— ⑥ 控制条显隐 ——
        let bar = if self.mode == FeedbackMode::Remote {
            FeedbackOp::ControlBar {
                state: BarState::AlwaysVisible,
                alpha: ISLAND_ALPHA_ACTIVE,
                fade_ms: 0,
            }
        } else {
            let idle = now.saturating_sub(self.bar_last_activity_ms);
            if idle < HOVER_IN_MS {
                FeedbackOp::ControlBar {
                    state: BarState::FadingIn,
                    alpha: ISLAND_ALPHA_ACTIVE,
                    fade_ms: HOVER_IN_MS,
                }
            } else if idle < BAR_IDLE_MS {
                FeedbackOp::ControlBar {
                    state: BarState::Idle,
                    alpha: ISLAND_ALPHA_DEFAULT,
                    fade_ms: 0,
                }
            } else {
                FeedbackOp::ControlBar {
                    state: BarState::FadingOut,
                    alpha: 0.0,
                    fade_ms: BAR_FADE_MS,
                }
            }
        };
        ops.push(bar);

        FeedbackFrame {
            ops,
            focus_ring_count,
            focus_center_offset_px: self.focus_center_offset(),
        }
    }

    /// 统计鼠标态淡出事件（供门禁断言「遥控模式 2s 淡出触发次数 = 0」）。
    pub fn record_fade_out(&mut self, now: u64) {
        let fading = self.mode != FeedbackMode::Remote
            && now.saturating_sub(self.bar_last_activity_ms) >= BAR_IDLE_MS;
        if fading && !self.bar_was_fading_out {
            self.fade_out_events += 1;
        }
        self.bar_was_fading_out = fading;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_is_monotonic_and_hits_endpoints() {
        assert_eq!(ease_focus(0.0), 0.0);
        assert_eq!(ease_focus(1.0), 1.0);
        let mut prev = 0.0;
        for i in 1..=20 {
            let v = ease_focus(i as f64 / 20.0);
            assert!(v >= prev, "缓动必须单调不回退");
            prev = v;
        }
    }
}
