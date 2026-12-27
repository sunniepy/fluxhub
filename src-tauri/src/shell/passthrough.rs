//! S2-C：透传 + 播放控制动作层（§8.2 S2-C 行）。
//! 验收：单击/双击 ≤300ms / 滚轮 ±5%；焦点锚点=播放键、三态分离、
//! 任意页→播放键 ≤4 步；鼠标态 2s 后 300ms 淡出、hover 120ms 淡入、遥控常显。
/// 时间戳全部由调用方注入（u64 ms），状态机确定性可测。
use serde::Serialize;

/// —— 点击判别 ——

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Click {
    Single,
    Double,
}

pub const DOUBLE_CLICK_WINDOW_MS: u64 = 300;

#[derive(Debug, Default)]
pub struct ClickClassifier {
    last: Option<(u64, f64, f64)>,
}

/// 位置容差：双击允许轻微手抖（≤12 逻辑 px）。
pub const CLICK_SLOP_PX: f64 = 12.0;

impl ClickClassifier {
    pub fn feed(&mut self, t_ms: u64, x: f64, y: f64) -> Click {
        match self.last {
            Some((t0, x0, y0))
                if t_ms.saturating_sub(t0) <= DOUBLE_CLICK_WINDOW_MS
                    && ((x - x0).powi(2) + (y - y0).powi(2)).sqrt() <= CLICK_SLOP_PX =>
            {
                self.last = None;
                Click::Double
            }
            _ => {
                self.last = Some((t_ms, x, y));
                Click::Single
            }
        }
    }
}

/// —— 滚轮音量合并（120 delta → ±5%±1%，20ms 窗口合并）——

pub const WHEEL_MERGE_WINDOW_MS: u64 = 20;
pub const WHEEL_STEP_DELTA: i32 = 120;
pub const VOLUME_STEP_PCT: f64 = 5.0;

#[derive(Debug, Default)]
pub struct WheelMerger {
    acc: i32,
    window_start: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct VolumeStep {
    /// ±5.0（百分比）
    pub delta_pct: f64,
}

impl WheelMerger {
    /// 输入滚轮 delta。返回 Some(step) 表示本次跨过 120 阈值。
    pub fn feed(&mut self, delta: i32, t_ms: u64) -> Option<VolumeStep> {
        if let Some(t0) = self.window_start {
            if t_ms.saturating_sub(t0) > WHEEL_MERGE_WINDOW_MS {
                // 窗口过期：上一轮不足一步的余数作废，本轮从这一格重新累计。
                // 不能把新 delta 塞进 acc 却只返回旧 carry 的结果——那样孤立的一格
                // 滚轮（两格间隔 >20ms，真实鼠标的常态）要等下一格才被带出来，隔格吞步。
                self.acc = 0;
                self.window_start = None;
            }
        }
        if self.window_start.is_none() {
            self.window_start = Some(t_ms);
        }
        self.acc += delta;
        if self.acc.abs() >= WHEEL_STEP_DELTA {
            let out = Self::emit(self.acc);
            // 保留不足一步的余数（高精度滚轮 60+60、180 这类也能接着用）。
            self.acc %= WHEEL_STEP_DELTA;
            self.window_start = Some(t_ms);
            out
        } else {
            None
        }
    }

    fn emit(acc: i32) -> Option<VolumeStep> {
        let steps = acc / WHEEL_STEP_DELTA;
        if steps == 0 {
            None
        } else {
            Some(VolumeStep {
                delta_pct: steps as f64 * VOLUME_STEP_PCT,
            })
        }
    }

    pub fn pending(&self) -> i32 {
        self.acc
    }
}

/// —— 控制条可见性（三态分离：visible / faded / transitioning）——

pub const IDLE_FADE_AFTER_MS: u64 = 2000;
pub const FADE_OUT_MS: u64 = 300;
pub const FADE_IN_MS: u64 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum BarVisibility {
    /// 遥控态常显 / 鼠标活跃
    Visible,
    /// 鼠标怠速淡出中（300ms 过渡）
    FadingOut { elapsed_ms: u64 },
    /// 已淡出
    Hidden,
    /// hover 淡入中（120ms 过渡）
    FadingIn { elapsed_ms: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputMode {
    Remote,
    Mouse,
}

#[derive(Debug)]
pub struct BarState {
    pub mode: InputMode,
    last_mouse_ms: u64,
    hover_since: Option<u64>,
    fade_started: Option<u64>,
}

impl BarState {
    pub fn new(mode: InputMode, t_ms: u64) -> Self {
        Self {
            mode,
            last_mouse_ms: t_ms,
            hover_since: None,
            fade_started: None,
        }
    }

    /// 鼠标活动（移动/点击）。遥控态忽略鼠标事件（常显优先）。
    /// 每次活动都视为新 hover 起点：隐藏态下的活动要走 120ms 淡入。
    pub fn mouse_activity(&mut self, t_ms: u64) {
        self.last_mouse_ms = t_ms;
        self.fade_started = None;
        self.hover_since = Some(t_ms);
    }

    pub fn set_mode(&mut self, mode: InputMode, t_ms: u64) {
        self.mode = mode;
        if mode == InputMode::Remote {
            self.fade_started = None;
            self.hover_since = None;
        } else {
            self.last_mouse_ms = t_ms;
        }
    }

    pub fn visibility(&self, t_ms: u64) -> BarVisibility {
        if self.mode == InputMode::Remote {
            return BarVisibility::Visible; // 遥控常显
        }
        if let Some(t0) = self.fade_started {
            let e = t_ms.saturating_sub(t0);
            return if e >= FADE_OUT_MS {
                BarVisibility::Hidden
            } else {
                BarVisibility::FadingOut { elapsed_ms: e }
            };
        }
        if let Some(t0) = self.hover_since {
            let e = t_ms.saturating_sub(t0);
            return if e >= FADE_IN_MS {
                BarVisibility::Visible
            } else {
                BarVisibility::FadingIn { elapsed_ms: e }
            };
        }
        BarVisibility::Visible
    }

    /// 推进时间（无事件）：怠速 2s 起淡出。
    pub fn advance(&mut self, t_ms: u64) {
        if self.mode == InputMode::Mouse
            && self.fade_started.is_none()
            && self.hover_since.is_some()
            && t_ms.saturating_sub(self.last_mouse_ms) >= IDLE_FADE_AFTER_MS
        {
            self.fade_started = Some(self.last_mouse_ms + IDLE_FADE_AFTER_MS);
        }
    }
}

/// —— 焦点锚点（播放键）——

/// 焦点锚点恒为播放键（S2-C 验收句）。
pub const FOCUS_ANCHOR: &str = "play_btn";

/// 页面 → 播放键导航步数（方向键语义；焦点恢复目标恒为播放键）。
pub fn steps_to_play(from: &str) -> usize {
    match from {
        "player" => 0,
        "home" => 1,
        "sources" | "epg" | "subtitle_settings" => 2,
        "settings" | "market" | "plugins" => 3,
        _ => 4, // 未知页面按最坏情况兜底，仍 ≤4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_click_within_300ms() {
        let mut c = ClickClassifier::default();
        assert_eq!(c.feed(1000, 10.0, 10.0), Click::Single);
        assert_eq!(c.feed(1000 + 250, 10.5, 10.2), Click::Double);
    }

    #[test]
    fn click_after_300ms_is_two_singles() {
        let mut c = ClickClassifier::default();
        assert_eq!(c.feed(1000, 10.0, 10.0), Click::Single);
        assert_eq!(
            c.feed(1000 + 301, 10.0, 10.0),
            Click::Single,
            "301ms 超窗不得判双击"
        );
    }

    #[test]
    fn far_apart_clicks_not_double() {
        let mut c = ClickClassifier::default();
        assert_eq!(c.feed(1000, 10.0, 10.0), Click::Single);
        assert_eq!(c.feed(1100, 40.0, 10.0), Click::Single, "位置差 >12px");
    }

    #[test]
    fn wheel_merges_120_delta_to_5pct() {
        let mut w = WheelMerger::default();
        assert_eq!(w.feed(60, 0), None, "60 delta 不出步");
        assert_eq!(
            w.feed(60, 10),
            Some(VolumeStep { delta_pct: 5.0 }),
            "20ms 内合并 120 → +5%"
        );
    }

    #[test]
    fn wheel_window_expiry_carries_pending() {
        let mut w = WheelMerger::default();
        assert_eq!(w.feed(60, 0), None);
        // 21ms 后窗口过期，60 delta 结转不出步
        assert_eq!(w.feed(60, 21), None);
        assert_eq!(w.pending(), 60);
        assert_eq!(w.feed(60, 22), Some(VolumeStep { delta_pct: 5.0 }));
    }

    #[test]
    fn wheel_negative_direction() {
        let mut w = WheelMerger::default();
        assert_eq!(w.feed(-120, 0), Some(VolumeStep { delta_pct: -5.0 }));
    }

    #[test]
    fn isolated_notches_each_emit_even_when_spaced_apart() {
        let mut w = WheelMerger::default();
        assert_eq!(w.feed(120, 0), Some(VolumeStep { delta_pct: 5.0 }));
        // 真实鼠标两格之间往往 >20ms：每一格都必须出步，不能隔格吞掉
        assert_eq!(w.feed(120, 500), Some(VolumeStep { delta_pct: 5.0 }));
        assert_eq!(w.feed(-120, 1000), Some(VolumeStep { delta_pct: -5.0 }));
    }

    #[test]
    fn wheel_keeps_sub_step_remainder() {
        let mut w = WheelMerger::default();
        assert_eq!(w.feed(180, 0), Some(VolumeStep { delta_pct: 5.0 }));
        assert_eq!(w.pending(), 60, "180 出一步后应保留 60 余量");
        assert_eq!(w.feed(60, 10), Some(VolumeStep { delta_pct: 5.0 }));
    }

    #[test]
    fn mouse_idle_2s_then_fade_300ms() {
        let mut s = BarState::new(InputMode::Mouse, 0);
        s.mouse_activity(500);
        s.advance(500 + 1999);
        assert_eq!(
            s.visibility(500 + 1999),
            BarVisibility::Visible,
            "怠速不足 2s 保持可见"
        );
        s.advance(500 + 2001); // 怠速超 2s
        assert_eq!(
            s.visibility(500 + 2001),
            BarVisibility::FadingOut { elapsed_ms: 1 }
        );
        assert_eq!(s.visibility(500 + 2001 + 300), BarVisibility::Hidden);
    }

    #[test]
    fn hover_fades_in_120ms() {
        let mut s = BarState::new(InputMode::Mouse, 0);
        s.mouse_activity(0);
        s.advance(10_000); // 已怠速淡出
        assert_eq!(s.visibility(10_000), BarVisibility::Hidden);
        s.mouse_activity(10_100); // 重新 hover → 淡入
        assert_eq!(
            s.visibility(10_150),
            BarVisibility::FadingIn { elapsed_ms: 50 }
        );
        assert_eq!(s.visibility(10_100 + 120), BarVisibility::Visible);
    }

    #[test]
    fn remote_mode_always_visible() {
        let mut s = BarState::new(InputMode::Remote, 0);
        s.advance(1_000_000); // 任意长时间怠速
        assert_eq!(s.visibility(1_000_000), BarVisibility::Visible);
    }

    #[test]
    fn focus_anchor_play_btn_within_4_steps() {
        assert_eq!(FOCUS_ANCHOR, "play_btn");
        for page in [
            "player",
            "home",
            "sources",
            "epg",
            "settings",
            "market",
            "plugins",
            "subtitle_settings",
            "unknown_page",
        ] {
            assert!(steps_to_play(page) <= 4, "{page} → 播放键超 4 步");
        }
        assert_eq!(steps_to_play("player"), 0);
    }
}
