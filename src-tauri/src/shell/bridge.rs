//! S2-A：bridge 探测 + ready 握手 + A 主题单档令牌（§8.2 S2-A 行）。
//! 验收：`ready()` resolve；主题切换洞几何 0px。
//! 时序契约：前端 probe（报能力）→ host 发令牌 → 前端 ready → host resolve。
//! 乱序（未 probe 先 ready / 未发令牌先 ready）一律拒绝，避免「白屏假就绪」。
use crate::plugins::core_theme_a::{theme_a_contribution, THEME_A_TOKENS};
use serde::Serialize;

/// 前端探测上报的能力集（§4 宿主桥接契约 v1）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrontendCaps {
    /// WebView 支持透明合成（洞渲染前置条件）。
    pub transparent_compositing: bool,
    /// 支持 `--wid`/子窗口洞（Linux GTK 首片恒 true）。
    pub native_hole: bool,
    /// devicePixelRatio（逻辑→物理换算源）。
    pub dpi_scale_x1000: u32,
}

/// 握手状态机：Booting →（probe）→ Probed →（令牌下发）→ Tokenized →（ready）→ Ready。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeState {
    Booting,
    Probed,
    Tokenized,
    Ready,
}

#[derive(Debug, thiserror::Error)]
pub enum BridgeError {
    #[error("E_BRIDGE_ORDER: {0}")]
    Order(&'static str),
    #[error("E_BRIDGE_CAPS: {0}")]
    Caps(&'static str),
}

pub struct Bridge {
    state: BridgeState,
    caps: Option<FrontendCaps>,
}

/// ready 回执：前端可安全渲染的第一帧凭据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReadyReceipt {
    /// 已下发的核心令牌数（A 主题 = 32）。
    pub tokens_applied: usize,
    /// 洞契约版本（S2-B 的 FrameSync 协议号）。
    pub hole_contract: u32,
}

impl Bridge {
    pub fn new() -> Self {
        Self {
            state: BridgeState::Booting,
            caps: None,
        }
    }

    pub fn state(&self) -> &BridgeState {
        &self.state
    }

    /// 前端探测：能力不满足即拒绝（洞渲染无法降级）。
    pub fn probe(&mut self, caps: FrontendCaps) -> Result<(), BridgeError> {
        if self.state != BridgeState::Booting {
            return Err(BridgeError::Order("probe must run once from Booting"));
        }
        if !caps.transparent_compositing || !caps.native_hole {
            return Err(BridgeError::Caps(
                "hole rendering requires transparent compositing + native hole",
            ));
        }
        if caps.dpi_scale_x1000 == 0 {
            return Err(BridgeError::Caps("dpi scale must be > 0"));
        }
        self.caps = Some(caps);
        self.state = BridgeState::Probed;
        Ok(())
    }

    /// 下发 A 主题单档全量令牌（S2-A 只做 A 档，B/C 与双密度延 S11）。
    pub fn activate_theme_a(&mut self) -> Result<usize, BridgeError> {
        if self.state != BridgeState::Probed {
            return Err(BridgeError::Order("tokens require Probed state"));
        }
        self.state = BridgeState::Tokenized;
        Ok(THEME_A_TOKENS.len())
    }

    /// 前端就绪：仅在「probe → 令牌」齐全后 resolve（验收句）。
    pub fn ready(&mut self) -> Result<ReadyReceipt, BridgeError> {
        if self.state != BridgeState::Tokenized {
            return Err(BridgeError::Order("ready requires probe + theme tokens"));
        }
        self.state = BridgeState::Ready;
        Ok(ReadyReceipt {
            tokens_applied: THEME_A_TOKENS.len(),
            hole_contract: 1,
        })
    }

    pub fn caps(&self) -> Option<&FrontendCaps> {
        self.caps.as_ref()
    }
}

impl Default for Bridge {
    fn default() -> Self {
        Self::new()
    }
}

/// 主题切换几何不变量：换主题只改变量，洞矩形逐字段相等（0px）。
/// 返回 Some(false) 表示出现重排（黑屏风险），门禁必须为 None。
pub fn theme_switch_hole_delta(
    before: &crate::shell::hole::LogicalRect,
    after: &crate::shell::hole::LogicalRect,
) -> Option<bool> {
    if before == after {
        None
    } else {
        Some(false)
    }
}

/// 令牌 → CSS 变量注入清单（serde 序列化给 WebView）。
pub fn token_sheet() -> Vec<(String, String)> {
    theme_a_contribution().tokens.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps() -> FrontendCaps {
        FrontendCaps {
            transparent_compositing: true,
            native_hole: true,
            dpi_scale_x1000: 1000,
        }
    }

    #[test]
    fn ready_resolves_only_after_probe_and_tokens() {
        let mut b = Bridge::new();
        assert!(b.ready().is_err(), "ready before probe must fail");
        b.probe(caps()).unwrap();
        assert!(b.ready().is_err(), "ready before tokens must fail");
        let n = b.activate_theme_a().unwrap();
        assert_eq!(n, 32);
        let receipt = b.ready().unwrap();
        assert_eq!(receipt.tokens_applied, 32);
        assert_eq!(b.state(), &BridgeState::Ready);
    }

    #[test]
    fn caps_gate_rejects_no_hole() {
        let mut b = Bridge::new();
        let bad = FrontendCaps {
            transparent_compositing: false,
            ..caps()
        };
        assert!(matches!(b.probe(bad), Err(BridgeError::Caps(_))));
    }

    #[test]
    fn token_sheet_complete() {
        let sheet = token_sheet();
        assert_eq!(sheet.len(), 32);
        assert!(sheet.iter().any(|(k, _)| k == "--bg-base"));
    }

    #[test]
    fn theme_switch_hole_geometry_zero() {
        use crate::shell::hole::LogicalRect;
        let hole = LogicalRect {
            x: 0.0,
            y: 0.0,
            w: 1280.0,
            h: 720.0,
        };
        assert_eq!(theme_switch_hole_delta(&hole, &hole), None);
    }
}
