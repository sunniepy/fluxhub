//! PlayerSession：**组合根**——把「布局状态机 + 插件注册表 + 播放引擎」接成一体。
//!
//! 分层要点（D0）：
//! - 会话不认识 mpv / X11：引擎以 `PlayEngineHandle` 注入插件，会话只调插件 API；
//! - 播放只有一条驱动路径：`session.dispatch/ open_channel → CoreMpv::command → 缝 → 引擎`；
//! - 动作归属走内核两层仲裁的第二层：`(user_pin, priority, id)` 选出声明者，
//!   执行者记在 `executed_by`，二者都留在结果里可审计。
//!
//! 这一层也是「切台不重建引擎」的承担者：同一会话对同一个插件实例反复 `Load`，
//! 插件对同一个引擎实例反复 `loadfile`——vo 不重建，才不会白闪。
use crate::kernel::arbitration::{resolve_handler, HandlerCandidate};
use crate::kernel::error::KernelError;
use crate::kernel::event_bus::EventBus;
use crate::kernel::registry::Registry;
use crate::seam::{EngineEvent, FrameView, PlayEngineHandle, SourceItem, Viewport};
use crate::shell::degrade::{DegradeState, Device, FatalKind, Recovery};
use crate::shell::s2f::layout::{BackLevel, FocusGroup, Page, ShellLayout};

use super::core_mpv::{CoreMpv, PlayCmd, PlayState, TickReport, PLUGIN_ID as CORE_MPV_ID};

/// core 内置插件的仲裁优先级（官方兜底高于可装插件）。
const CORE_PRIORITY: i32 = 10;

/// 音量步进 5%：与 S2-C 滚轮合并（120 delta → 5%）同一口径，键鼠手感一致。
pub const VOLUME_STEP: i32 = 5;

/// `open_channel` 的回执（壳体据此渲染，门禁据此断言）。
#[derive(Debug, Clone, PartialEq)]
pub struct LoadAck {
    pub url: String,
    /// true = 首播（建链），false = 切台（复用同一引擎实例）
    pub first_load: bool,
    pub engine_commands: u64,
    pub state: PlayState,
}

/// 一次动作派发的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct ActionOutcome {
    pub action: String,
    /// 真正执行者（插件 id 或 `kernel.shell`）
    pub executed_by: String,
    /// 仲裁选出的声明者（None = 无插件声明，走内核默认）
    pub declared_by: Option<String>,
    pub changed: bool,
    pub back: Option<BackLevel>,
    pub page: Page,
    pub focus: String,
}

/// 首帧观测（真实像素口径，来自引擎而非自报）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FirstFrame {
    pub elapsed_ms: u64,
    pub stats: FrameView,
    pub misalignment_px: f64,
}

pub struct PlayerSession {
    registry: Registry,
    pub layout: ShellLayout,
    loads: u32,
    switches: u32,
    /// S2-E 降级状态机：开台进 B 档，出帧撤层，引擎报错升 A 档。
    degrade: DegradeState,
    device: Device,
}

impl PlayerSession {
    /// 无引擎会话：纯逻辑（动作派发/返回三级/状态机）可独立门禁。
    pub fn new() -> Result<Self, KernelError> {
        Self::build(super::load_common_plugins()?)
    }

    /// 真播放会话：引擎句柄注入 core.mpv 插件。
    pub fn with_engine(engine: PlayEngineHandle) -> Result<Self, KernelError> {
        Self::build(super::load_common_plugins_with(Some(engine))?)
    }

    /// 真播放会话 + 一份停用名单：按进程级启用集构造，证明「启停贯穿播放链路」。
    ///
    /// 逻辑会话与壳的 `play_open` 必须读**同一份**启用集，否则「停用 core.mpv」
    /// 只在界面上灰一条按钮，引擎照旧起。停用名单由调用方（宿主/门禁）传入，
    /// 内核不碰库——持久化仍留在宿主层（D0 分层不变）。
    pub fn with_engine_and_disabled(
        engine: PlayEngineHandle,
        disabled: &[String],
    ) -> Result<Self, KernelError> {
        let mut reg = super::load_common_plugins_with(Some(engine))?;
        reg.apply_disabled(disabled)?;
        Self::build(reg)
    }

    fn build(registry: Registry) -> Result<Self, KernelError> {
        Ok(Self {
            registry,
            layout: ShellLayout::new(),
            loads: 0,
            switches: 0,
            degrade: DegradeState::new(),
            device: Device::Desktop,
        })
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// 壳侧控制条命令入口：经组合根（PlayerSession → core.mpv 插件 → 缝 → 引擎）
    /// 下发一条播放命令。壳不再直接碰引擎后端；启用集判据仍走同一份注册表。
    ///
    /// 返回 `Ok(changed)`（状态是否变化）；`Err` 只表示「命令没被接受」：
    /// 播放驱动被停用、插件缺失、或引擎下发失败（与「状态本来就没变」区分开）。
    pub fn command(&mut self, cmd: PlayCmd) -> Result<bool, String> {
        if !self.playback_admissible() {
            return Err("E_PLAY_DRIVER_DISABLED".into());
        }
        let bus = self.bus();
        let p = self.mpv()?;
        let errors = p.error_count();
        let changed = p.command(cmd, &bus);
        if p.error_count() > errors {
            return Err("E_PLAYER_DISPATCH_FAILED: 播放引擎未接受命令".into());
        }
        Ok(changed)
    }

    /// 当前降级档位摘要（壳侧 `player_state` 可观测）。
    pub fn degrade_fatal(&self) -> bool {
        self.degrade.is_fatal()
    }

    pub fn bus(&self) -> EventBus {
        self.registry.events().clone()
    }

    pub fn has_engine(&mut self) -> bool {
        self.mpv().map(|p| p.has_engine()).unwrap_or(false)
    }

    pub fn engine_commands(&mut self) -> u64 {
        self.mpv().map(|p| p.engine_commands()).unwrap_or(0)
    }

    pub fn viewport(&mut self) -> Option<Viewport> {
        self.mpv().ok().and_then(|p| p.viewport())
    }

    /// 播放状态克隆（借用期短，避免壳体持锁）。
    pub fn state(&mut self) -> Option<PlayState> {
        self.mpv().ok().map(|p| p.state().clone())
    }

    /// 观屏距离（决定降级层按钮尺寸：桌面 120×40 / TV 160×48）。
    pub fn set_device(&mut self, d: Device) {
        self.device = d;
    }

    pub fn device(&self) -> Device {
        self.device
    }

    pub fn degrade(&self) -> &DegradeState {
        &self.degrade
    }

    /// 重试：撤 A 档恢复层，焦点 0ms 回播放键（§7.8 焦点裁定）。
    pub fn retry_recovery(&mut self) -> Option<Recovery> {
        if !self.degrade.is_fatal() {
            return None;
        }
        let r = self.degrade.first_frame()?;
        self.layout.focus_group = FocusGroup::Player;
        self.layout.focus_id = r.focus_id.clone();
        self.bus().emit(
            CORE_MPV_ID,
            "player:recover",
            serde_json::json!({ "cover_ms": r.cover_ms, "focus": r.focus_id, "executed_by": CORE_MPV_ID }),
        );
        Some(r)
    }

    pub fn loads(&self) -> u32 {
        self.loads
    }

    pub fn switches(&self) -> u32 {
        self.switches
    }

    fn mpv(&mut self) -> Result<&mut CoreMpv, String> {
        self.registry
            .plugin_mut(CORE_MPV_ID)
            .and_then(|p| p.as_any().downcast_mut::<CoreMpv>())
            .ok_or_else(|| format!("E_PLAYER_PLUGIN_MISSING: {CORE_MPV_ID}"))
    }

    /// 当前启用集里是否还有播放驱动（与壳 `play_open` 同一判据）。
    pub fn playback_admissible(&self) -> bool {
        self.registry.enabled_playback_driver().is_some()
    }

    /// 打开/切换频道：一律经插件下发 `Load`（同一引擎实例 → 不重建 vo）。
    ///
    /// 播放驱动被停用时**拒绝起播**，而不是界面灰了按钮、引擎仍在后台跑——
    /// 这是「启停贯穿播放链路」在逻辑会话侧的落点。
    pub fn open_channel(&mut self, item: &SourceItem) -> Result<LoadAck, String> {
        self.open_channel_at(item, 0)
    }

    /// 同 [`Self::open_channel`]，但从 `start_ms` 起播（续播 / 恢复位置）。
    /// `start_ms` 随 `Load` 下发到引擎；≤0 视作从头。
    pub fn open_channel_at(&mut self, item: &SourceItem, start_ms: i64) -> Result<LoadAck, String> {
        if !self.playback_admissible() {
            return Err("E_PLAY_DRIVER_DISABLED".into());
        }
        let bus = self.bus();
        let first = self.loads == 0;
        let p = self.mpv()?;
        let errors = p.error_count();
        let changed = p.command(PlayCmd::Load(item.url.clone(), start_ms.max(0)), &bus);
        // core.mpv 在引擎下发失败时 error_count 递增且返回 false；
        // 而状态未变（例如同地址从头重播）不算拒绝，不能误报。
        if !changed && p.error_count() > errors {
            return Err("E_PLAYER_LOAD_REJECTED".into());
        }
        let engine_commands = p.engine_commands();
        let state = p.state().clone();
        self.degrade.begin_wait(std::time::Instant::now());
        self.loads += 1;
        if !first {
            self.switches += 1;
        }
        bus.emit(
            CORE_MPV_ID,
            "player:channel",
            serde_json::json!({
                "id": item.id,
                "title": item.title,
                "url": item.url,
                "switch": !first,
            }),
        );
        Ok(LoadAck {
            url: item.url.clone(),
            first_load: first,
            engine_commands,
            state,
        })
    }

    /// 设绝对音量（0..100）。静音中调音量会解除静音（用户意图是「要听见」）。
    pub fn set_volume(&mut self, v: i32) -> bool {
        let bus = self.bus();
        let mut changed = false;
        let mut applied = v.clamp(0, 100);
        if let Ok(p) = self.mpv() {
            changed = p.command(PlayCmd::SetVolume(v), &bus);
            applied = p.state().volume;
        }
        bus.emit(
            CORE_MPV_ID,
            "player:volume",
            serde_json::json!({
                "volume": applied,
                "muted": false,
                "delta": 0,
                "executed_by": CORE_MPV_ID,
            }),
        );
        changed
    }

    /// 相对调音量（步进见 [`VOLUME_STEP`]）。
    pub fn adjust_volume(&mut self, delta: i32) -> bool {
        let cur = self.mpv().map(|p| p.state().volume).unwrap_or(100);
        let target = (cur + delta).clamp(0, 100);
        let bus = self.bus();
        let mut changed = false;
        if let Ok(p) = self.mpv() {
            changed = p.command(PlayCmd::SetVolume(target), &bus);
        }
        bus.emit(
            CORE_MPV_ID,
            "player:volume",
            serde_json::json!({
                "volume": target,
                "muted": false,
                "delta": delta,
                "executed_by": CORE_MPV_ID,
            }),
        );
        changed
    }

    /// 静音开/关。mpv 自己保留 `volume`，关静音即恢复原音量（不需要我们记账）。
    pub fn toggle_mute(&mut self) -> bool {
        let bus = self.bus();
        let mut changed = false;
        let mut muted = false;
        let mut volume = 100;
        if let Ok(p) = self.mpv() {
            let m = !p.state().muted;
            changed = p.command(PlayCmd::Mute(m), &bus);
            muted = m;
            volume = p.state().volume;
        }
        bus.emit(
            CORE_MPV_ID,
            "player:volume",
            serde_json::json!({
                "volume": volume,
                "muted": muted,
                "delta": 0,
                "executed_by": CORE_MPV_ID,
            }),
        );
        changed
    }

    /// 推进一拍：回收引擎消息 + 同步状态 + 推进降级档位（UI 循环每帧调一次）。
    pub fn tick(&mut self) -> TickReport {
        let bus = self.bus();
        let report = match self.mpv() {
            Ok(p) => p.tick(&bus),
            Err(_) => TickReport::default(),
        };

        // 事件 → 档位：出帧撤层；引擎错误立即升 A 档（解码失败不需要等 2s）。
        for e in &report.events {
            match e {
                EngineEvent::FirstFrame { .. } => {
                    if let Some(r) = self.degrade.first_frame() {
                        self.layout.focus_group = FocusGroup::Player;
                        self.layout.focus_id = r.focus_id;
                    }
                }
                EngineEvent::Error(_) => self.degrade.on_fatal(FatalKind::DecodeFailed),
                _ => {}
            }
        }
        self.degrade.tick(std::time::Instant::now());
        self.sync_degrade_focus();
        report
    }

    /// A 档焦点必落重试钮（不丢焦点）；其余档位不抢焦点。
    fn sync_degrade_focus(&mut self) {
        if let Some(t) = self.degrade.focus_target() {
            self.layout.focus_group = FocusGroup::Overlay;
            self.layout.focus_id = t.to_string();
        }
    }

    /// 轮询直到首帧（或超时）；返回真实像素口径的首帧观测。
    pub fn wait_first_frame(&mut self, timeout: std::time::Duration) -> Option<FirstFrame> {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            let r = self.tick();
            if let Some(EngineEvent::FirstFrame {
                elapsed_ms,
                stats,
                misalignment_px,
            }) = r
                .events
                .iter()
                .find(|e| matches!(e, EngineEvent::FirstFrame { .. }))
            {
                return Some(FirstFrame {
                    elapsed_ms: *elapsed_ms,
                    stats: *stats,
                    misalignment_px: *misalignment_px,
                });
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        None
    }

    /// 动作派发（core 14 + `x.fluxhub.player.*`）。
    /// `confirm` 在播放器上下文解释为播放/暂停（裁定③，§7A.8）。
    pub fn dispatch(&mut self, action: &str) -> ActionOutcome {
        let declared_by = self.declared_by(action);
        let bus = self.bus();
        let mut changed = false;
        let mut back = None;
        let executed_by: String;

        match action {
            "confirm" | "x.fluxhub.player.media_play_pause" => {
                executed_by = CORE_MPV_ID.into();
                if let Ok(p) = self.mpv() {
                    changed = p.command(PlayCmd::Confirm, &bus);
                }
            }
            "x.fluxhub.player.seek_forward" => {
                executed_by = CORE_MPV_ID.into();
                if let Ok(p) = self.mpv() {
                    changed = p.command(PlayCmd::Seek(10_000), &bus);
                }
            }
            "x.fluxhub.player.seek_backward" => {
                executed_by = CORE_MPV_ID.into();
                if let Ok(p) = self.mpv() {
                    changed = p.command(PlayCmd::Seek(-10_000), &bus);
                }
            }
            "volume_up" | "volume_down" => {
                executed_by = CORE_MPV_ID.into();
                let step = if action == "volume_up" {
                    VOLUME_STEP
                } else {
                    -VOLUME_STEP
                };
                changed = self.adjust_volume(step);
            }
            "x.fluxhub.player.volume_mute" => {
                executed_by = CORE_MPV_ID.into();
                changed = self.toggle_mute();
            }
            "back" => {
                // 返回只动焦点/层级，不碰播放（§7.7 播放不中断）
                executed_by = "kernel.shell".into();
                back = Some(self.layout.back());
            }
            "menu" => {
                executed_by = "kernel.shell".into();
                self.layout.open_overlay();
                changed = true;
            }
            "home" => {
                executed_by = "kernel.shell".into();
                self.layout.page = Page::Home;
                self.layout.focus_group = FocusGroup::Main;
                self.layout.focus_id = "home_first".into();
                changed = true;
            }
            "focus_reset" => {
                executed_by = "kernel.shell".into();
                self.layout.focus_group = FocusGroup::Player;
                self.layout.focus_id = crate::shell::s2f::layout::FOCUS_ANCHOR.into();
                changed = true;
            }
            // 播放页内方向键不移动焦点（焦点恒在播放键，§7.7）
            _ => executed_by = "kernel.shell".into(),
        }

        bus.emit(
            CORE_MPV_ID,
            "player:action",
            serde_json::json!({
                "action": action,
                "executed_by": executed_by,
                "declared_by": declared_by,
            }),
        );
        ActionOutcome {
            action: action.into(),
            executed_by,
            declared_by,
            changed,
            back,
            page: self.layout.page,
            focus: self.layout.focus_id.clone(),
        }
    }

    /// 内核第二层仲裁：谁声明了这条动作（(user_pin, priority, id) 降序取唯一）。
    ///
    /// `confirm` 是核心 14 动作，本身不出现在任何 manifest 里；播放器上下文按裁定③
    /// 特化为 `x.fluxhub.player.media_play_pause`，再由仲裁选出声明者。
    fn declared_by(&self, action: &str) -> Option<String> {
        let probe = match action {
            "confirm" => "x.fluxhub.player.media_play_pause",
            other => other,
        };
        // 只认已启用插件的声明：`contributed_actions` 按 enabled 过滤，
        // 停用的插件声明仍留在注册表（重新启用免重装），但不得参与仲裁。
        let candidates: Vec<HandlerCandidate> = self
            .registry
            .contributed_actions()
            .into_iter()
            .filter(|(_, name)| name == probe)
            .map(|(id, _)| HandlerCandidate {
                user_pin: 0,
                priority: if id.starts_with("com.fluxhub.core") {
                    CORE_PRIORITY
                } else {
                    0
                },
                id,
            })
            .collect();
        resolve_handler(&candidates).map(|h| h.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seam::{EngineSnapshot, PlayEngine, PlayError};

    struct Silent(EngineSnapshot);

    impl PlayEngine for Silent {
        fn apply(&mut self, _c: &crate::seam::EngineCmd) -> Result<(), PlayError> {
            Ok(())
        }
        fn pump(&mut self, _t: f64) -> Vec<EngineEvent> {
            Vec::new()
        }
        fn snapshot(&self) -> EngineSnapshot {
            self.0.clone()
        }
    }

    fn session() -> PlayerSession {
        let h = PlayEngineHandle::spawn(Viewport::default(), || {
            Ok(Silent(EngineSnapshot::default()))
        })
        .expect("spawn");
        PlayerSession::with_engine(h).expect("session")
    }

    fn item(url: &str) -> SourceItem {
        SourceItem {
            id: "c1".into(),
            kind: crate::seam::SourceKind::Live,
            title: "CCTV-1".into(),
            url: url.into(),
            group: None,
            logo: None,
            need_resolve: false,
        }
    }

    #[test]
    fn confirm_routes_to_core_mpv_by_arbitration() {
        let mut s = session();
        let o = s.dispatch("confirm");
        assert_eq!(o.executed_by, CORE_MPV_ID);
        assert_eq!(
            o.declared_by.as_deref(),
            Some(CORE_MPV_ID),
            "media_play_pause 声明者应为 core.mpv"
        );
    }

    #[test]
    fn back_three_levels_never_touches_engine() {
        let mut s = session();
        s.open_channel(&item("/tmp/a.mp4")).expect("load");
        let before = s.engine_commands();
        s.layout.toggle_sidebar();
        s.layout.push_modal("confirm_install");
        assert_eq!(s.dispatch("back").back, Some(BackLevel::PopOverlay));
        assert_eq!(s.dispatch("back").back, Some(BackLevel::SidebarToMain));
        assert_eq!(s.dispatch("back").back, Some(BackLevel::ToHome));
        assert_eq!(s.engine_commands(), before, "返回键不得触碰引擎");
        assert!(s.state().unwrap().playing, "返回不得停播");
    }

    #[test]
    fn channel_switch_reuses_one_engine() {
        let mut s = session();
        let a = s.open_channel(&item("/tmp/a.mp4")).expect("first");
        assert!(a.first_load);
        let b = s.open_channel(&item("/tmp/b.ts")).expect("switch");
        assert!(!b.first_load);
        assert_eq!(s.loads(), 2);
        assert_eq!(s.switches(), 1);
        // 同一引擎实例：命令数累加而不是回落到 1
        assert!(b.engine_commands > a.engine_commands);
    }

    /// 启停贯穿播放链路：停用播放驱动后，逻辑会话与真实播放读的是同一份启用集。
    /// 「界面灰了一条按钮、引擎照旧起」正是这条要钉死的退化。
    #[test]
    fn disabled_play_driver_refuses_load_and_arbitration() {
        let h = PlayEngineHandle::spawn(Viewport::default(), || {
            Ok(Silent(EngineSnapshot::default()))
        })
        .expect("spawn");
        let mut s = PlayerSession::with_engine_and_disabled(h, &[CORE_MPV_ID.to_string()])
            .expect("session with disabled driver");

        assert!(!s.playback_admissible(), "停用后不应还有播放驱动");
        // 停用时 on_disable 自己发了一条 Stop（这是合法的收尾）；记下基线，
        // 起播不得在它之上再加命令——「灰按钮照旧播」正是要钉死的退化。
        let baseline = s.engine_commands();
        assert_eq!(
            s.open_channel(&item("/tmp/a.mp4")).unwrap_err(),
            "E_PLAY_DRIVER_DISABLED"
        );
        assert_eq!(
            s.engine_commands(),
            baseline,
            "停用后起播不得往引擎下发命令"
        );

        // 仲裁也不认停用插件的声明：confirm 不再由 core.mpv 声明。
        let o = s.dispatch("confirm");
        assert_eq!(o.declared_by, None, "停用插件的动作声明不得参与仲裁");

        // 重新启用后恢复（声明保留，不必重装）。
        assert!(!s.registry().is_enabled(CORE_MPV_ID));
        s.registry.enable(CORE_MPV_ID).expect("re-enable");
        assert!(s.playback_admissible());
        assert!(s.open_channel(&item("/tmp/a.mp4")).is_ok());
    }
}
