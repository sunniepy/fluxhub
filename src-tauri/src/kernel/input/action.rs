//! S3 归一化层（§7A.8）：原始事件 → 动作枚举。
//!
//! 归一化层是「设备差异」的唯一出口：捕获层交上来的是键盘码/遥控码/触摸坐标，
//! 业务层只该看到 `nav_up` / `confirm` 这类语义动作。中间少一道归一化，
//! 每加一个设备就要在业务代码里加分支，这正是 §7A.9「动作语义跨端 100% 一致」
//! 要防的事。
use serde::Serialize;

/// 核心 14 动作（内核冻结契约，不可增删）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub enum CoreAction {
    NavUp,
    NavDown,
    NavLeft,
    NavRight,
    Confirm,
    Back,
    Menu,
    Home,
    PageNext,
    PagePrev,
    VolumeUp,
    VolumeDown,
    FocusReset,
    VoiceTrigger,
}

/// 全部核心动作（顺序与规格一致，UI 快捷键提示按此顺序渲染）。
pub const CORE_ACTIONS: [CoreAction; 14] = [
    CoreAction::NavUp,
    CoreAction::NavDown,
    CoreAction::NavLeft,
    CoreAction::NavRight,
    CoreAction::Confirm,
    CoreAction::Back,
    CoreAction::Menu,
    CoreAction::Home,
    CoreAction::PageNext,
    CoreAction::PagePrev,
    CoreAction::VolumeUp,
    CoreAction::VolumeDown,
    CoreAction::FocusReset,
    CoreAction::VoiceTrigger,
];

impl CoreAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NavUp => "nav_up",
            Self::NavDown => "nav_down",
            Self::NavLeft => "nav_left",
            Self::NavRight => "nav_right",
            Self::Confirm => "confirm",
            Self::Back => "back",
            Self::Menu => "menu",
            Self::Home => "home",
            Self::PageNext => "page_next",
            Self::PagePrev => "page_prev",
            Self::VolumeUp => "volume_up",
            Self::VolumeDown => "volume_down",
            Self::FocusReset => "focus_reset",
            Self::VoiceTrigger => "voice_trigger",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        CORE_ACTIONS.iter().copied().find(|a| a.as_str() == s)
    }

    /// 导航类动作（帧桶的合并规则对导航与触发区别对待）。
    pub fn is_nav(self) -> bool {
        matches!(
            self,
            Self::NavUp | Self::NavDown | Self::NavLeft | Self::NavRight
        )
    }

    /// 触发类动作（与导航同桶时全丢，避免对旧焦点执行动作）。
    pub fn is_trigger(self) -> bool {
        matches!(self, Self::Confirm | Self::Back | Self::Menu | Self::Home)
    }

    /// 音量白名单（合并计数而不是丢弃：连按音量不能被防抖吞掉）。
    pub fn is_volume(self) -> bool {
        matches!(self, Self::VolumeUp | Self::VolumeDown)
    }
}

/// 归一化后的动作：核心动作或插件命名空间动作（`x.<plugin-id>.<action>`）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub enum Action {
    Core(CoreAction),
    /// 已注册的扩展动作，原样保留完整 id（业务层按声明查 handler）。
    Ext(String),
}

impl Action {
    pub fn core(a: CoreAction) -> Self {
        Self::Core(a)
    }

    pub fn as_id(&self) -> &str {
        match self {
            Self::Core(a) => a.as_str(),
            Self::Ext(s) => s,
        }
    }

    pub fn core_action(&self) -> Option<CoreAction> {
        match self {
            Self::Core(a) => Some(*a),
            Self::Ext(_) => None,
        }
    }

    /// 解析动作 id。命名空间规则：`x.<plugin-id>.<action>`，插件 id 至少两段
    /// （`fluxhub.player`），动作段非空。裸 `x.foo` 之类一律拒——否则「命名空间」
    /// 会退化成任意字符串，插件的动作就可能撞到内核动作名上。
    pub fn parse(id: &str) -> Result<Self, InputError> {
        if let Some(c) = CoreAction::parse(id) {
            return Ok(Self::Core(c));
        }
        let rest = id
            .strip_prefix("x.")
            .ok_or_else(|| InputError::BadAction(id.into()))?;
        let (plugin, action) = rest
            .rsplit_once('.')
            .ok_or_else(|| InputError::BadAction(id.into()))?;
        // 保留命名空间先判：`x.kernel.evil` 只有一段插件名，但它占的是内核域，
        // 报「保留命名空间」比报「格式不对」更能指出问题所在。
        if plugin == "kernel" || plugin == "fluxhub.core" || plugin.starts_with("fluxhub.core.") {
            return Err(InputError::ReservedNamespace(id.into()));
        }
        if !plugin.contains('.') || action.is_empty() {
            return Err(InputError::BadAction(id.into()));
        }
        Ok(Self::Ext(id.to_string()))
    }

    /// 动作 id 是否合法（不需要解析出具体插件）。
    pub fn is_valid_id(id: &str) -> bool {
        Self::parse(id).is_ok()
    }
}

/// 输入来源标记（§7A.8 九类）。业务层不感知来源，只有策略层用它做抢占与去抖。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum SourceMark {
    Mouse,
    Touch,
    Trackpad,
    RemoteG23Pro,
    Gamepad,
    Serial,
    HttpRemote,
    VoiceAsr,
    Keypad,
}

impl SourceMark {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mouse => "mouse",
            Self::Touch => "touch",
            Self::Trackpad => "trackpad",
            Self::RemoteG23Pro => "remote-g23pro",
            Self::Gamepad => "gamepad",
            Self::Serial => "serial",
            Self::HttpRemote => "http-remote",
            Self::VoiceAsr => "voice-asr",
            Self::Keypad => "keypad",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [
            Self::Mouse,
            Self::Touch,
            Self::Trackpad,
            Self::RemoteG23Pro,
            Self::Gamepad,
            Self::Serial,
            Self::HttpRemote,
            Self::VoiceAsr,
            Self::Keypad,
        ]
        .into_iter()
        .find(|m| m.as_str() == s)
    }

    /// 指针类（鼠标/触摸/触摸板）：只产生 hover，不产生遥控焦点。
    pub fn is_pointer(self) -> bool {
        matches!(self, Self::Mouse | Self::Touch | Self::Trackpad)
    }

    /// 方向键类（抢占链里的 dpad 档）。
    pub fn is_dpad(self) -> bool {
        matches!(self, Self::RemoteG23Pro | Self::Gamepad | Self::Keypad)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputError {
    /// 动作 id 不合规（缺命名空间段 / 动作段为空）。
    BadAction(String),
    /// 占了内核保留命名空间。
    ReservedNamespace(String),
    /// 来源标记未知。
    UnknownSource(String),
}

impl std::fmt::Display for InputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadAction(s) => write!(f, "E_INPUT_BAD_ACTION: {s}"),
            Self::ReservedNamespace(s) => write!(f, "E_INPUT_RESERVED_NS: {s}"),
            Self::UnknownSource(s) => write!(f, "E_INPUT_UNKNOWN_SOURCE: {s}"),
        }
    }
}

impl std::error::Error for InputError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_actions_round_trip() {
        for a in CORE_ACTIONS {
            assert_eq!(CoreAction::parse(a.as_str()), Some(a));
            assert_eq!(Action::parse(a.as_str()).unwrap(), Action::Core(a));
        }
    }

    #[test]
    fn fourteen_core_actions_exactly() {
        assert_eq!(CORE_ACTIONS.len(), 14);
    }

    #[test]
    fn plugin_namespace_requires_two_segments() {
        assert!(Action::parse("x.fluxhub.player.cc_toggle").is_ok());
        assert!(Action::parse("x.acme.g23pro.calibrate").is_ok());
        assert!(Action::parse("x.foo").is_err(), "裸 x.foo 不是合法命名空间");
        assert!(Action::parse("x.player.").is_err(), "动作段不能为空");
        assert!(Action::parse("nav_up2").is_err());
    }

    #[test]
    fn core_namespace_is_reserved() {
        assert!(matches!(
            Action::parse("x.fluxhub.core.mpv.play"),
            Err(InputError::ReservedNamespace(_))
        ));
        assert!(matches!(
            Action::parse("x.kernel.evil"),
            Err(InputError::ReservedNamespace(_))
        ));
    }
}
