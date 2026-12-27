//! 硬解门禁：不需要显示器、不需要硬解设备，但每条都能被证伪。
//!
//! 背景：本机（Kylin / aarch64）没有 `/dev/dri`，也没有 `vcodec` 设备节点，
//! 真硬解物理上跑不起来。所以这里不验「硬解成功」，而是验三件产品必须保证的事：
//!
//! 1. **不谎报**：`auto-safe` / `auto` 这类请求值，永不被当成已启用硬解；
//! 2. **不甩锅**：设备缺失要能被探测出来并写清原因，而不是笼统说「不支持」；
//! 3. **不静默**：强制指定后端但设备不存在时，结论必须落在软解。
//!
//! 「硬解成功」只能在有设备的机器上验，由 `s2d_gate.rs` 的窗内像素门禁负责；
//! 本文件保证的是：换到有设备的机器时，判定逻辑不会把软解说成硬解。
use fluxhub::shell::hwdec::{
    classify_current, request_is_forced, HwDecProbe, HwDecState, DEFAULT_HW_DEVICE_NODES,
};

/// 本机一定存在的文件，用来验证「节点存在」这一支。
const EXISTING: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");

fn absent_candidates() -> Vec<String> {
    vec![
        "/dev/__fluxhub_no_such_render_node__".to_string(),
        "/dev/__fluxhub_no_such_vcodec__".to_string(),
    ]
}

#[test]
fn no_means_software() {
    let s = classify_current("no");
    assert_eq!(s, HwDecState::Software);
    assert!(!s.is_hardware(), "no 必须判成软解");
    assert_eq!(s.backend(), None);
    assert_eq!(s.label(), "软解");
}

#[test]
fn request_value_leaking_into_current_is_still_software() {
    // 极端情况：有人把请求值写进了实况字段。判据不能因此变成「硬解」。
    for v in ["auto-safe", "auto", "yes", "auto-copy", "AUTO-SAFE"] {
        let s = classify_current(v);
        assert!(!s.is_hardware(), "{v} 是请求值，绝不能算硬解");
        assert_eq!(s, HwDecState::Software);
    }
}

#[test]
fn empty_current_is_unknown_not_hardware() {
    assert_eq!(classify_current(""), HwDecState::Unknown);
    assert_eq!(classify_current("  "), HwDecState::Unknown);
    assert!(!classify_current("").is_hardware(), "未知不是硬解");
}

#[test]
fn real_backends_are_hardware() {
    for v in [
        "vaapi",
        "vdpau",
        "nvdec",
        "vaapi-copy",
        "drm",
        "videotoolbox",
    ] {
        let s = classify_current(v);
        assert!(s.is_hardware(), "{v} 是真后端，应算硬解");
        assert_eq!(s.backend(), Some(v));
        assert_eq!(s.label(), format!("硬解 {v}"));
    }
}

#[test]
fn probe_reports_every_checked_path() {
    // 诚实性：探测必须交代查过哪些路径，否则「没设备」和「没查」无法区分。
    let probe = HwDecProbe::with_candidates(absent_candidates());
    assert_eq!(probe.checked.len(), 2);
    assert!(!probe.device_present());
    for c in absent_candidates() {
        assert!(probe.checked.contains(&c), "checked 漏了 {c}");
    }
    let s = probe.summary();
    assert!(s.contains("无硬解设备节点"), "summary 应说明缺失: {s}");
    assert!(
        s.contains("__fluxhub_no_such_render_node__"),
        "summary 应列出查过路径: {s}"
    );
}

#[test]
fn probe_without_device_never_reports_present() {
    let probe = HwDecProbe::with_candidates(absent_candidates());
    assert_eq!(probe.present, None);
    assert!(!probe.device_present());
}

#[test]
fn probe_detects_present_node() {
    // 用真实存在的文件冒充设备节点，验证「存在」这一支不会漏报。
    let probe = HwDecProbe::with_candidates(vec![
        "/dev/__fluxhub_no_such_node__".to_string(),
        EXISTING.to_string(),
    ]);
    assert_eq!(probe.present.as_deref(), Some(EXISTING));
    assert!(probe.device_present());
    assert!(probe.summary().contains("设备节点存在"));
}

#[test]
fn no_device_plus_no_backend_is_honestly_software() {
    // 本机的真实组合：没有设备节点 + mpv 报 no。
    // 任何一层「乐观处理」都会把它变成硬解，这条断言就是防线。
    let probe = HwDecProbe::with_candidates(absent_candidates());
    let state = classify_current("no");
    assert!(!probe.device_present(), "测试前提：无设备");
    assert!(!state.is_hardware(), "无设备时不可能硬解: {state:?}");
}

#[test]
fn forced_request_is_distinguishable_from_auto() {
    // auto* 失败是正常降级；指定后端失败说明期待落空，诊断要能分开。
    assert!(request_is_forced("vaapi"));
    assert!(request_is_forced("nvdec"));
    assert!(!request_is_forced("auto-safe"));
    assert!(!request_is_forced("auto"));
    assert!(!request_is_forced("no"));
    assert!(!request_is_forced(""));
}

#[test]
fn default_probe_covers_the_known_device_families() {
    // 换机器时探测范围不能只剩一种后端，否则会误判「无设备」。
    let joined = DEFAULT_HW_DEVICE_NODES.join(" ");
    for needle in ["/dev/dri/", "vcodec", "/dev/vdec", "nvidia"] {
        assert!(joined.contains(needle), "默认探测缺少 {needle}: {joined}");
    }
}
