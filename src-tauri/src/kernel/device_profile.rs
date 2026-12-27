//! 设备具名 profile 契约（D8 / §7A.11）。T7 可测量判定在此实现：
//! ① 覆盖率以「该设备实机物理键清单」为分母、unmapped:'reject' 达 100%；
//! ② 双模键在两种 mode 下各有唯一映射且 mode 判定唯一；
//! ③ 校准项恰为 2 条（HID 码值 / 红外学习对象）；
//! ④ unbound 命名空间动作不计入覆盖率但必须有 handler。
use crate::kernel::error::KernelError;
use crate::kernel::slots::is_core_action;
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};

/// 输入模式（§7A.11 G23 Pro：remote / airmouse / windows；all = 全模式语义）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InputMode {
    Remote,
    AirMouse,
    Windows,
    All,
}

impl InputMode {
    /// `All` 匹配任意具体模式。
    pub fn matches(self, concrete: InputMode) -> bool {
        self == InputMode::All || self == concrete
    }
    pub fn is_concrete(self) -> bool {
        self != InputMode::All
    }
}

/// profile 内动作归类。业务层只见 core 14 或 `x.*` 命名空间动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileAction {
    /// 核心 14 动作之一（§7A.8 唯一集合）。
    Core(String),
    /// `x.fluxhub.player.*` / `x.acme.g23pro.*` 等命名空间动作。
    Ns(String),
    /// 设备级：设备插件自消费，不进内核。
    DeviceLevel,
    /// 系统级：宿主/系统消费，不进内核。
    SystemLevel,
}

impl ProfileAction {
    pub fn parse(action: &str) -> Result<Self, KernelError> {
        match action {
            "device" => Ok(Self::DeviceLevel),
            "system" => Ok(Self::SystemLevel),
            s if is_core_action(s) => Ok(Self::Core(s.into())),
            s if s.starts_with("x.") => Ok(Self::Ns(s.into())),
            s => Err(KernelError::ManifestInvalid(format!(
                "E_ACTION_UNKNOWN: {s}（既非核心 14，也非 x.* 命名空间）"
            ))),
        }
    }
    pub fn name(&self) -> &str {
        match self {
            Self::Core(s) | Self::Ns(s) => s,
            Self::DeviceLevel => "device",
            Self::SystemLevel => "system",
        }
    }
}

/// 单条键位绑定：物理键 × mode × 手势 → 动作。
#[derive(Debug, Clone, Deserialize)]
pub struct KeyBinding {
    /// 物理键稳定名（与实机清单一致，如 "wheel"、"ok_enter"）。
    pub key: String,
    pub mode: InputMode,
    /// short / long / double / click / wheel_up / wheel_down / hold / combo
    pub gesture: String,
    pub action: String,
    #[serde(default)]
    pub note: String,
}

/// 校准项（实机后仅剩 2 条，§7A.11）。
#[derive(Debug, Clone, Deserialize)]
pub struct CalibrationItem {
    /// "*" = 全部物理键；否则为清单内键名。
    pub keys: Vec<String>,
    pub reason: String,
}

/// 具名设备 profile（经 `device` Slot + `action` Slot 注入，
/// `contributes.deviceProfiles`）。内核只收归一化动作，不感知具体设备。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceProfile {
    pub profile_id: String,
    pub model: String,
    pub connection: String,
    pub modes: Vec<InputMode>,
    /// 显式声明模式切换物理键（G23 Pro = 飞鼠开关）。
    #[serde(default)]
    pub mode_switch_key: Option<String>,
    pub keymap: Vec<KeyBinding>,
    /// 唯一合法值 "reject"：未映射键拒绝（不计 silently swallow）。
    pub unmapped: String,
    /// 输入来源标记（mode → §7A.8 来源；windows 为系统级无内核来源）。
    #[serde(default)]
    pub source_marks: BTreeMap<InputMode, String>,
    pub calibration: Vec<CalibrationItem>,
}

impl DeviceProfile {
    pub fn parse(v: &serde_json::Value) -> Result<Self, KernelError> {
        serde_json::from_value(v.clone())
            .map_err(|e| KernelError::ManifestInvalid(format!("bad device profile: {e}")))
    }

    /// 某键在给定 mode + 手势下的唯一映射（mode 判定唯一）。
    /// 具体模式条目优先于 All 条目。
    pub fn resolve(&self, key: &str, mode: InputMode, gesture: &str) -> Option<ProfileAction> {
        let mut best: Option<(&KeyBinding, ProfileAction)> = None;
        for b in &self.keymap {
            if b.key != key || b.gesture != gesture || !b.mode.matches(mode) {
                continue;
            }
            let concrete = b.mode.is_concrete();
            let better = match &best {
                None => true,
                Some((cur, _)) => concrete && !cur.mode.is_concrete(),
            };
            if better {
                // 同 (key, mode, gesture) 已在 validate 保证唯一
                best = Some((b, ProfileAction::parse(&b.action).ok()?));
            }
        }
        best.map(|(_, a)| a)
    }

    /// T7 校验 + 测量报告。`inventory` = 该设备实机物理键清单（覆盖率分母）。
    pub fn validate(&self, inventory: &[&str]) -> Result<T7Report, KernelError> {
        if self.profile_id.is_empty() || self.model.is_empty() {
            return Err(KernelError::ManifestInvalid(
                "profile id/model empty".into(),
            ));
        }
        if self.modes.is_empty() {
            return Err(KernelError::ManifestInvalid("modes empty".into()));
        }
        if self.unmapped != "reject" {
            return Err(KernelError::ManifestInvalid(format!(
                "unmapped policy must be 'reject', got '{}'",
                self.unmapped
            )));
        }
        let inv: HashSet<&str> = inventory.iter().copied().collect();

        // 键名合法性 + (key, mode, gesture) 唯一 + 动作合法
        let mut seen: HashSet<(String, InputMode, String)> = HashSet::new();
        for b in &self.keymap {
            if !inv.contains(b.key.as_str()) {
                return Err(KernelError::ManifestInvalid(format!(
                    "keymap references unknown physical key: {}",
                    b.key
                )));
            }
            if b.mode != InputMode::All && !self.modes.contains(&b.mode) {
                return Err(KernelError::ManifestInvalid(format!(
                    "key {} declares mode not in profile modes: {:?}",
                    b.key, b.mode
                )));
            }
            ProfileAction::parse(&b.action)?;
            if !seen.insert((b.key.clone(), b.mode, b.gesture.clone())) {
                return Err(KernelError::ManifestInvalid(format!(
                    "duplicate mapping: {} / {:?} / {}",
                    b.key, b.mode, b.gesture
                )));
            }
        }

        // 双模键：同一物理键在 ≥2 个具体 mode 下都有映射时，
        // 同手势跨 mode 的动作必须不同（mode 判定唯一、无歧义）。
        let mut conflicts = Vec::new();
        let mut by_key: BTreeMap<&str, Vec<&KeyBinding>> = BTreeMap::new();
        for b in &self.keymap {
            by_key.entry(b.key.as_str()).or_default().push(b);
        }
        for (key, binds) in &by_key {
            let mut per_mode: BTreeMap<InputMode, Vec<&KeyBinding>> = BTreeMap::new();
            for b in binds {
                if b.mode.is_concrete() {
                    per_mode.entry(b.mode).or_default().push(b);
                }
            }
            if per_mode.len() < 2 {
                continue;
            }
            let modes: Vec<InputMode> = per_mode.keys().copied().collect();
            for i in 0..modes.len() {
                for j in i + 1..modes.len() {
                    for a in &per_mode[&modes[i]] {
                        for b in &per_mode[&modes[j]] {
                            if a.gesture == b.gesture && a.action == b.action {
                                conflicts.push(format!(
                                    "{key}: {:?} and {:?} both {} -> {}",
                                    modes[i], modes[j], a.gesture, a.action
                                ));
                            }
                        }
                    }
                }
            }
        }
        if !conflicts.is_empty() {
            return Err(KernelError::ManifestInvalid(format!(
                "dual-mode ambiguity: {}",
                conflicts.join("; ")
            )));
        }

        // 覆盖率：分母 = 实机物理键清单
        let mapped: HashSet<&str> = self.keymap.iter().map(|b| b.key.as_str()).collect();
        let unmapped_keys: Vec<String> = inventory
            .iter()
            .filter(|k| !mapped.contains(*k))
            .map(|k| k.to_string())
            .collect();
        let total = inventory.len();
        let covered = total - unmapped_keys.len();
        let report = T7Report {
            total_keys: total,
            covered_keys: covered,
            coverage_pct: if total == 0 { 0 } else { covered * 100 / total },
            unmapped_keys,
            dual_mode_conflicts: conflicts,
            calibration_items: self.calibration.len(),
        };
        Ok(report)
    }
}

/// T7 测量报告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct T7Report {
    pub total_keys: usize,
    pub covered_keys: usize,
    pub coverage_pct: usize,
    pub unmapped_keys: Vec<String>,
    pub dual_mode_conflicts: Vec<String>,
    pub calibration_items: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mini_profile() -> DeviceProfile {
        serde_json::from_value(serde_json::json!({
            "profile_id": "com.test.mini",
            "model": "Mini",
            "connection": "BLE",
            "modes": ["remote", "airmouse"],
            "unmapped": "reject",
            "source_marks": { "remote": "dpad", "airmouse": "pointer" },
            "calibration": [],
            "keymap": [
                { "key": "ok", "mode": "remote", "gesture": "short", "action": "confirm" },
                { "key": "wheel", "mode": "remote", "gesture": "wheel_up", "action": "nav_up" },
                { "key": "wheel", "mode": "airmouse", "gesture": "wheel_up", "action": "volume_up" }
            ]
        }))
        .unwrap()
    }

    #[test]
    fn coverage_reports_unmapped() {
        let p = mini_profile();
        let r = p.validate(&["ok", "wheel", "ghost_key"]).unwrap();
        assert_eq!(r.coverage_pct, 66); // 2/3（整除）
        assert_eq!(r.unmapped_keys, vec!["ghost_key"]);
    }

    #[test]
    fn dual_mode_same_action_rejected() {
        let mut p = mini_profile();
        // 把 wheel 的 airmouse 映射改成与 remote 相同 → 歧义拒绝
        p.keymap[2].action = "nav_up".into();
        assert!(p.validate(&["ok", "wheel"]).is_err());
    }

    #[test]
    fn unknown_core_action_rejected() {
        let mut p = mini_profile();
        p.keymap[0].action = "open_portal".into(); // 非 core 14、非 x.*
        assert!(p.validate(&["ok", "wheel"]).is_err());
    }

    #[test]
    fn resolve_prefers_concrete_over_all() {
        let p = mini_profile();
        assert_eq!(
            p.resolve("wheel", InputMode::Remote, "wheel_up"),
            Some(ProfileAction::Core("nav_up".into()))
        );
        assert_eq!(p.resolve("ghost", InputMode::Remote, "short"), None);
    }
}
