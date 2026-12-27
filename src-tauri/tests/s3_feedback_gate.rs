//! S3 反馈层视图门禁（§7A.8 五层调度第 ④ 层 / §7A.9 三输入状态语汇 / §9.7 可测量项）。
//!
//! 判据：反馈层必须产出**可绘制的指令**，而不只是「该不该画环」的布尔；
//! 且三套视觉分离、同一时刻只有一个有效焦点环、洞内不画环。
use fluxhub::kernel::device_profile::InputMode;
use fluxhub::kernel::input::feedback::*;
use fluxhub::kernel::input::{SourceMark, Writer};
use fluxhub::kernel::InputRouter;

fn remote_layer(now: u64) -> FeedbackLayer {
    FeedbackLayer::new(SourceMark::RemoteG23Pro, InputMode::Remote, true, now)
}

fn sample_nodes(l: &mut FeedbackLayer) {
    // 交互岛（控制条播放键锚点）+ 面板卡 + 视频洞 + 一个禁用控件
    l.register(ViewNode::island(
        "play_btn",
        0,
        ViewRect::new(40.0, 620.0, 56.0, 56.0),
        Some("播放/暂停 (Space)"),
    ));
    l.register(ViewNode::island(
        "cc_btn",
        1,
        ViewRect::new(108.0, 620.0, 56.0, 56.0),
        Some("双语译文 (CC)"),
    ));
    l.register(ViewNode::panel(
        "card_1",
        2,
        ViewRect::new(40.0, 120.0, 300.0, 80.0),
    ));
    l.register(ViewNode::panel(
        "card_2",
        3,
        ViewRect::new(40.0, 220.0, 300.0, 80.0),
    ));
    l.register(
        ViewNode::panel("card_disabled", 4, ViewRect::new(40.0, 320.0, 300.0, 80.0)).disabled(),
    );
    l.register(ViewNode::hole(
        "video_hole",
        ViewRect::new(0.0, 0.0, 1280.0, 720.0),
    ));
}

fn find_ring(f: &FeedbackFrame) -> Option<&FeedbackOp> {
    f.ops
        .iter()
        .find(|o| matches!(o, FeedbackOp::FocusRing { .. }))
}

fn count_op(f: &FeedbackFrame, pred: impl Fn(&FeedbackOp) -> bool) -> usize {
    f.ops.iter().filter(|o| pred(o)).count()
}

/// ① 三套视觉分离：鼠标态只出 hover，不出焦点环。
#[test]
fn mouse_shows_hover_only_no_focus_ring() {
    let mut l = FeedbackLayer::new(SourceMark::Mouse, InputMode::Windows, true, 0);
    sample_nodes(&mut l);
    l.on_pointer_move("play_btn", 0);
    let f = l.render(None, Some("play_btn"), 200);
    assert_eq!(f.focus_ring_count, 0, "鼠标态不画焦点环");
    assert_eq!(
        count_op(&f, |o| matches!(o, FeedbackOp::FocusRing { .. })),
        0
    );
    assert_eq!(count_op(&f, |o| matches!(o, FeedbackOp::Hover { .. })), 1);
    match find_hover(&f) {
        Some(FeedbackOp::Hover {
            alpha,
            tooltip,
            fade_ms,
            ..
        }) => {
            assert_eq!(*alpha, ISLAND_ALPHA_ACTIVE, "hover 后衬底升到 .88");
            assert_eq!(tooltip.as_deref(), Some("播放/暂停 (Space)"));
            assert_eq!(*fade_ms, HOVER_IN_MS);
        }
        _ => panic!("缺 Hover 指令"),
    }
}

fn find_hover(f: &FeedbackFrame) -> Option<&FeedbackOp> {
    f.ops.iter().find(|o| matches!(o, FeedbackOp::Hover { .. }))
}

/// ② hover 120ms 淡入：未到点仍是默认 .72，且不显示 tooltip（双通道揭示信号）。
#[test]
fn hover_fades_in_after_120ms_not_before() {
    let mut l = FeedbackLayer::new(SourceMark::Mouse, InputMode::Windows, true, 0);
    sample_nodes(&mut l);
    l.on_pointer_move("cc_btn", 1000);
    let early = l.render(None, Some("cc_btn"), 1000 + HOVER_IN_MS - 1);
    match find_hover(&early) {
        Some(FeedbackOp::Hover { alpha, tooltip, .. }) => {
            assert_eq!(*alpha, ISLAND_ALPHA_DEFAULT);
            assert!(tooltip.is_none(), "淡入未完成前不给气泡");
        }
        _ => panic!("缺 Hover 指令"),
    }
    let late = l.render(None, Some("cc_btn"), 1000 + HOVER_IN_MS);
    match find_hover(&late) {
        Some(FeedbackOp::Hover { alpha, tooltip, .. }) => {
            assert_eq!(*alpha, ISLAND_ALPHA_ACTIVE);
            assert_eq!(tooltip.as_deref(), Some("双语译文 (CC)"));
        }
        _ => panic!("缺 Hover 指令"),
    }
}

/// ③ 禁用控件：变灰不响应，且遥控焦点不能移入。
#[test]
fn disabled_node_is_grey_and_unfocusable() {
    let mut l = FeedbackLayer::new(SourceMark::Mouse, InputMode::Windows, true, 0);
    sample_nodes(&mut l);
    l.on_pointer_move("card_disabled", 0);
    let f = l.render(None, Some("card_disabled"), 200);
    assert_eq!(
        count_op(&f, |o| matches!(o, FeedbackOp::Disabled { .. })),
        1
    );
    assert_eq!(
        count_op(&f, |o| matches!(o, FeedbackOp::Hover { .. })),
        0,
        "禁用不得提亮/给气泡"
    );

    let mut r = remote_layer(0);
    sample_nodes(&mut r);
    r.register(ViewNode::panel(
        "card_3",
        5,
        ViewRect::new(40.0, 420.0, 300.0, 80.0),
    ));
    r.set_focus_target("card_2", 0);
    // 顺序：play_btn(0) cc_btn(1) card_1(2) card_2(3) card_disabled(4 跳过) card_3(5) → 洞不入
    let next = r.focus_next(1).unwrap();
    assert_eq!(next, "card_3", "必须跳过禁用控件");
    r.set_focus_target("card_disabled", 10);
    let ring = r.render(Some("card_disabled"), None, 300);
    assert_eq!(ring.focus_ring_count, 0, "禁用控件不画焦点环");
}

/// ④ 洞非焦点节点：洞内不画焦点环，环只画交互岛/面板。
#[test]
fn hole_never_draws_focus_ring() {
    let mut l = remote_layer(0);
    sample_nodes(&mut l);
    l.set_focus_target("play_btn", 0);
    let f = l.render(Some("play_btn"), None, 200);
    assert_eq!(f.focus_ring_count, 1);
    assert!(matches!(
        find_ring(&f),
        Some(FeedbackOp::FocusRing { island: true, .. })
    ));

    // 即使业务层误把 focusId 写进洞，反馈层也不画环
    let f2 = l.render(Some("video_hole"), None, 400);
    assert_eq!(f2.focus_ring_count, 0, "洞内不画焦点环");
}

/// ⑤ F岛/F板双态参数：2px 环、3px/2px offset、8px 直角角标；指令里没有 scale/阴影字段。
#[test]
fn focus_ring_tokens_are_island_or_panel() {
    let mut l = remote_layer(0);
    sample_nodes(&mut l);
    l.set_focus_target("play_btn", 0);
    let f = l.render(Some("play_btn"), None, 0);
    match find_ring(&f) {
        Some(FeedbackOp::FocusRing {
            island,
            ring_px,
            pad_px,
            corner_px,
            ..
        }) => {
            assert!(*island);
            assert_eq!(*ring_px, RING_PX);
            assert_eq!(*pad_px, PAD_ISLAND_PX, "F岛 3px offset");
            assert_eq!(*corner_px, CORNER_PX);
        }
        _ => panic!("缺焦点环"),
    }
    l.set_focus_target("card_1", 200);
    let f2 = l.render(Some("card_1"), None, 400);
    match find_ring(&f2) {
        Some(FeedbackOp::FocusRing { island, pad_px, .. }) => {
            assert!(!*island);
            assert_eq!(*pad_px, PAD_PANEL_PX, "F板 2px offset");
        }
        _ => panic!("缺焦点环"),
    }
    // 序列化后不得出现被禁的 scale / boxShadow / 双层阴影字段
    let json = serde_json::to_string(&f2).unwrap();
    assert!(
        !json.to_ascii_lowercase().contains("scale"),
        "焦点环禁 scale"
    );
    assert!(
        !json.to_ascii_lowercase().contains("shadow"),
        "焦点环禁双层阴影"
    );
}

/// ⑥ 焦点环开关 + 输入模式：关掉不画；pointer/touch 不画。
#[test]
fn focus_ring_requires_enabled_and_remote_like_mode() {
    let mut l = remote_layer(0);
    sample_nodes(&mut l);
    l.set_focus_target("play_btn", 0);
    l.set_ring_enabled(false);
    assert_eq!(l.render(Some("play_btn"), None, 200).focus_ring_count, 0);
    l.set_ring_enabled(true);
    assert_eq!(l.render(Some("play_btn"), None, 200).focus_ring_count, 1);

    let mut touch = FeedbackLayer::new(SourceMark::Touch, InputMode::Windows, true, 0);
    sample_nodes(&mut touch);
    touch.set_focus_target("play_btn", 0);
    let f = touch.render(Some("play_btn"), Some("play_btn"), 200);
    assert_eq!(f.focus_ring_count, 0, "触屏不画焦点环");
    assert_eq!(
        count_op(&f, |o| matches!(o, FeedbackOp::Hover { .. })),
        0,
        "触屏优先无 hover"
    );
}

/// ⑦ 同一时刻只有一个有效焦点环：hover 与 focus 同时存在时仍只 1 个环。
#[test]
fn exactly_one_focus_ring_even_with_hover_present() {
    let mut l = remote_layer(0);
    sample_nodes(&mut l);
    l.set_focus_target("play_btn", 0);
    let f = l.render(Some("play_btn"), Some("cc_btn"), 200);
    assert_eq!(f.focus_ring_count, 1);
    assert_eq!(
        count_op(&f, |o| matches!(o, FeedbackOp::FocusRing { .. })),
        1
    );
    assert_eq!(
        count_op(&f, |o| matches!(o, FeedbackOp::Hover { .. })),
        0,
        "遥控态不画 hover 浮态"
    );
}

/// ⑧ 焦点平滑移动：160ms 缓动、进度单调、终帧到达目标。
#[test]
fn focus_moves_smoothly_over_160ms() {
    let mut l = remote_layer(0);
    sample_nodes(&mut l);
    l.set_viewport(720.0);
    l.set_focus_target("play_btn", 0);
    l.render(Some("play_btn"), None, 0);
    l.set_focus_target("card_1", 1000);
    let mut prev = -1.0f32;
    for t in 0..FOCUS_MOVE_MS {
        let f = l.render(Some("card_1"), None, 1000 + t);
        let moves: Vec<&FeedbackOp> = f
            .ops
            .iter()
            .filter(|o| matches!(o, FeedbackOp::FocusMove { .. }))
            .collect();
        assert_eq!(moves.len(), 1, "动画期间每帧一条 FocusMove");
        if let FeedbackOp::FocusMove {
            progress,
            duration_ms,
            ..
        } = moves[0]
        {
            assert!(*progress >= prev, "progress 必须单调");
            prev = *progress;
            assert_eq!(*duration_ms, FOCUS_MOVE_MS);
        }
    }
    let done = l.render(Some("card_1"), None, 1000 + FOCUS_MOVE_MS);
    assert_eq!(
        count_op(&done, |o| matches!(o, FeedbackOp::FocusMove { .. })),
        0,
        "终帧不再发移动指令"
    );
    assert_eq!(
        l.focus_rect(1000 + FOCUS_MOVE_MS),
        ViewRect::new(40.0, 120.0, 300.0, 80.0)
    );
}

/// ⑨ 面板跟随滚动：上/下 1/3 边缘区才滚，中间 1/3 不动。
#[test]
fn panel_scrolls_only_in_edge_thirds() {
    let mut l = remote_layer(0);
    l.set_viewport(720.0);
    // 间距 300px（> 720/3 = 240），每次导航都进边缘区
    for i in 0..12u32 {
        l.register(ViewNode::panel(
            &format!("row_{i}"),
            i,
            ViewRect::new(40.0, 100.0 + 300.0 * i as f64, 300.0, 80.0),
        ));
    }
    l.set_focus_target("row_0", 0);
    let f = l.render(Some("row_0"), None, 0);
    assert_eq!(
        count_op(&f, |o| matches!(o, FeedbackOp::PanelScroll { .. })),
        1,
        "首个焦点进上 1/3 要滚"
    );
    let y_after_first = l.scroll_y();

    // 中间 1/3 内的一个小位移：手动把焦点目标挪 20px，不应产生滚动指令
    let mut l2 = remote_layer(0);
    l2.set_viewport(720.0);
    l2.register(ViewNode::panel(
        "a",
        0,
        ViewRect::new(40.0, 340.0, 300.0, 80.0),
    ));
    l2.register(ViewNode::panel(
        "b",
        1,
        ViewRect::new(40.0, 360.0, 300.0, 80.0),
    ));
    l2.set_focus_target("a", 0);
    l2.render(Some("a"), None, 0);
    l2.set_focus_target("b", 200);
    let f2 = l2.render(Some("b"), None, 400);
    assert_eq!(
        count_op(&f2, |o| matches!(o, FeedbackOp::PanelScroll { .. })),
        0,
        "中间 1/3 不动"
    );
    assert!(y_after_first >= 0.0);
}

/// ⑩ 连续 20 次导航焦点中心距视口中心 ≤8px（§12.8 / §9.7）。
#[test]
fn twenty_nav_steps_keep_focus_center_within_8px() {
    let mut l = remote_layer(0);
    l.set_viewport(720.0);
    // 间距 600px（> 视口 2/3）：每次导航必进下 1/3 边缘区，滚动后焦点居中。
    for i in 0..20u32 {
        l.register(ViewNode::panel(
            &format!("r{i}"),
            i,
            ViewRect::new(40.0, 400.0 + 600.0 * i as f64, 300.0, 80.0),
        ));
    }
    l.set_focus_target("r0", 0);
    for i in 1..20u32 {
        l.set_focus_target(&format!("r{i}"), i as u64 * 200);
        let f = l.render(Some(&format!("r{i}")), None, i as u64 * 200 + 160);
        assert!(
            f.focus_center_offset_px <= CENTER_TOLERANCE_PX,
            "第 {i} 步偏移 {}px",
            f.focus_center_offset_px
        );
    }
}

/// ⑪ 键盘态：执行动作给短暂 toast + 快捷键提示条，不改 hover。
#[test]
fn keyboard_toast_and_hotkey_hint_without_touching_hover() {
    let mut l = FeedbackLayer::new(SourceMark::Keypad, InputMode::Windows, true, 0);
    sample_nodes(&mut l);
    l.note_action("x.fluxhub.player.media_play_pause", 100);
    let f = l.render(None, None, 200);
    assert_eq!(count_op(&f, |o| matches!(o, FeedbackOp::Toast { .. })), 1);
    assert_eq!(
        count_op(&f, |o| matches!(
            o,
            FeedbackOp::HotkeyHint { visible: true, .. }
        )),
        1
    );
    assert_eq!(
        count_op(&f, |o| matches!(o, FeedbackOp::Hover { .. })),
        0,
        "键盘执行动作不改光标"
    );
    let expired = l.render(None, None, 100 + TOAST_MS + 1);
    assert_eq!(
        count_op(&expired, |o| matches!(o, FeedbackOp::Toast { .. })),
        0,
        "toast 是短暂的"
    );
    // 导航不弹 toast
    l.note_action("nav_down", 2000);
    let nav = l.render(None, None, 2010);
    assert_eq!(count_op(&nav, |o| matches!(o, FeedbackOp::Toast { .. })), 0);
}

/// ⑫ 控制条：遥控常显且 2s 淡出触发次数 = 0；鼠标 2s→300ms 淡出、hover 120ms 淡入。
#[test]
fn control_bar_remote_always_visible_mouse_fades_after_2s() {
    let mut remote = remote_layer(0);
    for t in [0, 1000, 2000, 5000, 10000] {
        let f = remote.render(None, None, t);
        assert!(f.ops.iter().any(|o| matches!(
            o,
            FeedbackOp::ControlBar {
                state: BarState::AlwaysVisible,
                ..
            }
        )));
        assert_eq!(
            remote.fade_out_events(),
            0,
            "遥控模式 2s 淡出触发次数必须为 0"
        );
    }
    let mut mouse = FeedbackLayer::new(SourceMark::Mouse, InputMode::Windows, true, 0);
    let f0 = mouse.render(None, None, 0);
    assert!(f0.ops.iter().any(|o| matches!(o, FeedbackOp::ControlBar { state: BarState::FadingIn, fade_ms, .. } if *fade_ms == HOVER_IN_MS)));
    let f1 = mouse.render(None, None, 500);
    assert!(f1.ops.iter().any(|o| matches!(
        o,
        FeedbackOp::ControlBar {
            state: BarState::Idle,
            ..
        }
    )));
    let f2 = mouse.render(None, None, BAR_IDLE_MS + 1);
    assert!(f2.ops.iter().any(|o| matches!(o, FeedbackOp::ControlBar { state: BarState::FadingOut, fade_ms, .. } if *fade_ms == BAR_FADE_MS)));
    assert_eq!(mouse.fade_out_events(), 1, "鼠标态怠速 2s 触发一次淡出");
    mouse.on_activity(2500);
    let f3 = mouse.render(None, None, 2500);
    assert!(
        f3.ops.iter().any(|o| matches!(
            o,
            FeedbackOp::ControlBar {
                state: BarState::FadingIn,
                ..
            }
        )),
        "活动后 hover 120ms 淡入"
    );
}

/// ⑬ 三态互不写入：鼠标 100 次 hover 不改 focus/selected；键盘 20 次导航不改 selected。
#[test]
fn tri_state_identities_stay_separated_through_view_layer() {
    let mut r = InputRouter::new(SourceMark::RemoteG23Pro, InputMode::Remote);
    sample_nodes(r.feedback_mut());
    r.tri_mut()
        .set_focus("ch-1", SourceMark::RemoteG23Pro)
        .unwrap();
    r.tri_mut().select("ch-1", Writer::Confirm).unwrap();
    // 模拟另一个指针路由的 100 次 hover：直接写三态（带来源校验），视图层只读
    for i in 0..100 {
        r.tri_mut()
            .set_hover(&format!("cc_btn_{}", i % 3), SourceMark::Mouse)
            .unwrap();
    }
    assert_eq!(r.tri().focus(), Some("ch-1"));
    assert_eq!(r.tri().selected(), Some("ch-1"));
    for i in 0..20 {
        r.tri_mut()
            .set_focus(&format!("card_{i}"), SourceMark::RemoteG23Pro)
            .unwrap();
    }
    assert_eq!(
        r.tri().selected(),
        Some("ch-1"),
        "键盘导航 20 次 selectedId 不变"
    );
}

/// ⑭ 五层闭环：router.frame() 同一拍产出业务动作 + 视图指令，且视图指令可序列化。
#[test]
fn router_frame_delivers_business_and_view_in_one_tick() {
    let mut r = InputRouter::new(SourceMark::RemoteG23Pro, InputMode::Remote);
    sample_nodes(r.feedback_mut());
    r.apply_focus("play_btn", SourceMark::RemoteG23Pro, 0)
        .unwrap();
    r.on_raw(&fluxhub::kernel::input::RawEvent::KeyDown {
        name: "arrowdown".into(),
        at_ms: 0,
    });
    let frame = r.frame(16, false);
    assert_eq!(frame.business.len(), 1, "业务层仍只收 1 条归一化动作");
    assert_eq!(frame.business[0].action.as_id(), "nav_down");
    assert_eq!(frame.view.focus_ring_count, 1, "同一拍也要产出视图指令");
    let json = serde_json::to_string(&frame.view).unwrap();
    assert!(
        json.contains("FocusRing"),
        "视图指令必须可序列化给前端 bundle"
    );
    assert!(json.contains("ControlBar"));
    // 业务动作不改三态：导航不写 selected
    assert_eq!(r.tri().selected(), None);
}

/// ⑮ 接线：move_focus 跳过禁用控件并同步起拍平滑移动。
#[test]
fn move_focus_skips_disabled_and_starts_animation() {
    let mut r = InputRouter::new(SourceMark::RemoteG23Pro, InputMode::Remote);
    sample_nodes(r.feedback_mut());
    r.register_node(ViewNode::panel(
        "card_3",
        5,
        ViewRect::new(40.0, 420.0, 300.0, 80.0),
    ));
    r.apply_focus("card_2", SourceMark::RemoteG23Pro, 0)
        .unwrap();
    let next = r.move_focus(1, SourceMark::RemoteG23Pro, 100).unwrap();
    assert_eq!(next, "card_3");
    assert_eq!(r.tri().focus(), Some("card_3"));
    let f = r.frame(120, true);
    assert_eq!(
        count_op(&f.view, |o| matches!(o, FeedbackOp::FocusMove { .. })),
        1
    );
}
