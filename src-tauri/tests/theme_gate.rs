//! 三主题与双密度集成门禁（规格 v0.6 §7A.12/§7A.13、O3 逐条验收）。
//!
//! - 三主题各 32 令牌、键集合一致（缺项拒绝加载）
//! - A 表与既有 core_theme_a 插件逐项一致（不重复定义漂移）
//! - B 主题收敛裁定：accent=#E0A458 / danger=#E86A5A / warning=#D98F3E
//! - 切换只改变量+alpha：几何令牌零位移、不重排、字色 0ms / alpha 160ms
//! - 覆盖面板 alpha 下限 A.88/B.92/C.96
//! - 双密度单档 32/112/16、命中区 56×56
//! - 前端同构：三主题令牌表与内核逐字对齐
use fluxhub::shell::theme::*;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read(rel: &str) -> String {
    let p = root().join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("读不到 {}: {e}", p.display()))
}

#[test]
fn three_themes_32_tokens_key_set_identical() {
    assert_eq!(ThemeId::ALL.len(), 3);
    assert!(validate_complete().is_ok());
    for t in ThemeId::ALL {
        assert_eq!(token_count(t), 32, "主题 {} 必须 32 项", t.as_str());
    }
    // 键集合逐项一致（A 为基准）。
    for (k, _) in TOKENS_A {
        for t in ThemeId::ALL {
            assert!(token(t, k).is_some(), "主题 {} 缺 {k}", t.as_str());
        }
    }
}

#[test]
fn theme_a_matches_existing_core_plugin() {
    // core_theme_a.rs 是 A 主题的既有权威表；内核表必须逐项一致，避免两份漂移。
    let src = read("src-tauri/src/plugins/core_theme_a.rs");
    for (k, v) in TOKENS_A {
        let needle = format!("(\"{k}\", \"{v}\")");
        assert!(
            src.contains(&needle),
            "core_theme_a.rs 与内核 A 表不一致：缺 {needle}"
        );
    }
}

#[test]
fn b_theme_adjudicated_colors() {
    assert_eq!(token(ThemeId::B, "--accent"), Some("#E0A458"));
    assert_eq!(token(ThemeId::B, "--danger"), Some("#E86A5A"));
    assert_eq!(token(ThemeId::B, "--warning"), Some("#D98F3E"));
    // warning 不是 accent 值（跨成员笔误已收敛）。
    assert_ne!(
        token(ThemeId::B, "--warning"),
        token(ThemeId::B, "--accent")
    );
    // C 的 accent-weak 加深至 ≥4.5:1，字面与 A 不同。
    assert_eq!(token(ThemeId::C, "--accent-weak"), Some("#2E6DD9"));
}

#[test]
fn c_theme_light_base_and_text_contrast() {
    assert_eq!(token(ThemeId::C, "--bg-base"), Some("#F7F9FC"));
    assert_eq!(token(ThemeId::C, "--bg-app"), Some("#FFFFFF"));
    assert_eq!(token(ThemeId::C, "--text-1"), Some("#0B1220"));
    // 浅底上 disabled-text 比 text-1 浅（对比度层级）。
    assert_ne!(
        token(ThemeId::C, "--disabled-text"),
        token(ThemeId::C, "--text-1")
    );
}

#[test]
fn switch_preserves_geometry_no_reflow() {
    let tc = transition_contract();
    assert_eq!(tc.text_color_ms, 0, "字色 0ms");
    assert_eq!(tc.panel_alpha_ms, 160, "面板 alpha 160ms");
    assert_eq!(tc.hole_displacement_px, 0, "洞几何 0px 位移");
    assert!(!tc.reflow, "不重排");
    for a in ThemeId::ALL {
        for b in ThemeId::ALL {
            assert!(
                switch_is_safe(a, b),
                "切换 {}→{} 应安全",
                a.as_str(),
                b.as_str()
            );
        }
    }
    // 所有主题切换的差异里都不含几何令牌。
    for a in ThemeId::ALL {
        for b in ThemeId::ALL {
            for (name, _, _) in diff(a, b) {
                assert!(
                    !GEOMETRY_TOKENS.contains(&name),
                    "几何令牌 {name} 不应出现在 {}→{} 差异里",
                    a.as_str(),
                    b.as_str()
                );
            }
        }
    }
    // 同主题切换无差异。
    for t in ThemeId::ALL {
        assert!(diff(t, t).is_empty());
    }
}

#[test]
fn overlay_alpha_floors() {
    assert_eq!(ThemeId::A.overlay_alpha_floor(), 0.88);
    assert_eq!(ThemeId::B.overlay_alpha_floor(), 0.92);
    assert_eq!(ThemeId::C.overlay_alpha_floor(), 0.96);
    assert_eq!(parse_alpha(".88"), 0.88);
    assert_eq!(parse_alpha("0.92"), 0.92);
    assert_eq!(parse_alpha("1"), 1.0);
    assert_eq!(parse_alpha("bad"), 0.0);
    for t in ThemeId::ALL {
        assert!(effective_overlay_alpha(t) >= t.overlay_alpha_floor() - 1e-9);
    }
}

#[test]
fn density_single_and_compact() {
    assert_eq!(Density::Single.icon(), 32.0);
    assert_eq!(Density::Single.card_h(), 112.0);
    assert_eq!(Density::Single.gap(), 16.0);
    assert_eq!(Density::Single.hit_target(), 56.0);
    assert_eq!(
        Density::Compact.hit_target(),
        56.0,
        "命中区恒 56×56，不改几何"
    );
    assert!(Density::Compact.card_h() < Density::Single.card_h());
    for d in [Density::Single, Density::Compact] {
        assert!(valid_density(d));
    }
}

#[test]
fn theme_invariant_tokens_same_across_themes() {
    // 主题无关组的独立项（不在 32 表内）恒有值。
    for (name, expected) in THEME_INVARIANT_TOKENS {
        assert!(!expected.is_empty(), "主题无关令牌 {name} 不应为空");
        for t in ThemeId::ALL {
            // 若该令牌恰在 32 表里，值必须一致。
            if let Some(v) = token(t, name) {
                assert_eq!(
                    v,
                    *expected,
                    "主题 {} 的 {name} 应恒为 {expected}",
                    t.as_str()
                );
            }
        }
    }
    // 与 32 表重叠的几何令牌三主题同值（切主题不位移）。
    for g in GEOMETRY_TOKENS {
        for a in ThemeId::ALL {
            for b in ThemeId::ALL {
                assert_eq!(token(a, g), token(b, g), "几何令牌 {g} 不应随主题变");
            }
        }
    }
    // --icon-stroke 裁定：以既有 core_theme_a 的 1.5px 为准（主题无关组 1.7px 是跨成员笔误）。
    for t in ThemeId::ALL {
        assert_eq!(
            token(t, "--icon-stroke"),
            Some("1.5px"),
            "主题 {} 的 icon-stroke 应为 1.5px",
            t.as_str()
        );
    }
}

fn luminance(hex: &str) -> f64 {
    let hex = hex.trim_start_matches('#');
    assert_eq!(hex.len(), 6, "对比度门禁只接受 #rrggbb：{hex}");
    let channel = |i: usize| {
        let v = u8::from_str_radix(&hex[i..i + 2], 16).unwrap() as f64 / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(0) + 0.7152 * channel(2) + 0.0722 * channel(4)
}

fn contrast(fg: &str, bg: &str) -> f64 {
    let a = luminance(fg);
    let b = luminance(bg);
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn text_contrast_meets_wcag_aa() {
    for t in ThemeId::ALL {
        let body = contrast(
            token(t, "--text-1").unwrap(),
            token(t, "--bg-base").unwrap(),
        );
        let button = contrast(
            token(t, "--text-on-accent").unwrap(),
            token(t, "--accent").unwrap(),
        );
        let accent_text = contrast(
            token(t, "--accent").unwrap(),
            token(t, "--bg-base").unwrap(),
        );
        assert!(
            body >= 4.5,
            "主题 {} 正文对比度 {body:.2} < 4.5",
            t.as_str()
        );
        assert!(
            button >= 4.5,
            "主题 {} 按钮字对比度 {button:.2} < 4.5",
            t.as_str()
        );
        assert!(
            accent_text >= 4.5,
            "主题 {} 强调文字对比度 {accent_text:.2} < 4.5",
            t.as_str()
        );
    }
    // C 的弱强调色也用于浅底文字，必须单独守住普通字号 AA。
    let weak = contrast(
        token(ThemeId::C, "--accent-weak").unwrap(),
        token(ThemeId::C, "--bg-base").unwrap(),
    );
    assert!(weak >= 4.5, "C 弱强调文字对比度 {weak:.2} < 4.5");
    // 危险确认按钮：背景 --warn-fg(=warning)。A/B 用 text-on-accent，C 覆写为正文深色 text-1。
    // C 白字 on #B37A18 仅 3.68:1，必须靠覆写守 AA。
    let c_danger = contrast(
        token(ThemeId::C, "--text-1").unwrap(),
        token(ThemeId::C, "--warning").unwrap(),
    );
    assert!(c_danger >= 4.5, "C 危险按钮字对比度 {c_danger:.2} < 4.5");
    // 前端必须真的存在该覆写，防止只改令牌忘了改组件（或反之）。
    let market = read("src/lib/components/MarketView.svelte");
    assert!(
        market.contains("[data-theme='C']) .primary.danger"),
        "MarketView 缺 C 主题危险按钮覆写"
    );
    let reader = read("src/lib/components/ReaderDemo.svelte");
    assert!(
        reader.contains("background: var(--accent); color: var(--text-on-accent)"),
        "ReaderDemo 封面未使用 --text-on-accent"
    );
}

#[test]
fn text_layers_meet_7a6_contrast_on_every_surface() {
    for t in ThemeId::ALL {
        for (tok, floor) in [
            ("--text-3", CONTRAST_SMALL),
            ("--text-2", CONTRAST_SMALL),
            ("--text-1", CONTRAST_BODY),
        ] {
            let worst = min_text_contrast(t, tok)
                .unwrap_or_else(|| panic!("主题 {} 缺 {tok} 或底色令牌", t.as_str()));
            assert!(
                worst >= floor,
                "主题 {} 的 {tok} 最差对比度 {worst:.2} < {floor:.1}（TEXT_SURFACES = {TEXT_SURFACES:?}）",
                t.as_str()
            );
        }
    }
}

#[test]
fn text_layers_stay_ordered_by_luminance() {
    let lum = |t: ThemeId, tok: &str| {
        let hex = token(t, tok).unwrap_or_else(|| panic!("主题 {} 缺 {tok}", t.as_str()));
        relative_luminance(hex_to_rgb(hex).unwrap_or_else(|| panic!("{tok}={hex} 非 #rrggbb")))
    };
    for t in ThemeId::ALL {
        let (l1, l2, l3) = (lum(t, "--text-1"), lum(t, "--text-2"), lum(t, "--text-3"));
        match t {
            ThemeId::A | ThemeId::B => assert!(
                l1 > l2 && l2 > l3,
                "主题 {} 亮度应 text-1 > text-2 > text-3：{l1:.4} / {l2:.4} / {l3:.4}",
                t.as_str()
            ),
            ThemeId::C => assert!(
                l1 < l2 && l2 < l3,
                "主题 {} 亮度应 text-1 < text-2 < text-3：{l1:.4} / {l2:.4} / {l3:.4}",
                t.as_str()
            ),
        }
        let gap = l2.max(l3) / l2.min(l3);
        assert!(
            gap >= 1.25,
            "主题 {} 的 text-2/text-3 亮度比 {gap:.2} < 1.25，层级过近",
            t.as_str()
        );
    }
}

#[test]
fn frontend_mirrors_theme_tokens() {
    // 前端 tokens.css 必须含三主题令牌与切换不变量（源码扫描锁定，防漂移）。
    let css = read("src/theme.css");
    for (k, v) in TOKENS_A {
        let needle = format!("{k}: {v}");
        assert!(css.contains(&needle), "src/theme.css 缺 A 主题 {needle}");
    }
    for (k, v) in TOKENS_B {
        // B 令牌以 [data-theme=B] 选择器出现，值仍需逐项一致。
        assert!(css.contains(v), "src/theme.css 缺 B 主题令牌值 {k}={v}");
    }
    for (k, v) in TOKENS_C {
        assert!(css.contains(v), "src/theme.css 缺 C 主题令牌值 {k}={v}");
    }
    // 切换动效常量。
    assert!(css.contains("160ms"), "面板 alpha 过渡应 160ms");
}
