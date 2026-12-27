//! S2-E：A/B 两档降级（D6、§7.5、§7.8）——几何与状态机的唯一决策源。
//!
//! 为什么单独成模块：降级最容易被写成「视图自己判断」，于是色相、文案、预留高度
//! 三处各算一遍，切换时必然重排。这里把「什么时候显示什么、显示在哪个矩形」
//! 全部算成数据，视图只做渲染（与 `hole.rs` 的「视图层只渲染，不算几何」同一原则）。
//!
//! 两档语义（§7.8 终版，覆盖旧稿）：
//! - **B 档 = 可恢复等待**：首帧超时 / 线路慢。洞内 pill，**不进焦点路径**，
//!   0–5s「加载中」→ >5s「线路响应慢」→ >8s 出现「切换线路」；按钮位**预留 44px**，
//!   出现与否都不重排。
//! - **A 档 = 降级故障**：播放中断 / 解码失败 / 坐标同步失败。与洞几何**无关**的
//!   320×200 窗口级恢复层，锚窗口中心，**焦点落重试钮**，恢复后 0ms 撤层回播放键。
//!
//! 不变量（验收句）：
//! 1. B→A 覆盖 `cover_ms = 0`、过渡期 `alpha ≡ 1`（不淡入，O6）；
//! 2. 任何一档都不改洞矩形（不重排）；
//! 3. 全程不丢焦点：A 档焦点必在重试钮，恢复必回播放键。
use crate::shell::hole::LogicalRect;
use serde::Serialize;
use std::time::{Duration, Instant};

/// 观屏距离：桌面 1280 宽 vs 大屏 TV（按钮按 TV 加大）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Device {
    Desktop,
    Tv,
}

/// B 档三段阈值（§7.5：0/5/8s）。
pub const SLOW_AFTER_MS: u64 = 5_000;
pub const SWITCH_AFTER_MS: u64 = 8_000;
/// 播放中断「>2s 才显示」A 档；解码/坐标失败立即显示。
pub const INTERRUPT_SHOW_AFTER_MS: u64 = 2_000;

/// B 档 pill 几何（CSS px，§7.5 逐项）。
pub const PILL_INSET: f64 = 24.0; // 洞左上内缩
pub const PILL_MAX_W: f64 = 140.0;
pub const PILL_H: f64 = 40.0;
pub const SPINNER_B: f64 = 32.0; // B 档 spinner 直径
pub const SPINNER_B_STROKE: f64 = 3.0;
pub const PILL_TEXT_PX: f64 = 14.0;
pub const PILL_PAD_X: f64 = 12.0;
pub const PILL_GAP: f64 = 8.0; // spinner 与文字间距
/// 按钮位预留高度：8px 间距 + 36px 按钮 = 44px（规格里那个 44px 就是它）。
pub const RESERVED_H: f64 = 44.0;
pub const SWITCH_BTN_W: f64 = 96.0;
pub const SWITCH_BTN_H: f64 = 36.0;
pub const SWITCH_BTN_TV: f64 = 48.0;

/// A 档恢复层几何。
pub const RECOVERY_W: f64 = 320.0;
pub const RECOVERY_H: f64 = 200.0;
pub const RECOVERY_SPINNER: f64 = 24.0;
pub const RETRY_BTN_W: f64 = 120.0;
pub const RETRY_BTN_H: f64 = 40.0;
pub const RETRY_BTN_W_TV: f64 = 160.0;
pub const RETRY_BTN_H_TV: f64 = 48.0;
pub const RETRY_GAP: f64 = 20.0; // 按钮下距

/// B 档文案（双通道：色相快速判别 + 文案承担语义，WCAG 1.4.1）。
pub const TEXT_WAIT: &str = "加载中";
pub const TEXT_SLOW: &str = "线路响应慢";
pub const TEXT_SWITCH: &str = "切换线路";

/// A 档原因文案（≤12 字）。
pub const TEXT_INTERRUPTED: &str = "播放中断，正在恢复";
pub const TEXT_DECODE_FAILED: &str = "解码失败，请重试";
pub const TEXT_COORD_FAILED: &str = "画面同步失败，请重试";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Stage {
    /// 正常播放（无任何降级层）。
    None,
    /// B 档第一段：加载中。
    Wait,
    /// B 档第二段：线路响应慢。
    Slow,
    /// B 档第三段：出现「切换线路」。
    SwitchLine,
    /// A 档：窗口级恢复层。
    Fatal(FatalKind),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum FatalKind {
    /// 播放中断（需 >2s 才显示）。
    Interrupted,
    /// 解码失败（立即显示）。
    DecodeFailed,
    /// 坐标同步失败（立即显示）。
    CoordFailed,
}

impl FatalKind {
    pub fn text(self) -> &'static str {
        match self {
            Self::Interrupted => TEXT_INTERRUPTED,
            Self::DecodeFailed => TEXT_DECODE_FAILED,
            Self::CoordFailed => TEXT_COORD_FAILED,
        }
    }
    /// 是否立即显示（解码/坐标失败即显示；中断要等 2s）。
    pub fn immediate(self) -> bool {
        !matches!(self, Self::Interrupted)
    }
}

/// 恢复后焦点回落的观测：`cover_ms = 0` 是「0ms 撤层」的可测形式。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Recovery {
    pub focus_id: String,
    pub cover_ms: u64,
}

/// 降级状态机。时间由调用方注入（`now`），便于门禁确定性地推进时钟。
#[derive(Debug, Clone)]
pub struct DegradeState {
    stage: Stage,
    /// B 档起算点（`Wait` 的首帧等待开始）。
    wait_since: Option<Instant>,
    /// 播放中断起算点（>2s 才升 A）。
    interrupt_since: Option<Instant>,
    /// 最近一次恢复观测。
    last_recovery: Option<Recovery>,
}

impl Default for DegradeState {
    fn default() -> Self {
        Self {
            stage: Stage::None,
            wait_since: None,
            interrupt_since: None,
            last_recovery: None,
        }
    }
}

impl DegradeState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stage(&self) -> Stage {
        self.stage
    }

    pub fn is_fatal(&self) -> bool {
        matches!(self.stage, Stage::Fatal(_))
    }

    /// 开台/切台：进入 B 档首段。A 档不因切台自动撤销（A 档要显式恢复）。
    pub fn begin_wait(&mut self, now: Instant) {
        if self.is_fatal() {
            return;
        }
        self.stage = Stage::Wait;
        self.wait_since = Some(now);
        self.interrupt_since = None;
    }

    /// 推进时钟：B 档三段递进；播放中断满 2s 升 A 档。
    pub fn tick(&mut self, now: Instant) {
        if let Some(since) = self.interrupt_since {
            if now.saturating_duration_since(since)
                >= Duration::from_millis(INTERRUPT_SHOW_AFTER_MS)
            {
                self.stage = Stage::Fatal(FatalKind::Interrupted);
                self.interrupt_since = None;
                self.wait_since = None;
                return;
            }
        }
        let Some(since) = self.wait_since else { return };
        let ms = now.saturating_duration_since(since).as_millis() as u64;
        self.stage = if ms >= SWITCH_AFTER_MS {
            Stage::SwitchLine
        } else if ms >= SLOW_AFTER_MS {
            Stage::Slow
        } else {
            Stage::Wait
        };
    }

    /// 出画：撤层（任何档）→ 焦点回播放键，0ms 覆盖。
    pub fn first_frame(&mut self) -> Option<Recovery> {
        if self.stage == Stage::None && self.wait_since.is_none() {
            return None;
        }
        let r = Recovery {
            focus_id: "play_btn".into(),
            cover_ms: 0,
        };
        self.stage = Stage::None;
        self.wait_since = None;
        self.interrupt_since = None;
        self.last_recovery = Some(r.clone());
        Some(r)
    }

    /// 播放中断：起算计时（>2s 才显示 A 档）。
    pub fn on_interrupt(&mut self, now: Instant) {
        if self.is_fatal() {
            return;
        }
        if self.interrupt_since.is_none() {
            self.interrupt_since = Some(now);
        }
    }

    /// 故障：解码失败 / 坐标同步失败立即升 A 档。
    pub fn on_fatal(&mut self, kind: FatalKind) {
        if kind.immediate() {
            self.stage = Stage::Fatal(kind);
            self.wait_since = None;
            self.interrupt_since = None;
        }
    }

    pub fn last_recovery(&self) -> Option<&Recovery> {
        self.last_recovery.as_ref()
    }

    /// A 档焦点目标：`Some("retry_btn")`；其余档位不进焦点路径（`None`）。
    pub fn focus_target(&self) -> Option<&'static str> {
        if self.is_fatal() {
            Some("retry_btn")
        } else {
            None
        }
    }

    /// 覆盖层不透明度：任何档位恒 1（不淡入，O6 / §9 验收）。
    pub fn overlay_alpha(&self) -> f64 {
        1.0
    }

    /// B→A 覆盖时长：0ms（洞底直接盖上，不做过渡）。
    pub fn cover_ms(&self) -> u64 {
        0
    }

    /// B 档预留高度：只要在 B 档就预留 44px（按钮出没出现都不重排）。
    pub fn reserved_h(&self) -> f64 {
        match self.stage {
            Stage::Wait | Stage::Slow | Stage::SwitchLine => RESERVED_H,
            _ => 0.0,
        }
    }
}

/// B 档 pill 几何：洞内左上内缩 24px，宽随文案算，封顶 140（≤4 字）。
pub fn pill_rect(hole: &LogicalRect, stage: Stage) -> Option<LogicalRect> {
    let text = match stage {
        Stage::Wait => TEXT_WAIT,
        Stage::Slow => TEXT_SLOW,
        Stage::SwitchLine => TEXT_SWITCH,
        _ => return None,
    };
    let chars = text.chars().count() as f64;
    let w = (SPINNER_B + PILL_GAP + chars * PILL_TEXT_PX + PILL_PAD_X * 2.0).min(PILL_MAX_W);
    Some(LogicalRect {
        x: hole.x + PILL_INSET,
        y: hole.y + PILL_INSET,
        w,
        h: PILL_H,
    })
}

/// B 档「切换线路」按钮：pill 下 8px，96×36（TV 48×48）。
/// 返回 `None` 表示此段不显示按钮（但位置照样被 [`RESERVED_H`] 预留）。
pub fn switch_btn_rect(hole: &LogicalRect, device: Device, stage: Stage) -> Option<LogicalRect> {
    if stage != Stage::SwitchLine {
        return None;
    }
    let (w, h) = switch_btn_size(device);
    let pill = pill_rect(hole, stage)?;
    Some(LogicalRect {
        x: pill.x,
        y: pill.y + PILL_H + PILL_GAP,
        w,
        h,
    })
}

pub fn switch_btn_size(device: Device) -> (f64, f64) {
    match device {
        Device::Desktop => (SWITCH_BTN_W, SWITCH_BTN_H),
        Device::Tv => (SWITCH_BTN_TV, SWITCH_BTN_TV),
    }
}

/// A 档恢复层：320×200 锚窗口中心（与洞几何无关）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecoveryLayer {
    pub rect: LogicalRect,
    pub spinner: f64,
    pub text: &'static str,
    pub retry: LogicalRect,
    /// 衬底是否整窗不透明（A 档 = 是；B 档从没有这层）。
    pub opaque_backdrop: bool,
}

pub fn recovery_layer(window: &LogicalRect, device: Device, kind: FatalKind) -> RecoveryLayer {
    let rect = LogicalRect {
        x: window.x + (window.w - RECOVERY_W) / 2.0,
        y: window.y + (window.h - RECOVERY_H) / 2.0,
        w: RECOVERY_W,
        h: RECOVERY_H,
    };
    let (bw, bh) = match device {
        Device::Desktop => (RETRY_BTN_W, RETRY_BTN_H),
        Device::Tv => (RETRY_BTN_W_TV, RETRY_BTN_H_TV),
    };
    let retry = LogicalRect {
        x: rect.x + (rect.w - bw) / 2.0,
        y: rect.y + rect.h - RETRY_GAP - bh,
        w: bw,
        h: bh,
    };
    RecoveryLayer {
        rect,
        spinner: RECOVERY_SPINNER,
        text: kind.text(),
        retry,
        opaque_backdrop: true,
    }
}
