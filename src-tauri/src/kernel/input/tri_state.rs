//! S3 三态分离（§7.5 / §9.7）：`hoverId` / `focusId` / `selectedId` 互不写入。
//!
//! 这三者的区别不是「哪个更好看」，而是三种输入方式各自的真相：
//! - 鼠标悬停是**临时**的（手指离开就没了），所以 `hoverId` 只能由指针写；
//! - 遥控焦点是**成套**的（焦点栈维护、返回要能回退），所以 `focusId` 只能由方向键写；
//! - 业务选中是**持久**的（用户的选择，换焦点也不该丢），所以 `selectedId` 只能由确认写。
//!
//! 只要允许互相写入，就会出现「鼠标划过列表 → 遥控焦点被偷走 → 按 OK 打开错频道」
//! 这类事故。这里用类型和来源检查把三条写入路径钉死，而不是靠调用方自觉。
use super::action::SourceMark;
use crate::kernel::device_profile::InputMode;

/// 输入方式的粗分类（决定谁能写哪个 ID）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Writer {
    Pointer,
    Dpad,
    Confirm,
}

/// 三态容器。字段私有：只能通过带来源校验的方法写入。
#[derive(Debug, Default, Clone)]
pub struct ThreeState {
    hover: Option<String>,
    focus: Option<String>,
    selected: Option<String>,
    /// 焦点栈（返回三级用；与 `ShellLayout::focus_stack` 语义一致，但这里只管 id）。
    focus_stack: Vec<Option<String>>,
    /// 被拒绝的越权写入次数（门禁可断言「拒绝而不是静默接受」）。
    rejected: u32,
}

impl ThreeState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn hover(&self) -> Option<&str> {
        self.hover.as_deref()
    }

    pub fn focus(&self) -> Option<&str> {
        self.focus.as_deref()
    }

    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub fn rejected(&self) -> u32 {
        self.rejected
    }

    /// 指针写 hover。非指针来源一律拒绝（键盘不许伪装成鼠标改 hover）。
    pub fn set_hover(&mut self, id: &str, source: SourceMark) -> Result<(), &'static str> {
        if !source.is_pointer() {
            self.rejected += 1;
            return Err("E_TRISTATE_HOVER_NOT_POINTER");
        }
        if self.hover.as_deref() != Some(id) {
            self.hover = Some(id.to_string());
        }
        Ok(())
    }

    /// 指针离开：清 hover，**不动 focus/selected**。
    pub fn clear_hover(&mut self, source: SourceMark) -> Result<(), &'static str> {
        if !source.is_pointer() {
            self.rejected += 1;
            return Err("E_TRISTATE_HOVER_NOT_POINTER");
        }
        self.hover = None;
        Ok(())
    }

    /// 方向键写 focus。指针来源拒绝：鼠标移动不应该抢走遥控焦点。
    pub fn set_focus(&mut self, id: &str, source: SourceMark) -> Result<(), &'static str> {
        if source.is_pointer() {
            self.rejected += 1;
            return Err("E_TRISTATE_FOCUS_FROM_POINTER");
        }
        if !source.is_dpad() && !matches!(source, SourceMark::Serial | SourceMark::HttpRemote) {
            self.rejected += 1;
            return Err("E_TRISTATE_FOCUS_NOT_DPAD");
        }
        if self.focus.as_deref() != Some(id) {
            self.focus_stack.push(self.focus.clone());
            self.focus = Some(id.to_string());
        }
        Ok(())
    }

    /// 确认写 selected。只有 confirm 路径能改业务选中。
    pub fn select(&mut self, id: &str, writer: Writer) -> Result<(), &'static str> {
        if writer != Writer::Confirm {
            self.rejected += 1;
            return Err("E_TRISTATE_SELECT_NOT_CONFIRM");
        }
        self.selected = Some(id.to_string());
        Ok(())
    }

    /// 焦点回退：弹窗关闭/返回时回到上一个焦点位置。
    pub fn pop_focus(&mut self) -> Option<String> {
        if let Some(prev) = self.focus_stack.pop() {
            self.focus = prev;
        }
        self.focus.clone()
    }

    /// 三 ID 快照（门禁直接比对，避免逐个 getter 漏项）。
    pub fn snapshot(&self) -> (Option<&str>, Option<&str>, Option<&str>) {
        (self.hover(), self.focus(), self.selected())
    }
}

/// 焦点环是否绘制（§7A.9：仅键盘/遥控/手柄且开关打开时绘制；移动端不显示）。
pub fn focus_ring_visible(mode: InputMode, ring_enabled: bool) -> bool {
    if !ring_enabled {
        return false;
    }
    matches!(
        mode,
        InputMode::Remote | InputMode::AirMouse | InputMode::Windows
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_writes_never_touch_focus_or_selected() {
        let mut s = ThreeState::new();
        s.set_focus("ch-1", SourceMark::RemoteG23Pro).unwrap();
        s.select("ch-1", Writer::Confirm).unwrap();

        for i in 0..100 {
            s.set_hover(&format!("ch-{}", i % 7), SourceMark::Mouse)
                .unwrap();
        }
        assert_eq!(s.focus(), Some("ch-1"), "鼠标移动 100 次 focusId 必须不变");
        assert_eq!(s.selected(), Some("ch-1"), "鼠标移动不得改业务选中");
    }

    #[test]
    fn focus_writes_never_touch_selected() {
        let mut s = ThreeState::new();
        s.select("ch-9", Writer::Confirm).unwrap();
        for i in 0..20 {
            s.set_focus(&format!("ch-{i}"), SourceMark::RemoteG23Pro)
                .unwrap();
        }
        assert_eq!(
            s.selected(),
            Some("ch-9"),
            "键盘导航 20 次 selectedId 必须不变"
        );
    }

    #[test]
    fn pointer_cannot_steal_focus() {
        let mut s = ThreeState::new();
        s.set_focus("ch-3", SourceMark::RemoteG23Pro).unwrap();
        assert_eq!(
            s.set_focus("ch-4", SourceMark::Mouse),
            Err("E_TRISTATE_FOCUS_FROM_POINTER")
        );
        assert_eq!(s.focus(), Some("ch-3"));
        assert_eq!(s.rejected(), 1);
    }

    #[test]
    fn dpad_cannot_fake_hover() {
        let mut s = ThreeState::new();
        assert!(s.set_hover("ch-1", SourceMark::RemoteG23Pro).is_err());
        assert_eq!(s.hover(), None);
    }

    #[test]
    fn only_confirm_selects() {
        let mut s = ThreeState::new();
        assert!(s.select("ch-1", Writer::Dpad).is_err());
        assert_eq!(s.selected(), None);
        s.select("ch-1", Writer::Confirm).unwrap();
        assert_eq!(s.selected(), Some("ch-1"));
    }

    #[test]
    fn focus_stack_returns_to_previous() {
        let mut s = ThreeState::new();
        s.set_focus("a", SourceMark::RemoteG23Pro).unwrap();
        s.set_focus("b", SourceMark::RemoteG23Pro).unwrap();
        assert_eq!(s.pop_focus().as_deref(), Some("a"), "返回要回上一个焦点");
    }

    #[test]
    fn ring_only_for_remote_like_modes() {
        assert!(focus_ring_visible(InputMode::Remote, true));
        assert!(
            !focus_ring_visible(InputMode::Remote, false),
            "开关关掉就不画"
        );
    }
}
