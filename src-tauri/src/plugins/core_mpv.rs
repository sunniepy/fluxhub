//! com.fluxhub.core.mpv —— play_engine 缝（S2-D，§8.2 #1）。
//! 播放器上下文里 confirm 解释为播放暂停（裁定③，§7A.8）。
//!
//! 本插件是**播放的唯一驱动方**：
//! - 上层只调 `command()`，它把 `PlayCmd` 翻成 `EngineCmd` 经缝下发；
//! - 引擎实况经 `tick()` 以快照回收，插件不猜状态；
//! - 插件**不认识** X11 / libmpv（源码里不出现壳体模块路径）：真引擎由组合根
//!   注入 `PlayEngineHandle`（`shell::s2d::playback`），插件只依赖 `seam::play`。
//!   这条约束由 `tests/player_gate.rs` 的源码扫描门禁守着。
use crate::kernel::error::KernelError;
use crate::kernel::event_bus::EventBus;
use crate::kernel::manifest::Manifest;
use crate::kernel::registry::{Host, Plugin};
use crate::seam::{EngineCmd, EngineEvent, EngineSnapshot, PlayEngineHandle, PlayError, Viewport};
use std::any::Any;
use std::time::{Duration, Instant};

pub const PLUGIN_ID: &str = "com.fluxhub.core.mpv";

/// 乐观 UI 的容忍窗口：用户刚按下暂停/播放，引擎快照可能还停在旧值，
/// 这段时间内以本地意图为准，避免按钮闪回。
const INTENT_GRACE: Duration = Duration::from_millis(400);

pub const MANIFEST_JSON: &str = r#"{
  "id": "com.fluxhub.core.mpv",
  "name": "MPV 播放引擎",
  "version": "0.6.0",
  "category": "play_engine",
  "lifecycle": { "on_load": "init", "on_suspend": "suspend", "on_unload": "dispose" },
  "runtime": "builtin",
  "trust_level": "official",
  "permissions": ["system"],
  "config_schema": {
    "properties": {
      "hwdec": { "type": "enum", "title": "硬解", "values": ["auto", "yes", "no"], "default": "auto" },
      "subtitleSize": { "type": "number", "title": "字幕字号", "minimum": 8, "maximum": 72, "default": 20 },
      "rememberPosition": { "type": "boolean", "title": "记住播放位置", "default": true }
    }
  },
  "contributes": {
    "seams": ["play_engine"],
    "slots": [
      "play_engine",
      { "slot": "view", "key": "player", "priority": 10, "component": "core.player.view" },
      { "slot": "control_action", "key": "media_play_pause", "priority": 50,
        "payload": { "action": "x.fluxhub.player.media_play_pause", "label": "播放/暂停", "primary": true } },
      { "slot": "control_action", "key": "seek_backward", "priority": 40,
        "payload": { "action": "x.fluxhub.player.seek_backward", "label": "快退 10 秒" } },
      { "slot": "control_action", "key": "seek_forward", "priority": 30,
        "payload": { "action": "x.fluxhub.player.seek_forward", "label": "快进 10 秒" } },
      { "slot": "control_action", "key": "media_prev", "priority": 20,
        "payload": { "action": "x.fluxhub.player.media_prev", "label": "上一个" } },
      { "slot": "control_action", "key": "media_next", "priority": 10,
        "payload": { "action": "x.fluxhub.player.media_next", "label": "下一个" } }
    ],
    "actions": [
      { "name": "x.fluxhub.player.media_play_pause", "handler": "com.fluxhub.core.mpv.playPause" },
      { "name": "x.fluxhub.player.media_prev", "handler": "com.fluxhub.core.mpv.prev" },
      { "name": "x.fluxhub.player.media_next", "handler": "com.fluxhub.core.mpv.next" },
      { "name": "x.fluxhub.player.seek_forward", "handler": "com.fluxhub.core.mpv.seekForward" },
      { "name": "x.fluxhub.player.seek_backward", "handler": "com.fluxhub.core.mpv.seekBackward" }
    ]
  }
}"#;

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct PlayState {
    pub url: Option<String>,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub playing: bool,
    pub volume: i32,
    pub muted: bool,
    pub speed: f32,
    /// 引擎实况：解码格式（None = 无引擎或未出帧）
    pub video_format: Option<String>,
    /// 引擎实况：硬解后端（`no` = 软解）
    pub hwdec: Option<String>,
    /// 引擎实况：音频输出后端（`null` = 无可用声卡时的降级）
    pub ao: Option<String>,
    /// 引擎实况：音频编码（如 `aac` / `mp3`）
    pub audio_codec: Option<String>,
    /// 首帧耗时（真实像素口径），None = 尚未出帧
    pub first_frame_ms: Option<u64>,
}

impl Default for PlayState {
    fn default() -> Self {
        Self {
            url: None,
            position_ms: 0,
            duration_ms: 0,
            playing: false,
            volume: 100,
            muted: false,
            speed: 1.0,
            video_format: None,
            hwdec: None,
            ao: None,
            audio_codec: None,
            first_frame_ms: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlayCmd {
    Load(String, i64),
    Play,
    Pause,
    Toggle,
    Stop,
    /// 相对跳转（毫秒，正=快进 / 负=快退）。
    Seek(i64),
    /// 绝对跳转（毫秒，0..duration）。
    SeekAbs(i64),
    SetVolume(i32),
    Mute(bool),
    SetSpeed(f32),
    /// 切轨：`kind` = `audio` / `sub`，`id` ≤ 0 表示关闭该类轨道（壳的控制条选轨）。
    SelectTrack { kind: String, id: i64 },
    /// confirm 在播放器上下文（裁定③）
    Confirm,
}

/// 一次 `tick` 的产物（壳体/门禁据此判断「这一拍发生了什么」）。
#[derive(Debug, Clone, Default)]
pub struct TickReport {
    pub events: Vec<EngineEvent>,
    pub changed: bool,
    pub fatal: Option<String>,
}

pub struct CoreMpv {
    manifest: Manifest,
    state: PlayState,
    engine: Option<PlayEngineHandle>,
    viewport: Option<Viewport>,
    /// 本地暂停意图（含截止时刻），见 `INTENT_GRACE`。
    pause_intent: Option<(bool, Instant)>,
    errors: u64,
}

impl CoreMpv {
    /// 无引擎：纯状态机（逻辑门禁与降级路径用）。
    pub fn new() -> Self {
        Self {
            manifest: serde_json::from_str(MANIFEST_JSON).expect("core.mpv manifest"),
            state: PlayState::default(),
            engine: None,
            viewport: None,
            pause_intent: None,
            errors: 0,
        }
    }

    /// 接上真引擎（组合根注入；插件本身不构造引擎）。
    pub fn with_engine(engine: PlayEngineHandle) -> Self {
        let mut s = Self::new();
        s.viewport = Some(engine.viewport());
        s.engine = Some(engine);
        s
    }

    pub fn state(&self) -> &PlayState {
        &self.state
    }

    pub fn viewport(&self) -> Option<Viewport> {
        self.viewport
    }

    pub fn has_engine(&self) -> bool {
        self.engine.is_some()
    }

    /// 已下发引擎命令条数（0 表示播放没被真正驱动）。
    pub fn engine_commands(&self) -> u64 {
        self.engine.as_ref().map(|e| e.sent()).unwrap_or(0)
    }

    pub fn error_count(&self) -> u64 {
        self.errors
    }

    /// 执行命令；返回是否发生状态变化。事件：play_engine:state。
    /// 有引擎时命令同时经缝下发——**下发失败不改状态**（不假装播了）。
    pub fn command(&mut self, cmd: PlayCmd, events: &EventBus) -> bool {
        let before = self.state.clone();
        if let Some(ec) = self.to_engine_cmd(&cmd) {
            if let Some(h) = self.engine.as_mut() {
                if let Err(e) = h.send(ec) {
                    self.errors += 1;
                    events.emit(
                        PLUGIN_ID,
                        "play_engine:error",
                        serde_json::json!({ "message": e.to_string(), "phase": "dispatch" }),
                    );
                    return false;
                }
            }
        }
        match cmd {
            PlayCmd::Load(url, dur) => {
                self.state.url = Some(url);
                self.state.duration_ms = dur.max(0);
                self.state.position_ms = 0;
                self.state.playing = true;
                self.state.first_frame_ms = None;
                self.pause_intent = None;
            }
            PlayCmd::Play => {
                self.state.playing = true;
                self.note_intent(false);
            }
            PlayCmd::Pause => {
                self.state.playing = false;
                self.note_intent(true);
            }
            PlayCmd::Toggle | PlayCmd::Confirm => {
                self.state.playing = !self.state.playing;
                self.note_intent(!self.state.playing);
            }
            PlayCmd::Stop => {
                self.state.playing = false;
                self.state.position_ms = 0;
                self.state.first_frame_ms = None;
                self.state.video_format = None;
                self.pause_intent = None;
            }
            PlayCmd::Seek(ms) => {
                self.state.position_ms =
                    (self.state.position_ms + ms).clamp(0, self.state.duration_ms.max(0));
            }
            PlayCmd::SeekAbs(ms) => {
                self.state.position_ms = ms.clamp(0, self.state.duration_ms.max(0));
            }
            PlayCmd::SetVolume(v) => {
                // 静音中调音量 = 用户要听见（与 `PlayerSession::set_volume` 的契约一致）。
                // 只改本插件的逻辑态不够：mpv 的 `mute` 属性仍为真，快照回写会把
                // `muted` 拉回来，用户听到的就是「调音量没用 / 有时没有声音」。
                if self.state.muted {
                    if let Some(h) = self.engine.as_mut() {
                        if let Err(e) = h.send(EngineCmd::Mute(false)) {
                            self.errors += 1;
                            events.emit(
                                PLUGIN_ID,
                                "play_engine:error",
                                serde_json::json!({
                                    "message": e.to_string(),
                                    "phase": "dispatch",
                                }),
                            );
                        }
                    }
                }
                self.state.volume = v.clamp(0, 100);
                self.state.muted = false;
            }
            PlayCmd::Mute(m) => self.state.muted = m,
            PlayCmd::SetSpeed(s) => self.state.speed = s.clamp(0.25, 4.0),
            // 切轨只下发引擎，不改变本插件的播放状态（轨道全集由引擎快照回传）。
            PlayCmd::SelectTrack { .. } => {}
        }
        let changed = self.state != before;
        if changed {
            events.emit(
                PLUGIN_ID,
                "play_engine:state",
                serde_json::to_value(&self.state).unwrap(),
            );
        }
        changed
    }

    /// 把插件命令翻成缝命令；无对应则返回 None（纯状态操作）。
    fn to_engine_cmd(&self, cmd: &PlayCmd) -> Option<EngineCmd> {
        match cmd {
            PlayCmd::Load(url, start_ms) => Some(EngineCmd::Load {
                url: url.clone(),
                start_ms: *start_ms,
            }),
            PlayCmd::Play => Some(EngineCmd::Pause(false)),
            PlayCmd::Pause => Some(EngineCmd::Pause(true)),
            PlayCmd::Toggle | PlayCmd::Confirm => Some(EngineCmd::TogglePause),
            PlayCmd::Stop => Some(EngineCmd::Stop),
            PlayCmd::Seek(ms) => Some(EngineCmd::SeekRel(*ms)),
            PlayCmd::SeekAbs(ms) => Some(EngineCmd::SeekAbs(*ms)),
            PlayCmd::SetVolume(v) => Some(EngineCmd::Volume((*v).clamp(0, 100))),
            PlayCmd::Mute(m) => Some(EngineCmd::Mute(*m)),
            PlayCmd::SetSpeed(s) => Some(EngineCmd::Speed(*s)),
            PlayCmd::SelectTrack { kind, id } => Some(EngineCmd::SelectTrack {
                kind: kind.clone(),
                id: *id,
            }),
        }
    }

    fn note_intent(&mut self, paused: bool) {
        if self.engine.is_some() {
            self.pause_intent = Some((paused, Instant::now()));
        }
    }

    /// 回收引擎消息：快照同步状态、事件上抛总线。壳体循环只调这一个。
    pub fn tick(&mut self, events: &EventBus) -> TickReport {
        let mut report = TickReport::default();
        let Some(handle) = self.engine.as_mut() else {
            return report;
        };
        let batch = handle.poll(Duration::ZERO);
        report.fatal = batch.fatal.clone();

        let before = self.state.clone();
        if let Some(s) = &batch.snapshot {
            self.merge_snapshot(s);
        }
        for ev in &batch.events {
            match ev {
                EngineEvent::Loaded { duration_ms, .. } => {
                    if *duration_ms > 0 {
                        self.state.duration_ms = *duration_ms;
                    }
                }
                EngineEvent::FirstFrame { elapsed_ms, .. } => {
                    self.state.first_frame_ms = Some(*elapsed_ms);
                }
                EngineEvent::Eof => {
                    self.state.playing = false;
                    self.state.position_ms = self.state.duration_ms;
                }
                EngineEvent::Error(msg) => {
                    self.errors += 1;
                    self.state.playing = false;
                    events.emit(
                        PLUGIN_ID,
                        "play_engine:error",
                        serde_json::json!({ "message": msg }),
                    );
                }
                EngineEvent::VideoReconfig { format } => {
                    self.state.video_format = format.clone();
                }
            }
            events.emit(PLUGIN_ID, "play_engine:event", event_payload(ev));
        }
        if let Some(EngineEvent::FirstFrame {
            elapsed_ms,
            stats,
            misalignment_px,
        }) = batch
            .events
            .iter()
            .find(|e| matches!(e, EngineEvent::FirstFrame { .. }))
        {
            events.emit(
                PLUGIN_ID,
                "play_engine:first_frame",
                serde_json::json!({
                    "elapsed_ms": elapsed_ms,
                    "non_black_ratio": stats.non_black_ratio,
                    "white_ratio": stats.white_ratio,
                    "mean_luma": stats.mean_luma,
                    "misalignment_px": misalignment_px,
                    "url": self.state.url,
                }),
            );
        }
        report.events = batch.events;
        report.changed = self.state != before;
        if report.changed {
            events.emit(
                PLUGIN_ID,
                "play_engine:state",
                serde_json::to_value(&self.state).unwrap(),
            );
        }
        report
    }

    fn merge_snapshot(&mut self, s: &EngineSnapshot) {
        let now = Instant::now();
        let intent_active =
            matches!(self.pause_intent, Some((_, t)) if now.duration_since(t) < INTENT_GRACE);
        if let Some((target, _)) = self.pause_intent {
            if s.paused == target {
                self.pause_intent = None;
            }
        }
        if self.state.url.is_some() && !intent_active {
            self.state.playing = !s.paused;
        }
        if s.position_ms > 0 {
            self.state.position_ms = s.position_ms;
        }
        if s.duration_ms > 0 {
            self.state.duration_ms = s.duration_ms;
        }
        if s.volume > 0 || s.muted {
            self.state.volume = s.volume;
            self.state.muted = s.muted;
        }
        if s.speed > 0.0 {
            self.state.speed = s.speed;
        }
        if s.video_format.is_some() {
            self.state.video_format = s.video_format.clone();
        }
        if s.hwdec.is_some() {
            self.state.hwdec = s.hwdec.clone();
        }
        if s.ao.is_some() {
            self.state.ao = s.ao.clone();
        }
        if s.audio_codec.is_some() {
            self.state.audio_codec = s.audio_codec.clone();
        }
    }
}

fn event_payload(ev: &EngineEvent) -> serde_json::Value {
    match ev {
        EngineEvent::Loaded { url, duration_ms } => {
            serde_json::json!({ "kind": "loaded", "url": url, "duration_ms": duration_ms })
        }
        EngineEvent::FirstFrame {
            elapsed_ms,
            stats,
            misalignment_px,
        } => serde_json::json!({
            "kind": "first_frame",
            "elapsed_ms": elapsed_ms,
            "non_black_ratio": stats.non_black_ratio,
            "misalignment_px": misalignment_px,
        }),
        EngineEvent::VideoReconfig { format } => {
            serde_json::json!({ "kind": "video_reconfig", "format": format })
        }
        EngineEvent::Eof => serde_json::json!({ "kind": "eof" }),
        EngineEvent::Error(m) => serde_json::json!({ "kind": "error", "message": m }),
    }
}

impl Default for CoreMpv {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for CoreMpv {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        host.events.emit(
            PLUGIN_ID,
            "play_engine:ready",
            serde_json::json!({ "engine": self.engine.is_some() }),
        );
        Ok(())
    }

    fn on_disable(&mut self, _host: &mut Host) -> Result<(), KernelError> {
        // 卸载/禁用零残留：停播 + 状态清空（引擎句柄随插件 Drop 关闭，线程 join）
        if let Some(h) = self.engine.as_mut() {
            let _ = h.send(EngineCmd::Stop);
        }
        self.state = PlayState::default();
        self.pause_intent = None;
        Ok(())
    }

    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}

/// 引擎错误 → 插件侧可读原因（保留错误码前缀，便于日志检索）。
pub fn describe(e: &PlayError) -> String {
    e.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seam::{EngineSnapshot, FrameView, PlayEngine};

    struct Fake {
        log: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        snap: EngineSnapshot,
        first_sent: bool,
    }

    impl PlayEngine for Fake {
        fn apply(&mut self, cmd: &EngineCmd) -> Result<(), PlayError> {
            self.log.lock().unwrap().push(cmd.kind().to_string());
            match cmd {
                EngineCmd::Load { .. } => {
                    self.snap.duration_ms = 60_000;
                    self.snap.position_ms = 0;
                    self.snap.paused = false;
                    self.first_sent = false;
                }
                EngineCmd::Pause(b) => self.snap.paused = *b,
                EngineCmd::TogglePause => self.snap.paused = !self.snap.paused,
                EngineCmd::Stop => {
                    self.snap.position_ms = 0;
                    self.snap.paused = true;
                }
                _ => {}
            }
            Ok(())
        }
        fn pump(&mut self, _t: f64) -> Vec<EngineEvent> {
            if !self.first_sent {
                self.first_sent = true;
                return vec![
                    EngineEvent::Loaded {
                        url: "x".into(),
                        duration_ms: 0,
                    },
                    EngineEvent::FirstFrame {
                        elapsed_ms: 120,
                        stats: FrameView {
                            non_black_ratio: 0.6,
                            white_ratio: 0.0,
                            mean_luma: 0.4,
                        },
                        misalignment_px: 0.0,
                    },
                ];
            }
            self.snap.position_ms += 20;
            Vec::new()
        }
        fn snapshot(&self) -> EngineSnapshot {
            self.snap.clone()
        }
    }

    fn attach() -> (CoreMpv, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let l2 = log.clone();
        let h = PlayEngineHandle::spawn(Viewport::default(), move || {
            Ok(Fake {
                log: l2,
                snap: EngineSnapshot::default(),
                first_sent: false,
            })
        })
        .expect("spawn fake engine");
        (CoreMpv::with_engine(h), log)
    }

    /// 引擎在独立线程里 apply：命令记录是异步落地的，全量并发跑时
    /// 「刚 command 就查 log」会偶发读到空。统一等待式，超时如实失败。
    fn wait_cmds(
        log: &std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        pred: impl Fn(&[String]) -> bool,
    ) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_millis(2000);
        loop {
            let v = log.lock().unwrap().clone();
            if pred(&v) {
                return v;
            }
            if Instant::now() >= deadline {
                panic!("engine commands never landed: {v:?}");
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// 等首帧事件与时长一起就位。`Loaded` 与 `FirstFrame` 可能落在不同批次：
    /// 只见首帧就返回会让紧随其后的 `duration_ms` 断言撞到竞态（并发下偶发）。
    fn wait_first_frame(p: &mut CoreMpv, bus: &EventBus, ms: u64) -> bool {
        let deadline = Instant::now() + Duration::from_millis(ms);
        let mut saw_frame = false;
        while Instant::now() < deadline {
            let r = p.tick(bus);
            if r.events
                .iter()
                .any(|e| matches!(e, EngineEvent::FirstFrame { .. }))
            {
                saw_frame = true;
            }
            if saw_frame && p.state().duration_ms > 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn load_goes_through_engine_and_first_frame_lands_in_state() {
        let (mut p, log) = attach();
        let bus = EventBus::new();
        assert!(p.command(PlayCmd::Load("/tmp/a.mp4".into(), 0), &bus));
        assert!(p.has_engine());
        assert!(
            wait_first_frame(&mut p, &bus, 2000),
            "first frame event never arrived"
        );
        assert_eq!(p.state().first_frame_ms, Some(120));
        assert_eq!(p.state().duration_ms, 60_000);
        let cmds = wait_cmds(&log, |c| c.first().map(String::as_str) == Some("load"));
        assert_eq!(cmds.first().map(String::as_str), Some("load"));
        assert!(p.engine_commands() >= 1);
    }

    #[test]
    fn confirm_toggles_once_through_seam() {
        let (mut p, log) = attach();
        let bus = EventBus::new();
        p.command(PlayCmd::Load("/tmp/a.mp4".into(), 0), &bus);
        p.command(PlayCmd::Confirm, &bus);
        assert!(!p.state().playing);
        p.command(PlayCmd::Confirm, &bus);
        assert!(p.state().playing);
        let cmds = wait_cmds(&log, |c| {
            c.iter().filter(|x| *x == "toggle_pause").count() >= 2
        });
        let toggles = cmds.iter().filter(|c| *c == "toggle_pause").count();
        assert_eq!(toggles, 2);
    }

    #[test]
    fn snapshot_position_advances_state() {
        let (mut p, _log) = attach();
        let bus = EventBus::new();
        p.command(PlayCmd::Load("/tmp/a.mp4".into(), 0), &bus);
        wait_first_frame(&mut p, &bus, 2000);
        let before = p.state().position_ms;
        std::thread::sleep(Duration::from_millis(250));
        p.tick(&bus);
        assert!(
            p.state().position_ms > before,
            "position did not advance: {before}"
        );
    }

    #[test]
    fn stop_clears_state_and_hits_engine() {
        let (mut p, log) = attach();
        let bus = EventBus::new();
        p.command(PlayCmd::Load("/tmp/a.mp4".into(), 0), &bus);
        p.command(PlayCmd::Stop, &bus);
        assert!(!p.state().playing);
        assert_eq!(p.state().position_ms, 0);
        let cmds = wait_cmds(&log, |c| c.iter().any(|x| x == "stop"));
        assert!(cmds.iter().any(|c| c == "stop"));
    }
}
