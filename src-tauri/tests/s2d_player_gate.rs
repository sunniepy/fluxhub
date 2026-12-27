//! 真窗口端到端门禁：**插件驱动**播放（S2-D 引擎 × core.mpv 插件）。
//!
//! 与 `player_gate.rs` 的分工：
//! - `player_gate.rs` 用假引擎证「命令/状态/分层的链路对」；
//! - 本文件用真 X11 + 真 libmpv 证「这条链路真能出画」，且首帧/对齐/切台口径与 S2-D 一致。
//!
//! 默认跳过（不在用户桌面弹窗）：`just test-player`（起隔离 Xvfb :96）。
use fluxhub::plugins::player::PlayerSession;
use fluxhub::seam::{SourceItem, SourceKind, Viewport};
use fluxhub::shell::s2d::{
    player_engine_config, spawn_player_engine, EngineConfig, FIRST_FRAME_BUDGET_MS,
};
use std::time::{Duration, Instant};

const H264: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../build/media/s2d_h264.mp4");
const HEVC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../build/media/s2d_hevc.mp4");
/// 带 AAC 音轨的素材（S2-E：真音频链路要用真音轨，纯视频轨验不出 ao）。
const AV: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../build/media/s2e_av.mp4");

fn enabled() -> bool {
    if std::env::var("FLUXHUB_S2D_RUN").as_deref() != Ok("1") {
        eprintln!("skip: set FLUXHUB_S2D_RUN=1 (use `just test-player`)");
        return false;
    }
    if std::env::var("DISPLAY")
        .map(|d| d.is_empty())
        .unwrap_or(true)
    {
        eprintln!("skip: DISPLAY not set");
        return false;
    }
    if !std::path::Path::new(H264).exists() {
        eprintln!("skip: media missing at {H264}");
        return false;
    }
    true
}

fn viewport() -> Viewport {
    Viewport {
        x: 0,
        y: 0,
        w: 640,
        h: 360,
    }
}

fn config() -> EngineConfig {
    // 产品路径：开音频（S2-E）。无声卡时 mpv 退 null ao，必须如实上报。
    let mut c = player_engine_config();
    if let Ok(vo) = std::env::var("FLUXHUB_S2D_VO") {
        c.vo = vo;
    }
    if let Ok(shot) = std::env::var("FLUXHUB_S2D_SHOT") {
        std::env::set_var("FLUXHUB_S2D_SHOT", shot);
    }
    c
}

fn wait_state(
    s: &mut PlayerSession,
    timeout: Duration,
    mut pred: impl FnMut(&mut PlayerSession) -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        s.tick();
        if pred(s) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// 像 UI 循环那样连续 tick 一段时间，返回这段时间结束时的状态。
fn pump(s: &mut PlayerSession, d: Duration) -> fluxhub::plugins::core_mpv::PlayState {
    let deadline = Instant::now() + d;
    while Instant::now() < deadline {
        s.tick();
        std::thread::sleep(Duration::from_millis(20));
    }
    s.state().expect("state")
}

fn item(url: &str, title: &str) -> SourceItem {
    SourceItem {
        id: "ch-1".into(),
        kind: SourceKind::Live,
        title: title.into(),
        url: url.into(),
        group: Some("央视".into()),
        logo: None,
        need_resolve: false,
    }
}

#[test]
fn plugin_driven_playback_renders_real_pixels() {
    if !enabled() {
        return;
    }
    let engine = spawn_player_engine(viewport(), config()).expect("spawn real engine");
    let mut session = PlayerSession::with_engine(engine).expect("session");
    assert!(session.has_engine());

    let ack = session
        .open_channel(&item(AV, "CCTV-1 综合"))
        .expect("open av");
    assert!(ack.first_load);
    assert_eq!(session.loads(), 1);

    let ff = session
        .wait_first_frame(Duration::from_secs(6))
        .expect("no first frame");
    assert!(
        ff.elapsed_ms <= FIRST_FRAME_BUDGET_MS,
        "首帧 {}ms 超预算 {}ms",
        ff.elapsed_ms,
        FIRST_FRAME_BUDGET_MS
    );
    assert!(
        ff.stats.non_black_ratio > 0.02,
        "首帧是黑的: {:?}",
        ff.stats
    );
    assert!(
        ff.misalignment_px <= 4.0,
        "洞错位 {:.2}px",
        ff.misalignment_px
    );

    let st = session.state().expect("state");
    assert!(st.playing, "插件状态应为播放中");
    assert_eq!(st.first_frame_ms, Some(ff.elapsed_ms));
    assert_eq!(
        st.video_format.as_deref(),
        Some("h264"),
        "解码格式来自引擎实况"
    );
    assert!(
        st.hwdec.as_deref().map(|h| !h.is_empty()).unwrap_or(false),
        "硬解状态必须如实上报"
    );
    eprintln!(
        "plugin play: {}ms fmt={:?} hwdec={:?} non_black={:.3} misalign={:.2}px",
        ff.elapsed_ms, st.video_format, st.hwdec, ff.stats.non_black_ratio, ff.misalignment_px
    );

    // 音频链路（S2-E）：ao 必须上报实况；音量/静音要真的落到引擎
    let got_ao = wait_state(&mut session, Duration::from_secs(3), |s| {
        s.state().map(|x| x.ao.is_some()).unwrap_or(false)
    });
    let st = session.state().expect("state");
    assert!(got_ao, "音频后端必须如实上报，got {:?}", st.ao);
    assert_eq!(
        st.audio_codec.as_deref(),
        Some("aac"),
        "音轨编码应来自引擎实况，got {:?}",
        st.audio_codec
    );
    session.set_volume(50);
    let mut vol = 0;
    for _ in 0..50 {
        session.tick();
        vol = session.state().unwrap().volume;
        if (vol - 50).abs() <= 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!((vol - 50).abs() <= 1, "音量没落到引擎: {vol}");
    session.toggle_mute();
    assert!(session.state().unwrap().muted, "静音没生效");
    session.toggle_mute();
    let after = session.state().unwrap();
    assert!(!after.muted, "取消静音没生效");
    assert_eq!(after.volume, vol, "取消静音必须还原原音量");
    eprintln!(
        "s2e audio: ao={:?} codec={:?} volume={} muted_round_trip=ok",
        after.ao, after.audio_codec, after.volume
    );

    // 暂停：位置必须真的停住（不是只翻了个 bool）。读位置要靠 tick 拉快照。
    pump(&mut session, Duration::from_millis(200));
    session.dispatch("confirm");
    let a = pump(&mut session, Duration::from_millis(500));
    let b = pump(&mut session, Duration::from_millis(400));
    assert!(
        (b.position_ms - a.position_ms).abs() <= 40,
        "暂停后位置仍在走: {} -> {}",
        a.position_ms,
        b.position_ms
    );
    assert!(!b.playing, "暂停后状态应显示未播放");

    // 恢复：位置必须真的继续走
    session.dispatch("confirm");
    let c = pump(&mut session, Duration::from_millis(700));
    assert!(
        c.position_ms > b.position_ms + 200,
        "恢复后位置没走: {} -> {}",
        b.position_ms,
        c.position_ms
    );
    assert!(c.playing, "恢复后状态应显示播放中");
}

#[test]
fn plugin_driven_switch_reuses_engine_and_decodes_hevc() {
    if !enabled() {
        return;
    }
    if !std::path::Path::new(HEVC).exists() {
        eprintln!("skip: {HEVC} missing");
        return;
    }
    let engine = spawn_player_engine(viewport(), config()).expect("spawn real engine");
    let mut session = PlayerSession::with_engine(engine).expect("session");

    session
        .open_channel(&item(H264, "CCTV-1 综合"))
        .expect("open h264");
    session
        .wait_first_frame(Duration::from_secs(6))
        .expect("first frame h264");
    let cmds_before = session.engine_commands();

    let t0 = Instant::now();
    let ack = session
        .open_channel(&item(HEVC, "CCTV-5 体育"))
        .expect("switch hevc");
    assert!(!ack.first_load, "第二次应是切台");
    let ff = session
        .wait_first_frame(Duration::from_secs(6))
        .expect("first frame hevc");
    assert!(
        ff.elapsed_ms <= FIRST_FRAME_BUDGET_MS,
        "切台首帧 {}ms 超预算（且必须来自新画面，不是残留帧）",
        ff.elapsed_ms
    );
    let switch_ms = t0.elapsed().as_millis() as u64;

    assert_eq!(session.loads(), 2);
    assert_eq!(session.switches(), 1);
    assert!(
        session.engine_commands() > cmds_before,
        "切台应复用同一引擎继续下发"
    );
    assert!(session.state().unwrap().playing, "切台后应继续播放");
    let got_hevc = wait_state(&mut session, Duration::from_secs(3), |s| {
        s.state()
            .map(|x| x.video_format.as_deref() == Some("hevc"))
            .unwrap_or(false)
    });
    assert!(
        got_hevc,
        "切台后应解出 hevc（不是没解出来），got {:?}",
        session.state().unwrap().video_format
    );
    eprintln!(
        "plugin switch: {}ms (首帧 {}ms) fmt=hevc hwdec={:?}",
        switch_ms,
        ff.elapsed_ms,
        session.state().unwrap().hwdec
    );
}
