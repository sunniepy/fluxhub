//! 状态记忆全量契约内核（规格 v0.6 §7A.10 四类还原表、O4 五域重启恢复、S11 收口）。
//!
//! 与 `chrono.rs`/`theme.rs` 同构：纯函数、无平台类型，把「返回路径必还原、
//! 冲突有兜底、五域重启恢复」这些容易在视图层写歪的规则变成可测的纯函数。
//!
//! 存储由内核 `kernel::storage::Storage`（kv(ns,key,value)）承担；本模块只定义
//! 状态载荷、序列化与还原决策，不持有 Storage 实例、不做 I/O。

use serde::{Deserialize, Serialize};

/// 五个记忆域（§7A.10 + O4：焦点/权重/图谱/播放进度/侧栏开合）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MemoryDomain {
    /// 页面级：首页焦点锚点。
    HomeFocus,
    /// 模块级：内容场权重与筛选。
    FluxWeights,
    /// 模块级：图谱视图（缩放/平移/选中）。
    GraphView,
    /// 会话级：播放器进度与字幕轨。
    Player,
    /// 页面级：侧栏开合。
    Sidebar,
}

impl MemoryDomain {
    pub const ALL: [MemoryDomain; 5] = [
        MemoryDomain::HomeFocus,
        MemoryDomain::FluxWeights,
        MemoryDomain::GraphView,
        MemoryDomain::Player,
        MemoryDomain::Sidebar,
    ];

    /// 存储命名空间（与内核 kv 的 ns 列对应）。
    pub fn ns(self) -> &'static str {
        match self {
            MemoryDomain::HomeFocus => "state.home",
            MemoryDomain::FluxWeights => "state.flux",
            MemoryDomain::GraphView => "state.graph",
            MemoryDomain::Player => "state.player",
            MemoryDomain::Sidebar => "state.sidebar",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            MemoryDomain::HomeFocus => "focus_id",
            MemoryDomain::FluxWeights => "weights",
            MemoryDomain::GraphView => "view",
            MemoryDomain::Player => "progress",
            MemoryDomain::Sidebar => "open",
        }
    }

    /// 还原冲突兜底策略。
    pub fn fallback(self) -> &'static str {
        match self {
            MemoryDomain::HomeFocus => "模块被禁则就近落相邻卡",
            MemoryDomain::FluxWeights => "权重全零自动回默认并提示",
            MemoryDomain::GraphView => "节点下线则聚焦最近邻",
            MemoryDomain::Player => "直播已结束则提示并给回看入口",
            MemoryDomain::Sidebar => "面板被禁则强制收起并焦点落播放键",
        }
    }
}

/// 还原类别（§7A.10 四类还原表）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RestoreClass {
    /// 页面级：首页焦点 → 回原卡片。
    HomeFocus,
    /// 模块级：内容场权重与筛选 → 全保留。
    FluxWeights,
    /// 模块级：图谱视图 → 缩放/平移/选中节点。
    GraphView,
    /// 会话级：播放器进度与侧栏 → 播放头/字幕轨/侧栏开合。
    PlayerAndSidebar,
}

// ── 状态载荷 ──────────────────────────────────────────────────────────

/// 首页焦点状态。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HomeFocusState {
    pub card_id: String,
    /// 页面/模块可见性（禁用时触发兜底）。
    pub module_enabled: bool,
    /// 备选相邻卡（兜底用）。
    pub neighbors: Vec<String>,
}

/// 内容场权重与筛选（三权重和滑块/预设）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FluxWeightsState {
    pub theme: f64,
    pub source: f64,
    pub duration: f64,
    pub filter_on: bool,
}

impl FluxWeightsState {
    /// 三权重和（用于判定全零兜底）。
    pub fn sum(&self) -> f64 {
        self.theme + self.source + self.duration
    }
}

/// 图谱视图状态（缩放/平移/选中节点）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphViewState {
    pub zoom: f64,
    pub pan_x: f64,
    pub pan_y: f64,
    pub selected_node: String,
    /// 当前在线节点集合（判定选中节点下线）。
    pub online_nodes: Vec<String>,
}

/// 播放器进度与侧栏状态。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerState {
    /// 播放头（秒）。
    pub position_s: u64,
    pub subtitle_track: String,
    /// 是否直播。
    pub is_live: bool,
    /// 直播是否已结束（判定兜底）。
    pub live_ended: bool,
    /// 回看入口可用。
    pub replay_available: bool,
    pub sidebar_open: bool,
}

// ── 还原决策（纯函数）─────────────────────────────────────────────────

/// 首页焦点还原：模块禁用则落最近邻（neighbors[0]），否则回原卡。
pub fn restore_home_focus(state: &HomeFocusState) -> String {
    if state.module_enabled {
        state.card_id.clone()
    } else {
        state
            .neighbors
            .first()
            .cloned()
            .unwrap_or_else(|| state.card_id.clone())
    }
}

/// 内容场权重还原：权重全零回默认（0.5/0.3/0.2）并提示；否则全保留。
pub fn restore_flux_weights(state: &FluxWeightsState) -> (FluxWeightsState, bool) {
    if state.sum() <= 1e-9 {
        (
            FluxWeightsState {
                theme: 0.5,
                source: 0.3,
                duration: 0.2,
                filter_on: state.filter_on,
            },
            true, // 提示
        )
    } else {
        (state.clone(), false)
    }
}

/// 图谱视图还原：选中节点下线则聚焦最近邻，缩放/平移全保留。
pub fn restore_graph_view(state: &GraphViewState) -> (GraphViewState, bool) {
    if state.online_nodes.is_empty() || state.online_nodes.contains(&state.selected_node) {
        return (state.clone(), false);
    }
    // 最近邻 = 在线集合首项（调用方按语义距离排好序）。
    let mut restored = state.clone();
    restored.selected_node = state.online_nodes[0].clone();
    (restored, true)
}

/// 播放器还原：直播已结束则提示并给回看入口；否则播放头/字幕轨/侧栏全还原。
pub fn restore_player(state: &PlayerState) -> (PlayerState, bool) {
    if state.is_live && state.live_ended {
        let mut s = state.clone();
        s.position_s = 0;
        (s, true) // 提示 + 回看入口由 replay_available 决定
    } else {
        (state.clone(), false)
    }
}

/// 侧栏还原：面板被禁（这里以 sidebar_open 与焦点锚点约束表达）时强制收起。
pub fn restore_sidebar(open: bool, panel_enabled: bool) -> bool {
    open && panel_enabled
}

/// 五域统一还原入口：接收序列化后的状态 JSON，按域还原并返回**还原后的状态 JSON**。
/// 五域同构（输入/输出都是完整状态），视图/宿主只需 ns_get → restore_domain → to_json，
/// 不写第二份语义，也避免「有的返回字符串、有的返回对象」的漂移。
pub fn restore_domain(domain: MemoryDomain, json: Option<&str>) -> Option<String> {
    let raw = json?;
    match domain {
        MemoryDomain::HomeFocus => serde_json::from_str::<HomeFocusState>(raw)
            .ok()
            .map(|mut s| {
                s.card_id = restore_home_focus(&s);
                serde_json::to_string(&s).unwrap_or_default()
            }),
        MemoryDomain::FluxWeights => serde_json::from_str::<FluxWeightsState>(raw).ok().map(|s| {
            let (r, _) = restore_flux_weights(&s);
            serde_json::to_string(&r).unwrap_or_default()
        }),
        MemoryDomain::GraphView => serde_json::from_str::<GraphViewState>(raw).ok().map(|s| {
            let (r, _) = restore_graph_view(&s);
            serde_json::to_string(&r).unwrap_or_default()
        }),
        MemoryDomain::Player => serde_json::from_str::<PlayerState>(raw).ok().map(|s| {
            let (r, _) = restore_player(&s);
            serde_json::to_string(&r).unwrap_or_default()
        }),
        MemoryDomain::Sidebar => serde_json::from_str::<bool>(raw)
            .ok()
            .map(|open| serde_json::to_string(&restore_sidebar(open, true)).unwrap_or_default()),
    }
}

/// 返回路径还原偏差必须为 0（判定「各往返 10 次还原偏差=0」）。
/// 对同一载荷连续还原 N 次，结果逐字节相同。
pub fn restore_is_stable(domain: MemoryDomain, json: &str, rounds: usize) -> bool {
    let mut current = json.to_string();
    for _ in 0..rounds {
        match restore_domain(domain, Some(&current)) {
            Some(next) if next == current => continue,
            Some(next) => current = next, // 首轮兜底可能变化（如权重全零→默认），之后应稳定
            None => return false,
        }
    }
    // 再还原一次必须等于上一轮（收敛）。
    restore_domain(domain, Some(&current)).is_some_and(|last| last == current)
}

// ── 库单测 ────────────────────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_domains_have_distinct_storage_keys() {
        assert_eq!(MemoryDomain::ALL.len(), 5);
        let mut keys = std::collections::BTreeSet::new();
        for d in MemoryDomain::ALL {
            assert!(keys.insert((d.ns(), d.key())), "五域存储键不得重复");
            assert!(!d.fallback().is_empty());
        }
    }

    #[test]
    fn home_focus_restores_or_falls_back_to_neighbor() {
        let ok = HomeFocusState {
            card_id: "card-5".into(),
            module_enabled: true,
            neighbors: vec!["card-4".into(), "card-6".into()],
        };
        assert_eq!(restore_home_focus(&ok), "card-5");
        let disabled = HomeFocusState {
            module_enabled: false,
            ..ok.clone()
        };
        assert_eq!(restore_home_focus(&disabled), "card-4");
        let no_neighbor = HomeFocusState {
            neighbors: vec![],
            module_enabled: false,
            ..ok
        };
        assert_eq!(restore_home_focus(&no_neighbor), "card-5"); // 无邻则保原卡
    }

    #[test]
    fn flux_weights_zero_falls_back_to_default() {
        let zero = FluxWeightsState {
            theme: 0.0,
            source: 0.0,
            duration: 0.0,
            filter_on: true,
        };
        let (r, prompted) = restore_flux_weights(&zero);
        assert!(prompted);
        assert_eq!((r.theme, r.source, r.duration), (0.5, 0.3, 0.2));
        assert!(r.filter_on, "筛选开关保留");

        let good = FluxWeightsState {
            theme: 0.4,
            source: 0.4,
            duration: 0.2,
            filter_on: false,
        };
        let (r, prompted) = restore_flux_weights(&good);
        assert!(!prompted);
        assert_eq!(r, good);
    }

    #[test]
    fn graph_view_offline_node_falls_back_to_neighbor() {
        let state = GraphViewState {
            zoom: 1.5,
            pan_x: 12.0,
            pan_y: -8.0,
            selected_node: "gone".into(),
            online_nodes: vec!["near".into(), "other".into()],
        };
        let (r, prompted) = restore_graph_view(&state);
        assert!(prompted);
        assert_eq!(r.selected_node, "near");
        assert_eq!(
            (r.zoom, r.pan_x, r.pan_y),
            (1.5, 12.0, -8.0),
            "缩放/平移全保留"
        );

        let online = GraphViewState {
            selected_node: "near".into(),
            ..state
        };
        let (r, prompted) = restore_graph_view(&online);
        assert!(!prompted);
        assert_eq!(r, online);
    }

    #[test]
    fn player_ended_live_gives_replay_hint() {
        let ended = PlayerState {
            position_s: 1234,
            subtitle_track: "zh".into(),
            is_live: true,
            live_ended: true,
            replay_available: true,
            sidebar_open: true,
        };
        let (r, prompted) = restore_player(&ended);
        assert!(prompted);
        assert_eq!(r.position_s, 0);
        assert!(r.replay_available);
        assert!(r.sidebar_open, "侧栏开合保留");

        let vod = PlayerState {
            is_live: false,
            live_ended: false,
            ..ended
        };
        let (r, prompted) = restore_player(&vod);
        assert!(!prompted);
        assert_eq!(r.position_s, 1234);
    }

    #[test]
    fn sidebar_restore_respects_panel_enabled() {
        assert_eq!(restore_sidebar(true, true), true);
        assert_eq!(restore_sidebar(true, false), false);
        assert_eq!(restore_sidebar(false, true), false);
    }

    #[test]
    fn restore_domain_roundtrip_and_stability() {
        let focus = HomeFocusState {
            card_id: "c".into(),
            module_enabled: true,
            neighbors: vec!["n".into()],
        };
        let json = serde_json::to_string(&focus).unwrap();
        let restored = restore_domain(MemoryDomain::HomeFocus, Some(&json)).unwrap();
        assert_eq!(restored, json, "启用的模块还原零偏差");
        assert!(restore_is_stable(MemoryDomain::HomeFocus, &json, 10));

        // 权重全零：首轮回默认，之后 10 轮稳定（还原偏差=0）。
        let zero = FluxWeightsState {
            theme: 0.0,
            source: 0.0,
            duration: 0.0,
            filter_on: false,
        };
        let zj = serde_json::to_string(&zero).unwrap();
        assert!(restore_is_stable(MemoryDomain::FluxWeights, &zj, 10));

        assert_eq!(
            restore_domain(MemoryDomain::HomeFocus, None),
            None,
            "无快照不还原"
        );
        assert_eq!(
            restore_domain(MemoryDomain::HomeFocus, Some("bad json")),
            None,
            "畸形快照不猜默认"
        );
    }
}
