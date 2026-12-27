//! Chrono Rail 时间轴主界面契约内核（规格 v0.6 §7B.1）。
//!
//! 视图层只渲染，几何与焦点在这里结算，理由与 `s2f::list_layout` / `surface_plan` 一致：
//! 把「像素 = CSS px@1080p」「15min 格对齐」「跨零点环绕」「蓝线每帧按 now 重算」
//! 这些容易在前端写歪的规则变成可测的纯函数。
//!
//! **无平台类型**：本模块不引用任何 `shell::s2d` / X11 / WebKit 类型，
//! Windows Tauri2 壳与 Qt6 壳链接同一份逻辑（`tests/chrono_gate.rs` 源码扫描锁定）。
//!
//! 时间统一用 i64 毫秒 epoch；日边界由调用方传入 `day_start`（内核不猜时区，
//! 与 `epgStore.ts::localMidnight` 同一口径）。

use serde::{Deserialize, Serialize};

// ── 几何常量（§7B.1；全部主题无关，切换主题不改这些值）────────────────
/// 固定标签列宽（主 12px/600 + 副 11px）。
pub const LABEL_W: f64 = 90.0;
/// 右栏意图队列宽。
pub const QUEUE_W: f64 = 278.0;
/// 刻度带高。
pub const TICK_H: f64 = 26.0;
/// 刻度文字左内缩。
pub const TICK_INSET: f64 = 6.0;
/// 四轨轨高（音频轨单独更矮）。
pub const TRACK_H: f64 = 104.0;
pub const AUDIO_TRACK_H: f64 = 82.0;
/// 轨间距。
pub const TRACK_GAP: f64 = 12.0;
/// 每分钟最少像素；低于此值无法分辨 15min 格。
pub const MIN_PX_PER_MIN: f64 = 2.0;
/// 视口至少覆盖 240 分钟（4 小时可见）。
pub const VIEW_MIN_MINUTES: f64 = 240.0;
/// 当前时刻蓝线宽。
pub const NOW_LINE_W: f64 = 2.0;
/// 意图队列一行高度（插 1 条 = 队列高 +56）。
pub const INTENT_ROW_H: f64 = 56.0;
/// 虚拟化：只渲染视口 ±1 小时。
pub const VIRTUAL_PAD_MINUTES: i64 = 60;
/// 焦点左右对齐步长 = 15min（900000ms）。
///
/// **规格裁定**：§7B.1 原文写 `t'=ceil((t+1)/90000)×90000`（15min 格），
/// 但 90000ms = 90s = 1.5min，与括号里的「15min」自相矛盾；文中其余时间
/// 均为 ms（如蓝线 `(now−viewStart)/60000×pxPerMin`）。取语义标注
/// 「15min 格」为准 = 900000ms，字面 90000 判为漏写一个 0。门禁锁定该值。
pub const FOCUS_STEP_MS: i64 = 15 * 60 * 1000;

/// 时钟唤醒的下限（ms）：再密就没有意义了，只会变成高频空转。
pub const MIN_WAKE_MS: i64 = 250;

/// 四轨，自上而下顺序固定（§7B.1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Track {
    Live,
    Vod,
    Reading,
    Audio,
}

impl Track {
    pub const ALL: [Track; 4] = [Track::Live, Track::Vod, Track::Reading, Track::Audio];

    pub fn index(self) -> usize {
        match self {
            Track::Live => 0,
            Track::Vod => 1,
            Track::Reading => 2,
            Track::Audio => 3,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Track::Live => "直播",
            Track::Vod => "点播",
            Track::Reading => "阅读",
            Track::Audio => "音频",
        }
    }

    pub fn height(self) -> f64 {
        match self {
            Track::Audio => AUDIO_TRACK_H,
            _ => TRACK_H,
        }
    }

    /// 跨媒介快速判别色相 token。语义由角标文字承担，色相仅判别，不新增色。
    /// 视频轨 `--accent`、音频轨 `--accent-weak`、阅读轨 `--warning`。
    pub fn hue_token(self) -> &'static str {
        match self {
            Track::Live | Track::Vod => "--accent",
            Track::Audio => "--accent-weak",
            Track::Reading => "--warning",
        }
    }
}

/// 卡片三态（决定底/边框/进度/角标）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum CardPhase {
    /// 过去：opacity .55 + 进度满灰 + 无角标。
    Past,
    /// 未来：无进度 +「可预约」+ 1px dashed。
    Future,
    /// 正在播：强调底/边框 + accent 进度 +「▶继续观看」，全屏唯一强调色。
    Playing,
}

impl CardPhase {
    /// 重叠多卡按 z = 正在播 > 未来 > 过去 取最高（§7B.1）。
    pub fn z(self) -> u8 {
        match self {
            CardPhase::Past => 1,
            CardPhase::Future => 2,
            CardPhase::Playing => 3,
        }
    }

    /// 角标文字：语义由文字承担，不靠颜色。
    pub fn badge(self) -> &'static str {
        match self {
            CardPhase::Past => "",
            CardPhase::Future => "可预约",
            CardPhase::Playing => "▶继续观看",
        }
    }
}

/// 一张时间轴卡片的契约载荷（视图层据此绝对定位）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RailCard {
    pub id: String,
    pub title: String,
    pub track: Track,
    /// 起始时刻，epoch ms。
    pub start_ts: i64,
    /// 结束时刻，epoch ms（半开区间）。
    pub end_ts: i64,
    /// 播放进度 0..=1，由本地进度或 EPG 时刻推导。
    pub progress: f64,
}

impl RailCard {
    pub fn contains(&self, ts: i64) -> bool {
        ts >= self.start_ts && ts < self.end_ts
    }

    pub fn phase_at(&self, now: i64) -> CardPhase {
        if now < self.start_ts {
            CardPhase::Future
        } else if now >= self.end_ts {
            CardPhase::Past
        } else {
            CardPhase::Playing
        }
    }
}

/// 焦点 = 轨 + 该轨对齐到的时刻。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Focus {
    pub track: Track,
    pub t: i64,
}

/// 意图队列一行（右栏常驻，三段：时间 / 动作 / 条件）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Intent {
    pub time_ms: i64,
    pub action: String,
    pub condition: String,
}

/// 像素/分钟：`(轨宽 − 标签列 − 队列栏) / 240`，下限 2。
/// ≥4 小时可见：轨宽够大时 ppm ≥ 2，视口覆盖 ≥ 240 分钟。
pub fn px_per_min(track_w: f64) -> f64 {
    let usable = track_w - LABEL_W - QUEUE_W;
    ((usable / VIEW_MIN_MINUTES).max(MIN_PX_PER_MIN) * 1000.0).round() / 1000.0
}

/// 视口覆盖的分钟数。
pub fn view_minutes(track_w: f64) -> f64 {
    let ppm = px_per_min(track_w);
    if ppm <= 0.0 {
        return VIEW_MIN_MINUTES;
    }
    (track_w - LABEL_W - QUEUE_W) / ppm
}

/// 卡片绝对定位：`start_ts/end_ts → x/width`，x 含 90px 标签列偏移。
pub fn card_geometry(start_ts: i64, end_ts: i64, view_start: i64, ppm: f64) -> (f64, f64) {
    let x = (start_ts - view_start) as f64 / 60_000.0 * ppm + LABEL_W;
    let w = (end_ts - start_ts) as f64 / 60_000.0 * ppm;
    (x, w.max(2.0))
}

/// 蓝线 x：每帧按 now 重算；视口平移只改 `view_start`，不改变蓝线代表的时刻。
pub fn now_line_x(now: i64, view_start: i64, ppm: f64) -> f64 {
    (now - view_start) as f64 / 60_000.0 * ppm + LABEL_W
}

/// 蓝线 x 反解回时刻：平移后 `time_at_x(now_line_x(now, vs, ppm), vs, ppm) == now`。
pub fn time_at_x(x: f64, view_start: i64, ppm: f64) -> i64 {
    if ppm <= 0.0 {
        return view_start;
    }
    view_start + ((x - LABEL_W) / ppm * 60_000.0).round() as i64
}

/// 下一次「值得重绘」的时刻还差多少毫秒。
///
/// 为什么不是固定 1 秒轮询：视口是 4 小时（[`VIEW_MIN_MINUTES`]），1120 宽时
/// `ppm≈3.13 px/min`，蓝线**约 19 秒才走 1 像素**。按 1Hz 轮询，19 次里有 18 次
/// 改的是一个视觉上完全相同的值，却每次都让整个响应式图失效（24 张卡的相位重算
/// + each 块 diff）。改成按「下一个真实变化点」唤醒后，唤醒从 3600 次/时降到
/// **约 225 次/时（16×）**，且每次唤醒**一定**有东西变（1 像素 / 分钟文案 / 卡片相位角标）。
///
/// 三个来源取最早：
/// - 蓝线走 1 像素：`ceil(60_000 / ppm)`；
/// - HUD 分钟文案换字：下一个整分；
/// - 卡片相位边界（`start_ts` / `end_ts`）：`edges` 里第一个**严格大于** `now` 的时刻。
///
/// 结果夹在 [`MIN_WAKE_MS`, 60_000]：低到 250ms 防止高频空转，高到 1 分钟保证文案不迟滞。
pub fn next_wake_ms(now: i64, edges: &[i64], ppm: f64) -> i64 {
    let px_step = if ppm.is_finite() && ppm > 0.0 {
        (60_000.0 / ppm).ceil() as i64
    } else {
        60_000
    };
    let mut delay = px_step.clamp(MIN_WAKE_MS, 60_000);
    delay = delay.min(60_000 - now.rem_euclid(60_000));
    for &e in edges {
        if e > now {
            delay = delay.min(e - now);
        }
    }
    delay.max(MIN_WAKE_MS)
}

/// 向上取整到 15min 格（含 t 恰在格边界时进位，等价于 `(t+1)` 先偏移）。
fn align_up_next(t: i64) -> i64 {
    (t + 1 + FOCUS_STEP_MS - 1) / FOCUS_STEP_MS * FOCUS_STEP_MS
}

/// 向下取整到 15min 格。
fn align_down_prev(t: i64) -> i64 {
    (t - 1) / FOCUS_STEP_MS * FOCUS_STEP_MS
}

/// 在指定轨中挑出覆盖 `t` 的卡，重叠按 z（正在播 > 未来 > 过去）取最高，
/// 同 z 再按 start 升序保证确定性。
fn pick_at(cards: &[RailCard], track: Track, t: i64, now: i64) -> Option<&RailCard> {
    cards
        .iter()
        .filter(|c| c.track == track && c.contains(t))
        .max_by(|a, b| {
            let za = a.phase_at(now).z();
            let zb = b.phase_at(now).z();
            za.cmp(&zb).then_with(|| b.start_ts.cmp(&a.start_ts))
        })
}

/// 该轨 start > `after` 的最小起点（左右移动落间隙时取下一卡起点）。
fn next_start(cards: &[RailCard], track: Track, after: i64) -> Option<i64> {
    cards
        .iter()
        .filter(|c| c.track == track && c.start_ts > after)
        .map(|c| c.start_ts)
        .min()
}

/// 该轨 start < `before` 的最大起点（左移落间隙时回退到上一卡起点）。
fn prev_start(cards: &[RailCard], track: Track, before: i64) -> Option<i64> {
    cards
        .iter()
        .filter(|c| c.track == track && c.start_ts < before)
        .map(|c| c.start_ts)
        .max()
}

/// 焦点左右移动：按 15min 格对齐，落卡取 z 最高，落间隙取（下/上）一卡起点。
pub fn focus_horizontal(cur: Focus, right: bool, cards: &[RailCard], now: i64) -> Focus {
    let t = if right {
        let aligned = align_up_next(cur.t);
        if pick_at(cards, cur.track, aligned, now).is_some() {
            aligned
        } else {
            next_start(cards, cur.track, aligned).unwrap_or(aligned)
        }
    } else {
        let aligned = align_down_prev(cur.t);
        if pick_at(cards, cur.track, aligned, now).is_some() {
            aligned
        } else {
            prev_start(cards, cur.track, aligned).unwrap_or(aligned)
        }
    };
    Focus {
        track: cur.track,
        t,
    }
}

/// 沿 `dir` 找下一张非空轨（跳过空轨，循环一圈回到原轨视为无目标）。
fn next_nonempty_track(cards: &[RailCard], from: Track, dir: i32) -> Option<Track> {
    let base = from.index() as i32;
    for step in 1..=Track::ALL.len() as i32 {
        let idx = (base + dir * step).rem_euclid(Track::ALL.len() as i32) as usize;
        let tr = Track::ALL[idx];
        if tr == from {
            return None;
        }
        if cards.iter().any(|c| c.track == tr) {
            return Some(tr);
        }
    }
    None
}

/// 焦点上下移动：换轨保 t；目标轨无覆盖 t 的卡则落最近卡（优先 t 之后）；
/// 空轨跳到下一非空轨。返回 None 表示无目标（仅一条非空轨时保持原焦点）。
pub fn focus_vertical(cur: Focus, down: bool, cards: &[RailCard], now: i64) -> Option<Focus> {
    let dir = if down { 1 } else { -1 };
    let track = next_nonempty_track(cards, cur.track, dir)?;
    if pick_at(cards, track, cur.t, now).is_some() {
        // 保 t：只换轨，时刻不变。
        return Some(Focus { track, t: cur.t });
    }
    // 无覆盖：优先 t 之后最近的 start，否则 t 之前最近的 start。
    let t = next_start(cards, track, cur.t)
        .or_else(|| prev_start(cards, track, cur.t))
        .unwrap_or(cur.t);
    Some(Focus { track, t })
}

/// 跨零点环绕：焦点时刻越过当日结束（day_start + 24h）时，视图层的 viewStart
/// 应进入次日；蓝线仍由 now 重算，不受 viewStart 变化影响。
pub const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// 焦点 t 所在的日起点（绝对 epoch），供视图层设 viewStart。
pub fn day_start_of(t: i64, base_day_start: i64) -> i64 {
    if t < base_day_start {
        return base_day_start;
    }
    base_day_start + (t - base_day_start) / DAY_MS * DAY_MS
}

/// 焦点卡进视口左/右 1/3 才平移；平移量 = 焦点卡中心 x − viewW/2。
/// 返回新的 viewStart（只动它，蓝线按 now 重算，故不随平移丢失 now 锚点）。
pub fn pan_view_for_focus(center_x: f64, view_w: f64, view_start: i64, ppm: f64) -> i64 {
    if ppm <= 0.0 || view_w <= 0.0 {
        return view_start;
    }
    let left_edge = view_w / 3.0;
    let right_edge = view_w * 2.0 / 3.0;
    if center_x < left_edge || center_x > right_edge {
        let delta_px = center_x - view_w / 2.0;
        let delta_ms = (delta_px / ppm * 60_000.0).round() as i64;
        view_start + delta_ms
    } else {
        view_start
    }
}

/// 意图队列顶插一行；返回插入后的行高。已有行内容 0 位移
/// （右栏独立于时间轴，插行不动卡片几何——由 `card_geometry` 纯函数天然保证）。
pub fn queue_height(len: usize) -> f64 {
    len as f64 * INTENT_ROW_H
}

/// 意图插入标记 x：目标时刻画 1px dashed accent 虚线框。
pub fn intent_marker_x(time_ms: i64, view_start: i64, ppm: f64) -> f64 {
    (time_ms - view_start) as f64 / 60_000.0 * ppm + LABEL_W
}

/// 虚拟化时间窗：视口 ±1 小时，返回 [from, to) 绝对时刻区间。
pub fn virtual_window(view_start: i64, track_w: f64) -> (i64, i64) {
    let span = (view_minutes(track_w) * 60_000.0).round() as i64;
    let pad = VIRTUAL_PAD_MINUTES * 60_000;
    (view_start - pad, view_start + span + pad)
}

/// 落在虚拟化时间窗内的卡片索引（与 `start/end` 相交即保留）。
pub fn visible_card_indices(cards: &[RailCard], window: (i64, i64)) -> Vec<usize> {
    cards
        .iter()
        .enumerate()
        .filter(|(_, c)| c.end_ts > window.0 && c.start_ts < window.1)
        .map(|(i, _)| i)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 对齐到 15min 格的基准：§7B.1 的对齐公式作用于绝对 epoch，
    /// 测试基准必须落在格边界，否则期望值会被绝对时刻的相位污染。
    fn aligned_base() -> i64 {
        (1_700_000_000_000_i64 / FOCUS_STEP_MS) * FOCUS_STEP_MS
    }

    fn card_at(id: &str, track: Track, start_ts: i64, end_ts: i64) -> RailCard {
        RailCard {
            id: id.into(),
            title: id.into(),
            track,
            start_ts,
            end_ts,
            progress: 0.0,
        }
    }

    fn card(id: &str, track: Track, start_h: i64, end_h: i64) -> RailCard {
        let base = aligned_base();
        card_at(
            id,
            track,
            base + start_h * 3_600_000,
            base + end_h * 3_600_000,
        )
    }

    #[test]
    fn geometry_and_blue_line_follow_now_not_pan() {
        let ppm = px_per_min(1600.0);
        assert!(ppm >= MIN_PX_PER_MIN);
        let base = aligned_base();
        let (x, w) = card_geometry(base, base + 900_000, base - 3_600_000, ppm);
        assert!((x - (LABEL_W + 60.0 * ppm)).abs() < 1e-6);
        assert!((w - 15.0 * ppm).abs() < 1e-6);

        let now = base + 10 * 3_600_000;
        let x0 = now_line_x(now, base, ppm);
        assert_eq!(time_at_x(x0, base, ppm), now);
        // 平移视口 1h：蓝线屏幕位置左移，但代表的时刻仍是 now。
        let vs1 = base + 3_600_000;
        let x1 = now_line_x(now, vs1, ppm);
        assert!(x1 < x0);
        assert_eq!(time_at_x(x1, vs1, ppm), now);
    }

    #[test]
    fn focus_horizontal_aligns_to_15min_and_takes_next_start_in_gap() {
        let cards = vec![card("a", Track::Live, 0, 2), card("b", Track::Live, 3, 5)];
        let now = cards[0].start_ts;
        let base = cards[0].start_ts;
        let cur = Focus {
            track: Track::Live,
            t: base + 20 * 60_000,
        }; // 0:20
        let r = focus_horizontal(cur, true, &cards, now);
        // 0:20 → 下一个 15min 格 = 0:30，仍落 a。
        assert_eq!(r.t, base + 30 * 60_000);
        // 1:55 → 下一格 2:00 正好是 a 的右边界（半开区间不含）→ 落入 a/b 间隙 → 取 b 起点 3:00。
        let cur2 = Focus {
            track: Track::Live,
            t: base + 115 * 60_000,
        };
        let r2 = focus_horizontal(cur2, true, &cards, now);
        assert_eq!(r2.t, base + 3 * 3_600_000);
    }

    #[test]
    fn overlap_takes_playing_z_and_vertical_keeps_t() {
        let base = aligned_base();
        // 两张卡都覆盖焦点时刻 t=2h，但在 now=4h 时一张已结束(Past)、一张进行中(Playing)。
        // 重叠按 z=正在播>过去 取最高 → playing。
        let past = card_at("past", Track::Vod, base, base + 3 * 3_600_000);
        let playing = card_at(
            "playing",
            Track::Vod,
            base + 3_600_000,
            base + 5 * 3_600_000,
        );
        let now = base + 4 * 3_600_000;
        let t = base + 2 * 3_600_000;
        assert_eq!(past.phase_at(now), CardPhase::Past);
        assert_eq!(playing.phase_at(now), CardPhase::Playing);
        let overlapping = [past, playing];
        let picked = pick_at(&overlapping, Track::Vod, t, now).unwrap();
        assert_eq!(picked.id, "playing");

        let cards = vec![card("l", Track::Live, 0, 24), card("v", Track::Vod, 0, 24)];
        let f = Focus {
            track: Track::Live,
            t: base + 5 * 3_600_000,
        };
        let down = focus_vertical(f, true, &cards, base + 5 * 3_600_000).unwrap();
        assert_eq!(down.track, Track::Vod);
        assert_eq!(down.t, f.t); // 换轨保 t
    }

    #[test]
    fn intent_queue_and_virtual_window() {
        assert_eq!(queue_height(0), 0.0);
        assert_eq!(queue_height(3) - queue_height(2), INTENT_ROW_H);
        let cards = vec![
            card("far", Track::Live, 0, 1),
            card("near", Track::Live, 5, 6),
        ];
        let vs = cards[1].start_ts;
        let win = virtual_window(vs, 1600.0);
        let vis = visible_card_indices(&cards, win);
        assert!(vis.contains(&1));
        assert!(!vis.contains(&0));
    }

    #[test]
    fn focus_step_is_15min_not_90s() {
        // 规格 §7B.1 字面 90000 与「15min 格」矛盾，这里锁定语义裁定值。
        assert_eq!(FOCUS_STEP_MS, 900_000);
        assert_eq!(FOCUS_STEP_MS, 15 * 60 * 1000);
    }

    // ── 时钟唤醒（1Hz 轮询 → 边界驱动） ────────────────────────────

    #[test]
    fn wake_follows_one_pixel_step_not_one_second() {
        // 1120 宽：usable = 1120-90-278 = 752px / 240min ≈ 3.133 px/min → 约 19.2s 走 1 像素。
        let ppm = 752.0 / VIEW_MIN_MINUTES;
        let now = aligned_base();
        let d = next_wake_ms(now, &[], ppm);
        assert!(
            (18_000..=20_000).contains(&d),
            "应约 19.2s 唤醒一次，实际 {d}ms（1Hz 轮询是 1000ms，说明没按像素对齐）"
        );
    }

    #[test]
    fn wake_takes_earliest_card_edge() {
        let ppm = 752.0 / VIEW_MIN_MINUTES;
        let now = aligned_base() + 1_000;
        let d = next_wake_ms(now, &[now + 4_000, now + 900_000], ppm);
        assert_eq!(d, 4_000, "相位边界比像素步更早，必须取边界");
        // 已经过去的边界不算，也不会早于像素步。
        let later = next_wake_ms(now, &[now - 1, now + 40_000], ppm);
        assert!((19_100..=19_200).contains(&later), "实际 {later}ms");
    }

    #[test]
    fn wake_never_exceeds_a_minute_and_never_below_floor() {
        let now = aligned_base() + 30_000;
        // 低 ppm（视野极宽）会被 1 分钟上限截住：HUD 分钟文案不许迟滞。
        assert_eq!(next_wake_ms(now, &[], 0.5), 30_000);
        assert!(next_wake_ms(now, &[], 0.0) <= 60_000);
        // 高 ppm（若将来加缩放）会被下限截住，不空转。
        assert_eq!(next_wake_ms(now, &[], 6_000.0), MIN_WAKE_MS);
    }

    #[test]
    fn wake_at_exact_minute_boundary_waits_full_minute() {
        let now = aligned_base() + 60_000; // 恰在整分
        let d = next_wake_ms(now, &[], 6_000.0); // 像素步远小于 1s，被下限截住
        assert_eq!(d, MIN_WAKE_MS);
        let d2 = next_wake_ms(now, &[], 1.0); // 1px/min → 60s，与分钟文案合并成一次
        assert_eq!(d2, 60_000);
    }
}
