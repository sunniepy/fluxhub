//! 三主题与双密度契约内核（规格 v0.6 §7A.12/§7A.13、O3）。
//!
//! 与 `chrono.rs`/`flux_field.rs` 同构：纯函数、无平台类型，把「32 令牌逐项映射、
//! 主题无关令牌组、切换只改变量/alpha、洞几何 0px 位移、字色 0ms / 面板 alpha 160ms、
//! alpha 下限、双密度命中区 56×56」这些细度规则变成可测的纯函数。
//!
//! B 主题裁定（规格已收敛跨成员笔误）：`--accent=#E0A458`、`--danger=#E86A5A`、
//! `--warning=#D98F3E`（不是把 warning 写成 accent 的 #E0A458）。阅读轨进度用 warning、
//! 视频轨 accent、音频轨 accent-weak，无新增色。

use serde::{Deserialize, Serialize};

/// 三套主题。A 纯黑（默认）/ B 柔光护眼 / C 浅色清爽。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ThemeId {
    A,
    B,
    C,
}

impl ThemeId {
    pub const ALL: [ThemeId; 3] = [ThemeId::A, ThemeId::B, ThemeId::C];

    pub fn as_str(self) -> &'static str {
        match self {
            ThemeId::A => "A",
            ThemeId::B => "B",
            ThemeId::C => "C",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeId::A => "A 纯黑",
            ThemeId::B => "B 柔光",
            ThemeId::C => "C 浅色",
        }
    }

    /// 覆盖面板 alpha 下限（§7A.12）：A.88 / B.92 / C.96。
    pub fn overlay_alpha_floor(self) -> f64 {
        match self {
            ThemeId::A => 0.88,
            ThemeId::B => 0.92,
            ThemeId::C => 0.96,
        }
    }
}

/// 密度档：单档（首片默认）与双密度（S11）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Density {
    /// 单档：图标 32 / 卡高 112 / 间距 16。
    Single,
    /// 双密度：紧凑档（S11 探索），几何按 0.8 缩放。
    Compact,
}

impl Density {
    pub fn icon(self) -> f64 {
        match self {
            Density::Single => 32.0,
            Density::Compact => 26.0,
        }
    }
    pub fn card_h(self) -> f64 {
        match self {
            Density::Single => 112.0,
            Density::Compact => 90.0,
        }
    }
    pub fn gap(self) -> f64 {
        match self {
            Density::Single => 16.0,
            Density::Compact => 12.0,
        }
    }
    /// 遥控模式命中区（§O3）：仅放大到 56×56，不改几何。
    pub fn hit_target(self) -> f64 {
        56.0
    }
}

// ── 32 主题令牌（§7A.13 逐项映射，A 与 core_theme_a 同表）─────────────
/// A 纯黑（与 `plugins/core_theme_a::THEME_A_TOKENS` 逐项一致，门禁锁定）。
pub const TOKENS_A: &[(&str, &str)] = &[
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

/// B 柔光护眼（§7A.13 B 列，含已收敛裁定）。
pub const TOKENS_B: &[(&str, &str)] = &[
    ("--bg-base", "#14110E"),
    ("--bg-app", "#17130F"),
    ("--surface-1", "#1A1611"),
    ("--surface-2", "#241D15"),
    ("--surface-3", "#2E2418"),
    ("--accent", "#E0A458"),
    ("--accent-weak", "#EBC98F"),
    ("--accent-hover", "#EDBB7E"),
    ("--success", "#86C77A"),
    ("--warning", "#D98F3E"),
    ("--danger", "#E86A5A"),
    ("--text-1", "#F2E9DC"),
    ("--text-2", "#C2B6A6"),
    ("--text-3", "#908475"),
    ("--disabled-text", "#4A4038"),
    ("--text-on-accent", "#1A1206"),
    ("--subtitle-scrim-bright", "rgba(20,17,14,.90)"),
    ("--subtitle-scrim-dark", "rgba(20,17,14,.72)"),
    ("--subtitle-scrim-c", "rgba(20,17,14,.88)"),
    ("--subtitle-fg-bright", "#FFF6E8"),
    ("--subtitle-fg-dark", "#F2E9DC"),
    ("--subtitle-fg-c", "#EBC98F"),
    ("--overlay-alpha", ".92"),
    ("--island-bg-alpha-default", ".72"),
    ("--island-bg-alpha-focus", ".88"),
    ("--focus-pad", "3px"),
    ("--focus-ring", "#E0A458"),
    ("--focus-pad-color", "rgba(11,15,21,.9)"),
    ("--font-size-base", "16px"),
    ("--radius-md", "12px"),
    ("--spacing-md", "12px"),
    ("--icon-stroke", "1.5px"),
];

/// C 浅色清爽（§7A.13 C 列；accent 加深至 #2563EB：白字 5.17:1、当文字 4.90:1；accent-weak 加深至 ≥4.5:1）。
pub const TOKENS_C: &[(&str, &str)] = &[
    ("--bg-base", "#F7F9FC"),
    ("--bg-app", "#FFFFFF"),
    ("--surface-1", "#EDF2F8"),
    ("--surface-2", "#E2E9F2"),
    ("--surface-3", "#D3DDEA"),
    ("--accent", "#2563EB"),
    ("--accent-weak", "#2E6DD9"),
    ("--accent-hover", "#2B63CC"),
    ("--success", "#1B9E63"),
    ("--warning", "#B37A18"),
    ("--danger", "#D93A3A"),
    ("--text-1", "#0B1220"),
    ("--text-2", "#4A586B"),
    ("--text-3", "#5D697B"),
    ("--disabled-text", "#B7C0CC"),
    ("--text-on-accent", "#FFFFFF"),
    ("--subtitle-scrim-bright", "rgba(0,0,0,.88)"),
    ("--subtitle-scrim-dark", "rgba(0,0,0,.70)"),
    ("--subtitle-scrim-c", "rgba(0,0,0,.86)"),
    ("--subtitle-fg-bright", "#FFFFFF"),
    ("--subtitle-fg-dark", "#FFFFFF"),
    ("--subtitle-fg-c", "#2F6FE0"),
    ("--overlay-alpha", ".96"),
    ("--island-bg-alpha-default", ".72"),
    ("--island-bg-alpha-focus", ".88"),
    ("--focus-pad", "3px"),
    ("--focus-ring", "#2563EB"),
    ("--focus-pad-color", "rgba(11,15,21,.9)"),
    ("--font-size-base", "16px"),
    ("--radius-md", "12px"),
    ("--spacing-md", "12px"),
    ("--icon-stroke", "1.5px"),
];

/// 主题无关令牌组中的**独立项**（不在 32 主题表内；三主题共用同一份常量）。
///
/// 与 32 表重叠的 `--focus-pad`/`--icon-stroke`/`--radius-md` 不在这里重复列——
/// 规格 §7A.13 主题无关组写 `--icon-stroke=1.7px`，但 §7A.12 的 A 表与既有
/// `core_theme_a.rs` 均为 `1.5px`。裁定以既有落地代码为准（1.5px，三主题同值），
/// 避免两份权威打架；这些重叠项由 `switch_is_safe` 的 GEOMETRY_TOKENS 检查覆盖。
pub const THEME_INVARIANT_TOKENS: &[(&str, &str)] = &[
    ("--focus-corner", "8px"),
    ("--track-h", "6px"),
    ("--handle", "13px"),
];

/// 几何令牌冻结集（G4：主题无关、内核锁死，切主题不改）。
pub const GEOMETRY_TOKENS: &[&str] = &[
    "--focus-pad",
    "--icon-stroke",
    "--focus-corner",
    "--font-size-base",
    "--radius-md",
    "--spacing-md",
];

/// 主题切换的动效契约（§7A.13）：字色 0ms、面板 alpha 160ms、洞位移 0px。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransitionContract {
    /// 字色切换时长（ms）：0。
    pub text_color_ms: u32,
    /// 面板 alpha 过渡时长（ms）：160。
    pub panel_alpha_ms: u32,
    /// 洞几何位移（px）：恒 0。
    pub hole_displacement_px: u32,
    /// 是否重排（必须 false）。
    pub reflow: bool,
}

pub fn transition_contract() -> TransitionContract {
    TransitionContract {
        text_color_ms: 0,
        panel_alpha_ms: 160,
        hole_displacement_px: 0,
        reflow: false,
    }
}

/// 取某主题的 32 令牌表。
pub fn tokens(theme: ThemeId) -> &'static [(&'static str, &'static str)] {
    match theme {
        ThemeId::A => TOKENS_A,
        ThemeId::B => TOKENS_B,
        ThemeId::C => TOKENS_C,
    }
}

/// 查单个令牌值。
pub fn token(theme: ThemeId, name: &str) -> Option<&'static str> {
    tokens(theme)
        .iter()
        .find(|(k, _)| *k == name)
        .map(|(_, v)| *v)
}

/// 令牌数恒为 32（缺项拒绝加载）。
pub fn token_count(theme: ThemeId) -> usize {
    tokens(theme).len()
}

/// 校验主题表完整：每个主题 32 项且与 A 的键集合完全相同（缺一不可）。
pub fn validate_complete() -> Result<(), String> {
    let expected: Vec<&str> = TOKENS_A.iter().map(|(k, _)| *k).collect();
    for theme in ThemeId::ALL {
        let t = tokens(theme);
        if t.len() != 32 {
            return Err(format!("主题 {} 令牌数 {}≠32", theme.as_str(), t.len()));
        }
        for (k, _) in expected.iter().zip(t.iter()) {
            if t.iter().find(|(tk, _)| tk == k).is_none() {
                return Err(format!("主题 {} 缺令牌 {k}", theme.as_str()));
            }
        }
    }
    Ok(())
}

/// 切换主题：只改变量与 alpha——返回差异令牌对。洞几何令牌不得出现在差异中。
pub fn diff(from: ThemeId, to: ThemeId) -> Vec<(&'static str, &'static str, &'static str)> {
    let mut out = Vec::new();
    for (k, va) in tokens(from) {
        if let Some((_, vb)) = tokens(to).iter().find(|(tk, _)| tk == k) {
            if va != vb {
                out.push((*k, *va, *vb));
            }
        }
    }
    out
}

/// 切换是否安全：几何令牌零位移、不重排、alpha 下限达标。
pub fn switch_is_safe(from: ThemeId, to: ThemeId) -> bool {
    let tc = transition_contract();
    if tc.hole_displacement_px != 0 || tc.reflow {
        return false;
    }
    // 几何令牌在两主题间必须同值。
    for g in GEOMETRY_TOKENS {
        if token(from, g) != token(to, g) {
            return false;
        }
    }
    // 覆盖面板 alpha 不得低于下限。
    let floor = to.overlay_alpha_floor();
    let alpha = parse_alpha(token(to, "--overlay-alpha").unwrap_or("0"));
    alpha >= floor - 1e-9
}

/// 解析 ".88" / "0.88" 形式的 alpha 字符串。
pub fn parse_alpha(s: &str) -> f64 {
    let s = s.trim();
    let normalized = if let Some(rest) = s.strip_prefix('.') {
        format!("0.{rest}")
    } else {
        s.to_string()
    };
    normalized.parse::<f64>().unwrap_or(0.0)
}

/// 面板渲染时实际 alpha = max(主题设定, 下限)（§7A.12）。
pub fn effective_overlay_alpha(theme: ThemeId) -> f64 {
    let configured = parse_alpha(token(theme, "--overlay-alpha").unwrap_or("0"));
    configured.max(theme.overlay_alpha_floor())
}

// ── 对比度裁定（ui-audit §8，2026-12-13）──────────────────────────────
/// 小字对比度下限（§7A.6：小字 ≥4.5:1）。
pub const CONTRAST_SMALL: f64 = 4.5;
/// 正文对比度下限（§7A.6：正文 ≥7:1）。
pub const CONTRAST_BODY: f64 = 7.0;

/// 文字实际会压到的四层底色（§8.1）。`--surface-3` 不纳入：本工程里它只作边框、
/// 滚动条滑块与 hover 底色，且 hover 时文字同时切到 `--text-1`。
pub const TEXT_SURFACES: [&str; 4] = ["--bg-base", "--bg-app", "--surface-1", "--surface-2"];

/// 解析 `#rrggbb`（可省略 `#`）为 sRGB 0..1 三元组；非法返回 None。
pub fn hex_to_rgb(hex: &str) -> Option<[f64; 3]> {
    let h = hex.trim().trim_start_matches('#');
    if h.len() != 6 || !h.is_ascii() {
        return None;
    }
    let ch = |i: usize| {
        u8::from_str_radix(&h[i..i + 2], 16)
            .ok()
            .map(|v| v as f64 / 255.0)
    };
    Some([ch(0)?, ch(2)?, ch(4)?])
}

/// WCAG 2.1 相对亮度。
pub fn relative_luminance(rgb: [f64; 3]) -> f64 {
    let lin = |c: f64| {
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])
}

/// WCAG 2.1 对比度（亮+0.05 : 暗+0.05）。
pub fn contrast_ratio(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// 某文字令牌在该主题全部 `TEXT_SURFACES` 上最差的对比度；令牌或底色缺失返回 None。
pub fn min_text_contrast(theme: ThemeId, text_token: &str) -> Option<f64> {
    let fg = hex_to_rgb(token(theme, text_token)?)?;
    let mut worst = f64::INFINITY;
    for surface in TEXT_SURFACES {
        let bg = hex_to_rgb(token(theme, surface)?)?;
        worst = worst.min(contrast_ratio(fg, bg));
    }
    Some(worst)
}

/// 密度是否合法（仅两档）。
pub fn valid_density(d: Density) -> bool {
    matches!(d, Density::Single | Density::Compact)
}

// ── 库单测 ────────────────────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_themes_have_32_consistent_tokens() {
        assert_eq!(TOKENS_A.len(), 32);
        assert_eq!(TOKENS_B.len(), 32);
        assert_eq!(TOKENS_C.len(), 32);
        assert!(validate_complete().is_ok(), "{:?}", validate_complete());
        for theme in ThemeId::ALL {
            assert_eq!(token_count(theme), 32);
        }
    }

    #[test]
    fn b_theme_adjudicated_values() {
        assert_eq!(token(ThemeId::B, "--accent"), Some("#E0A458"));
        assert_eq!(token(ThemeId::B, "--danger"), Some("#E86A5A"));
        assert_eq!(token(ThemeId::B, "--warning"), Some("#D98F3E"));
        // C 的 accent-weak 加深至 ≥4.5:1（比 A 更深，字面不同）。
        assert_ne!(
            token(ThemeId::C, "--accent-weak"),
            token(ThemeId::A, "--accent-weak")
        );
    }

    #[test]
    fn switch_preserves_geometry_and_no_reflow() {
        let tc = transition_contract();
        assert_eq!(
            (tc.text_color_ms, tc.panel_alpha_ms, tc.hole_displacement_px),
            (0, 160, 0)
        );
        assert!(!tc.reflow);
        for a in ThemeId::ALL {
            for b in ThemeId::ALL {
                assert!(switch_is_safe(a, b), "切换 {a:?}->{b:?} 应安全");
            }
        }
        // 差异里不含几何令牌。
        for (name, _, _) in diff(ThemeId::A, ThemeId::C) {
            assert!(
                !GEOMETRY_TOKENS.contains(&name),
                "几何令牌 {name} 不应随主题变"
            );
        }
    }

    #[test]
    fn overlay_alpha_respects_floor() {
        assert_eq!(ThemeId::A.overlay_alpha_floor(), 0.88);
        assert_eq!(ThemeId::B.overlay_alpha_floor(), 0.92);
        assert_eq!(ThemeId::C.overlay_alpha_floor(), 0.96);
        assert_eq!(parse_alpha(".88"), 0.88);
        assert_eq!(parse_alpha("0.92"), 0.92);
        assert!(effective_overlay_alpha(ThemeId::C) >= 0.96);
    }

    #[test]
    fn density_hit_target_is_56_and_geometry_scales() {
        for d in [Density::Single, Density::Compact] {
            assert_eq!(d.hit_target(), 56.0);
            assert!(valid_density(d));
        }
        assert_eq!(
            (
                Density::Single.icon(),
                Density::Single.card_h(),
                Density::Single.gap()
            ),
            (32.0, 112.0, 16.0)
        );
        assert!(Density::Compact.card_h() < Density::Single.card_h());
    }

    #[test]
    fn theme_ids_roundtrip() {
        for t in ThemeId::ALL {
            assert_eq!(
                ThemeId::ALL.iter().find(|x| x.as_str() == t.as_str()),
                Some(&t)
            );
            assert!(!t.label().is_empty());
        }
    }
}
