//! com.fluxhub.core.theme-a —— theme 缝（S2-A，§8.2 #5）。
//! A 主题单档：§7A.13 全量核心令牌整包激活；禁插件单独覆写（G1/G4）。
use crate::kernel::error::KernelError;
use crate::kernel::manifest::{Manifest, ThemeContribution};
use crate::kernel::registry::{Host, Plugin};
use std::any::Any;
use std::collections::BTreeMap;

pub const MANIFEST_JSON: &str = r#"{
  "id": "com.fluxhub.core.theme-a",
  "name": "A 纯黑主题",
  "version": "0.6.0",
  "category": "ui_extension",
  "lifecycle": { "on_load": "init", "on_suspend": "suspend", "on_unload": "dispose" },
  "runtime": "builtin",
  "trust_level": "official",
  "permissions": [],
  "contributes": {
    "seams": ["theme"],
    "slots": ["theme"],
    "actions": []
  }
}"#;

/// §7A.13 A 纯黑列（32 项，subtitle-fg 含 bright/dark 两值并计）。
pub const THEME_A_TOKENS: &[(&str, &str)] = &[
    ("--bg-base", "#0B0F15"),
    ("--bg-app", "#0F141C"),
    ("--surface-1", "#131923"),
    ("--surface-2", "#1E2734"),
    ("--surface-3", "#27334A"),
    ("--accent", "#4285F4"),
    ("--accent-weak", "#8FB6FF"),
    ("--accent-hover", "#699EF6"),
    ("--success", "#5CE09A"),
    ("--warning", "#E0B45C"),
    ("--danger", "#FF5C5C"),
    ("--text-1", "#E8EDF4"),
    ("--text-2", "#A5B0BE"),
    ("--text-3", "#848F9D"),
    ("--disabled-text", "#3C4654"),
    ("--text-on-accent", "#0B0F15"),
    ("--subtitle-scrim-bright", "rgba(0,0,0,.88)"),
    ("--subtitle-scrim-dark", "rgba(0,0,0,.64)"),
    ("--subtitle-scrim-c", "rgba(0,0,0,.86)"),
    ("--subtitle-fg-bright", "#FFFFFF"),
    ("--subtitle-fg-dark", "#E8EDF4"),
    ("--subtitle-fg-c", "#8FB6FF"),
    ("--overlay-alpha", ".88"),
    ("--island-bg-alpha-default", ".72"),
    ("--island-bg-alpha-focus", ".88"),
    ("--focus-pad", "3px"),
    ("--focus-ring", "#4285F4"),
    ("--focus-pad-color", "rgba(11,15,21,.9)"),
    ("--font-size-base", "16px"),
    ("--radius-md", "12px"),
    ("--spacing-md", "12px"),
    ("--icon-stroke", "1.5px"),
];

/// 主题 A 预设贡献（内核冻结 32 令牌，整包激活）。
pub fn theme_a_contribution() -> ThemeContribution {
    let mut tokens = BTreeMap::new();
    for (k, v) in THEME_A_TOKENS {
        tokens.insert((*k).to_string(), (*v).to_string());
    }
    ThemeContribution {
        theme_id: "A".into(),
        tokens,
    }
}

/// 几何令牌冻结集（G4：主题无关、内核锁死；不在 32 主题令牌之列）。
pub const GEOMETRY_TOKENS: &[&str] = &[
    "--focus-pad",
    "--icon-stroke",
    "--focus-corner",
    "--font-size-base",
    "--radius-md",
    "--spacing-md",
];

pub fn is_core_token(name: &str) -> bool {
    THEME_A_TOKENS.iter().any(|(k, _)| *k == name)
}

pub fn is_geometry_token(name: &str) -> bool {
    GEOMETRY_TOKENS.contains(&name)
}

pub struct CoreThemeA {
    manifest: Manifest,
}

impl CoreThemeA {
    pub fn new() -> Self {
        Self {
            manifest: serde_json::from_str(MANIFEST_JSON).expect("core.theme-a manifest"),
        }
    }
}

impl Default for CoreThemeA {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for CoreThemeA {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        host.events.emit(
            "com.fluxhub.core.theme-a",
            "theme:activate",
            serde_json::json!({ "theme": "A" }),
        );
        Ok(())
    }

    fn on_disable(&mut self, _host: &mut Host) -> Result<(), KernelError> {
        Ok(())
    }

    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}
