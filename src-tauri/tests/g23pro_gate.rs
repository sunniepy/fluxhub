//! G23 Pro 具名 profile 门禁（D8 / §7A.11 / T7 可测量判定）。
use fluxhub::kernel::device_profile::InputMode;
use fluxhub::kernel::installer::{commit, inspect, Sha256DevVerifier};
use fluxhub::kernel::registry::Registry;
use fluxhub::kernel::SourcePreemption;
use fluxhub::plugins::g23pro::{G23Pro, RULINGS};

/// T7-①：映射覆盖率以「实机物理键清单」为分母 = 100%，unmapped=0。
#[test]
fn t7_coverage_100_unmapped_zero() {
    let g = G23Pro::new();
    let p = g.profile().unwrap();
    assert_eq!(p.unmapped, "reject");
    let r = p.validate(fluxhub::plugins::g23pro::PHYSICAL_KEYS).unwrap();
    assert_eq!(r.total_keys, PHYSICAL_KEYS_LEN, "inventory count");
    assert_eq!(r.coverage_pct, 100, "T7: coverage must be 100%");
    assert!(r.unmapped_keys.is_empty(), "T7: unmapped = 0");
}

const PHYSICAL_KEYS_LEN: usize = 47;

/// T7-②：双模键（wheel / flymouse_switch）在两种 mode 下各有唯一映射且 mode 判定唯一。
#[test]
fn t7_dual_mode_unique_per_mode() {
    let p = G23Pro::new().profile().unwrap();
    // wheel：airmouse=volume，remote=nav —— 同手势跨 mode 必须不同
    assert_eq!(
        p.resolve("wheel", InputMode::AirMouse, "wheel_up")
            .map(|a| a.name().to_string()),
        Some("volume_up".into())
    );
    assert_eq!(
        p.resolve("wheel", InputMode::Remote, "wheel_up")
            .map(|a| a.name().to_string()),
        Some("nav_up".into())
    );
    assert_eq!(
        p.resolve("wheel", InputMode::AirMouse, "wheel_down")
            .map(|a| a.name().to_string()),
        Some("volume_down".into())
    );
    assert_eq!(
        p.resolve("wheel", InputMode::Remote, "wheel_down")
            .map(|a| a.name().to_string()),
        Some("nav_down".into())
    );
    // flymouse_switch：点按=modeSwitch（设备级）、长按=虚拟键盘（系统级）
    assert_eq!(
        p.resolve("flymouse_switch", InputMode::Remote, "short")
            .map(|a| a.name().to_string()),
        Some("device".into())
    );
    assert_eq!(
        p.resolve("flymouse_switch", InputMode::Windows, "long")
            .map(|a| a.name().to_string()),
        Some("system".into())
    );
    // validate 已覆盖「同手势跨 mode 同动作 = 拒绝」
    p.validate(fluxhub::plugins::g23pro::PHYSICAL_KEYS).unwrap();
}

/// T7-③：校准项恰为 2 条（HID 码值 / 红外学习对象），全部键有唯一映射或设备级标注。
#[test]
fn t7_calibration_exactly_two() {
    let g = G23Pro::new();
    let p = g.profile().unwrap();
    let r = p.validate(fluxhub::plugins::g23pro::PHYSICAL_KEYS).unwrap();
    assert_eq!(r.calibration_items, 2);
    // 四条唯一裁定逐条在案
    assert_eq!(RULINGS.len(), 4);
    for (tag, _) in RULINGS {
        assert!(tag.starts_with("ruling_"), "{tag}");
    }
}

/// CC/CH± 实机无物理键：unbound 声明不计入覆盖率但必须有 handler。
#[test]
fn cc_ch_unbound_declared_with_handlers() {
    let g = G23Pro::new();
    let unbound = g.unbound_actions();
    let names: Vec<&str> = unbound.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "x.fluxhub.player.cc_toggle",
            "x.fluxhub.player.ch_next",
            "x.fluxhub.player.ch_prev"
        ]
    );
    for (name, handler) in &unbound {
        assert!(
            handler.starts_with("com.fluxhub.player."),
            "{name} handler must be player core"
        );
        assert!(!handler.is_empty());
    }
    // unbound 动作不占物理键：47 键清单中无 cc/ch 条目
    let keys = fluxhub::plugins::g23pro::PHYSICAL_KEYS;
    assert!(!keys.iter().any(|k| k.contains("cc") || k.contains("ch_")));
}

/// 命名空间归一：所有 Ns 动作 ∈ x.fluxhub.player.* / x.acme.g23pro.*；禁 vendor.* 旧写法。
#[test]
fn namespace_actions_normalized() {
    let p = G23Pro::new().profile().unwrap();
    for b in &p.keymap {
        if let fluxhub::kernel::ProfileAction::Ns(name) =
            fluxhub::kernel::ProfileAction::parse(&b.action).unwrap()
        {
            assert!(
                name.starts_with("x.fluxhub.player.") || name.starts_with("x.acme.g23pro."),
                "{name} violates namespace rule"
            );
            assert!(
                !name.contains("vendor."),
                "legacy vendor.* forbidden: {name}"
            );
        }
    }
}

/// 新增/禁用 G23 Pro 后内核与核心动作集 diff=0（§7A.11 判定②）。
#[test]
fn core_actions_diff_zero_after_profile_load() {
    let mut reg = fluxhub::plugins::load_common_plugins().unwrap();
    let core_before: Vec<(String, String)> = reg
        .contributed_actions()
        .into_iter()
        .filter(|(pid, _)| pid.starts_with("com.fluxhub.core."))
        .collect();

    reg.load(Box::new(G23Pro::new())).unwrap();
    assert!(reg.ids().contains(&"com.acme.g23pro".to_string()));
    reg.disable("com.acme.g23pro").unwrap();

    let core_after: Vec<(String, String)> = reg
        .contributed_actions()
        .into_iter()
        .filter(|(pid, _)| pid.starts_with("com.fluxhub.core."))
        .collect();
    assert_eq!(
        core_before, core_after,
        "core action set changed after loading g23pro profile"
    );
}

/// 设备断开 = profile 注销：卸载后 id 消失、零残留、核心动作不变。
#[test]
fn device_disconnect_deregisters_profile() {
    let mut reg = fluxhub::plugins::load_common_plugins().unwrap();
    reg.load(Box::new(G23Pro::new())).unwrap();
    let core_before: Vec<(String, String)> = reg
        .contributed_actions()
        .into_iter()
        .filter(|(pid, _)| pid.starts_with("com.fluxhub.core."))
        .collect();

    reg.uninstall("com.acme.g23pro").unwrap();
    assert!(!reg.ids().contains(&"com.acme.g23pro".to_string()));
    assert_eq!(reg.storage().ns_count("com.acme.g23pro").unwrap(), 0);
    let core_after: Vec<(String, String)> = reg
        .contributed_actions()
        .into_iter()
        .filter(|(pid, _)| pid.starts_with("com.fluxhub.core."))
        .collect();
    assert_eq!(core_before, core_after);
}

/// 内核不变量：插件调用 setSourcePreemption 即拒（E_KERNEL_INVARIANT，K-008 备案）。
#[test]
fn preemption_chain_is_kernel_invariant() {
    let mut sp = SourcePreemption::new();
    // 插件身份调用 → 拒绝
    let err = sp.set_source_preemption(false, "touch").unwrap_err();
    assert_eq!(err, "E_KERNEL_INVARIANT");
    // 内核身份合法调用 → 成功且按链仲裁
    sp.set_source_preemption(true, "touch").unwrap();
    assert_eq!(
        sp.resolve_source(&["dpad", "pointer", "touch"]),
        Some("touch")
    );
    // 链内容本身不可被插件贡献覆盖（常量）
    assert_eq!(
        fluxhub::kernel::slots::SOURCE_PREEMPTION_CHAIN,
        ["voice", "serial", "http-remote", "dpad", "touch", "pointer"].as_slice()
    );
}

/// 真实 .fxp（Python deflate 打包）安装 G23 Pro → 默认禁用。
#[test]
fn g23pro_fxp_installs_default_disabled() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../build/fxp/com.acme.g23pro.fxp");
    let Ok(bytes) = std::fs::read(&path) else {
        return; // 未打包环境跳过（python3 scripts/pack_fxp.py 可重建）
    };
    let mut reg = Registry::new().unwrap();
    let pending = inspect(&bytes, &Sha256DevVerifier, &reg.ids()).expect("inspect g23pro.fxp");
    assert_eq!(pending.manifest.id, "com.acme.g23pro");
    assert!(!pending.needs_second_confirm);
    let report = commit(&mut reg, pending, false, &Sha256DevVerifier).unwrap();
    assert!(!report.enabled, "must be disabled by default");
    assert_eq!(reg.storage().ns_count("com.acme.g23pro").unwrap(), 0);
    reg.uninstall("com.acme.g23pro").unwrap();
    assert_eq!(reg.ids().len(), 0);
}
