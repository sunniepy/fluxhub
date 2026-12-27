//! 播放门禁（S2-D × player 核心插件）：证明「播放确实是插件驱动的」。
//!
//! 三类证据，都不靠自报：
//! 1. **命令证据**：假引擎记录收到的 `EngineCmd`，逐条核对（load / toggle_pause / stop）；
//! 2. **实况证据**：快照回传后 `PlayState` 真的跟着变（位置、时长、解码格式）；
//! 3. **分层证据**：`core_mpv.rs` / `seam/play.rs` 源码里没有任何 `crate::shell` 依赖，
//!    引擎只能由组合根注入——插件不认识 X11 与 libmpv。
//!
//! 真窗口的那一段在 `s2d_player_gate.rs`（`just test-player` 起 Xvfb 跑）。
use fluxhub::kernel::event_bus::EventBus;
use fluxhub::plugins::player::PlayerSession;
use fluxhub::seam::{
    EngineCmd, EngineEvent, EngineSnapshot, FrameView, PlayEngine, PlayEngineHandle, PlayError,
    SourceItem, SourceKind, Viewport,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MEDIA_A: &str = "/tmp/fluxhub-gate-a.mp4";
const MEDIA_B: &str = "/tmp/fluxhub-gate-b.ts";

#[derive(Default)]
struct Recorder {
    cmds: Mutex<Vec<String>>,
    spawns: AtomicUsize,
}

struct FakeEngine {
    rec: Arc<Recorder>,
    snap: EngineSnapshot,
    first_sent: bool,
    fail_load: bool,
}

impl PlayEngine for FakeEngine {
    fn apply(&mut self, cmd: &EngineCmd) -> Result<(), PlayError> {
        self.rec.cmds.lock().unwrap().push(cmd.kind().to_string());
        match cmd {
            EngineCmd::Load { .. } if self.fail_load => {
                return Err(PlayError::Io("E_PLAY_IO: simulated".into()))
            }
            EngineCmd::Load { .. } => {
                self.snap.duration_ms = 60_000;
                self.snap.position_ms = 0;
                self.snap.paused = false;
                self.snap.video_format = Some("h264".into());
                self.snap.hwdec = Some("no".into());
                self.snap.vo = Some("x11".into());
                self.first_sent = false;
            }
            EngineCmd::Pause(b) => self.snap.paused = *b,
            EngineCmd::TogglePause => self.snap.paused = !self.snap.paused,
            EngineCmd::Volume(v) => self.snap.volume = *v,
            EngineCmd::Mute(m) => self.snap.muted = *m,
            EngineCmd::Speed(s) => self.snap.speed = *s,
            EngineCmd::Stop => {
                self.snap.position_ms = 0;
                self.snap.paused = true;
            }
            _ => {}
        }
        Ok(())
    }

    fn pump(&mut self, _timeout_secs: f64) -> Vec<EngineEvent> {
        if !self.first_sent {
            self.first_sent = true;
            return vec![
                EngineEvent::Loaded {
                    url: MEDIA_A.into(),
                    duration_ms: 60_000,
                },
                EngineEvent::FirstFrame {
                    elapsed_ms: 87,
                    stats: FrameView {
                        non_black_ratio: 0.55,
                        white_ratio: 0.0,
                        mean_luma: 0.31,
                    },
                    misalignment_px: 0.0,
                },
            ];
        }
        self.snap.position_ms += 33;
        Vec::new()
    }

    fn snapshot(&self) -> EngineSnapshot {
        self.snap.clone()
    }
}

fn session_with(fail_load: bool) -> (PlayerSession, Arc<Recorder>) {
    let rec = Arc::new(Recorder::default());
    let r2 = rec.clone();
    let h = PlayEngineHandle::spawn(
        Viewport {
            x: 0,
            y: 0,
            w: 640,
            h: 360,
        },
        move || {
            r2.spawns.fetch_add(1, Ordering::SeqCst);
            Ok(FakeEngine {
                rec: r2.clone(),
                snap: EngineSnapshot::default(),
                first_sent: false,
                fail_load,
            })
        },
    )
    .expect("spawn fake engine");
    (PlayerSession::with_engine(h).expect("session"), rec)
}

fn item(url: &str) -> SourceItem {
    SourceItem {
        id: "ch-1".into(),
        kind: SourceKind::Live,
        title: "CCTV-1 综合".into(),
        url: url.into(),
        group: Some("央视".into()),
        logo: None,
        need_resolve: false,
    }
}

fn drain(
    rx: &std::sync::mpsc::Receiver<fluxhub::kernel::event_bus::Event>,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    while let Ok(e) = rx.try_recv() {
        out.push((e.plugin_id, e.topic));
    }
    out
}

/// 引擎在独立线程里 apply 命令，命令记录是异步落地的。全量并发跑时
/// 「刚 dispatch 就查 recorder」会撞到线程还没调度到 —— 所有证据都走这个等待式，
/// 超时则如实失败（而不是靠 sleep 赌）。
fn wait_cmds(rec: &Arc<Recorder>, pred: impl Fn(&[String]) -> bool) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let cmds = rec.cmds.lock().unwrap().clone();
        if pred(&cmds) {
            return cmds;
        }
        if Instant::now() >= deadline {
            panic!("recorder 命令未到位: {cmds:?}");
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn plugin_drives_engine_and_first_frame_surfaces_on_bus() {
    let (mut s, rec) = session_with(false);
    let bus = s.bus();
    let rx = bus.take_receiver().expect("receiver");

    let ack = s.open_channel(&item(MEDIA_A)).expect("open channel");
    assert!(ack.first_load);
    assert_eq!(ack.state.url.as_deref(), Some(MEDIA_A));

    // 先等首帧：引擎线程必然已把 load 处理完（命令是异步下发的，
    // 全量并发时刚 open_channel 就查 recorder 会撞到线程还没调度到）。
    let ff = s
        .wait_first_frame(Duration::from_secs(2))
        .expect("no first frame");
    // 插件 → 缝 → 引擎：命令真的下去了
    let cmds = wait_cmds(&rec, |c| c.len() >= 1);
    assert_eq!(cmds.first().map(String::as_str), Some("load"));
    assert_eq!(ff.elapsed_ms, 87);
    assert!(ff.stats.non_black_ratio > 0.02);
    assert_eq!(s.state().unwrap().first_frame_ms, Some(87));

    let topics: Vec<String> = drain(&rx).into_iter().map(|(_, t)| t).collect();
    assert!(
        topics.iter().any(|t| t == "play_engine:first_frame"),
        "总线缺首帧事件: {topics:?}"
    );
    assert!(
        topics.iter().any(|t| t == "play_engine:state"),
        "总线缺状态事件: {topics:?}"
    );
    assert!(
        topics.iter().any(|t| t == "player:channel"),
        "总线缺频道事件: {topics:?}"
    );
}

#[test]
fn confirm_pauses_and_resumes_through_the_seam() {
    let (mut s, rec) = session_with(false);
    s.open_channel(&item(MEDIA_A)).expect("open");
    s.wait_first_frame(Duration::from_secs(2));

    let o1 = s.dispatch("confirm");
    assert_eq!(o1.executed_by, "com.fluxhub.core.mpv");
    assert!(!s.state().unwrap().playing);
    let o2 = s.dispatch("confirm");
    assert!(o2.changed);
    assert!(s.state().unwrap().playing);

    let cmds = wait_cmds(&rec, |c| {
        c.iter().filter(|x| *x == "toggle_pause").count() >= 2
    });
    let toggles = cmds.iter().filter(|c| *c == "toggle_pause").count();
    assert_eq!(
        toggles, 2,
        "confirm 必须走引擎的 toggle，而不是只在本地翻 bool"
    );
}

#[test]
fn snapshot_syncs_position_duration_and_decode_format() {
    let (mut s, _rec) = session_with(false);
    s.open_channel(&item(MEDIA_A)).expect("open");
    s.wait_first_frame(Duration::from_secs(2));

    let p0 = s.state().unwrap().position_ms;
    std::thread::sleep(Duration::from_millis(250));
    s.tick();
    let st = s.state().unwrap();
    assert!(
        st.position_ms > p0,
        "位置没跟着引擎走: {p0} -> {}",
        st.position_ms
    );
    assert_eq!(st.duration_ms, 60_000);
    assert_eq!(
        st.video_format.as_deref(),
        Some("h264"),
        "解码格式必须来自引擎实况"
    );
    assert_eq!(st.hwdec.as_deref(), Some("no"), "软解要如实上报");
}

#[test]
fn engine_error_does_not_fake_playback() {
    let (mut s, rec) = session_with(true);
    let bus = s.bus();
    let rx = bus.take_receiver().unwrap();

    // 下发是异步的：load 先发出去，引擎的失败经缝回传，tick 收口后才改状态。
    s.open_channel(&item(MEDIA_A)).expect("dispatch is async");
    let deadline = Instant::now() + Duration::from_millis(1500);
    let mut events = Vec::new();
    while Instant::now() < deadline {
        s.tick();
        events.extend(drain(&rx));
        if events.iter().any(|(_, t)| t == "play_engine:error") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    assert!(
        events
            .iter()
            .any(|(p, t)| p == "com.fluxhub.core.mpv" && t == "play_engine:error"),
        "总线缺错误事件: {events:?}"
    );
    assert!(!s.state().unwrap().playing, "引擎报错后不得假装在播");
    let cmds = wait_cmds(&rec, |c| c.len() >= 1);
    assert_eq!(cmds.len(), 1, "只下发一次 load，不做无意义重试");
}

#[test]
fn channel_switch_reuses_one_engine_instance() {
    let (mut s, rec) = session_with(false);
    s.open_channel(&item(MEDIA_A)).expect("open a");
    s.wait_first_frame(Duration::from_secs(2));
    let n1 = s.engine_commands();
    s.open_channel(&item(MEDIA_B)).expect("switch b");
    let n2 = s.engine_commands();

    assert_eq!(
        rec.spawns.load(Ordering::SeqCst),
        1,
        "切台不得重建引擎（重建 vo 会白闪）"
    );
    assert_eq!(s.loads(), 2);
    assert_eq!(s.switches(), 1);
    assert!(n2 > n1, "切台应复用同一引擎继续下发命令");
    let cmds = wait_cmds(&rec, |c| c.iter().filter(|x| *x == "load").count() >= 2);
    let loads = cmds.iter().filter(|c| *c == "load").count();
    assert_eq!(loads, 2);
}

#[test]
fn back_levels_never_interrupt_playback() {
    let (mut s, rec) = session_with(false);
    s.open_channel(&item(MEDIA_A)).expect("open");
    s.wait_first_frame(Duration::from_secs(2));
    let before = s.engine_commands();

    s.layout.toggle_sidebar();
    s.layout.push_modal("confirm_uninstall");
    assert!(s.dispatch("back").back.is_some());
    assert!(s.dispatch("back").back.is_some());
    assert!(s.dispatch("back").back.is_some());

    assert!(
        s.state().unwrap().playing,
        "返回键不得停播（§7.7 播放不中断）"
    );
    assert_eq!(s.engine_commands(), before, "返回键不得触碰引擎");
    let cmds = wait_cmds(&rec, |c| c.len() >= 1);
    assert!(!cmds.iter().any(|c| c == "stop"), "返回键不得 stop");
}

#[test]
fn player_actions_resolve_through_arbitration() {
    let (mut s, _rec) = session_with(false);
    s.open_channel(&item(MEDIA_A)).expect("open");
    // 声明者由仲裁选出；执行者按「谁真的能做到」记录，二者可不同（如静音由键盘声明、
    // 由播放插件执行）。这正是两层仲裁的意义，不是矛盾。
    let table = [
        ("confirm", Some("com.fluxhub.core.mpv")),
        (
            "x.fluxhub.player.media_play_pause",
            Some("com.fluxhub.core.mpv"),
        ),
        (
            "x.fluxhub.player.seek_forward",
            Some("com.fluxhub.core.mpv"),
        ),
        (
            "x.fluxhub.player.seek_backward",
            Some("com.fluxhub.core.mpv"),
        ),
        (
            "x.fluxhub.player.volume_mute",
            Some("com.fluxhub.core.keyboard"),
        ),
        ("volume_up", None),
        ("volume_down", None),
        ("back", None),
        ("menu", None),
        ("home", None),
        ("focus_reset", None),
    ];
    for (action, declared) in table {
        let o = s.dispatch(action);
        assert!(!o.executed_by.is_empty(), "{action} 无执行者");
        assert_eq!(
            o.declared_by.as_deref(),
            declared,
            "{action} 声明者解析错误"
        );
    }
}

#[test]
fn seek_and_volume_steps_hit_the_engine() {
    let (mut s, rec) = session_with(false);
    s.open_channel(&item(MEDIA_A)).expect("open");
    s.wait_first_frame(Duration::from_secs(2));
    s.dispatch("volume_up");
    s.dispatch("volume_down");
    s.dispatch("x.fluxhub.player.seek_forward");
    let cmds = wait_cmds(&rec, |c| {
        c.iter().filter(|x| *x == "volume").count() >= 2
            && c.iter().filter(|x| *x == "seek_rel").count() >= 1
    });
    assert_eq!(cmds.iter().filter(|c| *c == "volume").count(), 2);
    assert_eq!(cmds.iter().filter(|c| *c == "seek_rel").count(), 1);
}

#[test]
fn no_engine_session_is_pure_state_only() {
    let mut s = PlayerSession::new().expect("logical session");
    assert!(!s.has_engine());
    let bus = s.bus();
    let rx = bus.take_receiver().unwrap();
    s.open_channel(&item(MEDIA_A)).expect("load without engine");
    assert!(s.dispatch("confirm").changed);
    assert!(!s.state().unwrap().playing);
    assert_eq!(s.engine_commands(), 0);
    let topics: Vec<String> = drain(&rx).into_iter().map(|(_, t)| t).collect();
    assert!(topics.iter().any(|t| t == "play_engine:state"));
    assert!(!topics.iter().any(|t| t == "play_engine:first_frame"));
}

#[test]
fn plugin_sources_have_no_shell_dependency() {
    // D0 可测量判定：播放插件与缝契约都不得直接依赖壳体（X11 / libmpv）。
    // 只看代码行：注释里可以（也应该）说明「这里不许出现什么」，那不是依赖。
    let files = [
        include_str!("../src/plugins/core_mpv.rs"),
        include_str!("../src/seam/play.rs"),
    ];
    for src in files {
        let code: String = src
            .lines()
            .filter(|l| {
                let t = l.trim_start();
                !(t.starts_with("//") || t.starts_with("/*") || t.starts_with('*'))
            })
            .collect::<Vec<_>>()
            .join("\n");
        for banned in [
            "crate::shell",
            "x11rb",
            "S2dEngine",
            "spawn_player_engine",
            "mpv_create",
        ] {
            assert!(!code.contains(banned), "插件/缝代码出现壳体依赖: {banned}");
        }
    }
}

#[test]
fn engine_handle_is_send_so_plugin_stays_send() {
    fn assert_send<T: Send>() {}
    assert_send::<PlayEngineHandle>();
    assert_send::<EventBus>();
}
