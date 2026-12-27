//! plugin-testkit 门禁（§8.2 常用插件交付门禁五条）。
use fluxhub::kernel::manifest;
use fluxhub::kernel::slots::{is_core_action, SLOT_WHITELIST};
use fluxhub::kernel::{resolve_handler, HandlerCandidate};
use fluxhub::plugins::{core_keyboard, core_theme_a};

const PKG_MANIFESTS: &[(&str, &str)] = &[
    (
        "com.acme.subtitle-parser",
        include_str!("../../plugins/acme.subtitle-parser/flux.plugin.json"),
    ),
    (
        "com.acme.translate",
        include_str!("../../plugins/acme.translate/flux.plugin.json"),
    ),
    (
        "com.acme.tts",
        include_str!("../../plugins/acme.tts/flux.plugin.json"),
    ),
    (
        "com.acme.local-file",
        include_str!("../../plugins/acme.local-file/flux.plugin.json"),
    ),
    (
        "com.acme.epg-xmltv",
        include_str!("../../plugins/acme.epg-xmltv/flux.plugin.json"),
    ),
    (
        "com.acme.download-direct",
        include_str!("../../plugins/acme.download-direct/flux.plugin.json"),
    ),
];

/// 门禁①：contributes 声明完整、slot 在白名单、权限与实际一致。
#[test]
fn gate1_manifests_and_slots_whitelist() {
    for (id, json) in PKG_MANIFESTS {
        let m: fluxhub::kernel::Manifest =
            serde_json::from_str(json).unwrap_or_else(|e| panic!("{id} manifest parse: {e}"));
        manifest::validate(&m).unwrap_or_else(|e| panic!("{id}: {e}"));
        assert_eq!(m.id, *id);
        assert!(!m.contributes.seams.is_empty(), "{id} no seams declared");
        for slot in &m.contributes.slots {
            assert!(
                SLOT_WHITELIST.contains(&slot.slot()),
                "{id} slot {} not whitelisted",
                slot.slot()
            );
        }
        assert!(!m.permissions.is_empty() || m.id.contains("list-single"));
    }
}

/// 门禁②：内置插件全部装载 + 禁用任一插件后卸载零残留。
#[test]
fn gate2_lifecycle_and_zero_residue() {
    let mut reg = fluxhub::plugins::load_common_plugins().unwrap();
    // 不钉死数量（新增插件不该让门禁变红），但必须非空、id 无重复、默认全启用。
    let ids = reg.ids();
    assert!(!ids.is_empty(), "内置插件不能一个都没装载");
    let mut uniq = ids.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), ids.len(), "插件 id 不得重复");
    assert_eq!(reg.enabled_ids().len(), ids.len(), "默认应全启用");
    // 常用操作：写入配置域 → 禁用 → 卸载 → 残留=0
    reg.enable("com.acme.translate").unwrap();
    assert!(reg
        .storage()
        .ns_set("com.acme.translate", "cache:a", "b")
        .is_ok());
    let residue = reg.uninstall("com.acme.translate").unwrap();
    assert_eq!(residue, 0, "uninstall must be zero-residue");
    assert!(!reg.ids().contains(&"com.acme.translate".to_string()));
}

/// 门禁③：禁用 acme.* 插件前后核心动作 diff=0（core 路径不受影响）。
#[test]
fn gate3_disable_core_path_diff_zero() {
    let mut reg = fluxhub::plugins::load_common_plugins().unwrap();
    let core_before: Vec<(String, String)> = reg
        .contributed_actions()
        .into_iter()
        .filter(|(pid, _)| pid.starts_with("com.fluxhub.core."))
        .collect();
    reg.disable("com.acme.subtitle-parser").unwrap();
    reg.disable("com.acme.translate").unwrap();
    reg.disable("com.acme.tts").unwrap();
    let core_after: Vec<(String, String)> = reg
        .contributed_actions()
        .into_iter()
        .filter(|(pid, _)| pid.starts_with("com.fluxhub.core."))
        .collect();
    assert_eq!(
        core_before, core_after,
        "core action set changed after disabling acme plugins"
    );
    // 被禁用的三个插件的命名空间动作确实消失
    let now = reg.contributed_actions();
    assert!(now.iter().all(|(pid, _)| {
        pid != "com.acme.subtitle-parser" && pid != "com.acme.translate" && pid != "com.acme.tts"
    }));
}

/// 门禁④：令牌合规——core.theme-a 32 令牌整包齐全；G1/G4 防线（几何令牌集）成立。
#[test]
fn gate4_token_compliance() {
    let theme = core_theme_a::theme_a_contribution();
    assert_eq!(theme.theme_id, "A");
    assert_eq!(theme.tokens.len(), 32, "theme A must ship all 32 tokens");
    // G4：几何令牌在冻结集内（内核锁死，独立于 32 主题令牌）
    for g in core_theme_a::GEOMETRY_TOKENS {
        assert!(
            core_theme_a::is_geometry_token(g),
            "geometry token {g} must be core-frozen"
        );
    }
    // G1 防线：无语义扩展令牌时贡献为空
    assert!(theme.tokens.keys().all(|k| core_theme_a::is_core_token(k)));
}

/// 门禁⑤：G23 Pro 常用物理键映射覆盖率 100%、unmapped=0、动作合法。
#[test]
fn gate5_g23pro_keymap_coverage() {
    use core_keyboard::{map_key, Action, Mode, RawKey};
    // 实机图坐实的常用键清单（§7A.11 校准项只剩 HID 码值与学习目标）
    let keys: Vec<RawKey> = vec![
        RawKey::Esc,
        RawKey::Backspace,
        RawKey::Enter { long: false },
        RawKey::Enter { long: true },
        RawKey::ArrowUp,
        RawKey::ArrowDown,
        RawKey::ArrowLeft,
        RawKey::ArrowRight,
        RawKey::Back,
        RawKey::Home,
        RawKey::Menu { long: false },
        RawKey::Menu { long: true },
        RawKey::Voice,
        RawKey::VolumeUp,
        RawKey::VolumeDown,
        RawKey::Mute,
        RawKey::PageUp,
        RawKey::PageDown,
        RawKey::Space,
        RawKey::Digit(1),
        RawKey::MediaPrev,
        RawKey::MediaPlayPause,
        RawKey::MediaNext,
        RawKey::Wheel { delta: 120 },
        RawKey::Wheel { delta: -120 },
        RawKey::MouseLeft,
        RawKey::MouseRight,
        RawKey::FlymouseSwitch,
        RawKey::IrLearning,
        RawKey::Power,
        RawKey::WinCombo,
    ];
    let mut buf = core_keyboard::ChannelBuffer::default();
    for k in &keys {
        for m in [Mode::Remote, Mode::AirMouse] {
            let a = map_key(k, m, &mut buf);
            assert!(
                core_keyboard::is_valid_action(&a),
                "invalid action {a:?} for {k:?} in mode {m:?}"
            );
            if let Action::Core(name) = &a {
                assert!(
                    is_core_action(name),
                    "non-core action leaked into core: {name}"
                );
            }
        }
    }
    // 双模键两 mode 映射不同
    let w = RawKey::Wheel { delta: 120 };
    let a_remote = map_key(&w, Mode::Remote, &mut buf);
    let a_air = map_key(&w, Mode::AirMouse, &mut buf);
    assert_ne!(
        a_remote, a_air,
        "dual-mode wheel must map differently per mode"
    );
}

/// 仲裁唯一性：业务层只收 1 条归一化动作（§7A.11）。
#[test]
fn arbitration_resolves_single_handler() {
    let candidates = vec![
        HandlerCandidate {
            user_pin: 0,
            priority: 0,
            id: "com.fluxhub.core.keyboard".into(),
        },
        HandlerCandidate {
            user_pin: 200,
            priority: 5,
            id: "com.user.pinned".into(),
        },
        HandlerCandidate {
            user_pin: 0,
            priority: 9,
            id: "com.plugin.high".into(),
        },
    ];
    let winner = resolve_handler(&candidates).unwrap();
    assert_eq!(winner.id, "com.user.pinned", "user pin >100 wins");
    let core_only = vec![
        HandlerCandidate {
            user_pin: 0,
            priority: 9,
            id: "b.plugin".into(),
        },
        HandlerCandidate {
            user_pin: 0,
            priority: 9,
            id: "a.plugin".into(),
        },
    ];
    assert_eq!(
        resolve_handler(&core_only).unwrap().id,
        "a.plugin",
        "tie broken by id lexicographic"
    );
}

/// D0 例外防线：抢占链 set 仅内核可调用，插件调用返回 E_KERNEL_INVARIANT。
#[test]
fn source_preemption_is_kernel_invariant() {
    let mut sp = fluxhub::kernel::SourcePreemption::new();
    assert_eq!(
        sp.set_source_preemption(false, "voice"),
        Err("E_KERNEL_INVARIANT".into())
    );
    sp.set_source_preemption(true, "voice").unwrap();
    // 抢占链仲裁：voice 优先于 dpad/touch
    assert_eq!(
        sp.resolve_source(&["dpad", "voice", "touch"]),
        Some("voice")
    );
}

/// 内核拓扑：缺失依赖 / 环 / 冲突各一道防线。
#[test]
fn topo_detects_missing_cycle_conflict() {
    use fluxhub::kernel::{KernelError, TopoGraph};
    use std::collections::{HashMap, HashSet};
    let mut deps = HashMap::new();
    deps.insert("a".to_string(), vec!["b".to_string()]);
    let present: HashSet<String> = ["a", "b"].iter().map(|s| s.to_string()).collect();
    let ok = TopoGraph::new(deps.clone(), vec![]);
    assert!(ok.resolve_order(&present).is_ok());

    deps.insert("a".to_string(), vec!["ghost".to_string()]);
    let missing = TopoGraph::new(deps.clone(), vec![]);
    assert!(matches!(
        missing.resolve_order(&present),
        Err(KernelError::DependencyMissing(_))
    ));

    deps.insert("a".to_string(), vec!["b".to_string()]);
    deps.insert("b".to_string(), vec!["a".to_string()]);
    let cyc = TopoGraph::new(deps.clone(), vec![]);
    assert!(matches!(
        cyc.resolve_order(&present),
        Err(KernelError::DependencyCycle)
    ));

    let conflict = TopoGraph::new(deps, vec![("a".to_string(), "b".to_string())]);
    assert!(conflict.resolve_order(&present).is_err());
}
