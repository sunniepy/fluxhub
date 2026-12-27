//! 硬解能力与实况判定：把「请求了什么」「实际用了什么」「为什么没用上」分开。
//!
//! 为什么单独成模块：无硬解设备的机器上永远测不到「硬解成功」，但
//! **「没测到硬解」和「硬解链路坏了」是两件事**。这里只回答三个可独立证伪的问题：
//!
//! 1. 设备节点在不在（[`HwDecProbe`]，只报查到的事实，不猜）；
//! 2. `hwdec-current` 到底是软解还是硬解（[`classify_current`]，判据唯一来源）；
//! 3. 强制请求失败时有没有如实降级（契约，假引擎/真窗口都能覆盖）。
//!
//! 判据为什么必须只看 `hwdec-current`：`auto-safe` / `auto` / `yes` 这些是
//! **请求值**，不是已生效的后端。把它们当成「硬解已启用」，就会在无 GPU 的机器上
//! 谎报硬解——这比测不到硬解更糟。
use serde::Serialize;
use std::path::Path;

/// `hwdec-current` 的语义分类。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum HwDecState {
    /// 真硬解，值即后端名（`vaapi` / `vdpau` / `nvdec` / `vaapi-copy` ...）。
    Hardware(String),
    /// 软解。mpv 无可用设备时把它报成 `no`。
    Software,
    /// mpv 还没给出实况（未加载文件或属性不可读）。
    Unknown,
}

impl HwDecState {
    pub fn is_hardware(&self) -> bool {
        matches!(self, Self::Hardware(_))
    }

    /// 后端名；软解/未知为 `None`。
    pub fn backend(&self) -> Option<&str> {
        match self {
            Self::Hardware(b) => Some(b.as_str()),
            _ => None,
        }
    }

    /// 可直接进状态栏/诊断的短标签。
    pub fn label(&self) -> String {
        match self {
            Self::Hardware(b) => format!("硬解 {b}"),
            Self::Software => "软解".into(),
            Self::Unknown => "未知".into(),
        }
    }
}

/// 这些值即使出现在 `hwdec-current` 里，也只有「请求/探测」语义，**不是**已生效后端。
///
/// `*-copy` 不在此列：`vaapi-copy` 仍是硬件解码，只是把帧拷回内存，算真硬解。
const NON_BACKEND_VALUES: &[&str] = &[
    "no",
    "yes",
    "auto",
    "auto-safe",
    "auto-copy",
    "auto-safe-copy",
];

/// `hwdec-current` → 状态。全项目只有这一处定义「什么算硬解」。
pub fn classify_current(raw: &str) -> HwDecState {
    let v = raw.trim();
    if v.is_empty() {
        return HwDecState::Unknown;
    }
    let lower = v.to_ascii_lowercase();
    if NON_BACKEND_VALUES.contains(&lower.as_str()) {
        return HwDecState::Software;
    }
    HwDecState::Hardware(v.to_string())
}

/// 请求值是否是「指定具体后端」（而非 `auto*` / `no`）。
///
/// 用于区分两种失败语义：`auto-safe` 失败是正常降级，`vaapi` 失败说明
/// 用户/配置明确期待硬解却没拿到，需要更醒目的诊断。
pub fn request_is_forced(request: &str) -> bool {
    let v = request.trim().to_ascii_lowercase();
    !v.is_empty() && !matches!(v.as_str(), "no" | "yes" | "auto" | "auto-safe")
}

/// 默认探测的设备节点。
///
/// - `/dev/dri/renderD128`：VA-API / VDPAU 的主设备（Intel/AMD/Mesa）；
/// - `/dev/vcodec`、`/dev/vdec`：部分国产 SoC 的 VPU 节点（Kylin `vacore` 驱动）；
/// - `/dev/nvidiactl`：NVDEC。
pub const DEFAULT_HW_DEVICE_NODES: &[&str] = &[
    "/dev/dri/renderD128",
    "/dev/dri/card0",
    "/dev/vcodec",
    "/dev/vdec",
    "/dev/nvidiactl",
];

/// 一次设备探测的原始事实：查了哪些路径、哪一个存在。
///
/// 语义边界很重要：**节点存在不等于硬解可用**（驱动仍可能初始化失败），
/// 但**节点不存在就一定不可用**。所以这里只提供 `device_present()`，
/// 不提供 `available()` —— 后者只能由运行时 `hwdec-current` 回答。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HwDecProbe {
    pub checked: Vec<String>,
    pub present: Option<String>,
}

impl Default for HwDecProbe {
    fn default() -> Self {
        Self::run()
    }
}

impl HwDecProbe {
    /// 按 [`DEFAULT_HW_DEVICE_NODES`] 探测本机。
    pub fn run() -> Self {
        Self::with_candidates(DEFAULT_HW_DEVICE_NODES.iter().map(|s| s.to_string()))
    }

    /// 指定候选路径探测（门禁用它注入不存在的路径，避免依赖本机硬件）。
    pub fn with_candidates<I: IntoIterator<Item = String>>(candidates: I) -> Self {
        let mut checked = Vec::new();
        let mut present = None;
        for c in candidates {
            if present.is_none() && Path::new(&c).exists() {
                present = Some(c.clone());
            }
            checked.push(c);
        }
        Self { checked, present }
    }

    pub fn device_present(&self) -> bool {
        self.present.is_some()
    }

    /// 一句话诊断，直接进报告/日志。
    pub fn summary(&self) -> String {
        match &self.present {
            Some(p) => format!("设备节点存在：{p}（后端仍需运行时确认）"),
            None if self.checked.is_empty() => "未探测任何设备节点".to_string(),
            None => format!("无硬解设备节点（已查 {}）", self.checked.join(", ")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_means_software() {
        assert_eq!(classify_current("no"), HwDecState::Software);
        assert!(!classify_current("no").is_hardware());
    }

    #[test]
    fn request_values_never_count_as_hardware() {
        for v in [
            "auto-safe",
            "auto",
            "yes",
            "auto-copy",
            "AUTO-SAFE",
            " auto ",
        ] {
            assert_eq!(
                classify_current(v),
                HwDecState::Software,
                "{v} 是请求值，不是后端"
            );
        }
    }

    #[test]
    fn empty_is_unknown_not_hardware() {
        assert_eq!(classify_current(""), HwDecState::Unknown);
        assert_eq!(classify_current("   "), HwDecState::Unknown);
    }

    #[test]
    fn backend_names_are_hardware() {
        for v in ["vaapi", "vdpau", "nvdec", "vaapi-copy", "drm"] {
            let s = classify_current(v);
            assert!(s.is_hardware(), "{v} 应算硬解");
            assert_eq!(s.backend(), Some(v));
        }
    }

    #[test]
    fn forced_request_is_distinguished_from_auto() {
        assert!(request_is_forced("vaapi"));
        assert!(request_is_forced("nvdec"));
        assert!(!request_is_forced("auto-safe"));
        assert!(!request_is_forced("auto"));
        assert!(!request_is_forced("no"));
        assert!(!request_is_forced(""));
    }
}
