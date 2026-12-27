//! com.fluxhub.core.keyboard —— input_provider 缝（S2-C，§8.2 #4）。
//! 动作映射归一：core 14 + x.fluxhub.player.*；设备级/系统级不进内核（§7A.11）。
use crate::kernel::error::KernelError;
use crate::kernel::manifest::Manifest;
use crate::kernel::registry::{Host, Plugin};
use crate::kernel::slots::is_core_action;
use std::any::Any;

/// 插件 id：遥控/键盘的核心键表归属它。宿主按 id 判「核心键表是否还启用」，
/// 而不是另存一份键表——停用它，遥控的兜底映射随之失效。
pub const PLUGIN_ID: &str = "com.fluxhub.core.keyboard";

pub const MANIFEST_JSON: &str = r#"{
  "id": "com.fluxhub.core.keyboard",
  "name": "键盘输入提供器",
  "version": "0.6.0",
  "category": "input_provider",
  "lifecycle": { "on_load": "init", "on_suspend": "suspend", "on_unload": "dispose" },
  "runtime": "builtin",
  "trust_level": "official",
  "permissions": ["device"],
  "contributes": {
    "seams": ["input_provider"],
    "slots": ["input_provider", "device", "action"],
    "actions": [
      { "name": "x.fluxhub.player.volume_mute", "handler": "com.fluxhub.core.keyboard.mute", "unbound": false },
      { "name": "x.fluxhub.player.channel_digit", "handler": "com.fluxhub.core.keyboard.channelDigit" }
    ]
  }
}"#;

/// 输入模式（§7A.8 九类中的 dpad/pointer 双模）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Remote,
    AirMouse,
}

/// 原始键（G23 Pro 物理键子集 + 键盘快捷键）。
#[derive(Debug, Clone, PartialEq)]
pub enum RawKey {
    Esc,
    Enter { long: bool },
    Backspace,
    Space,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Back,
    Home,
    Menu { long: bool },
    Voice,
    VolumeUp,
    VolumeDown,
    Mute,
    PageUp,
    PageDown,
    Digit(u32),
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    Wheel { delta: i32 },
    MouseLeft,
    MouseRight,
    FlymouseSwitch,
    IrLearning,
    Power,
    WinCombo,
}

/// 归一化动作（业务层只收这三种）。
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// 核心 14 动作之一
    Core(&'static str),
    /// x.<ns>.* 命名空间动作（带载荷）
    Ns(&'static str, String),
    /// 设备级/系统级：不进内核，设备插件自消费
    DeviceLevel,
}

/// 数字键逐位追加，提交计 1 步（§7A.11）。
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ChannelBuffer {
    digits: Vec<u32>,
}

impl ChannelBuffer {
    pub fn push(&mut self, d: u32) {
        if self.digits.len() < 4 {
            self.digits.push(d);
        }
    }
    pub fn commit(&mut self) -> Option<u32> {
        if self.digits.is_empty() {
            return None;
        }
        let n = self.digits.iter().fold(0u32, |acc, d| acc * 10 + *d);
        self.digits.clear();
        Some(n)
    }
    pub fn is_empty(&self) -> bool {
        self.digits.is_empty()
    }
}

/// 键 → 动作映射（mode 由 profile 判定，双模键两 mode 映射不同）。
pub fn map_key(key: &RawKey, mode: Mode, buf: &mut ChannelBuffer) -> Action {
    match (key, mode) {
        (RawKey::Esc, _) => Action::Core("back"),
        (RawKey::Backspace, _) => Action::Core("back"), // 裁定②：输入框退格由 back handler 子行为
        (RawKey::Enter { long: false }, _) => Action::Core("confirm"),
        (RawKey::Enter { long: true }, _) => Action::Core("menu"), // 长按≥500ms
        (RawKey::ArrowUp, _) => Action::Core("nav_up"),
        (RawKey::ArrowDown, _) => Action::Core("nav_down"),
        (RawKey::ArrowLeft, _) => Action::Core("nav_left"),
        (RawKey::ArrowRight, _) => Action::Core("nav_right"),
        (RawKey::Back, _) => Action::Core("back"),
        (RawKey::Home, _) => Action::Core("home"),
        (RawKey::Menu { long: false }, _) => Action::Core("menu"),
        (RawKey::Menu { long: true }, _) => Action::DeviceLevel, // 背光开关：设备级
        (RawKey::Voice, _) => Action::Core("voice_trigger"),
        (RawKey::VolumeUp, _) => Action::Core("volume_up"),
        (RawKey::VolumeDown, _) => Action::Core("volume_down"),
        (RawKey::Mute, _) => Action::Ns("x.fluxhub.player.volume_mute", String::new()),
        (RawKey::PageUp, _) => Action::Core("page_next"),
        (RawKey::PageDown, _) => Action::Core("page_prev"),
        (RawKey::Digit(d), _) => {
            buf.push(*d);
            Action::Ns("x.fluxhub.player.channel_digit", format!("{d}"))
        }
        (RawKey::Space, _) => Action::Core("confirm"), // 裁定③
        (RawKey::MediaPrev, _) => Action::Ns("x.fluxhub.player.media_prev", String::new()),
        (RawKey::MediaPlayPause, _) => {
            Action::Ns("x.fluxhub.player.media_play_pause", String::new())
        }
        (RawKey::MediaNext, _) => Action::Ns("x.fluxhub.player.media_next", String::new()),
        // 双模键：飞鼠=滚轮音量（120 delta ±5%、20ms 合并）；遥控=nav_up/nav_down
        (RawKey::Wheel { delta }, Mode::AirMouse) if *delta >= 0 => Action::Core("volume_up"),
        (RawKey::Wheel { delta }, Mode::AirMouse) if *delta < 0 => Action::Core("volume_down"),
        (RawKey::Wheel { delta }, Mode::Remote) if *delta >= 0 => Action::Core("nav_up"),
        (RawKey::Wheel { delta }, Mode::Remote) if *delta < 0 => Action::Core("nav_down"),
        (RawKey::MouseLeft, Mode::AirMouse) => Action::Core("confirm"), // 命中洞 100%
        (RawKey::MouseRight, Mode::AirMouse) => Action::Core("menu"),
        // 设备级/系统级：不进内核
        (RawKey::FlymouseSwitch, _)
        | (RawKey::IrLearning, _)
        | (RawKey::Power, _)
        | (RawKey::WinCombo, _) => Action::DeviceLevel,
        // 兜底：非匹配组合一律设备级（unmapped reject 之外的防御分支）
        _ => Action::DeviceLevel,
    }
}

pub struct CoreKeyboard {
    manifest: Manifest,
    buf: ChannelBuffer,
}

impl CoreKeyboard {
    pub fn new() -> Self {
        Self {
            manifest: serde_json::from_str(MANIFEST_JSON).expect("core.keyboard manifest"),
            buf: ChannelBuffer::default(),
        }
    }

    pub fn commit_channel(&mut self) -> Option<u32> {
        self.buf.commit()
    }

    pub fn channel_pending(&self) -> bool {
        !self.buf.is_empty()
    }
}

impl Default for CoreKeyboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for CoreKeyboard {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        host.events.emit(
            "com.fluxhub.core.keyboard",
            "input_provider:ready",
            serde_json::json!({}),
        );
        Ok(())
    }

    fn on_disable(&mut self, _host: &mut Host) -> Result<(), KernelError> {
        self.buf = ChannelBuffer::default();
        Ok(())
    }

    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}

/// 测试/门禁辅助：动作合法性（core 只能映射核心 14）。
pub fn is_valid_action(a: &Action) -> bool {
    match a {
        Action::Core(name) => is_core_action(name),
        Action::Ns(name, _) => name.starts_with("x.fluxhub.player."),
        Action::DeviceLevel => true,
    }
}
