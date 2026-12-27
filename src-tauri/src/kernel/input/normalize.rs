//! S3 归一化层实现：原始事件 → [`Action`]。
//!
//! 三个入口各自独立，但出口只有一个动作枚举：
//! - 设备 profile（G23 Pro / 手柄 / 串口）走 `DeviceProfile::resolve`，本层只负责手势；
//! - 标准键盘走 §7A.8 快捷键表（空格/M/←→/N P/F/Ctrl+Space/T/Ctrl+O/H）；
//! - 指针（鼠标/触摸/触摸板）只产出 hover 与少量动作（滚轮→音量在 S2-C 已做）。
//!
//! 手势识别的边界写死在这里，避免「长按」在三个设备上三种实现：
//! `long >= 600ms`（判定长按，与「连发起点 300ms」不同——连发是策略层的事），
//! `double <= 300ms`（与 passthrough ClickClassifier 同阈值）。
use super::action::{Action, CoreAction, InputError, SourceMark};
use crate::kernel::device_profile::{DeviceProfile, InputMode};
use std::collections::HashMap;

/// 长按判定阈值（按住多久算 long 手势）。
pub const LONG_PRESS_MS: u64 = 600;
/// 双击窗口（与 S2-C 单击/双击判别同一阈值）。
pub const DOUBLE_CLICK_MS: u64 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    Short,
    Long,
    Double,
}

impl Gesture {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Short => "short",
            Self::Long => "long",
            Self::Double => "double",
        }
    }
}

/// 捕获层交上来的原始事件（已从 evdev/遥控码解出稳定键名）。
#[derive(Debug, Clone, PartialEq)]
pub enum RawEvent {
    /// 按下：键名 + 时间戳（ms，单调时钟）。
    KeyDown { name: String, at_ms: u64 },
    /// 抬起。
    KeyUp { name: String, at_ms: u64 },
    /// 指针移动（只影响 hover，不产生动作）。
    PointerMove { x: f64, y: f64 },
    /// 滚轮（S2-C 已转音量，这里只保留计数语义）。
    Wheel { delta: i32 },
    /// 设备模式切换（如飞鼠开关）：不改动作，只切 mode。
    ModeSwitch,
}

/// 归一化产物：动作 + 来源 + 时间（策略层与总线都用它）。
#[derive(Debug, Clone, PartialEq)]
pub struct Normalized {
    pub action: Action,
    pub source: SourceMark,
    pub at_ms: u64,
    /// 原始键名（诊断用；业务层不读）。
    pub raw: String,
}

/// 按键状态机：把 KeyDown/KeyUp 序列压成 short / long / double。
#[derive(Debug, Default)]
pub struct GestureTracker {
    /// 键名 → 按下时刻
    down: HashMap<String, u64>,
    /// 键名 → 上一次 short 抬起的时刻（双击判定）
    last_tap: HashMap<String, u64>,
}

impl GestureTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn key_down(&mut self, name: &str, at_ms: u64) {
        self.down.insert(name.to_string(), at_ms);
    }

    /// 抬起并结算手势。未按下的抬起返回 `None`（乱序事件不猜）。
    pub fn key_up(&mut self, name: &str, at_ms: u64) -> Option<Gesture> {
        let down_at = self.down.remove(name)?;
        let held = at_ms.saturating_sub(down_at);
        if held >= LONG_PRESS_MS {
            self.last_tap.remove(name);
            return Some(Gesture::Long);
        }
        let double = self
            .last_tap
            .get(name)
            .map(|prev| at_ms.saturating_sub(*prev) <= DOUBLE_CLICK_MS)
            .unwrap_or(false);
        if double {
            self.last_tap.remove(name);
            Some(Gesture::Double)
        } else {
            self.last_tap.insert(name.to_string(), at_ms);
            Some(Gesture::Short)
        }
    }

    /// 正在按住的键（用于长按连发）。
    pub fn held(&self) -> Vec<(&str, u64)> {
        self.down.iter().map(|(k, v)| (k.as_str(), *v)).collect()
    }

    pub fn is_down(&self, name: &str) -> bool {
        self.down.contains_key(name)
    }
}

/// 标准键盘快捷键（§7A.8 原文映射）。
///
/// `ctrl` 必须参与匹配：`Ctrl+Space` 是语音，裸空格是播放暂停——只按键名查表
/// 会把两者混成一个动作。
pub fn keyboard_shortcut(name: &str, ctrl: bool, gesture: Gesture) -> Option<Action> {
    let ext = |s: &str| Action::Ext(s.to_string());
    if ctrl {
        return match name {
            "space" => Some(Action::Core(CoreAction::VoiceTrigger)),
            "o" => Some(ext("x.acme.local-file.open")),
            _ => None,
        };
    }
    // 长按/双击只在明确绑定了手势的键上生效，其余一律按短按处理，
    // 避免「按住右键」之类被误读成另一个动作。
    match (name, gesture) {
        ("space", _) => Some(ext("x.fluxhub.player.media_play_pause")),
        ("m", _) => Some(ext("x.fluxhub.player.volume_mute")),
        ("arrowleft", _) => Some(ext("x.fluxhub.player.seek_backward")),
        ("arrowright", _) => Some(ext("x.fluxhub.player.seek_forward")),
        ("n", _) => Some(ext("x.fluxhub.player.ch_next")),
        ("p", _) => Some(ext("x.fluxhub.player.ch_prev")),
        ("f", _) => Some(ext("x.fluxhub.player.fullscreen")),
        ("t", _) => Some(ext("x.acme.translate.toggle")),
        ("h", _) => Some(ext("x.acme.tts.help")),
        ("arrowup", _) => Some(Action::Core(CoreAction::NavUp)),
        ("arrowdown", _) => Some(Action::Core(CoreAction::NavDown)),
        ("enter", _) => Some(Action::Core(CoreAction::Confirm)),
        ("escape", _) => Some(Action::Core(CoreAction::Back)),
        ("menu", _) => Some(Action::Core(CoreAction::Menu)),
        ("home", _) => Some(Action::Core(CoreAction::Home)),
        ("pageup", _) => Some(Action::Core(CoreAction::PagePrev)),
        ("pagedown", _) => Some(Action::Core(CoreAction::PageNext)),
        ("volumeup", _) => Some(Action::Core(CoreAction::VolumeUp)),
        ("volumedown", _) => Some(Action::Core(CoreAction::VolumeDown)),
        ("focusreset", _) => Some(Action::Core(CoreAction::FocusReset)),
        _ => None,
    }
}

/// 归一化器：吃原始事件，吐 [`Normalized`]。
///
/// 一个归一化器对应一个设备实例（手势状态是每设备独立的：遥控上的「长按 OK」
/// 和键盘上的「长按 Enter」互不影响）。
pub struct InputNormalizer {
    source: SourceMark,
    mode: InputMode,
    tracker: GestureTracker,
}

impl InputNormalizer {
    pub fn new(source: SourceMark, mode: InputMode) -> Self {
        Self {
            source,
            mode,
            tracker: GestureTracker::new(),
        }
    }

    pub fn mode(&self) -> InputMode {
        self.mode
    }

    pub fn source(&self) -> SourceMark {
        self.source
    }

    pub fn tracker(&self) -> &GestureTracker {
        &self.tracker
    }

    /// 喂一个事件，返回归一化动作（指针移动返回空：它只改 hover）。
    pub fn feed(&mut self, ev: &RawEvent) -> Vec<Normalized> {
        match ev {
            RawEvent::KeyDown { name, at_ms } => {
                self.tracker.key_down(name, *at_ms);
                Vec::new()
            }
            RawEvent::KeyUp { name, at_ms } => {
                let Some(g) = self.tracker.key_up(name, *at_ms) else {
                    return Vec::new();
                };
                match keyboard_shortcut(name, false, g) {
                    Some(a) => vec![Normalized {
                        action: a,
                        source: self.source,
                        at_ms: *at_ms,
                        raw: name.clone(),
                    }],
                    None => Vec::new(),
                }
            }
            RawEvent::PointerMove { .. } | RawEvent::Wheel { .. } => Vec::new(),
            RawEvent::ModeSwitch => {
                self.mode = match self.mode {
                    InputMode::Remote => InputMode::AirMouse,
                    _ => InputMode::Remote,
                };
                Vec::new()
            }
        }
    }

    /// 设备 profile 路径：键名 + 手势 → 动作（mode 由 profile 仲裁，唯一）。
    pub fn resolve_profile(
        &self,
        profile: &DeviceProfile,
        key: &str,
        gesture: Gesture,
        at_ms: u64,
    ) -> Result<Option<Normalized>, InputError> {
        let Some(pa) = profile.resolve(key, self.mode, gesture.as_str()) else {
            return Ok(None);
        };
        let id = pa.name().to_string();
        let action = Action::parse(&id)?;
        Ok(Some(Normalized {
            action,
            source: self.source,
            at_ms,
            raw: key.to_string(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_then_double_gesture() {
        let mut t = GestureTracker::new();
        t.key_down("ok", 0);
        assert_eq!(t.key_up("ok", 80), Some(Gesture::Short));
        t.key_down("ok", 200);
        assert_eq!(
            t.key_up("ok", 260),
            Some(Gesture::Double),
            "260-80=180ms ≤300ms 算双击"
        );
    }

    #[test]
    fn long_press_needs_600ms() {
        let mut t = GestureTracker::new();
        t.key_down("ok", 0);
        assert_eq!(t.key_up("ok", 599), Some(Gesture::Short));
        t.key_down("ok", 1_000);
        assert_eq!(t.key_up("ok", 1_600), Some(Gesture::Long));
    }

    #[test]
    fn stray_key_up_is_ignored() {
        let mut t = GestureTracker::new();
        assert_eq!(t.key_up("ghost", 10), None, "没按下的抬起不能猜成一个短按");
    }

    #[test]
    fn ctrl_space_is_voice_not_play_pause() {
        assert_eq!(
            keyboard_shortcut("space", true, Gesture::Short),
            Some(Action::Core(CoreAction::VoiceTrigger))
        );
        assert_eq!(
            keyboard_shortcut("space", false, Gesture::Short)
                .unwrap()
                .as_id(),
            "x.fluxhub.player.media_play_pause"
        );
    }

    #[test]
    fn normalizer_emits_on_key_up_only() {
        let mut n = InputNormalizer::new(SourceMark::Keypad, InputMode::Remote);
        assert!(n
            .feed(&RawEvent::KeyDown {
                name: "space".into(),
                at_ms: 0
            })
            .is_empty());
        let out = n.feed(&RawEvent::KeyUp {
            name: "space".into(),
            at_ms: 90,
        });
        assert_eq!(out.len(), 1, "抬起才结算，按下不发动作（避免长按双触发）");
        assert_eq!(out[0].action.as_id(), "x.fluxhub.player.media_play_pause");
        assert_eq!(out[0].source, SourceMark::Keypad);
    }

    #[test]
    fn unmapped_key_is_rejected_not_invented() {
        let mut n = InputNormalizer::new(SourceMark::Keypad, InputMode::Remote);
        n.feed(&RawEvent::KeyDown {
            name: "f13".into(),
            at_ms: 0,
        });
        assert!(n
            .feed(&RawEvent::KeyUp {
                name: "f13".into(),
                at_ms: 50
            })
            .is_empty());
    }
}
