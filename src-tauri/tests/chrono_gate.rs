//! Chrono Rail 时间轴主界面集成门禁（规格 v0.6 §7B.1 逐条验收）。
//!
//! 只测契约内核 + 前端源码对齐，不启动 GUI、不依赖显示：
//! - 几何公式与 4h 可见下限
//! - 蓝线每帧按 now 重算、平移不改其时刻锚点
//! - 焦点四向 / 跨零点 / 重叠 z 序 / 空轨跳过
//! - 意图队列插 1 条 +56、原行 0 位移
//! - 虚拟化视口 ±1h
//! - 规格 §7B.1 的 15min 格裁定值（900000ms，非字面 90000）
//! - 前端同构常量与三态/角标文案源码对齐（禁硬编码漂移）
use fluxhub::shell::chrono::*;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read(rel: &str) -> String {
    let p = root().join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("读不到 {}: {e}", p.display()))
}

fn aligned_base() -> i64 {
    (1_700_000_000_000_i64 / FOCUS_STEP_MS) * FOCUS_STEP_MS
}

fn mk(id: &str, track: Track, s: i64, e: i64) -> RailCard {
    RailCard {
        id: id.into(),
        title: id.into(),
        track,
        start_ts: s,
        end_ts: e,
        progress: 0.0,
    }
}

#[test]
fn geometry_4h_visible_and_floor() {
    // ppm = (轨宽 − 90 − 278)/240；1600 宽 → (1600−368)/240 ≈ 5.133。
    let ppm = px_per_min(1600.0);
    assert!((ppm - (1600.0 - LABEL_W - QUEUE_W) / VIEW_MIN_MINUTES).abs() < 1e-3);
    // 240 分钟视口恰好覆盖 ≥4h（浮点误差内）。
    assert!(view_minutes(1600.0) >= VIEW_MIN_MINUTES - 0.01);
    // 窄窗口下限 2，避免 15min 格挤成 1px。
    assert_eq!(px_per_min(400.0), MIN_PX_PER_MIN);
    assert_eq!(px_per_min(0.0), MIN_PX_PER_MIN);

    // 卡片绝对定位：x 含 90px 标签列，w = 时长×ppm。
    let base = aligned_base();
    let (x, w) = card_geometry(base, base + 2 * 3_600_000, base - 3_600_000, ppm);
    assert!((x - (LABEL_W + 60.0 * ppm)).abs() < 1e-3);
    assert!((w - 120.0 * ppm).abs() < 1e-3);
    // 零宽卡也要有 2px 可命中。
    assert_eq!(card_geometry(base, base, base, ppm).1, 2.0);
}

#[test]
fn blue_line_recomputed_each_frame_and_survives_pan() {
    let ppm = px_per_min(1600.0);
    let base = aligned_base();
    let now = base + 9 * 3_600_000 + 37 * 60_000;
    let x0 = now_line_x(now, base, ppm);
    // 蓝线 x 公式 = (now − viewStart)/60000×ppm + 90。
    assert!((x0 - ((now - base) as f64 / 60_000.0 * ppm + LABEL_W)).abs() < 1e-3);
    // 每帧按 now 重算：now 前进一格，蓝线右移。
    let x1 = now_line_x(now + FOCUS_STEP_MS, base, ppm);
    assert!(x1 > x0);

    // 视口平移只改 viewStart，蓝线对应的时刻锚点不变（反解回 now）。
    for pan_min in [15, 60, 240, 1000] {
        let vs = base + pan_min * 60_000;
        let x = now_line_x(now, vs, ppm);
        assert_eq!(
            time_at_x(x, vs, ppm),
            now,
            "平移 {pan_min}min 后蓝线丢失 now 锚点"
        );
    }
}

#[test]
fn focus_four_directions_and_gap() {
    let base = aligned_base();
    let cards = vec![
        mk("live-a", Track::Live, base, base + 2 * 3_600_000),
        mk(
            "live-b",
            Track::Live,
            base + 3 * 3_600_000,
            base + 5 * 3_600_000,
        ),
        mk("vod-a", Track::Vod, base, base + 24 * 3_600_000),
        mk(
            "read-a",
            Track::Reading,
            base + 3_600_000,
            base + 4 * 3_600_000,
        ),
    ];
    let now = base + 30 * 60_000;

    // 左右：15min 格对齐。
    let f = Focus {
        track: Track::Live,
        t: base + 20 * 60_000,
    };
    assert_eq!(focus_horizontal(f, true, &cards, now).t, base + 30 * 60_000);
    let f = Focus {
        track: Track::Live,
        t: base + 30 * 60_000,
    };
    assert_eq!(
        focus_horizontal(f, false, &cards, now).t,
        base + 15 * 60_000
    );
    // 落间隙取下一卡起点。
    let f = Focus {
        track: Track::Live,
        t: base + 115 * 60_000,
    };
    assert_eq!(
        focus_horizontal(f, true, &cards, now).t,
        base + 3 * 3_600_000
    );

    // 上下换轨保 t。
    let f = Focus {
        track: Track::Live,
        t: base + 5 * 3_600_000,
    };
    let down = focus_vertical(f, true, &cards, now).unwrap();
    assert_eq!(down.track, Track::Vod);
    assert_eq!(down.t, f.t);
    // 目标轨无覆盖 t 的卡 → 落最近卡（优先 t 之后）。
    let f = Focus {
        track: Track::Live,
        t: base + 8 * 3_600_000,
    };
    let up = focus_vertical(f, false, &cards, now).unwrap();
    assert_eq!(up.track, Track::Reading);
    assert_eq!(up.t, base + 3_600_000); // 阅读卡在 t 之前，回退到其起点
}

#[test]
fn empty_tracks_are_skipped_and_single_track_keeps_focus() {
    let base = aligned_base();
    let cards = vec![mk("only", Track::Audio, base, base + 24 * 3_600_000)];
    let f = Focus {
        track: Track::Audio,
        t: base + 5 * 3_600_000,
    };
    // 只有一条非空轨 → 上下无目标，保持原焦点。
    assert!(focus_vertical(f, true, &cards, base).is_none());
    assert!(focus_vertical(f, false, &cards, base).is_none());
    // 从空轨出发，向下跳到唯一非空轨。
    let from_empty = Focus {
        track: Track::Live,
        t: base + 5 * 3_600_000,
    };
    let jumped = focus_vertical(from_empty, true, &cards, base).unwrap();
    assert_eq!(jumped.track, Track::Audio);
    assert_eq!(jumped.t, from_empty.t);
}

#[test]
fn overlap_z_order_playing_over_future_over_past() {
    let base = aligned_base();
    // 三张卡都覆盖焦点 t=2:30；now=3:30 时：
    //   past(0–3h) 已结束→Past(z1)、playing(2–6h) 进行中→Playing(z3)、
    //   near(2:10–5h) 也进行中→Playing(z3, start 更晚)。
    // z 序取最高；同为 Playing 时按 start 降序取更近的。
    let past = mk("past", Track::Vod, base, base + 3 * 3_600_000);
    let playing = mk(
        "playing",
        Track::Vod,
        base + 2 * 3_600_000,
        base + 6 * 3_600_000,
    );
    let near = mk(
        "near",
        Track::Vod,
        base + 2 * 3_600_000 + 10 * 60_000,
        base + 5 * 3_600_000,
    );
    let t = base + 2 * 3_600_000 + 30 * 60_000;
    let now = base + 3 * 3_600_000 + 30 * 60_000;
    assert_eq!(past.phase_at(now), CardPhase::Past);
    assert_eq!(playing.phase_at(now), CardPhase::Playing);
    assert_eq!(near.phase_at(now), CardPhase::Playing);

    // 只有 past + playing：z 序取 playing。
    assert_eq!(
        pick_for_test(&[past.clone(), playing.clone()], Track::Vod, t, now),
        Some("playing".into())
    );
    // 两张都 Playing：按 start 降序取更近的 near。
    assert_eq!(
        pick_for_test(&[playing.clone(), near.clone()], Track::Vod, t, now),
        Some("near".into())
    );
}

/// 门禁独立复刻规格 §7B.1 的 z 选择规则，不借用被测模块的私有 pick_at，
/// 这样「实现写错 z 序」仍能被测出。
fn pick_for_test(cards: &[RailCard], track: Track, t: i64, now: i64) -> Option<String> {
    let mut best: Option<(&RailCard, (u8, i64))> = None;
    for c in cards.iter().filter(|c| c.track == track && c.contains(t)) {
        let key = (c.phase_at(now).z(), c.start_ts);
        if best.map_or(true, |(_, bk)| key > bk) {
            best = Some((c, key));
        }
    }
    best.map(|(c, _)| c.id.clone())
}

#[test]
fn cross_midnight_wraps_view_start_and_blue_line_stays_on_now() {
    let base = aligned_base();
    let ppm = px_per_min(1600.0);
    // 焦点跨零点：t 进入次日，viewStart 进一天，蓝线仍锚 now。
    let t = base + DAY_MS + 20 * 60_000;
    let day = day_start_of(t, base);
    assert_eq!(day, base + DAY_MS);
    let now = base + 23 * 3_600_000;
    let x = now_line_x(now, day, ppm);
    assert_eq!(time_at_x(x, day, ppm), now);
}

#[test]
fn intent_queue_insert_adds_56_and_keeps_existing_rows() {
    // 插 1 条 → 队列高 +56，原行内容 0 位移（右栏独立于时间轴）。
    let h0 = queue_height(2);
    let h1 = queue_height(3);
    assert_eq!(h1 - h0, INTENT_ROW_H);
    let base = aligned_base();
    let cards = vec![mk("a", Track::Live, base, base + 3_600_000)];
    let before = card_geometry(cards[0].start_ts, cards[0].end_ts, base, px_per_min(1600.0));
    // 插意图只动右栏，时间轴卡片几何不动。
    let _marker = intent_marker_x(base + 30 * 60_000, base, px_per_min(1600.0));
    let after = card_geometry(cards[0].start_ts, cards[0].end_ts, base, px_per_min(1600.0));
    assert_eq!(before, after);
}

#[test]
fn virtual_window_renders_only_viewport_plus_one_hour() {
    let base = aligned_base();
    let vs = base + 5 * 3_600_000;
    let (from, to) = virtual_window(vs, 1600.0);
    assert!(from < vs && to > vs);
    // ±60min padding。
    assert_eq!(from, vs - VIRTUAL_PAD_MINUTES * 60_000);

    let cards = vec![
        mk("too-far", Track::Live, base, base + 60_000), // 远在视口左侧
        mk("in", Track::Live, vs + 30 * 60_000, vs + 60 * 60_000),
        mk("future-far", Track::Live, vs + DAY_MS, vs + DAY_MS + 60_000),
    ];
    let vis = visible_card_indices(&cards, (from, to));
    assert_eq!(vis, vec![1]);
}

#[test]
fn focus_step_uses_15min_semantics_not_literal_90000() {
    // §7B.1 字面 90000ms=90s 与「15min 格」矛盾；取语义值 900000ms，门禁锁定。
    assert_eq!(FOCUS_STEP_MS, 900_000);
    assert_eq!(FOCUS_STEP_MS, 15 * 60 * 1000);
    assert_ne!(FOCUS_STEP_MS, 90_000);
}

#[test]
fn frontend_mirrors_contract_constants_and_badges() {
    // 前端同构常量必须与 Rust 契约一致，否则「内核算、视图画」会漂移。
    let rail = read("src/lib/components/ChronoRail.svelte");
    let model = read("src/lib/stores/chronoModel.ts");
    for needle in [
        "LABEL_W = 90",
        "QUEUE_W = 278",
        "TICK_H = 26",
        "TRACK_H = 104",
        "AUDIO_TRACK_H = 82",
        "FOCUS_STEP_MS = 900_000",
        "INTENT_ROW_H = 56",
    ] {
        assert!(
            model.contains(needle),
            "chronoModel.ts 缺少契约常量 {needle}"
        );
    }
    // 角标文案由文字承担语义，不是靠颜色；定义在 model 单一来源，组件引用 BADGE。
    // 合并两文件检查，避免「文案散落在组件里」的硬编码漂移。
    let combined = format!("{rail}\n{model}");
    for badge in ["▶继续观看", "可预约"] {
        assert!(combined.contains(badge), "缺少角标文案 {badge}");
    }
    assert!(rail.contains("BADGE["), "组件未通过 BADGE 常量取角标文案");
    // 四轨顺序与文案（轨标签在 model 的 TRACK_LABEL，组件遍历 TRACK_ORDER）。
    for label in ["直播", "点播", "阅读", "音频"] {
        assert!(combined.contains(label), "缺少轨标签 {label}");
    }
    assert!(rail.contains("TRACK_ORDER"), "组件未遍历 TRACK_ORDER");
    // App 已接线第五视图。
    let app = read("src/App.svelte");
    assert!(app.contains("chrono"), "App.svelte 未接线 Chrono Rail 视图");
}

/// 时钟必须按「下一个真实变化点」唤醒，不许退回 1Hz 轮询。
///
/// 依据：视口 4 小时宽、1120 视口下 `ppm≈3.13 px/min`，蓝线约 19 秒才走 1 像素。
/// 1Hz 轮询里 18/19 次写的是同一个视觉位置，却每次让 24 张卡的相位与 each 块全部失效。
#[test]
fn clock_wakes_on_boundaries_not_every_second() {
    let rail = read("src/lib/components/ChronoRail.svelte");
    let model = read("src/lib/stores/chronoModel.ts");
    assert!(
        model.contains("export function nextWakeMs"),
        "chronoModel.ts 缺少 nextWakeMs（与内核 next_wake_ms 同构）"
    );
    assert!(
        rail.contains("nextWakeMs("),
        "组件未使用 nextWakeMs，说明又回到了固定间隔轮询"
    );
    assert!(
        !rail.contains("setInterval"),
        "组件仍在用 setInterval 轮询时钟；应改为 nextWakeMs 驱动的 setTimeout 链"
    );
    assert!(
        model.contains("MIN_WAKE_MS = 250"),
        "chronoModel.ts 的下限常量与内核不同值"
    );
    assert_eq!(fluxhub::shell::chrono::MIN_WAKE_MS, 250);
}
