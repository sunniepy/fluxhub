//! 音频链路门禁（S2-E 期间补的音频环，规格里 S2-E 本体是 A/B 降级）。
//!
//! 与 S2-D 一样，这里只认可测事实，不认「宣称支持」：
//! - 音量步进 5% 且 0..100 夹紧（与 S2-C 滚轮 120delta→5% 同口径）；
//! - 静音只切 `mute`，不动 `volume`（关静音必须还原到原音量）；
//! - 音频后端（`ao`）与编码从引擎实况回传，无声卡降级为 `null` 也要如实上报；
//! - 音量/静音命令必须**经插件 → 缝 → 引擎**，而不是只改本地字段。
//!
//! 真窗口那一段（真 ao、真出画）在 `s2d_player_gate.rs`；
//! A/B 两档降级在 `s2e_gate.rs`。
use fluxhub::kernel::event_bus::Event;
use fluxhub::plugins::player::{PlayerSession, VOLUME_STEP};
use fluxhub::seam::{
    EngineCmd, EngineEvent, EngineSnapshot, PlayEngine, PlayEngineHandle, PlayError, SourceItem,
    SourceKind, Viewport,
};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Rec {
    log: Mutex<Vec<String>>,
}

struct AudioFake {
    rec: Arc<Rec>,
    snap: EngineSnapshot,
}

impl PlayEngine for AudioFake {
    fn apply(&mut self, cmd: &EngineCmd) -> Result<(), PlayError> {
        match cmd {
            EngineCmd::Volume(v) => {
                self.rec.log.lock().unwrap().push(format!("volume:{v}"));
                self.snap.volume = *v;
                self.snap.muted = false;
            }
            EngineCmd::Mute(m) => {
                self.rec.log.lock().unwrap().push(format!("mute:{m}"));
                self.snap.muted = *m;
            }
            EngineCmd::Load { .. } => {
                self.rec.log.lock().unwrap().push("load".into());
                self.snap.duration_ms = 60_000;
                self.snap.paused = false;
                // 无声卡环境 mpv 的真实降级值，正好用来验「降级也要上报」
                self.snap.ao = Some("null".into());
                self.snap.audio_codec = Some("aac".into());
            }
            other => self.rec.log.lock().unwrap().push(other.kind().to_string()),
        }
        Ok(())
    }
    fn pump(&mut self, _t: f64) -> Vec<EngineEvent> {
        Vec::new()
    }
    fn snapshot(&self) -> EngineSnapshot {
        self.snap.clone()
    }
}

fn session() -> (PlayerSession, Arc<Rec>) {
    let rec = Arc::new(Rec::default());
    let r2 = rec.clone();
    let h = PlayEngineHandle::spawn(Viewport::default(), move || {
        Ok(AudioFake {
            rec: r2,
            snap: EngineSnapshot::default(),
        })
    })
    .expect("spawn audio fake");
    (PlayerSession::with_engine(h).expect("session"), rec)
}

fn item() -> SourceItem {
    SourceItem {
        id: "ch-1".into(),
        kind: SourceKind::Live,
        title: "CCTV-1 综合".into(),
        url: "/tmp/s2e.mp4".into(),
        group: None,
        logo: None,
        need_resolve: false,
    }
}

fn tick_until(s: &mut PlayerSession, mut pred: impl FnMut(&mut PlayerSession) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        s.tick();
        if pred(s) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn volume_uses_5_percent_steps_and_clamps() {
    let (mut s, _rec) = session();
    s.open_channel(&item()).expect("load");
    s.set_volume(50);
    assert_eq!(s.state().unwrap().volume, 50);

    s.adjust_volume(VOLUME_STEP);
    assert_eq!(s.state().unwrap().volume, 55, "步进必须是 5%");
    s.adjust_volume(-VOLUME_STEP * 2);
    assert_eq!(s.state().unwrap().volume, 45);

    s.set_volume(-30);
    assert_eq!(s.state().unwrap().volume, 0, "下限必须夹到 0");
    s.set_volume(500);
    assert_eq!(s.state().unwrap().volume, 100, "上限必须夹到 100");
}

#[test]
fn volume_commands_reach_the_engine() {
    let (mut s, rec) = session();
    s.open_channel(&item()).expect("load");
    s.set_volume(40);
    s.adjust_volume(VOLUME_STEP);
    // 引擎跑在 PlayEngineHandle 的独立线程上，command 经队列异步送达；
    // 高负载下不能假设返回时 log 已落盘（与 mute 用例同款等待）。
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut log = rec.log.lock().unwrap().clone();
    while Instant::now() < deadline
        && !(log.contains(&"volume:40".to_string()) && log.contains(&"volume:45".to_string()))
    {
        std::thread::sleep(Duration::from_millis(5));
        log = rec.log.lock().unwrap().clone();
    }
    assert!(
        log.contains(&"volume:40".to_string()),
        "引擎没收到 40: {log:?}"
    );
    assert!(
        log.contains(&"volume:45".to_string()),
        "引擎没收到 45: {log:?}"
    );
}

#[test]
fn mute_keeps_volume_and_round_trips() {
    let (mut s, rec) = session();
    s.open_channel(&item()).expect("load");
    s.set_volume(60);

    s.toggle_mute();
    let st = s.state().unwrap();
    assert!(st.muted, "静音没生效");
    assert_eq!(st.volume, 60, "静音不得清掉音量");

    s.toggle_mute();
    let st = s.state().unwrap();
    assert!(!st.muted, "取消静音没生效");
    assert_eq!(st.volume, 60, "取消静音必须还原原音量");

    // 引擎跑在 PlayEngineHandle 的独立线程上，command 经队列异步送达；
    // 高负载下不能假设 toggle_mute 返回时 log 已落盘。带超时等，而不是立刻断言。
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut log = rec.log.lock().unwrap().clone();
    while Instant::now() < deadline
        && !(log.contains(&"mute:true".to_string()) && log.contains(&"mute:false".to_string()))
    {
        std::thread::sleep(Duration::from_millis(5));
        log = rec.log.lock().unwrap().clone();
    }
    assert!(
        log.contains(&"mute:true".to_string()) && log.contains(&"mute:false".to_string()),
        "{log:?}"
    );
}

#[test]
fn volume_while_muted_also_clears_engine_mute() {
    // 契约：静音中调音量 = 用户要听见。只改插件逻辑态不够，必须同时把引擎的 mute 关掉，
    // 否则引擎快照回写会把 muted 拉回 true——用户听到的是「音量调不动 / 没声音」。
    let (mut s, rec) = session();
    s.open_channel(&item()).expect("load");
    s.toggle_mute();
    assert!(s.state().unwrap().muted, "前置：应先处于静音");

    s.set_volume(45);
    assert!(!s.state().unwrap().muted, "调音量必须同时解除静音（逻辑态）");
    assert_eq!(s.state().unwrap().volume, 45);

    // 引擎命令经独立线程异步送达：带超时等 mute:false 落日志。
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut log = rec.log.lock().unwrap().clone();
    while Instant::now() < deadline && !log.contains(&"mute:false".to_string()) {
        std::thread::sleep(Duration::from_millis(5));
        log = rec.log.lock().unwrap().clone();
    }
    assert!(
        log.contains(&"mute:false".to_string()),
        "调音量没解除引擎静音：{log:?}"
    );
}

#[test]
fn audio_backend_and_codec_come_from_engine_truth() {
    let (mut s, _rec) = session();
    s.open_channel(&item()).expect("load");
    tick_until(&mut s, |s| {
        s.state().map(|st| st.ao.is_some()).unwrap_or(false)
    });
    let st = s.state().unwrap();
    assert_eq!(
        st.ao.as_deref(),
        Some("null"),
        "无声卡降级必须如实上报 null"
    );
    assert_eq!(st.audio_codec.as_deref(), Some("aac"));
}

#[test]
fn volume_events_go_out_on_the_bus() {
    let (mut s, _rec) = session();
    let bus = s.bus();
    let rx = bus.take_receiver().unwrap();
    s.open_channel(&item()).expect("load");
    s.set_volume(35);
    s.toggle_mute();

    let mut vols = Vec::new();
    while let Ok(Event { topic, payload, .. }) = rx.try_recv() {
        if topic == "player:volume" {
            vols.push(payload);
        }
    }
    assert_eq!(vols.len(), 2, "每次调音量/静音都应有一条 player:volume");
    assert_eq!(vols[0]["volume"], 35);
    assert_eq!(vols[0]["delta"], 0);
    assert_eq!(vols[1]["muted"], true);
    assert_eq!(vols[1]["executed_by"], "com.fluxhub.core.mpv");
}

#[test]
fn mute_is_declared_by_keyboard_but_executed_by_player() {
    let (mut s, _rec) = session();
    s.open_channel(&item()).expect("load");
    let o = s.dispatch("x.fluxhub.player.volume_mute");
    assert_eq!(
        o.declared_by.as_deref(),
        Some("com.fluxhub.core.keyboard"),
        "静音键由键盘插件声明"
    );
    assert_eq!(
        o.executed_by, "com.fluxhub.core.mpv",
        "但真正执行的是播放插件"
    );
    assert!(s.state().unwrap().muted);
}

#[test]
fn volume_still_works_without_engine() {
    let mut s = PlayerSession::new().expect("logical");
    s.set_volume(80);
    assert_eq!(
        s.state().unwrap().volume,
        80,
        "无引擎时音量状态仍要可改（降级不崩）"
    );
    s.toggle_mute();
    assert!(s.state().unwrap().muted);
    assert_eq!(s.engine_commands(), 0);
}

#[test]
fn s2d_keeps_audio_off_while_product_path_turns_it_on() {
    // S2-D 首片只验视频；产品播放路径必须开音频（S2-E 的分界点，写成断言防止回退）。
    use fluxhub::shell::s2d::{player_engine_config, EngineConfig};
    assert!(
        !EngineConfig::default().audio,
        "S2-D 门禁环境应保持静默（只验视频）"
    );
    assert!(player_engine_config().audio, "产品播放路径必须开音频");
}
