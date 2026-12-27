//! 首帧门禁：与视频后端无关的 `load → ready → 非黑像素` 状态机。
//!
//! 为什么单独抽出来：X11 `GetImage`、Render API FBO 回读、未来的 Wayland
//! surface 都会产生不同的像素来源，但“什么算首帧”必须是同一条判据：
//! 1. 新文件已就绪（`FileLoaded` / `PlaybackRestart`）；
//! 2. 当前样本属于本次加载的 epoch；
//! 3. 真实像素里确实有画面（非黑、非透明）；
//! 4. 未超过首帧预算。
//!
//! 旧帧、黑帧、迟到样本、超时都只能返回明确的拒绝原因，不能悄悄算作出画。
use super::window::FrameStats;
use crate::shell::pixels::PixelStats;
use std::time::{Duration, Instant};

/// 产品路径的首帧等待上限。超过即报错，不让 UI 永远停在加载中。
pub const FIRST_FRAME_TIMEOUT_MS: u64 = 15_000;

#[derive(Debug, Clone, PartialEq)]
pub enum FramePoll {
    /// 当前没有等待中的首帧。
    Inactive,
    /// 文件尚未就绪：此时即使洞里有非黑像素，也只能是旧画面。
    NotReady { elapsed_ms: u64 },
    /// 样本来自旧 epoch，不能参与本次首帧判定。
    StaleEpoch { expected: u64, got: u64 },
    /// 已就绪，但真实像素仍是黑/透明。
    Black { elapsed_ms: u64, stats: PixelStats },
    /// 首帧成立。
    Accepted { elapsed_ms: u64, stats: PixelStats },
    /// 超过预算。
    TimedOut { waited_ms: u64, last: PixelStats },
}

impl FramePoll {
    pub fn accepted(&self) -> bool {
        matches!(self, Self::Accepted { .. })
    }
}

#[derive(Debug)]
pub struct FirstFrameGate {
    timeout: Duration,
    epoch: u64,
    started: Instant,
    ready: bool,
    waiting: bool,
}

impl Default for FirstFrameGate {
    fn default() -> Self {
        Self::new(Duration::from_millis(FIRST_FRAME_TIMEOUT_MS))
    }
}

impl FirstFrameGate {
    pub fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            epoch: 0,
            started: Instant::now(),
            ready: false,
            waiting: false,
        }
    }

    /// 开始等待新文件首帧。`now` 显式传入，便于测试和非阻塞事件循环对齐。
    pub fn begin(&mut self, epoch: u64, now: Instant) {
        self.epoch = epoch;
        self.started = now;
        self.ready = false;
        self.waiting = true;
    }

    /// 收到 `FileLoaded` / `PlaybackRestart`。旧 epoch 的就绪事件必须被忽略。
    pub fn mark_ready(&mut self, epoch: u64) -> bool {
        if self.waiting && epoch == self.epoch {
            self.ready = true;
            true
        } else {
            false
        }
    }

    pub fn is_waiting(&self) -> bool {
        self.waiting
    }

    pub fn is_ready(&self) -> bool {
        self.ready
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// 主动停止/切台失败时调用，清掉等待状态，迟到的帧不会误报。
    pub fn abort(&mut self) {
        self.waiting = false;
        self.ready = false;
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// 观察一帧真实像素。`epoch` 由样本携带，用来拒绝迟到的旧 surface。
    pub fn observe(&mut self, epoch: u64, now: Instant, stats: PixelStats) -> FramePoll {
        if !self.waiting {
            return FramePoll::Inactive;
        }
        if epoch != self.epoch {
            return FramePoll::StaleEpoch {
                expected: self.epoch,
                got: epoch,
            };
        }

        let elapsed_ms = now.saturating_duration_since(self.started).as_millis() as u64;
        if elapsed_ms > self.timeout.as_millis() as u64 {
            self.waiting = false;
            self.ready = false;
            return FramePoll::TimedOut {
                waited_ms: elapsed_ms,
                last: stats,
            };
        }
        if !self.ready {
            return FramePoll::NotReady { elapsed_ms };
        }
        if !stats.has_picture() {
            return FramePoll::Black { elapsed_ms, stats };
        }

        self.waiting = false;
        self.ready = false;
        FramePoll::Accepted { elapsed_ms, stats }
    }
}

impl From<FrameStats> for PixelStats {
    fn from(s: FrameStats) -> Self {
        Self {
            samples: s.pixels,
            non_black_ratio: s.non_black_ratio,
            white_ratio: s.white_ratio,
            mean_luma: s.mean_luma,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats(non_black: f64) -> PixelStats {
        PixelStats {
            samples: 100,
            non_black_ratio: non_black,
            white_ratio: 0.0,
            mean_luma: 0.2,
        }
    }

    #[test]
    fn accepts_non_black_after_ready() {
        let base = Instant::now();
        let mut g = FirstFrameGate::new(Duration::from_secs(2));
        g.begin(1, base);
        assert!(g.mark_ready(1));
        let p = g.observe(1, base + Duration::from_millis(120), stats(0.4));
        assert!(matches!(
            p,
            FramePoll::Accepted {
                elapsed_ms: 120,
                ..
            }
        ));
    }

    #[test]
    fn non_black_before_ready_is_old_frame() {
        let base = Instant::now();
        let mut g = FirstFrameGate::new(Duration::from_secs(2));
        g.begin(1, base);
        assert!(matches!(
            g.observe(1, base, stats(0.8)),
            FramePoll::NotReady { .. }
        ));
    }

    #[test]
    fn stale_epoch_cannot_satisfy_new_load() {
        let base = Instant::now();
        let mut g = FirstFrameGate::new(Duration::from_secs(2));
        g.begin(2, base);
        assert!(matches!(
            g.observe(1, base + Duration::from_millis(10), stats(0.8)),
            FramePoll::StaleEpoch {
                expected: 2,
                got: 1
            }
        ));
        assert!(
            !g.mark_ready(1),
            "旧 epoch 的 FileLoaded 不能把新加载标记为就绪"
        );
    }

    #[test]
    fn black_after_ready_is_rejected() {
        let base = Instant::now();
        let mut g = FirstFrameGate::new(Duration::from_secs(2));
        g.begin(1, base);
        g.mark_ready(1);
        assert!(matches!(
            g.observe(1, base, stats(0.0)),
            FramePoll::Black { .. }
        ));
        assert!(g.is_waiting(), "黑帧之后还要继续等真实画面");
    }

    #[test]
    fn times_out_even_if_last_frame_was_black() {
        let base = Instant::now();
        let mut g = FirstFrameGate::new(Duration::from_millis(100));
        g.begin(1, base);
        g.mark_ready(1);
        let p = g.observe(1, base + Duration::from_millis(101), stats(0.0));
        assert!(matches!(p, FramePoll::TimedOut { waited_ms: 101, .. }));
        assert!(!g.is_waiting());
    }

    #[test]
    fn begin_resets_previous_state() {
        let base = Instant::now();
        let mut g = FirstFrameGate::new(Duration::from_secs(2));
        g.begin(1, base);
        g.mark_ready(1);
        g.observe(1, base, stats(0.8));
        g.begin(2, base + Duration::from_millis(50));
        assert!(g.is_waiting());
        assert!(!g.is_ready());
        assert!(!g.mark_ready(1));
        assert!(g.mark_ready(2));
        assert!(g
            .observe(2, base + Duration::from_millis(100), stats(0.8))
            .accepted());
    }

    #[test]
    fn abort_invalidates_late_frames() {
        let base = Instant::now();
        let mut g = FirstFrameGate::new(Duration::from_secs(2));
        g.begin(5, base);
        g.abort();
        assert!(!g.is_waiting());
        assert!(matches!(
            g.observe(5, base, stats(0.9)),
            FramePoll::Inactive
        ));
    }
}
