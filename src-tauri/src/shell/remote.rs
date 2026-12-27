//! 遥控器接入：把「按了哪个键」翻成「要做什么」，并保证只有一个入口。
//!
//! ## 为什么需要这一层
//!
//! 输入五层（evdev → 归一化 → 策略 → 反馈 → 业务）早就实现了，但**没有任何壳调用它**：
//! 键只走到 WebView 就按 DOM 事件散落到各组件里，于是
//! ① 遥控器特有的键（音量/静音/媒体/数字/菜单）没人接；
//! ② 键表写死在 `core_keyboard` 与 `g23pro` 两处，改一处不改另一处；
//! ③ 停用遥控插件对按键毫无影响——和「启停贯穿播放链路」是同一个病。
//!
//! 这一层把三件事收进来：
//! - **键表来自插件数据**（`contributes.device_profiles`，经 [`crate::kernel::Registry::device_profiles`]
//!   取得），停用插件 = 键表随之失效，不另存一份硬编码表；
//! - **手势与去抖走已有的策略层**（[`InputPolicy`]）：短按/长按按抬起结算，
//!   同源 50ms 去抖、16ms 帧桶复用同一份实现；
//! - **只翻译，不执行**：产出的是动作 id（`nav_up` / `x.fluxhub.player.volume_mute` …），
//!   由页面决定怎么落地。宿主不在这里偷偷调播放器，责任边界清楚。
//!
//! ## 边界（明确不做）
//!
//! - **不重复处理页面已处理的键**：方向键/Enter/空格/Escape 由页面自身的焦点与组件
//!   处理器负责（`PlayerView` 的 `onKey` 就在处理）。遥控层只补页面没有的键，
//!   否则一次按键会触发两次动作。
//! - **不直读 `/dev/input`**：红外接收器/直连设备要走 evdev 线程，本机没有可验证的
//!   设备，先不做；HID 遥控器（绝大多数无线/蓝牙遥控）本就以键盘事件到达 WebView。
//! - **宿主不做频道号落点**：数字键只累计并回显（[`Outcome::channel`]），提交结果由页面
//!   按播放列表会话落点（`src/lib/stores/channelSwitch.ts`：频道号 = 原始序号，1 起）。
//!   播放列表只活在前端会话里，宿主没有那份数据，凭空 `play_open` 会播错台。

use crate::kernel::device_profile::{DeviceProfile, InputMode, ProfileAction};
use crate::kernel::input::action::{Action, SourceMark};
use crate::kernel::input::normalize::{keyboard_shortcut, Gesture, GestureTracker, Normalized};
use crate::kernel::input::policy::InputPolicy;
use crate::plugins::core_keyboard::{map_key, Action as KeyAction, ChannelBuffer, Mode, RawKey};
use serde_json::{json, Value};

/// 遥控来源标记：与门禁里的 `SourceMark::RemoteG23Pro` 一致，策略层按来源去抖。
const SOURCE: SourceMark = SourceMark::RemoteG23Pro;

/// 按键状态。页面发的是 DOM `keydown`/`keyup`，这里是它们的最小映射。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyState {
    Down,
    Up,
}

/// 遥控层接管的键。
///
/// 只列**页面没有处理**的那些：方向/确认/返回留给页面，避免同一次按键被处理两遍。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    VolUp,
    VolDown,
    Mute,
    MediaPlayPause,
    MediaPrev,
    MediaNext,
    Menu,
    Home,
    Back,
    /// G23 Pro 语音键：壳钩子拦 Win+H 后送进来的 `Voice`（按下即触发，抬起结束）。
    Voice,
    Digit(u32),
}

impl Key {
    /// 设备 profile 里的键名（`g23pro` 的 keymap 用这套命名）。
    fn profile_key(self) -> &'static str {
        match self {
            Self::VolUp => "vol_up",
            Self::VolDown => "vol_down",
            Self::Mute => "mute",
            Self::MediaPlayPause => "media_play_pause",
            Self::MediaPrev => "media_prev",
            Self::MediaNext => "media_next",
            Self::Menu => "menu_backlight",
            Self::Home => "home_key",
            Self::Back => "back_key",
            Self::Voice => "voice",
            Self::Digit(_) => "",
        }
    }

    /// 核心键表的原始键（`core_keyboard::map_key` 的入参）。
    fn raw(self) -> RawKey {
        match self {
            Self::VolUp => RawKey::VolumeUp,
            Self::VolDown => RawKey::VolumeDown,
            Self::Mute => RawKey::Mute,
            Self::MediaPlayPause => RawKey::MediaPlayPause,
            Self::MediaPrev => RawKey::MediaPrev,
            Self::MediaNext => RawKey::MediaNext,
            Self::Menu => RawKey::Menu { long: false },
            Self::Home => RawKey::Home,
            Self::Back => RawKey::Back,
            Self::Voice => RawKey::Voice,
            Self::Digit(d) => RawKey::Digit(d),
        }
    }

    /// 标准键盘快捷键表里的键名（`keyboard_shortcut` 的入参）。
    fn shortcut_name(self) -> &'static str {
        match self {
            Self::VolUp => "volumeup",
            Self::VolDown => "volumedown",
            Self::Mute => "mute",
            Self::MediaPlayPause => "mediaplaypause",
            Self::MediaPrev => "mediaprev",
            Self::MediaNext => "medianext",
            Self::Menu => "menu",
            Self::Home => "home",
            Self::Back => "browserback",
            Self::Voice => "voice",
            Self::Digit(_) => "digit",
        }
    }
}

/// DOM `KeyboardEvent.key` → 遥控键。不是遥控键就返回 `None`（交给页面）。
///
/// 同时接受 `key`（`"AudioVolumeUp"`）与旧浏览器的 `keyCode` 风格别名，
/// 因为 WebKitGTK 不同版本对多媒体键的命名并不完全一致。
pub fn resolve(dom: &str) -> Option<Key> {
    match dom {
        "AudioVolumeUp" | "VolumeUp" | "AudioVolumeUp2" => Some(Key::VolUp),
        "AudioVolumeDown" | "VolumeDown" | "AudioVolumeDown2" => Some(Key::VolDown),
        "AudioVolumeMute" | "VolumeMute" | "MicrophoneMuteToggle" => Some(Key::Mute),
        "MediaPlayPause" | "MediaPlay" | "MediaPause" | "Play" | "Pause" => {
            Some(Key::MediaPlayPause)
        }
        "MediaTrackPrevious" | "MediaPreviousTrack" | "MediaRewind" => Some(Key::MediaPrev),
        "MediaTrackNext" | "MediaFastForward" => Some(Key::MediaNext),
        "ContextMenu" | "Apps" => Some(Key::Menu),
        "BrowserHome" | "GoHome" => Some(Key::Home),
        "BrowserBack" => Some(Key::Back),
        "Voice" | "VoiceTrigger" => Some(Key::Voice),
        d if d.len() == 1 => d
            .chars()
            .next()
            .and_then(|c| c.to_digit(10))
            .map(Key::Digit),
        _ => None,
    }
}

/// 一次按键翻译的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    /// 要执行的动作 id（已过策略层去抖/帧桶）。
    pub actions: Vec<ActionOut>,
    /// 累计中的频道号（数字键按下的位序，如 `"12"`）——前端回显用。
    pub pending: String,
    /// 本次提交的频道号（确认/返回/超时提交时才有）。
    pub channel: Option<u32>,
    /// 没翻译成动作时的原因（未知键、设备级动作、被去抖吞掉），便于诊断而不是静默。
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActionOut {
    pub id: String,
    /// 合并次数（音量连按走策略层白名单，会被合并成 `count > 1`）。
    pub count: u32,
}

impl Outcome {
    fn empty() -> Self {
        Self {
            actions: Vec::new(),
            pending: String::new(),
            channel: None,
            reason: None,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "actions": self.actions.iter().map(|a| json!({ "id": a.id, "count": a.count })).collect::<Vec<_>>(),
            "pending": self.pending,
            "channel": self.channel,
            "reason": self.reason,
        })
    }
}

/// 进程级遥控会话：手势状态机 + 策略层 + 数字缓冲。
///
/// 为什么要有状态：短按/长按要跨事件结算（按下时不知道会按多久），
/// 去抖要记住上一次放行时刻——这些都必须是**同一份**状态，不能每次调用重建。
pub struct Remote {
    mode: InputMode,
    tracker: GestureTracker,
    policy: InputPolicy,
    buf: ChannelBuffer,
    /// 数字键的显示串（保留前导零：频道 `01` 与 `1` 不是同一台）。
    pending: String,
    key: Key,
}

impl Default for Remote {
    fn default() -> Self {
        Self::new()
    }
}

impl Remote {
    pub fn new() -> Self {
        Self {
            mode: InputMode::Remote,
            tracker: GestureTracker::new(),
            policy: InputPolicy::new(),
            buf: ChannelBuffer::default(),
            pending: String::new(),
            key: Key::Home,
        }
    }

    pub fn mode(&self) -> InputMode {
        self.mode
    }

    /// 累计中的频道号（`""` = 没在输入）。
    pub fn pending(&self) -> String {
        self.pending.clone()
    }

    /// 喂一个按键事件。
    ///
    /// `profile` 由调用方从**已启用**插件里取，停用即传 `None`；
    /// `keyboard` 是 `core.keyboard` 插件是否仍启用——它提供兜底键表，
    /// 停用后遥控映射就该一起失效（否则「停用」只是界面上的一个开关）。
    pub fn feed(
        &mut self,
        dom: &str,
        state: KeyState,
        at_ms: u64,
        profile: Option<&DeviceProfile>,
        keyboard: bool,
    ) -> Outcome {
        let Some(key) = resolve(dom) else {
            return Outcome::empty();
        };
        self.key = key;

        // 长按/短按都要等抬起才知道，所以按下时只登记；其余键按下即发。
        match state {
            KeyState::Down => {
                self.tracker.key_down(dom, at_ms);
                if matches!(key, Key::Menu) {
                    return Outcome::empty();
                }
                self.emit(key, Gesture::Short, at_ms, profile, keyboard)
            }
            KeyState::Up => {
                let Some(gesture) = self.tracker.key_up(dom, at_ms) else {
                    // 乱序/重复的抬起不猜（与 GestureTracker 的契约一致）。
                    return Outcome::empty();
                };
                if !matches!(key, Key::Menu) {
                    return Outcome::empty();
                }
                self.emit(key, gesture, at_ms, profile, keyboard)
            }
        }
    }

    fn emit(
        &mut self,
        key: Key,
        gesture: Gesture,
        at_ms: u64,
        profile: Option<&DeviceProfile>,
        keyboard: bool,
    ) -> Outcome {
        let mut out = Outcome::empty();
        if !keyboard {
            out.reason = Some(
                "核心键表已停用（插件 com.fluxhub.core.keyboard）：遥控映射一并失效".to_string(),
            );
            return out;
        }

        // 数字键直达缓冲：去抖会把「1、2」连打里的第二位吞掉，这里必须绕开策略层。
        if let Key::Digit(d) = key {
            self.buf.push(d);
            // 与 ChannelBuffer 的 4 位上限一致，显示串不无限长。
            if self.pending.len() < 4 {
                self.pending.push(char::from(b'0' + d as u8));
            }
            out.pending = self.pending.clone();
            out.actions.push(ActionOut {
                id: "x.fluxhub.player.channel_digit".to_string(),
                count: 1,
            });
            return out;
        }

        let Some(id) = self.action_id(key, gesture, profile) else {
            out.reason = Some(format!(
                "{:?} 在当前离线表里没有映射（插件停用或设备级动作）",
                key
            ));
            return out;
        };
        let Ok(action) = Action::parse(&id) else {
            out.reason = Some(format!("动作 id 不合规：{id}"));
            return out;
        };

        let n = Normalized {
            action,
            source: SOURCE,
            at_ms,
            raw: key.shortcut_name().to_string(),
        };
        self.policy.feed(n, at_ms);
        // 一次按键就是一个结算点：不让导航/触发落在同一帧桶里互相吞掉。
        for e in self.policy.flush(at_ms, true) {
            out.actions.push(ActionOut {
                id: e.action.as_id().to_string(),
                count: e.count,
            });
        }
        if out.actions.is_empty() {
            out.reason = Some("被 50ms 同源去抖吞掉（连按过快）".to_string());
        }
        out.pending = self.pending();
        out
    }

    /// 按键 → 动作 id。优先级说明见模块文档：
    /// ① 已启用设备 profile（插件数据）→ ② 标准键盘快捷键表 → ③ 核心键表兜底。
    fn action_id(
        &mut self,
        key: Key,
        gesture: Gesture,
        profile: Option<&DeviceProfile>,
    ) -> Option<String> {
        if let Some(p) = profile {
            if let Some(pk) = Some(key.profile_key()).filter(|s| !s.is_empty()) {
                // 语音键的手势在键表里是 hold（按住说话），不是 short。
                let g = if matches!(key, Key::Voice) {
                    "hold"
                } else {
                    gesture.as_str()
                };
                match p.resolve(pk, self.mode, g) {
                    Some(ProfileAction::Core(s) | ProfileAction::Ns(s)) => return Some(s),
                    // 设备级/系统级不归业务层（背光、关机之类）。
                    Some(ProfileAction::DeviceLevel | ProfileAction::SystemLevel) => return None,
                    None => {} // unmapped:'reject' → 继续回落
                }
            }
        }
        if let Some(a) = keyboard_shortcut(key.shortcut_name(), false, gesture) {
            return Some(a.as_id().to_string());
        }
        match map_key(&key.raw(), mode_of(self.mode), &mut self.buf) {
            KeyAction::Core(s) => Some(s.to_string()),
            KeyAction::Ns(n, _) => Some(n.to_string()),
            KeyAction::DeviceLevel => None,
        }
    }

    /// 提交频道号（前端在 1.5s 无输入后调用）。空缓冲返回 `None`。
    pub fn commit_channel(&mut self) -> Option<u32> {
        self.pending.clear();
        self.buf.commit()
    }

    pub fn key(&self) -> Key {
        self.key
    }
}

fn mode_of(m: InputMode) -> Mode {
    match m {
        InputMode::AirMouse => Mode::AirMouse,
        _ => Mode::Remote,
    }
}

/// 从**已启用**插件里取第一份能解析的 device profile。
///
/// 每次按键都现取：profile 的启用状态可能刚被改过（设置页停用/启用），
/// 缓存会让「停用后仍然生效」——这正是要避免的退化。解析一份几十条的键表是微秒级。
pub fn active_profile(profiles: &[(String, Value)]) -> Option<(String, DeviceProfile)> {
    for (id, value) in profiles {
        if let Ok(p) = DeviceProfile::parse(value) {
            return Some((id.clone(), p));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g23() -> DeviceProfile {
        // manifest 是「清单」形态，profile 在 contributes.device_profiles[0]。
        let m: Value = serde_json::from_str(crate::plugins::g23pro::MANIFEST_JSON).unwrap();
        DeviceProfile::parse(&m["contributes"]["device_profiles"][0]).expect("g23pro profile")
    }

    #[test]
    fn volume_key_maps_to_core_action_without_profile() {
        let mut r = Remote::new();
        let out = r.feed("AudioVolumeUp", KeyState::Down, 1_000, None, true);
        assert_eq!(out.actions.len(), 1, "{out:?}");
        assert_eq!(out.actions[0].id, "volume_up");
    }

    #[test]
    fn mute_key_maps_to_player_namespace() {
        let mut r = Remote::new();
        let out = r.feed("AudioVolumeMute", KeyState::Down, 1_000, None, true);
        assert_eq!(out.actions[0].id, "x.fluxhub.player.volume_mute", "{out:?}");
    }

    #[test]
    fn digits_accumulate_and_commit() {
        let mut r = Remote::new();
        for (i, k) in ["1", "2", "3"].iter().enumerate() {
            let out = r.feed(k, KeyState::Down, 1_000 + i as u64 * 10, None, true);
            assert_eq!(out.actions[0].id, "x.fluxhub.player.channel_digit");
        }
        assert_eq!(r.pending(), "123");
        assert_eq!(r.commit_channel(), Some(123));
        assert_eq!(
            r.pending(),
            "",
            "提交后必须清空，否则下一台频道号会接在旧数字后面"
        );
    }

    #[test]
    fn unknown_key_is_not_invented() {
        let mut r = Remote::new();
        assert!(
            r.feed("ArrowUp", KeyState::Down, 0, None, true)
                .actions
                .is_empty(),
            "方向键归页面处理"
        );
        assert!(r
            .feed("x", KeyState::Down, 0, None, true)
            .actions
            .is_empty());
    }

    #[test]
    fn rapid_repeat_is_debounced_but_not_lost_after_window() {
        let mut r = Remote::new();
        assert_eq!(
            r.feed("AudioVolumeMute", KeyState::Down, 0, None, true)
                .actions
                .len(),
            1
        );
        let second = r.feed("AudioVolumeMute", KeyState::Down, 20, None, true);
        assert!(second.actions.is_empty(), "20ms 内重复必须被吞：{second:?}");
        assert!(second.reason.is_some(), "被吞也要给原因，不能静默");
        assert_eq!(
            r.feed("AudioVolumeMute", KeyState::Down, 120, None, true)
                .actions
                .len(),
            1,
            "过窗口要放行"
        );
    }

    #[test]
    fn profile_drives_menu_long_press_to_device_level() {
        let p = g23();
        let mut r = Remote::new();
        r.feed("ContextMenu", KeyState::Down, 1_000, Some(&p), true);
        let out = r.feed("ContextMenu", KeyState::Up, 1_600, Some(&p), true);
        assert!(
            out.actions.is_empty(),
            "长按菜单=背光（设备级），不进业务层：{out:?}"
        );
        assert!(out.reason.is_some());

        let mut r = Remote::new();
        r.feed("ContextMenu", KeyState::Down, 1_000, Some(&p), true);
        let short = r.feed("ContextMenu", KeyState::Up, 1_100, Some(&p), true);
        assert_eq!(short.actions[0].id, "menu");
    }

    #[test]
    fn voice_key_maps_to_voice_trigger_through_profile_hold_gesture() {
        let p = g23();
        let mut r = Remote::new();
        let out = r.feed("Voice", KeyState::Down, 1_000, Some(&p), true);
        assert_eq!(out.actions.len(), 1, "{out:?}");
        assert_eq!(out.actions[0].id, "voice_trigger");
        // 抬起不产生第二个动作（结束录音由前端按 Voice up 事件收尾）。
        let up = r.feed("Voice", KeyState::Up, 1_600, Some(&p), true);
        assert!(up.actions.is_empty(), "{up:?}");
        // 没有 profile 时走核心键表兜底，仍是 voice_trigger。
        let mut r2 = Remote::new();
        let bare = r2.feed("VoiceTrigger", KeyState::Down, 1_000, None, true);
        assert_eq!(bare.actions[0].id, "voice_trigger", "{bare:?}");
    }

    #[test]
    fn browser_back_and_home_map_to_back_and_home() {
        let p = g23();
        let mut r = Remote::new();
        let back = r.feed("BrowserBack", KeyState::Down, 1_000, Some(&p), true);
        assert_eq!(back.actions[0].id, "back", "{back:?}");
        let mut r = Remote::new();
        let home = r.feed("BrowserHome", KeyState::Down, 1_000, Some(&p), true);
        assert_eq!(home.actions[0].id, "home", "{home:?}");
    }

    #[test]
    fn disabling_core_keyboard_kills_the_fallback_with_a_reason() {
        let mut r = Remote::new();
        let out = r.feed("AudioVolumeUp", KeyState::Down, 1_000, None, false);
        assert!(out.actions.is_empty(), "核心键表停用后不许再翻译：{out:?}");
        assert!(
            out.reason.unwrap_or_default().contains("核心键表已停用"),
            "失效必须给原因，不能静默"
        );
    }
}
