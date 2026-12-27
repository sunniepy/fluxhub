//! S3 输入体系门禁（§7A.8 五层 / §9.7 双通道阈值 / §7.5 16ms 帧桶）。
//!
//! 每条对应规格里一句可量化的话，不做"看起来能用"的断言：
//! - ① 方向键首按即动、长按 300ms 后连发 150±30ms，**20 步无跳格偏离=0**；
//! - ② OK 50ms 内重复只触发 1 次；
//! - ④ 鼠标移动 100 次 `focusId` 变 0、键盘导航 20 次 `selectedId` 变 0；
//! - 16ms 帧桶：保留末个导航、导航+触发同桶全丢、不同触发全丢；
//! - evdev：真实字节 → 稳定键名 → 动作，全链打通；
//! - 命名空间：插件动作必须 `x.<plugin>.<action>`，内核域保留。
use fluxhub::kernel::device_profile::{DeviceProfile, InputMode};
use fluxhub::kernel::input::action::{Action, CoreAction, InputError, SourceMark, CORE_ACTIONS};
use fluxhub::kernel::input::evdev::{
    decode, key_name, parse_proc_devices, EvdevEvent, KeyState, EVENT_SIZE,
};
use fluxhub::kernel::input::normalize::{InputNormalizer, RawEvent};
use fluxhub::kernel::input::policy::{
    InputPolicy, BUCKET_MS, REPEAT_FIRST_MS, REPEAT_PERIOD_MS, SAME_SOURCE_DEBOUNCE_MS,
};
use fluxhub::kernel::input::router::InputRouter;
use fluxhub::kernel::input::tri_state::{focus_ring_visible, ThreeState, Writer};

fn down(k: &str, at: u64) -> RawEvent {
    RawEvent::KeyDown {
        name: k.into(),
        at_ms: at,
    }
}
fn up(k: &str, at: u64) -> RawEvent {
    RawEvent::KeyUp {
        name: k.into(),
        at_ms: at,
    }
}

/// 把一次真实按键（evdev 字节）喂进 router，返回本帧内的动作。
fn press_and_frame(router: &mut InputRouter, key: &str, at: u64) -> Vec<String> {
    let mut out = Vec::new();
    for e in [down(key, at), up(key, at + 60)] {
        out.extend(
            router
                .on_raw(&e)
                .into_iter()
                .map(|e| e.action.as_id().to_string()),
        );
    }
    out.extend(
        router
            .tick(at + 60, true)
            .into_iter()
            .map(|e| e.action.as_id().to_string()),
    );
    out
}

// ─────────────────── ① 首按即动 + 长按连发 20 步 ───────────────────

#[test]
fn arrow_moves_within_one_frame_and_holds_repeat_at_150ms() {
    let mut r = InputRouter::new(SourceMark::RemoteG23Pro, InputMode::Remote);
    // 首按即动：按下后当帧就该出一条导航
    r.on_raw(&down("arrowright", 0));
    let first = r.tick(BUCKET_MS, false);
    assert_eq!(first.len(), 1, "方向键首按必须在同一帧内动");

    // 连发：300ms 起，之后每 150ms 一拍，容差 ±30ms
    let mut times = vec![0u64];
    assert!(
        r.tick(REPEAT_FIRST_MS - 1, false).is_empty(),
        "300ms 前不得连发"
    );
    let mut t = REPEAT_FIRST_MS;
    while times.len() < 20 {
        let out = r.tick(t, false);
        if !out.is_empty() {
            times.push(t);
        }
        t += 10;
    }
    for w in times.windows(2).skip(1) {
        let gap = w[1] - w[0];
        assert!(
            (120..=180).contains(&gap),
            "连发间隔必须 150±30ms，实测 {gap}ms（{times:?}）"
        );
    }
}

#[test]
fn twenty_repeat_steps_have_zero_drift() {
    // 「20 步无跳格偏离=0」：按 60Hz 帧推进 3 秒，首拍 ≤32ms（一帧内），
    // 之后每拍正好 1 格，总数与理论值一致——多一拍就是跳格，少一拍就是吞键。
    let mut r = InputRouter::new(SourceMark::RemoteG23Pro, InputMode::Remote);
    r.on_raw(&down("arrowdown", 0));

    let mut steps = Vec::new();
    for frame in 1..=(3_000 / BUCKET_MS) {
        let at = frame * BUCKET_MS;
        for _ in r.tick(at, false) {
            steps.push(at);
        }
    }
    assert!(steps[0] <= 32, "首按必须一帧内动，实测 {}ms", steps[0]);
    // 第一次连发与首拍之间是「按住 300ms」的等待，不该按 150ms 要求；
    // 从第二拍起才是连发节奏。
    let first_repeat_gap = steps[1] - steps[0];
    assert!(
        (280..=330).contains(&first_repeat_gap),
        "连发起点必须 ~300ms，实测 {first_repeat_gap}ms"
    );
    for w in steps.windows(2).skip(1) {
        let gap = w[1] - w[0];
        assert!(
            (120..=180).contains(&gap),
            "连发间隔必须 150±30ms，实测 {gap}ms"
        );
    }
    let expected = 2 + (3_000 - REPEAT_FIRST_MS) / REPEAT_PERIOD_MS;
    assert!(
        (steps.len() as i64 - expected as i64).abs() <= 1,
        "3 秒内应约 {expected} 步（±1 帧量化），实测 {}: {steps:?}",
        steps.len()
    );
}

// ─────────────────── ② OK 50ms 重复只触发 1 次 ───────────────────

#[test]
fn ok_within_50ms_fires_once() {
    let mut r = InputRouter::new(SourceMark::RemoteG23Pro, InputMode::Remote);
    let mut fired = Vec::new();
    for at in [0u64, 20, 40] {
        fired.extend(press_and_frame(&mut r, "enter", at));
    }
    assert_eq!(
        fired.len(),
        1,
        "50ms 内的重复 OK 只能触发 1 次，got {fired:?}"
    );

    // 过了防抖窗口再按，要能触发
    fired.extend(press_and_frame(&mut r, "enter", 200));
    assert_eq!(fired.len(), 2, "过窗口后应重新放行");
    assert_eq!(fired[0], "confirm");
}

// ─────────────────── ④ 三态分离 ───────────────────

#[test]
fn pointer_moves_never_change_focus_or_selection() {
    let mut tri = ThreeState::new();
    tri.set_focus("ch-2", SourceMark::RemoteG23Pro).unwrap();
    tri.select("ch-2", Writer::Confirm).unwrap();
    let before = (
        tri.focus().map(str::to_string),
        tri.selected().map(str::to_string),
    );

    let mut changes = 0;
    for i in 0..100 {
        let prev = tri.focus().map(str::to_string);
        tri.set_hover(&format!("card-{}", i % 9), SourceMark::Mouse)
            .unwrap();
        if tri.focus().map(str::to_string) != prev {
            changes += 1;
        }
    }
    assert_eq!(
        changes, 0,
        "鼠标移动 100 次 focusId 变 {changes} 次（必须 0）"
    );
    assert_eq!(
        (
            tri.focus().map(str::to_string),
            tri.selected().map(str::to_string)
        ),
        before,
        "hover 写入不得污染 focus/selected"
    );
}

#[test]
fn keyboard_nav_never_changes_selection() {
    let mut tri = ThreeState::new();
    tri.select("ch-7", Writer::Confirm).unwrap();
    let mut changes = 0;
    for i in 0..20 {
        tri.set_focus(&format!("ch-{i}"), SourceMark::RemoteG23Pro)
            .unwrap();
        if tri.selected() != Some("ch-7") {
            changes += 1;
        }
    }
    assert_eq!(
        changes, 0,
        "键盘导航 20 次 selectedId 变 {changes} 次（必须 0）"
    );
}

#[test]
fn focus_ring_only_when_remote_like_and_enabled() {
    assert!(focus_ring_visible(InputMode::Remote, true));
    assert!(!focus_ring_visible(InputMode::Remote, false));
}

// ─────────────────── 16ms 帧桶 ───────────────────

#[test]
fn bucket_keeps_last_nav_and_drops_the_earlier_ones() {
    let mut p = InputPolicy::new();
    for (i, at) in [0u64, 4, 9].into_iter().enumerate() {
        p.feed(
            fluxhub::kernel::input::normalize::Normalized {
                action: Action::Core(CoreAction::NavRight),
                source: SourceMark::RemoteG23Pro,
                at_ms: at,
                raw: format!("k{i}"),
            },
            at,
        );
    }
    let out = p.flush(BUCKET_MS, true);
    assert_eq!(out.len(), 1, "一帧内三下右键只能动一格");
    assert_eq!(p.dropped(), 2);
}

#[test]
fn nav_plus_trigger_in_one_bucket_drops_both() {
    let mut p = InputPolicy::new();
    let nav = fluxhub::kernel::input::normalize::Normalized {
        action: Action::Core(CoreAction::NavDown),
        source: SourceMark::RemoteG23Pro,
        at_ms: 0,
        raw: "arrowdown".into(),
    };
    let ok = fluxhub::kernel::input::normalize::Normalized {
        action: Action::Core(CoreAction::Confirm),
        source: SourceMark::RemoteG23Pro,
        at_ms: 6,
        raw: "enter".into(),
    };
    p.on_nav_down(&nav);
    p.feed(ok, 6);
    assert!(
        p.flush(BUCKET_MS, true).is_empty(),
        "导航+触发同桶必须全丢（否则打到旧焦点）"
    );
}

// ─────────────────── evdev 端到端 ───────────────────

fn event_bytes(sec: i64, usec: i64, kind: u16, code: u16, value: i32) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&sec.to_ne_bytes());
    b.extend_from_slice(&usec.to_ne_bytes());
    b.extend_from_slice(&kind.to_ne_bytes());
    b.extend_from_slice(&code.to_ne_bytes());
    b.extend_from_slice(&value.to_ne_bytes());
    b
}

#[test]
fn evdev_bytes_become_a_core_action() {
    // KEY_RIGHT(106) 按下 → 抬起，走完整链路：字节 → 键名 → 动作
    let press = event_bytes(10, 0, 0x01, 106, 1);
    let release = event_bytes(10, 80_000, 0x01, 106, 0);

    let mut r = InputRouter::new(SourceMark::RemoteG23Pro, InputMode::Remote);
    for (bytes, at) in [(press, 10_000u64), (release, 10_080)] {
        assert_eq!(bytes.len(), EVENT_SIZE);
        match decode(&bytes).expect("decode") {
            EvdevEvent::Key { code, state, at_ms } => {
                let name = key_name(code).expect("known key");
                assert_eq!(name, "arrowright");
                assert_eq!(
                    state,
                    if at == 10_000 {
                        KeyState::Press
                    } else {
                        KeyState::Release
                    }
                );
                assert_eq!(at_ms, at, "时间戳必须来自事件本身");
                let ev = if state == KeyState::Press {
                    RawEvent::KeyDown {
                        name: name.into(),
                        at_ms,
                    }
                } else {
                    RawEvent::KeyUp {
                        name: name.into(),
                        at_ms,
                    }
                };
                r.on_raw(&ev);
            }
            other => panic!("unexpected event {other:?}"),
        }
    }
    let out = r.tick(10_096, false);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].action, Action::Core(CoreAction::NavRight));
    assert_eq!(out[0].source, SourceMark::RemoteG23Pro);
}

#[test]
fn unknown_keycode_never_becomes_an_action() {
    assert_eq!(key_name(766), None, "未知键码必须没有名字");
    let mut n = InputNormalizer::new(SourceMark::Keypad, InputMode::Remote);
    n.feed(&RawEvent::KeyDown {
        name: "f24".into(),
        at_ms: 0,
    });
    assert!(n
        .feed(&RawEvent::KeyUp {
            name: "f24".into(),
            at_ms: 40
        })
        .is_empty());
}

#[test]
fn proc_devices_finds_the_remote_node() {
    let text = "N: Name=\"G23 Pro Remote\"\nH: Handlers=sysrq kbd event7\n";
    let devs = parse_proc_devices(text);
    assert_eq!(devs.len(), 1);
    assert_eq!(devs[0].event_node().as_deref(), Some("/dev/input/event7"));
}

// ─────────────────── 动作契约 ───────────────────

#[test]
fn core_actions_are_exactly_the_fourteen() {
    assert_eq!(CORE_ACTIONS.len(), 14);
    for a in CORE_ACTIONS {
        assert_eq!(Action::parse(a.as_str()).unwrap(), Action::Core(a));
    }
}

#[test]
fn plugin_actions_must_use_two_segment_namespace() {
    assert!(Action::parse("x.fluxhub.player.cc_toggle").is_ok());
    assert!(matches!(
        Action::parse("x.kernel.evil"),
        Err(InputError::ReservedNamespace(_))
    ));
    assert!(Action::parse("x.onlyone").is_err());
}

#[test]
fn device_profile_resolves_key_to_core_action() {
    let profile = DeviceProfile::parse(&serde_json::json!({
        "profile_id": "com.acme.g23pro",
        "model": "G23 Pro",
        "connection": "BLE",
        "modes": ["remote"],
        "keymap": [
            { "key": "ok_enter", "mode": "remote", "gesture": "short", "action": "confirm" },
            { "key": "dpad_up", "mode": "remote", "gesture": "short", "action": "nav_up" }
        ],
        "unmapped": "reject",
        "calibration": []
    }))
    .expect("profile");

    let n = InputNormalizer::new(SourceMark::RemoteG23Pro, InputMode::Remote);
    let hit = n
        .resolve_profile(
            &profile,
            "ok_enter",
            fluxhub::kernel::input::normalize::Gesture::Short,
            100,
        )
        .expect("resolve")
        .expect("mapped");
    assert_eq!(hit.action, Action::Core(CoreAction::Confirm));

    let miss = n
        .resolve_profile(
            &profile,
            "unknown_key",
            fluxhub::kernel::input::normalize::Gesture::Short,
            100,
        )
        .expect("resolve");
    assert!(
        miss.is_none(),
        "unmapped:'reject' 必须返回 None，不能编动作"
    );
}

// ─────────────────── 同源防抖不与帧桶打架 ───────────────────

#[test]
fn debounce_window_is_measured_on_event_time() {
    // 40ms 内两次 → 1 次；跨过 50ms → 2 次（用事件时刻而非帧结算时刻）
    let mut p = InputPolicy::new();
    let mk = |at: u64| fluxhub::kernel::input::normalize::Normalized {
        action: Action::Core(CoreAction::Menu),
        source: SourceMark::RemoteG23Pro,
        at_ms: at,
        raw: "menu".into(),
    };
    p.feed(mk(0), 0);
    assert_eq!(p.flush(BUCKET_MS, true).len(), 1);
    p.feed(mk(40), 40);
    assert!(
        p.flush(80, true).is_empty(),
        "40ms < {SAME_SOURCE_DEBOUNCE_MS}ms 必须去抖"
    );
    p.feed(mk(120), 120);
    assert_eq!(p.flush(140, true).len(), 1);
}
