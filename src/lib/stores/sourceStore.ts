/**
 * 直播源爬取前端 store（设计：docs/design-source-crawl-frontend-backend §2.1/§2.3/§2.4）。
 *
 * 四份 writable（不建第二份真值）：
 * - sourceConfig：配置主体（读 `source_config_get` + localStorage 首帧缓存）；
 * - sourceCandidates：发现候选；
 * - sourceReport：最近一次刷新报告（含 playlist）；
 * - sourceRuntime：唯一可视状态机（phase/busy/paused/stage/done/total/error）。
 *
 * 失效提醒：徽标由 `sourceConfig.health[].notified` 用纯函数 `badgeFromConfig` 派生，
 * 不另开 store；`source:alert` 的浮层 + 回源刷新由 App 级 onNativeEvent 触发
 * （`applySourceAlert` 只回源，不直接写 notified）。
 */
import { get, writable } from 'svelte/store';
import { bridge } from '../bridge';
import { readStorage, writeStorage } from '../storage';
import { rememberPlaylist, type PlaylistImportResult } from './playlistSession';
import {
  defaultSourceConfig,
  reason,
  validateConfigDraft,
  upsertChannelEdit,
  removeChannelEdit,
  SOURCE_PLUGIN_ID,
  type ChannelEdit,
  type DiscoverResult,
  type DiscoveryEntry,
  type RefreshReport,
  type SourceCandidate,
  type SourceConfig,
  type SourceEntry,
} from './sourceModel';

export type SourcePhase = 'idle' | 'discovering' | 'discovered' | 'refreshing' | 'paused' | 'done' | 'error';

export interface RuntimeState {
  phase: SourcePhase;
  busy: boolean;
  paused: boolean;
  stage: string;
  done: number;
  total: number;
  error: string;
}

const CACHE_KEY = 'fluxhub.source.config.v1';
const PUSH_DEBOUNCE_MS = 400;

export const sourceConfig = writable<SourceConfig>(defaultSourceConfig());
export const sourceCandidates = writable<SourceCandidate[]>([]);
export const sourceSelected = writable<Set<string>>(new Set());
export const sourceReport = writable<RefreshReport | null>(null);
export const sourceRuntime = writable<RuntimeState>({
  phase: 'idle',
  busy: false,
  paused: false,
  stage: '',
  done: 0,
  total: 0,
  error: '',
});

/**
 * 启动一次性事件（master §4.6 启动刷新 / §6.2 崩溃恢复提示）。
 * 由 `source_config_get` 回包的 `shouldRefreshOnStart` / `pendingRefresh` 填入；
 * 前端消费后立即清除，避免多处挂载或回源拉配置时重复触发。
 * 后端另有 START_REFRESH_FIRED 做进程级兜底，两道闸不共享真值。
 */
interface StartupFlags { shouldRefresh: boolean; pending: boolean }
const startupFlags = writable<StartupFlags>({ shouldRefresh: false, pending: false });

/**
 * 「上次更新未完成」提示的展示状态：App 启动消费后置 true，源管理页显示确认条；
 * 用户点「回滚」或「忽略」时由 ackPendingRollback / dismissPendingNotice 清除并 ack 后端标记。
 */
export const sourcePendingNotice = writable<boolean>(false);

/** 后端配置缺字段时用默认值补齐（前向兼容：mock / 旧缓存）。 */
export function withDefaults(c: Partial<SourceConfig> | null | undefined): SourceConfig {
  const d = defaultSourceConfig();
  if (!c) return d;
  return {
    ...d,
    ...c,
    discovery: Array.isArray(c.discovery) ? c.discovery : [],
    sources: Array.isArray(c.sources) ? c.sources : [],
    dismissed: Array.isArray(c.dismissed) ? c.dismissed : [],
    blockHosts: Array.isArray(c.blockHosts) ? c.blockHosts : [],
    aliases: c.aliases ?? {},
    aliasRegex: Array.isArray(c.aliasRegex) ? c.aliasRegex : [],
    channelEdits: Array.isArray(c.channelEdits) ? c.channelEdits : [],
    health: Array.isArray(c.health) ? c.health : [],
    normalize: { ...d.normalize, ...(c.normalize ?? {}) },
    probe: { ...d.probe, ...(c.probe ?? {}) },
    epgAlign: { ...d.epgAlign, ...(c.epgAlign ?? {}) },
    limits: { ...d.limits, ...(c.limits ?? {}) },
  };
}

function saveCache(cfg: SourceConfig): void {
  writeStorage(CACHE_KEY, JSON.stringify(cfg));
}

function loadCache(): SourceConfig | null {
  const raw = readStorage(CACHE_KEY);
  if (!raw) return null;
  try {
    return withDefaults(JSON.parse(raw) as Partial<SourceConfig>);
  } catch {
    return null;
  }
}

/** 首帧：同步读缓存；随后与宿主对账（不覆盖未保存的修改：对账只在无 pending 时写）。 */
export function initSourceStore(): void {
  const cached = loadCache();
  if (cached) sourceConfig.set(cached);
  void reloadSourceConfig();
}

/** 回源拉配置（不直接写 notified，避免与后端真值形成两处真值）。 */
export async function reloadSourceConfig(): Promise<void> {
  try {
    const res = await bridge.sendCommand<{
      config?: Partial<SourceConfig>;
      found?: boolean;
      migrated?: boolean;
      shouldRefreshOnStart?: boolean;
      pendingRefresh?: boolean;
    }>('source_config_get', { pluginId: SOURCE_PLUGIN_ID });
    // 启动标志只在首次拉取时接收：后续回源（alert/保存后）回包可能仍为真，
    // 但已被消费，不覆盖已清空的值。
    startupFlags.update((f) => ({
      shouldRefresh: f.shouldRefresh || res?.shouldRefreshOnStart === true,
      pending: f.pending || res?.pendingRefresh === true,
    }));
    if (res?.config) {
      const next = withDefaults(res.config);
      // 有未推送的本地修改时不覆盖（不抢）。
      if (!pendingConfig) {
        sourceConfig.set(next);
        saveCache(next);
      }
    }
  } catch (e) {
    sourceRuntime.update((r) => ({ ...r, error: reason(e) }));
  }
}

let pushTimer: ReturnType<typeof setTimeout> | null = null;
let pendingConfig: SourceConfig | null = null;

/** 本地即时更新 + 400ms debounce 推送 `source_config_set`（不抢：合并连改）。 */
export function updateSourceConfig(mutator: (cfg: SourceConfig) => SourceConfig): void {
  const next = mutator(get(sourceConfig));
  sourceConfig.set(next);
  pendingConfig = next;
  if (pushTimer) clearTimeout(pushTimer);
  pushTimer = setTimeout(() => {
    void flushSourceConfig();
  }, PUSH_DEBOUNCE_MS);
}

export async function flushSourceConfig(): Promise<void> {
  if (pushTimer) {
    clearTimeout(pushTimer);
    pushTimer = null;
  }
  const cfg = pendingConfig;
  pendingConfig = null;
  if (!cfg) return;
  const draftErr = validateConfigDraft(cfg);
  if (draftErr) {
    sourceRuntime.update((r) => ({ ...r, error: draftErr }));
    return;
  }
  try {
    await bridge.sendCommand('source_config_set', { pluginId: SOURCE_PLUGIN_ID, config: cfg });
    saveCache(cfg);
  } catch (e) {
    sourceRuntime.update((r) => ({ ...r, error: reason(e) }));
  }
}

// ---------------------------------------------------------------------------
// 发现 / 刷新 / 暂停 / 回滚 / dismiss / 确认
// ---------------------------------------------------------------------------

export async function discoverSources(): Promise<void> {
  sourceRuntime.update((r) => ({
    ...r,
    phase: 'discovering',
    busy: true,
    error: '',
    stage: '',
    done: 0,
    total: 0,
  }));
  try {
    const res = await bridge.sendCommand<DiscoverResult>('source_discover', {
      pluginId: SOURCE_PLUGIN_ID,
    });
    const list = res?.candidates ?? [];
    sourceCandidates.set(list);
    const sel = new Set<string>();
    for (const c of list) if (c.selected) sel.add(c.url);
    sourceSelected.set(sel);
    sourceRuntime.update((r) => ({ ...r, phase: 'discovered', busy: false }));
    if (res?.errors?.length) {
      sourceRuntime.update((r) => ({ ...r, error: res.errors!.join('；') }));
    }
  } catch (e) {
    sourceRuntime.update((r) => ({ ...r, phase: 'error', busy: false, error: reason(e) }));
  }
}

export async function refreshSources(urls?: string[]): Promise<RefreshReport | null> {
  sourceRuntime.update((r) => ({
    ...r,
    phase: 'refreshing',
    busy: true,
    paused: false,
    error: '',
    stage: 'fetch',
    done: 0,
    total: 0,
  }));
  lastStage = '';
  lastPct = -1;
  try {
    const args: Record<string, unknown> = { pluginId: SOURCE_PLUGIN_ID };
    if (urls && urls.length > 0) args.selectedUrls = urls;
    const report = await bridge.sendCommand<RefreshReport>('source_refresh', args);
    sourceReport.set(report);
    sourceRuntime.update((r) => ({ ...r, phase: 'done', busy: false }));
    if (report?.playlist) {
      // 复用播放列表工作台：刷新产出即已发布结果（不需要再走 m3u_import）。
      rememberPlaylist({
        data: report.playlist as unknown as PlaylistImportResult,
        path: report.playlist.path,
        group: null,
        sortBy: 'original',
        query: '',
        selectedIndex: null,
        deselected: false,
      });
    }
    await reloadSourceConfig();
    return report;
  } catch (e) {
    sourceRuntime.update((r) => ({ ...r, phase: 'error', busy: false, error: reason(e) }));
    return null;
  }
}

export async function pauseSourceRefresh(): Promise<void> {
  try {
    const r = await bridge.sendCommand<{ paused?: boolean }>('source_refresh_pause', {
      pluginId: SOURCE_PLUGIN_ID,
    });
    const paused = !!r?.paused;
    sourceRuntime.update((s) => ({ ...s, paused, phase: paused ? 'paused' : s.phase }));
  } catch (e) {
    sourceRuntime.update((r) => ({ ...r, error: reason(e) }));
  }
}

export async function resumeSourceRefresh(): Promise<void> {
  try {
    const r = await bridge.sendCommand<{ paused?: boolean }>('source_refresh_resume', {
      pluginId: SOURCE_PLUGIN_ID,
    });
    const paused = !!r?.paused;
    sourceRuntime.update((s) => ({ ...s, paused, phase: paused ? s.phase : 'refreshing' }));
  } catch (e) {
    sourceRuntime.update((r) => ({ ...r, error: reason(e) }));
  }
}

export async function rollbackSources(): Promise<PlaylistImportResult | null> {
  try {
    const pl = await bridge.sendCommand<PlaylistImportResult>('source_rollback', {
      pluginId: SOURCE_PLUGIN_ID,
    });
    if (pl && !pl.preview) {
      rememberPlaylist({
        data: pl,
        path: pl.path,
        group: null,
        sortBy: 'original',
        query: '',
        selectedIndex: null,
        deselected: false,
      });
    }
    return pl;
  } catch (e) {
    sourceRuntime.update((r) => ({ ...r, error: reason(e) }));
    return null;
  }
}

export async function dismissCandidate(url: string): Promise<void> {
  try {
    await bridge.sendCommand('source_candidate_dismiss', { pluginId: SOURCE_PLUGIN_ID, url });
    sourceCandidates.update((list) => list.filter((c) => c.url !== url));
    sourceSelected.update((s) => {
      const n = new Set(s);
      n.delete(url);
      return n;
    });
  } catch (e) {
    sourceRuntime.update((r) => ({ ...r, error: reason(e) }));
  }
}

/** 确认失效提醒：后端清 `health[].notified` 并落盘 → 回源 → 徽标消失。 */
export async function ackSourceAlert(sourceId?: string): Promise<void> {
  try {
    const args: Record<string, unknown> = { pluginId: SOURCE_PLUGIN_ID };
    if (sourceId) args.sourceId = sourceId;
    await bridge.sendCommand('source_alert_ack', args);
    await reloadSourceConfig();
  } catch (e) {
    sourceRuntime.update((r) => ({ ...r, error: reason(e) }));
  }
}

export function resetSourceRuntime(): void {
  sourceRuntime.set({ phase: 'idle', busy: false, paused: false, stage: '', done: 0, total: 0, error: '' });
}

/**
 * App 级启动钩子：拉一次配置后若后端判定「本次该启动刷新」，消费标志并走既有
 * refreshSources（不另造命令）。由 App.onMount 调用一次，稍晚于 initSourceStore
 * 让首帧配置先落 store。返回是否真的触发了刷新，便于日志/提示。
 */
export async function consumeStartupRefresh(): Promise<boolean> {
  await reloadSourceConfig();
  const flags = get(startupFlags);
  if (!flags.shouldRefresh) return false;
  startupFlags.update((f) => ({ ...f, shouldRefresh: false }));
  // 不动 pending 标记：那是「上次崩溃」提示，与本次启动刷新是两个独立事件，
  // 由用户确认崩溃提示时才 ack。刷新流程自身会 mark→clear 覆盖标记。
  await refreshSources();
  return true;
}

/** 取出「上次更新未完成」标志并消费（供 App 弹提示）。 */
export function consumePendingRefresh(): boolean {
  const pending = get(startupFlags).pending;
  if (pending) startupFlags.update((f) => ({ ...f, pending: false }));
  return pending;
}

/** 确认启动类一次性提示：ackPending 让后端清未完成标记，避免下次启动重报。 */
export async function ackStartupFlags(): Promise<void> {
  try {
    await bridge.sendCommand('source_alert_ack', { pluginId: SOURCE_PLUGIN_ID, ackPending: true });
  } catch (e) {
    sourceRuntime.update((r) => ({ ...r, error: reason(e) }));
  }
}

/** 忽略「上次更新未完成」提示：清展示 + ack 后端标记（保留当前列表）。 */
export async function dismissPendingNotice(): Promise<void> {
  sourcePendingNotice.set(false);
  await ackStartupFlags();
}

// 配置编辑小工具（组件只调这里）
export function addDiscoveryEntry(kind: string, url: string): void {
  const trimmed = url.trim();
  if (!trimmed) return;
  const id = `d-${Date.now().toString(36)}`;
  updateSourceConfig((cfg) => ({
    ...cfg,
    discovery: [...cfg.discovery, { id, kind, url: trimmed, enabled: true }],
  }));
}

export function removeDiscoveryEntry(id: string): void {
  updateSourceConfig((cfg) => ({
    ...cfg,
    discovery: cfg.discovery.filter((d) => d.id !== id),
  }));
}

export function toggleDiscoveryEnabled(id: string): void {
  updateSourceConfig((cfg) => ({
    ...cfg,
    discovery: cfg.discovery.map((d) => (d.id === id ? { ...d, enabled: !d.enabled } : d)),
  }));
}

export function removeSourceEntry(id: string): void {
  updateSourceConfig((cfg) => ({
    ...cfg,
    sources: cfg.sources.filter((s) => s.id !== id),
  }));
}

/** R54：已确认源启用 / 停用（停用的源不参与刷新与发布，可保留配置）。 */
export function toggleSourceEnabled(id: string): void {
  updateSourceConfig((cfg) => ({
    ...cfg,
    sources: cfg.sources.map((s) => (s.id === id ? { ...s, enabled: !s.enabled } : s)),
  }));
}

/** R54：已确认源优先级 0–100（同分时高优先，越界收敛到区间内）。 */
export function setSourcePriority(id: string, priority: number): void {
  const p = Math.max(0, Math.min(100, Math.round(priority)));
  updateSourceConfig((cfg) => ({
    ...cfg,
    sources: cfg.sources.map((s) => (s.id === id ? { ...s, priority: p } : s)),
  }));
}

/** R54：批量启用 / 停用所有发现源。 */
export function setAllDiscoveryEnabled(enabled: boolean): void {
  updateSourceConfig((cfg) => ({
    ...cfg,
    discovery: cfg.discovery.map((d) => ({ ...d, enabled })),
  }));
}

/** R54：批量启用 / 停用所有已确认源。 */
export function setAllSourcesEnabled(enabled: boolean): void {
  updateSourceConfig((cfg) => ({
    ...cfg,
    sources: cfg.sources.map((s) => ({ ...s, enabled })),
  }));
}

/** R52：直接加入一条已确认源（Relay 中枢输出等已可信地址，无需先走发现候选）。 */
export function addSourceEntry(url: string, kind = 'm3u'): string | null {
  const trimmed = url.trim();
  if (!trimmed) return null;
  const id = `s-${Date.now().toString(36)}`;
  updateSourceConfig((cfg) => ({
    ...cfg,
    sources: [...cfg.sources, { id, url: trimmed, kind, priority: 0, enabled: true }],
  }));
  return id;
}

/** R52：撤销移除发现源（按原位置放回，重复 id 幂等跳过）。 */
export function restoreDiscoveryEntry(entry: DiscoveryEntry, index: number): void {
  updateSourceConfig((cfg) => {
    if (cfg.discovery.some((d) => d.id === entry.id)) return cfg;
    const list = cfg.discovery.slice();
    list.splice(Math.max(0, Math.min(index, list.length)), 0, { ...entry });
    return { ...cfg, discovery: list };
  });
}

/** R52：撤销移除已确认源（按原位置放回，重复 id 幂等跳过）。 */
export function restoreSourceEntry(entry: SourceEntry, index: number): void {
  updateSourceConfig((cfg) => {
    if (cfg.sources.some((s) => s.id === entry.id)) return cfg;
    const list = cfg.sources.slice();
    list.splice(Math.max(0, Math.min(index, list.length)), 0, { ...entry });
    return { ...cfg, sources: list };
  });
}

/** 保存一条频道编辑项（按 key 覆盖；400ms 内自动落盘）。 */
export function saveChannelEdit(edit: ChannelEdit): void {
  updateSourceConfig((cfg) => ({
    ...cfg,
    channelEdits: upsertChannelEdit(cfg.channelEdits, edit),
  }));
}

/** 删除一条频道编辑项（幂等）。 */
export function deleteChannelEdit(key: string): void {
  updateSourceConfig((cfg) => ({
    ...cfg,
    channelEdits: removeChannelEdit(cfg.channelEdits, key),
  }));
}

/** R56：撤销移除频道编辑项（按原位置放回，重复 key 幂等跳过）。 */
export function restoreChannelEdit(edit: ChannelEdit, index: number): void {
  updateSourceConfig((cfg) => {
    if (cfg.channelEdits.some((e) => e.key === edit.key)) return cfg;
    const list = cfg.channelEdits.slice();
    list.splice(Math.max(0, Math.min(index, list.length)), 0, { ...edit });
    return { ...cfg, channelEdits: list };
  });
}

// ---------------------------------------------------------------------------
// 事件消费（App 级 onNativeEvent 调用；rAF 合并 + 阶段/5% 去重）
// ---------------------------------------------------------------------------

let progressPending: { stage: string; done: number; total: number } | null = null;
let rafHandle: number | null = null;
let lastStage = '';
let lastPct = -1;

export function applySourceProgress(payload: { stage?: unknown; done?: unknown; total?: unknown }): void {
  progressPending = {
    stage: String(payload?.stage ?? ''),
    done: Number(payload?.done ?? 0),
    total: Number(payload?.total ?? 0),
  };
  if (rafHandle !== null) return;
  const run = () => {
    rafHandle = null;
    const p = progressPending;
    if (!p) return;
    const pct = p.total > 0 ? Math.floor((p.done / p.total) * 20) * 5 : 0;
    if (p.stage === lastStage && pct === lastPct) return;
    lastStage = p.stage;
    lastPct = pct;
    sourceRuntime.update((r) => ({ ...r, stage: p.stage, done: p.done, total: p.total }));
  };
  if (typeof requestAnimationFrame === 'function') rafHandle = requestAnimationFrame(run);
  else run();
}

/** `source:alert` 的前端职责：只回源拉配置（徽标由 notified 派生），浮层由 App 侧弹。 */
export function applySourceAlert(_payload: { level?: unknown; sourceIds?: unknown }): void {
  void reloadSourceConfig();
}
