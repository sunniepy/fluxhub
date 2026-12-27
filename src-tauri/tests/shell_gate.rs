//! 壳体切片集成门禁（S2-A → S2-B → S2-C，§8.2）。
use fluxhub::shell::bridge::{Bridge, FrontendCaps};
use fluxhub::shell::hole::{misalignment_ok, FrameSync, HoleContract, LogicalRect};
use fluxhub::shell::passthrough::{
    steps_to_play, BarState, BarVisibility, Click, ClickClassifier, InputMode, WheelMerger,
    FOCUS_ANCHOR,
};

/// S2-A→B 全链：probe → A 主题令牌 → ready → 洞契约（alpha=1、错位 ≤4px、2 帧重锁）。
#[test]
fn slice_a_then_b_handshake_and_hole() {
    let mut b = Bridge::new();
    b.probe(FrontendCaps {
        transparent_compositing: true,
        native_hole: true,
        dpi_scale_x1000: 2000,
    })
    .unwrap();
    b.activate_theme_a().unwrap();
    let receipt = b.ready().unwrap();
    assert_eq!(receipt.tokens_applied, 32);
    assert_eq!(receipt.hole_contract, 1);

    // 前端布局洞（逻辑）→ 原生洞（物理 @2x）
    let layout = LogicalRect {
        x: 0.0,
        y: 0.0,
        w: 1280.0,
        h: 720.0,
    };
    let contract = HoleContract::new(&layout, 2.0);
    assert_eq!(contract.bottom_alpha, 1.0);
    assert_eq!(
        contract.rect,
        fluxhub::shell::hole::PhysicalRect {
            x: 0,
            y: 0,
            w: 2560,
            h: 1440
        }
    );

    // 布局变化 → 2 帧稳定才重锁，重锁后与前端上报错位 ≤4px
    let new_layout = LogicalRect {
        x: 0.0,
        y: 0.0,
        w: 1280.0,
        h: 600.0,
    };
    let mut fs = FrameSync::locked_at(layout);
    fs.report(new_layout);
    fs.tick(new_layout);
    fs.tick(new_layout);
    assert!(fs.is_locked());
    let native = fluxhub::shell::hole::to_physical(&new_layout, 2.0);
    let reported = fluxhub::shell::hole::to_physical(
        &LogicalRect {
            x: 0.5,
            y: 0.0,
            w: 1280.5,
            h: 600.0,
        },
        2.0,
    );
    assert!(misalignment_ok(&native, &reported), "同源几何不得超 4px");
}

/// S2-C 串联：双击进全屏、滚轮音量、控制条怠速淡出、焦点锚点=播放键。
#[test]
fn slice_c_control_layer() {
    let mut clicks = ClickClassifier::default();
    let mut wheel = WheelMerger::default();
    let mut bar = BarState::new(InputMode::Mouse, 0);

    // 播放区：单击 = 播放暂停；300ms 内再点 = 双击全屏
    assert_eq!(clicks.feed(100, 640.0, 360.0), Click::Single);
    assert_eq!(clicks.feed(200, 640.0, 360.0), Click::Double);
    // 滚轮：120 delta → +5%
    assert_eq!(
        wheel.feed(120, 300),
        Some(fluxhub::shell::passthrough::VolumeStep { delta_pct: 5.0 })
    );
    // 活动后 2s 怠速 → 300ms 淡出 → 隐藏
    bar.mouse_activity(300);
    bar.advance(300 + 2000 + 1);
    assert_eq!(bar.visibility(300 + 2000 + 301), BarVisibility::Hidden);

    // 焦点锚点与步数上限
    assert_eq!(FOCUS_ANCHOR, "play_btn");
    assert!(steps_to_play("market") <= 4);
}

/// 遥控态优先：模式切回遥控，控制条常显且鼠标事件不再触发淡出。
#[test]
fn remote_mode_overrides_mouse_fade() {
    let mut bar = BarState::new(InputMode::Mouse, 0);
    bar.mouse_activity(100);
    bar.set_mode(InputMode::Remote, 200);
    bar.advance(100_000);
    assert_eq!(
        bar.visibility(100_000),
        fluxhub::shell::passthrough::BarVisibility::Visible
    );
}
