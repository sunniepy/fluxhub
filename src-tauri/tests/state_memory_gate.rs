//! 状态记忆全量集成门禁（规格 v0.6 §7A.10 四类还原表、O4 五域、S11 逐条验收）。
//!
//! - 五域存储键唯一、四类还原表齐全
//! - 首页焦点：回原卡 / 模块禁则就近邻 / 无邻保原卡
//! - 内容场权重：全零回默认并提示 / 否则全保留
//! - 图谱视图：节点下线聚最近邻、缩放平移全保留
//! - 播放器：直播结束提示+回看入口、否则进度/字幕轨/侧栏全还原
//! - 还原偏差 10 轮 = 0；畸形快照不猜默认
//! - Storage 真实持久化往返（ns_set/ns_get）
//! - 前端同构：五域还原语义源码对齐
use fluxhub::shell::state_memory::*;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read(rel: &str) -> String {
    let p = root().join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("读不到 {}: {e}", p.display()))
}

#[test]
fn five_domains_and_four_restore_classes() {
    assert_eq!(MemoryDomain::ALL.len(), 5);
    let mut keys = std::collections::BTreeSet::new();
    for d in MemoryDomain::ALL {
        assert!(keys.insert((d.ns(), d.key())), "五域存储键不得重复");
        assert!(
            d.fallback().contains("则") || d.fallback().contains("回"),
            "兜底须可读: {}",
            d.fallback()
        );
    }
    // 四类还原表（首页焦点/权重/图谱/播放器+侧栏）。
    let classes = [
        RestoreClass::HomeFocus,
        RestoreClass::FluxWeights,
        RestoreClass::GraphView,
        RestoreClass::PlayerAndSidebar,
    ];
    assert_eq!(classes.len(), 4);
    assert!(classes.iter().all(|c| format!("{c:?}").len() > 3));
}

#[test]
fn home_focus_fallback_chain() {
    let ok = HomeFocusState {
        card_id: "hero-3".into(),
        module_enabled: true,
        neighbors: vec!["hero-2".into(), "hero-4".into()],
    };
    assert_eq!(restore_home_focus(&ok), "hero-3", "启用则回原卡");
    let disabled = HomeFocusState {
        module_enabled: false,
        ..ok.clone()
    };
    assert_eq!(restore_home_focus(&disabled), "hero-2", "模块禁则就近邻");
    let lone = HomeFocusState {
        neighbors: vec![],
        module_enabled: false,
        ..ok
    };
    assert_eq!(restore_home_focus(&lone), "hero-3", "无邻保原卡");
}

#[test]
fn flux_weights_zero_default_and_preserve() {
    let zero = FluxWeightsState {
        theme: 0.0,
        source: 0.0,
        duration: 0.0,
        filter_on: true,
    };
    assert_eq!(zero.sum(), 0.0);
    let (r, prompted) = restore_flux_weights(&zero);
    assert!(prompted, "权重全零需提示");
    assert_eq!((r.theme, r.source, r.duration), (0.5, 0.3, 0.2));
    assert!(r.filter_on, "筛选开关保留");

    let partial = FluxWeightsState {
        theme: 0.5,
        source: 0.0,
        duration: 0.0,
        filter_on: false,
    };
    let (r, prompted) = restore_flux_weights(&partial);
    assert!(!prompted, "非全零不提示");
    assert_eq!(r, partial, "权重全保留");
}

#[test]
fn graph_view_offline_falls_back_and_keeps_camera() {
    let state = GraphViewState {
        zoom: 2.0,
        pan_x: 33.5,
        pan_y: -17.0,
        selected_node: "offline-node".into(),
        online_nodes: vec!["nearest".into(), "far".into()],
    };
    let (r, prompted) = restore_graph_view(&state);
    assert!(prompted, "节点下线需提示");
    assert_eq!(r.selected_node, "nearest", "聚焦最近邻");
    assert_eq!(
        (r.zoom, r.pan_x, r.pan_y),
        (2.0, 33.5, -17.0),
        "缩放/平移全保留"
    );
}

#[test]
fn player_ended_live_and_vod() {
    let ended = PlayerState {
        position_s: 900,
        subtitle_track: "en".into(),
        is_live: true,
        live_ended: true,
        replay_available: true,
        sidebar_open: true,
    };
    let (r, prompted) = restore_player(&ended);
    assert!(prompted, "直播结束需提示");
    assert_eq!(r.position_s, 0);
    assert!(r.replay_available, "给回看入口");
    assert_eq!(r.subtitle_track, "en");
    assert!(r.sidebar_open);

    let vod = PlayerState {
        is_live: false,
        live_ended: false,
        ..ended
    };
    let (r, prompted) = restore_player(&vod);
    assert!(!prompted);
    assert_eq!(r.position_s, 900, "点播进度全还原");
}

#[test]
fn sidebar_restore_and_ten_round_zero_drift() {
    assert_eq!(restore_sidebar(true, true), true);
    assert_eq!(restore_sidebar(true, false), false);

    // 五域各 10 轮还原偏差=0。
    let focus = HomeFocusState {
        card_id: "c".into(),
        module_enabled: true,
        neighbors: vec!["n".into()],
    };
    assert!(restore_is_stable(
        MemoryDomain::HomeFocus,
        &serde_json::to_string(&focus).unwrap(),
        10
    ));
    let w = FluxWeightsState {
        theme: 0.5,
        source: 0.3,
        duration: 0.2,
        filter_on: true,
    };
    assert!(restore_is_stable(
        MemoryDomain::FluxWeights,
        &serde_json::to_string(&w).unwrap(),
        10
    ));
    let g = GraphViewState {
        zoom: 1.0,
        pan_x: 0.0,
        pan_y: 0.0,
        selected_node: "n".into(),
        online_nodes: vec!["n".into()],
    };
    assert!(restore_is_stable(
        MemoryDomain::GraphView,
        &serde_json::to_string(&g).unwrap(),
        10
    ));
    let p = PlayerState {
        position_s: 1,
        subtitle_track: "zh".into(),
        is_live: false,
        live_ended: false,
        replay_available: false,
        sidebar_open: false,
    };
    assert!(restore_is_stable(
        MemoryDomain::Player,
        &serde_json::to_string(&p).unwrap(),
        10
    ));
    let zero = FluxWeightsState {
        theme: 0.0,
        source: 0.0,
        duration: 0.0,
        filter_on: false,
    };
    assert!(restore_is_stable(
        MemoryDomain::FluxWeights,
        &serde_json::to_string(&zero).unwrap(),
        10
    ));
}

#[test]
fn malformed_snapshot_never_guesses() {
    assert_eq!(restore_domain(MemoryDomain::HomeFocus, None), None);
    assert_eq!(
        restore_domain(MemoryDomain::HomeFocus, Some("not json")),
        None
    );
    assert_eq!(
        restore_domain(MemoryDomain::Player, Some("{}")),
        None,
        "字段缺失不猜默认"
    );
}

#[test]
fn storage_roundtrip_persists_all_five_domains() {
    // 真实 SQLite 持久化往返：五域各写一次、读回、还原。
    let s = fluxhub::kernel::storage::Storage::open_in_memory().expect("storage");
    for (d, payload) in [
        (
            MemoryDomain::HomeFocus,
            r#"{"card_id":"hero-1","module_enabled":true,"neighbors":["hero-2"]}"#,
        ),
        (
            MemoryDomain::FluxWeights,
            r#"{"theme":0.5,"source":0.3,"duration":0.2,"filter_on":true}"#,
        ),
        (
            MemoryDomain::GraphView,
            r#"{"zoom":1.0,"pan_x":0,"pan_y":0,"selected_node":"n1","online_nodes":["n1"]}"#,
        ),
        (
            MemoryDomain::Player,
            r#"{"position_s":42,"subtitle_track":"zh","is_live":false,"live_ended":false,"replay_available":true,"sidebar_open":true}"#,
        ),
        (MemoryDomain::Sidebar, "true"),
    ] {
        s.ns_set(d.ns(), d.key(), payload).expect("写入状态");
        let got = s
            .ns_get(d.ns(), d.key())
            .expect("读取状态")
            .expect("应有快照");
        assert_eq!(got, payload, "域 {} 持久化应无损", d.ns());
        assert!(
            restore_domain(d, Some(&got)).is_some(),
            "域 {} 还原应成功",
            d.ns()
        );
    }
}

#[test]
fn frontend_mirrors_restore_semantics() {
    // 前端状态模型须含五域、四类还原与冲突兜底文案（源码扫描锁定）。
    let model = read("src/lib/stores/stateMemoryModel.ts");
    for domain in ["HomeFocus", "FluxWeights", "GraphView", "Player", "Sidebar"] {
        assert!(model.contains(domain), "stateMemoryModel.ts 缺域 {domain}");
    }
    for kw in [
        "restoreHomeFocus",
        "restoreFluxWeights",
        "restoreGraphView",
        "restorePlayer",
    ] {
        assert!(model.contains(kw), "stateMemoryModel.ts 缺还原函数 {kw}");
    }
    // 兜底语义文案（就近邻/全零回默认/最近邻/回看入口）。
    for kw in ["相邻", "默认", "最近邻", "回看"] {
        assert!(model.contains(kw), "stateMemoryModel.ts 缺兜底语义 {kw}");
    }
}
