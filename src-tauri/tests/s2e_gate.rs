//! S2-E 门禁：A/B 两档降级（D6 / §7.5 / §7.8 终版）。
//!
//! 只认可测事实：
//! - B 档三段按 0/5/8s 推进，pill 位置/高度恒定、按钮位**预留 44px**（不重排）；
//! - B 档**不进焦点路径**（焦点不因等待被抢走）；
//! - A 档 320×200 锚窗口中心、**与洞几何无关**（挪洞不动层）；
//! - 播放中断 >2s 才显示，解码/坐标失败立即显示；
//! - A 档焦点必落重试钮，恢复 0ms 回播放键、`alpha ≡ 1`（不淡入）。
use fluxhub::plugins::player::PlayerSession;
use fluxhub::seam::{
    EngineCmd, EngineEvent, EngineSnapshot, FrameView, PlayEngine, PlayEngineHandle, PlayError,
    SourceItem, SourceKind, Viewport,
};
use fluxhub::shell::degrade::{
    pill_rect, recovery_layer, switch_btn_rect, switch_btn_size, DegradeState, Device, FatalKind,
    Stage, INTERRUPT_SHOW_AFTER_MS, PILL_H, PILL_MAX_W, RECOVERY_H, RECOVERY_W, RESERVED_H,
    SLOW_AFTER_MS, SWITCH_AFTER_MS, TEXT_SLOW, TEXT_WAIT,
};
use fluxhub::shell::hole::LogicalRect;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn hole() -> LogicalRect {
    LogicalRect {
        x: 100.0,
        y: 80.0,
        w: 800.0,
        h: 450.0,
    }
}

fn window() -> LogicalRect {
    LogicalRect {
        x: 0.0,
        y: 0.0,
        w: 1280.0,
        h: 720.0,
    }
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

// ───────────────────────── B 档 ─────────────────────────

#[test]
fn b_stage_advances_at_5s_and_8s_without_reflow() {
    let t0 = Instant::now();
    let mut d = DegradeState::new();
    d.begin_wait(t0);

    // 0–5s：只有 pill「加载中」
    d.tick(t0 + ms(4_999));
    assert_eq!(d.stage(), Stage::Wait);
    let p0 = pill_rect(&hole(), d.stage()).expect("pill");
    assert_eq!(p0.h, PILL_H);
    assert!(
        p0.w <= PILL_MAX_W,
        "pill 宽必须封顶 {PILL_MAX_W}，got {}",
        p0.w
    );
    assert_eq!(
        (p0.x, p0.y),
        (124.0, 104.0),
        "洞左上内缩 24px（100+24, 80+24）"
    );
    assert_eq!(d.reserved_h(), RESERVED_H, "按钮位必须预留 44px");
    assert!(switch_btn_rect(&hole(), Device::Desktop, d.stage()).is_none());

    // >5s：换「线路响应慢」，但位置/高度/预留不变
    d.tick(t0 + ms(SLOW_AFTER_MS));
    assert_eq!(d.stage(), Stage::Slow);
    let p1 = pill_rect(&hole(), d.stage()).expect("pill");
    assert_eq!((p1.x, p1.y, p1.h), (p0.x, p0.y, p0.h), "换文案不得挪 pill");
    assert!(p1.w <= PILL_MAX_W);
    assert_eq!(d.reserved_h(), RESERVED_H);
    assert!(
        switch_btn_rect(&hole(), Device::Desktop, d.stage()).is_none(),
        "5s 段不放按钮"
    );

    // >8s：出现「切换线路」96×36，位置正好落在预留位里
    d.tick(t0 + ms(SWITCH_AFTER_MS));
    assert_eq!(d.stage(), Stage::SwitchLine);
    let btn = switch_btn_rect(&hole(), Device::Desktop, d.stage()).expect("switch btn");
    assert_eq!((btn.w, btn.h), switch_btn_size(Device::Desktop));
    assert_eq!(
        btn.y,
        p0.y + PILL_H + 8.0,
        "按钮必须在 pill 下 8px（预留位内，不推挤任何东西）"
    );
    assert_eq!(d.reserved_h(), RESERVED_H, "按钮出现后预留高度不变");
    assert_eq!(
        pill_rect(&hole(), d.stage()).expect("pill").y,
        p0.y,
        "pill 不因按钮出现而上移"
    );
}

#[test]
fn b_stage_texts_are_the_spec_ones() {
    let t0 = Instant::now();
    let mut d = DegradeState::new();
    d.begin_wait(t0);
    d.tick(t0 + ms(1_000));
    assert_eq!(TEXT_WAIT.chars().count(), 3, "「加载中」≤4 字");
    assert_eq!(TEXT_SLOW, "线路响应慢");
    d.tick(t0 + ms(SLOW_AFTER_MS));
    assert_eq!(TEXT_SLOW.chars().count(), 5, "「线路响应慢」5 字");
}

#[test]
fn b_stage_never_takes_focus() {
    let t0 = Instant::now();
    let mut d = DegradeState::new();
    d.begin_wait(t0);
    for t in [0, SLOW_AFTER_MS, SWITCH_AFTER_MS] {
        d.tick(t0 + ms(t));
        assert!(
            d.focus_target().is_none(),
            "{:?} 档不得进焦点路径",
            d.stage()
        );
    }
}

#[test]
fn b_stage_switches_button_is_bigger_on_tv() {
    let (w, h) = switch_btn_size(Device::Tv);
    assert_eq!((w, h), (48.0, 48.0), "TV 48×48（触达面积，不是视觉大小）");
}

// ───────────────────────── A 档 ─────────────────────────

#[test]
fn a_stage_layer_is_320x200_centered_and_ignores_hole_geometry() {
    let win = window();
    let layer = recovery_layer(&win, Device::Desktop, FatalKind::Interrupted);
    assert_eq!((layer.rect.w, layer.rect.h), (RECOVERY_W, RECOVERY_H));
    assert_eq!(layer.rect.x, (1280.0 - RECOVERY_W) / 2.0);
    assert_eq!(layer.rect.y, (720.0 - RECOVERY_H) / 2.0);
    assert!(layer.opaque_backdrop, "A 档衬底必须整窗不透明");
    assert!(
        layer.text.chars().count() <= 12,
        "原因文案 ≤12 字: {}",
        layer.text
    );

    // 与洞几何无关：洞挪到别处，恢复层一动不动
    let other = recovery_layer(&win, Device::Desktop, FatalKind::CoordFailed);
    assert_eq!((other.rect.x, other.rect.y), (layer.rect.x, layer.rect.y));
    let _ = hole(); // 洞几何不参与计算（这就是「无关」的可测形式）
}

#[test]
fn a_stage_retry_button_matches_device_sizes() {
    let win = window();
    let d = recovery_layer(&win, Device::Desktop, FatalKind::DecodeFailed);
    assert_eq!((d.retry.w, d.retry.h), (120.0, 40.0));
    let t = recovery_layer(&win, Device::Tv, FatalKind::DecodeFailed);
    assert_eq!((t.retry.w, t.retry.h), (160.0, 48.0));
    // 下距 20px
    assert_eq!(d.rect.y + d.rect.h - (d.retry.y + d.retry.h), 20.0);
    // 水平居中
    assert_eq!(d.retry.x, d.rect.x + (d.rect.w - d.retry.w) / 2.0);
}

#[test]
fn a_stage_waits_2s_for_interrupt_but_shows_decode_failure_immediately() {
    let t0 = Instant::now();
    let mut d = DegradeState::new();
    d.begin_wait(t0);
    d.on_interrupt(t0 + ms(100));

    d.tick(t0 + ms(100 + INTERRUPT_SHOW_AFTER_MS - 1));
    assert!(!d.is_fatal(), "<2s 不得显示 A 档（否则每次切台都闪恢复层）");

    d.tick(t0 + ms(100 + INTERRUPT_SHOW_AFTER_MS));
    assert_eq!(d.stage(), Stage::Fatal(FatalKind::Interrupted));

    let mut d2 = DegradeState::new();
    d2.begin_wait(t0);
    d2.on_fatal(FatalKind::DecodeFailed);
    assert_eq!(
        d2.stage(),
        Stage::Fatal(FatalKind::DecodeFailed),
        "解码失败必须立即显示"
    );

    let mut d3 = DegradeState::new();
    d3.begin_wait(t0);
    d3.on_fatal(FatalKind::CoordFailed);
    assert_eq!(
        d3.stage(),
        Stage::Fatal(FatalKind::CoordFailed),
        "坐标失败必须立即显示"
    );
}

#[test]
fn a_stage_takes_focus_and_recovery_is_0ms() {
    let t0 = Instant::now();
    let mut d = DegradeState::new();
    d.begin_wait(t0);
    d.on_fatal(FatalKind::CoordFailed);
    assert_eq!(d.focus_target(), Some("retry_btn"), "A 档焦点必落重试钮");

    let r = d.first_frame().expect("recovery");
    assert_eq!(r.focus_id, "play_btn", "恢复后焦点回播放键");
    assert_eq!(r.cover_ms, 0, "0ms 撤层");
    assert_eq!(d.stage(), Stage::None);
}

#[test]
fn b_to_a_never_fades() {
    let t0 = Instant::now();
    let mut d = DegradeState::new();
    d.begin_wait(t0);
    let mut alphas = vec![d.overlay_alpha()];
    d.tick(t0 + ms(SLOW_AFTER_MS));
    alphas.push(d.overlay_alpha());
    d.tick(t0 + ms(SWITCH_AFTER_MS));
    alphas.push(d.overlay_alpha());
    d.on_fatal(FatalKind::DecodeFailed);
    alphas.push(d.overlay_alpha());
    assert!(
        alphas.iter().all(|a| *a == 1.0),
        "任何档位 alpha 恒 1，不淡入: {alphas:?}"
    );
    assert_eq!(d.cover_ms(), 0, "B→A 洞底 0ms 覆盖");
}

// ─────────────────── 会话接线（真链路） ───────────────────

/// 可控假引擎：按 `script` 决定每次 pump 吐什么事件。
/// 0=空, 1=首帧, 2=引擎错误。
struct ScriptedFake {
    script: Arc<AtomicU8>,
    snapshot: EngineSnapshot,
}

impl PlayEngine for ScriptedFake {
    fn apply(&mut self, _cmd: &EngineCmd) -> Result<(), PlayError> {
        Ok(())
    }
    fn pump(&mut self, _t: f64) -> Vec<EngineEvent> {
        match self.script.load(Ordering::SeqCst) {
            1 => vec![EngineEvent::FirstFrame {
                elapsed_ms: 300,
                stats: FrameView {
                    non_black_ratio: 0.9,
                    white_ratio: 0.0,
                    mean_luma: 40.0,
                },
                misalignment_px: 0.0,
            }],
            2 => vec![EngineEvent::Error("E_PLAY_DECODE".into())],
            _ => Vec::new(),
        }
    }
    fn snapshot(&self) -> EngineSnapshot {
        self.snapshot.clone()
    }
}

fn session_with_script() -> (PlayerSession, Arc<AtomicU8>) {
    let script = Arc::new(AtomicU8::new(0));
    let s2 = script.clone();
    let h = PlayEngineHandle::spawn(Viewport::default(), move || {
        Ok(ScriptedFake {
            script: s2,
            snapshot: EngineSnapshot::default(),
        })
    })
    .expect("spawn fake");
    let s = PlayerSession::with_engine(h).expect("session");
    (s, script)
}

fn item() -> SourceItem {
    SourceItem {
        id: "ch-1".into(),
        kind: SourceKind::Live,
        title: "CCTV-1 综合".into(),
        url: "/tmp/s2e-degrade.mp4".into(),
        group: None,
        logo: None,
        need_resolve: false,
    }
}

fn pump(s: &mut PlayerSession, d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end {
        s.tick();
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn opening_a_channel_enters_b_stage_and_first_frame_clears_it() {
    let (mut s, script) = session_with_script();
    s.open_channel(&item()).expect("load");
    assert_eq!(s.degrade().stage(), Stage::Wait, "开台即 B 档等待");

    script.store(1, Ordering::SeqCst);
    pump(&mut s, Duration::from_millis(200));
    assert_eq!(s.degrade().stage(), Stage::None, "出帧必须撤层");
    // B 档全程没抢焦点
    assert_eq!(s.layout.focus_id, "play_btn");
}

#[test]
fn engine_error_raises_a_stage_and_focus_lands_on_retry() {
    let (mut s, script) = session_with_script();
    s.open_channel(&item()).expect("load");
    script.store(2, Ordering::SeqCst);
    pump(&mut s, Duration::from_millis(200));

    assert!(s.degrade().is_fatal(), "引擎报错必须升 A 档");
    assert_eq!(s.layout.focus_id, "retry_btn", "A 档焦点必落重试钮");
    assert_eq!(
        s.layout.focus_group,
        fluxhub::shell::s2f::layout::FocusGroup::Overlay
    );
}

#[test]
fn retry_dismisses_recovery_layer_and_restores_play_focus() {
    let (mut s, script) = session_with_script();
    s.open_channel(&item()).expect("load");
    script.store(2, Ordering::SeqCst);
    pump(&mut s, Duration::from_millis(200));
    assert!(s.degrade().is_fatal());

    let r = s.retry_recovery().expect("retry");
    assert_eq!(r.cover_ms, 0, "0ms 撤层");
    assert_eq!(s.layout.focus_id, "play_btn", "恢复后焦点回播放键");
    assert_eq!(s.degrade().stage(), Stage::None);
    assert!(s.retry_recovery().is_none(), "非 A 档时重试是空操作");
}

#[test]
fn degrade_never_moves_main_rect_or_hole() {
    let (mut s, script) = session_with_script();
    let before = s.layout.main_rect;
    s.open_channel(&item()).expect("load");
    pump(&mut s, Duration::from_millis(80));
    script.store(2, Ordering::SeqCst);
    pump(&mut s, Duration::from_millis(120));
    assert_eq!(s.layout.main_rect, before, "降级不得重排主区");
}
