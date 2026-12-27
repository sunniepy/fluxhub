//! S2-F 主区/侧栏/首页布局状态机（§7.7 焦点组 / §7A.9 骨架容器 / §8.2 S2-F）。
//! 桌面 ≥1280：折叠 = 浮层覆盖不回流主区 —— 侧栏开合只动可见性，
//! main_rect 逐字段恒定（主区不重排）；开合 10 次不丢焦点锚点。
use crate::shell::hole::LogicalRect;
use serde::Serialize;

/// 焦点组最小 5 组（§7.7）：mainGroup 在播放页特化为 playerGroup。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum FocusGroup {
    TopBar,
    Rail,
    Main,
    Player,
    Sidebar,
    Overlay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Page {
    Home,
    Player,
    Sources,
    Settings,
    Market,
    Plugins,
    Epg,
    SubtitleSettings,
}

/// 焦点锚点恒为播放键（S2-C/F 共用）。
pub const FOCUS_ANCHOR: &str = "play_btn";

/// 返回键三级顺序（§7.7）：焦点栈出栈 → sidebarGroup 交回 mainGroup 播放键
/// → 关浮层；三级之外兜底回首页。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum BackLevel {
    /// 第 1 级：弹窗焦点栈出栈（先出栈关弹窗，§7.7/§7.7 确认弹窗段）。
    PopOverlay,
    /// 第 2 级：侧栏焦点交回 mainGroup 播放键（整组禁用）。
    SidebarToMain,
    /// 第 3 级：关非栈浮层（280px 更多浮层等），主区不重排。
    CloseOverlay,
    /// 兜底：浮层已空 → 回首页。
    ToHome,
}

pub struct ShellLayout {
    pub page: Page,
    pub sidebar_open: bool,
    pub focus_group: FocusGroup,
    pub focus_id: String,
    /// 弹窗焦点栈：入栈保存 (group, id)，返回时先出栈（§7.7 四机制）。
    pub focus_stack: Vec<(FocusGroup, String)>,
    /// 非栈浮层（控制条「更多」280px，锚侧栏、不遮洞）。
    pub overlay_open: bool,
    /// 主区几何：恒定，侧栏开合不得回流（§7A.9 桌面）。
    pub main_rect: LogicalRect,
    /// playerGroup 锚点：确认弹窗期间仍维持播放键（§7.7 确认弹窗不阻塞播放）。
    pub player_anchor: String,
    toggles: usize,
}

impl ShellLayout {
    pub fn new() -> Self {
        Self {
            page: Page::Player,
            sidebar_open: false,
            focus_group: FocusGroup::Player,
            focus_id: FOCUS_ANCHOR.into(),
            focus_stack: Vec::new(),
            overlay_open: false,
            main_rect: LogicalRect {
                x: 0.0,
                y: 0.0,
                w: 1280.0,
                h: 720.0,
            },
            player_anchor: FOCUS_ANCHOR.into(),
            toggles: 0,
        }
    }

    pub fn toggles(&self) -> usize {
        self.toggles
    }

    /// 侧栏开合：收起整组禁用、焦点强制回落播放键；开时焦点进 sidebarGroup。
    /// 两种状态都不改 main_rect（浮层覆盖不回流主区）。
    pub fn toggle_sidebar(&mut self) {
        self.sidebar_open = !self.sidebar_open;
        self.toggles += 1;
        if self.sidebar_open {
            self.focus_group = FocusGroup::Sidebar;
            self.focus_id = "sidebar_first".into();
        } else {
            // 整组禁用 + 焦点强制回落播放键
            self.focus_group = FocusGroup::Player;
            self.focus_id = FOCUS_ANCHOR.into();
        }
    }

    /// 弹窗打开：焦点入 overlayGroup，playerGroup 锚点维持播放键、播放不中断。
    pub fn push_modal(&mut self, id: &str) {
        self.focus_stack
            .push((self.focus_group, self.focus_id.clone()));
        self.focus_group = FocusGroup::Overlay;
        self.focus_id = id.into();
    }

    /// 非栈浮层（更多菜单），主区不重排。
    pub fn open_overlay(&mut self) {
        self.overlay_open = true;
    }

    /// 返回键三级（§7.7）。返回本次命中的级别，供门禁逐条核对。
    pub fn back(&mut self) -> BackLevel {
        // ① 焦点栈出栈 → 关弹窗
        if let Some((group, id)) = self.focus_stack.pop() {
            self.focus_group = group;
            self.focus_id = id;
            return BackLevel::PopOverlay;
        }
        // ② sidebarGroup → mainGroup 播放键（整组禁用）
        if self.focus_group == FocusGroup::Sidebar {
            self.focus_group = FocusGroup::Player;
            self.focus_id = FOCUS_ANCHOR.into();
            return BackLevel::SidebarToMain;
        }
        // ③ 关非栈浮层
        if self.overlay_open {
            self.overlay_open = false;
            return BackLevel::CloseOverlay;
        }
        // 兜底：回首页，焦点入 mainGroup
        self.page = Page::Home;
        self.focus_group = FocusGroup::Main;
        self.focus_id = "home_first".into();
        BackLevel::ToHome
    }

    /// 弹窗期间播放锚点不丢（§7.7 确认弹窗不阻塞播放）。
    pub fn playing_anchor_held(&self) -> bool {
        self.player_anchor == FOCUS_ANCHOR
    }
}

impl Default for ShellLayout {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_toggle_10_times_no_focus_loss() {
        let mut s = ShellLayout::new();
        let rect0 = s.main_rect;
        for i in 0..10 {
            s.toggle_sidebar();
            assert_eq!(s.main_rect, rect0, "第 {} 次开合主区重排了", i + 1);
            if !s.sidebar_open {
                assert_eq!(s.focus_id, FOCUS_ANCHOR, "收起后焦点必须回落播放键");
                assert_eq!(s.focus_group, FocusGroup::Player);
            }
        }
        assert_eq!(s.toggles(), 10);
        assert!(s.playing_anchor_held());
    }

    #[test]
    fn back_three_levels_in_order() {
        let mut s = ShellLayout::new();
        s.toggle_sidebar(); // 侧栏打开，焦点进 sidebarGroup
        s.push_modal("confirm_install"); // 从侧栏弹确认框
        assert_eq!(s.focus_group, FocusGroup::Overlay);
        assert!(s.playing_anchor_held());
        s.open_overlay(); // 非栈浮层
        assert_eq!(s.back(), BackLevel::PopOverlay);
        assert_eq!(s.back(), BackLevel::SidebarToMain);
        assert_eq!(s.back(), BackLevel::CloseOverlay);
        assert_eq!(s.focus_id, FOCUS_ANCHOR);
        assert_eq!(s.back(), BackLevel::ToHome);
        assert_eq!(s.page, Page::Home);
    }

    #[test]
    fn modal_restores_previous_focus_group() {
        let mut s = ShellLayout::new();
        s.focus_group = FocusGroup::Main;
        s.focus_id = "source_row_3".into();
        s.push_modal("confirm_uninstall");
        assert_eq!(s.back(), BackLevel::PopOverlay);
        assert_eq!(s.focus_group, FocusGroup::Main);
        assert_eq!(s.focus_id, "source_row_3");
    }
}
