/**
 * 状态记忆全量前端同构模型（规格 v0.6 §7A.10 / O4 / S11）。
 *
 * 五域、四类还原与冲突兜底与 Rust `shell/state_memory.rs` 一一对应；
 * `tests/state_memory_gate.rs::frontend_mirrors` 锁定这些标识符，防「内核算、视图画」漂移。
 * 视图只负责把还原后的状态画出来，不写第二份兜底语义。
 */

export type MemoryDomain =
  | 'HomeFocus' | 'FluxWeights' | 'GraphView' | 'Player' | 'Sidebar';

export interface DomainMeta {
  ns: string;
  key: string;
  fallback: string;
}

export const DOMAIN_META: Record<MemoryDomain, DomainMeta> = {
  HomeFocus:   { ns: 'state.home',   key: 'focus_id', fallback: '模块被禁则就近落相邻卡' },
  FluxWeights: { ns: 'state.flux',   key: 'weights',  fallback: '权重全零自动回默认并提示' },
  GraphView:   { ns: 'state.graph',  key: 'view',     fallback: '节点下线则聚焦最近邻' },
  Player:      { ns: 'state.player', key: 'progress', fallback: '直播已结束则提示并给回看入口' },
  Sidebar:     { ns: 'state.sidebar',key: 'open',     fallback: '面板被禁则强制收起并焦点落播放键' },
};

export const ALL_DOMAINS: MemoryDomain[] = [
  'HomeFocus', 'FluxWeights', 'GraphView', 'Player', 'Sidebar',
];

// ── 状态载荷 ──────────────────────────────────────────────────────────
export interface HomeFocusState {
  card_id: string;
  module_enabled: boolean;
  neighbors: string[];
}

export interface FluxWeightsState {
  theme: number;
  source: number;
  duration: number;
  filter_on: boolean;
}

export interface GraphViewState {
  zoom: number;
  pan_x: number;
  pan_y: number;
  selected_node: string;
  online_nodes: string[];
}

export interface PlayerState {
  position_s: number;
  subtitle_track: string;
  is_live: boolean;
  live_ended: boolean;
  replay_available: boolean;
  sidebar_open: boolean;
}

// ── 还原决策（与 Rust 同构）──────────────────────────────────────────

/** 首页焦点：模块禁用则落最近邻（neighbors[0]），否则回原卡。 */
export function restoreHomeFocus(state: HomeFocusState): string {
  return state.module_enabled ? state.card_id : (state.neighbors[0] ?? state.card_id);
}

/** 内容场权重：权重全零回默认（0.5/0.3/0.2）并提示；否则全保留。 */
export function restoreFluxWeights(state: FluxWeightsState): { state: FluxWeightsState; prompted: boolean } {
  const sum = state.theme + state.source + state.duration;
  if (sum <= 1e-9) {
    return { state: { theme: 0.5, source: 0.3, duration: 0.2, filter_on: state.filter_on }, prompted: true };
  }
  return { state: { ...state }, prompted: false };
}

/** 图谱视图：选中节点下线则聚焦最近邻，缩放/平移全保留。 */
export function restoreGraphView(state: GraphViewState): { state: GraphViewState; prompted: boolean } {
  if (state.online_nodes.length === 0 || state.online_nodes.includes(state.selected_node)) {
    return { state: { ...state }, prompted: false };
  }
  return { state: { ...state, selected_node: state.online_nodes[0] }, prompted: true };
}

/** 播放器：直播已结束则提示并给回看入口；否则播放头/字幕轨/侧栏全还原。 */
export function restorePlayer(state: PlayerState): { state: PlayerState; prompted: boolean } {
  if (state.is_live && state.live_ended) {
    return { state: { ...state, position_s: 0 }, prompted: true };
  }
  return { state: { ...state }, prompted: false };
}

/** 侧栏：面板被禁则强制收起。 */
export function restoreSidebar(open: boolean, panelEnabled: boolean): boolean {
  return open && panelEnabled;
}

/** 五域统一还原入口：输入快照 JSON，输出还原后的状态 JSON（同构 Rust restore_domain）。 */
export function restoreDomain(domain: MemoryDomain, json: string | null): string | null {
  if (!json) return null;
  try {
    switch (domain) {
      case 'HomeFocus': {
        const s = JSON.parse(json) as HomeFocusState;
        s.card_id = restoreHomeFocus(s);
        return JSON.stringify(s);
      }
      case 'FluxWeights':
        return JSON.stringify(restoreFluxWeights(JSON.parse(json) as FluxWeightsState).state);
      case 'GraphView':
        return JSON.stringify(restoreGraphView(JSON.parse(json) as GraphViewState).state);
      case 'Player':
        return JSON.stringify(restorePlayer(JSON.parse(json) as PlayerState).state);
      case 'Sidebar':
        return JSON.stringify(restoreSidebar(JSON.parse(json) as boolean, true));
    }
  } catch {
    return null; // 畸形快照不猜默认
  }
}

/** 10 轮还原偏差=0（首轮兜底可能收敛，之后恒定）。 */
export function restoreIsStable(domain: MemoryDomain, json: string, rounds: number): boolean {
  let current = json;
  for (let i = 0; i < rounds; i++) {
    const next = restoreDomain(domain, current);
    if (next === null) return false;
    current = next;
  }
  return restoreDomain(domain, current) === current;
}
