/**
 * 点播源（vodhub，内置 `com.acme.vodhub`）前端唯一入口（ vod.md §5.5，P2c ）。
 *
 * - 配置存 `plugin_config`（≤ 32 KiB），读写复用既有 `plugin_config_get/set`；
 * - 7 条 `source_vod_*` 是壳侧命令（不在 `SHARED_COMMANDS`），本 store 只做参数/回包适配，
 *   **不伪造成功**：命令失败原样抛出错误文本（`E_SOURCE_*: …`），由页面显示；
 * - 与直播源爬取完全独立（P1-5 边界）：本文件不触碰直播源爬取的状态与命令；
 * - 不新增定时器；片库只是壳侧进程内投影（不落盘），这里只缓存最近一次回包。
 */
import { get, writable } from 'svelte/store';
import { bridge } from '../bridge';
import { formatDuration } from '../format';
import type { WatchItem } from './watchStore';

export const VOD_PLUGIN_ID = 'com.acme.vodhub';
export const VOD_CONFIG_VERSION = 1;
/** 与 `vodhub::CONFIG_MAX_BYTES` / `host_api::PLUGIN_CONFIG_MAX_BYTES` 一致（32 KiB）。 */
export const VOD_CONFIG_MAX_BYTES = 32 * 1024;
export const VOD_BRANDS = ['xtream', 'libretv', 'tvbox'] as const;
/** 首屏海报卡渲染上限（Xtream 列表一次回全量，上万条不能一次挂进 DOM）。 */
export const VOD_PAGE_SIZE = 60;

// ---------------------------------------------------------------------------
// 配置 schema（与 `src-tauri/src/plugins/vodhub.rs` camelCase 一一对应）
// ---------------------------------------------------------------------------

export interface VodSourceEntry {
  id: string;
  brand: string;
  baseUrl: string;
  username: string;
  password: string;
  /** BoxJS 脚本源码（仅 tvbox 品牌使用；内核 QuickJS 执行）。 */
  script: string;
  label: string;
  priority: number;
  enabled: boolean;
}

export interface VodDiscoveryEntry {
  id: string;
  kind: string;
  url: string;
  enabled: boolean;
  extractRules: string[];
}

export interface VodProbeConfig {
  enabled: boolean;
  sampleSize: number;
  concurrency: number;
  intervalMs: number;
  timeoutMs: number;
}

export interface VodDedupConfig {
  mergeByTitle: boolean;
  priorityWeights: Record<string, number>;
}

export interface VodLimitsConfig {
  maxBytesPerSource: number;
  userAgent: string;
}

export interface VodHubConfig {
  version: number;
  sources: VodSourceEntry[];
  discovery: VodDiscoveryEntry[];
  dismissed: string[];
  probe: VodProbeConfig;
  dedup: VodDedupConfig;
  limits: VodLimitsConfig;
}

export function defaultVodConfig(): VodHubConfig {
  return {
    version: VOD_CONFIG_VERSION,
    sources: [],
    discovery: [],
    dismissed: [],
    probe: { enabled: true, sampleSize: 12, concurrency: 4, intervalMs: 200, timeoutMs: 15000 },
    dedup: { mergeByTitle: false, priorityWeights: { source: 3, category: 1 } },
    limits: { maxBytesPerSource: 33554432, userAgent: 'FluxHub/0.6' },
  };
}

// ---------------------------------------------------------------------------
// 回包类型（壳侧 JSON 形状）
// ---------------------------------------------------------------------------

export interface VodCandidate {
  key: string;
  brand: string;
  baseUrl: string;
  username: string;
  password: string;
  label: string;
  from: string;
}

export interface VodDiscoveryError {
  entryId: string;
  code: string;
  message: string;
}

export interface DiscoverReport {
  candidates: VodCandidate[];
  dismissed: string[];
  errors: VodDiscoveryError[];
}

export interface VodProbe {
  id: string;
  brand: string;
  label: string;
  ok: boolean;
  categories: string[];
  sampleCount: number;
  latencyMs: number;
  code?: string | null;
  message?: string | null;
}

export interface ProbeReport {
  probes: VodProbe[];
  elapsedMs: number;
}

export interface VodLibrarySource {
  id: string;
  brand: string;
  label: string;
  categories: string[];
  itemCount: number;
}

export interface VodLibrary {
  sources: VodLibrarySource[];
  activeSourceId: string | null;
}

export interface VodCommitFailure {
  id: string;
  code: string;
  message: string;
}

export interface CommitReport {
  committed: number;
  libraries: VodLibrary;
  failed: VodCommitFailure[];
  elapsedMs: number;
}

export interface VodItem {
  id: string;
  kind?: string;
  title: string;
  url: string;
  group?: string | null;
  logo?: string | null;
  needResolve?: boolean;
  /** 条目所属源（跨源搜索必带；列表回包顶层也有 sourceId）。 */
  sourceId?: string;
}

export interface VodPage {
  items: VodItem[];
  page: number;
  hasMore: boolean;
  total?: number | null;
  sourceId?: string;
}

export interface VodSearchError {
  sourceId: string;
  code: string;
  message: string;
}

export interface VodSearchPage extends VodPage {
  errors?: VodSearchError[];
  sources?: number;
}

export interface VodMeta {
  id: string;
  title: string;
  plot?: string | null;
  year?: string | null;
  poster?: string | null;
  group?: string | null;
  episodeCount?: number | null;
}

export interface VodEpisode {
  id: string;
  series_id?: string;
  title: string;
  season: number;
  number: number;
  url: string;
  need_resolve?: boolean;
}

export interface VodDetail {
  meta: VodMeta;
  episodes: VodEpisode[];
}

export interface VodPlayTarget {
  url: string;
  headers: [string, string][];
}

/** `source_vod_resolve` 的 `target`（R4）：`item` 与 `episode` 二选一，判别字段固定 `type`。 */
export type VodResolveTarget =
  | { type: 'item'; item: Record<string, unknown> }
  | { type: 'episode'; episode: Record<string, unknown>; seriesId?: string; title?: string };

// ---------------------------------------------------------------------------
// 归一 / 校验（镜像 `vodhub.rs` 的 parse_config / validate_config）
// ---------------------------------------------------------------------------

function msgOf(error: unknown): string {
  return String((error as Error)?.message ?? error);
}

function asObj(v: unknown): Record<string, unknown> {
  return v && typeof v === 'object' && !Array.isArray(v) ? (v as Record<string, unknown>) : {};
}
function strOr(v: unknown, fallback = ''): string {
  return typeof v === 'string' ? v : fallback;
}
function boolOr(v: unknown, fallback: boolean): boolean {
  return typeof v === 'boolean' ? v : fallback;
}
function intOr(v: unknown, fallback: number): number {
  const n = Number(v);
  return Number.isFinite(n) ? Math.trunc(n) : fallback;
}

/** 宿主/JSON 文本 → 完整配置（缺省字段按 Rust serde default 补齐；非法值保留原样交给 validate 拒收）。 */
export function normalizeVodConfig(raw: unknown): VodHubConfig {
  const d = defaultVodConfig();
  const o = asObj(raw);
  const sources: VodSourceEntry[] = (Array.isArray(o.sources) ? o.sources : []).map((x) => {
    const s = asObj(x);
    return {
      id: strOr(s.id),
      brand: strOr(s.brand, 'xtream').toLowerCase() || 'xtream',
      baseUrl: strOr(s.baseUrl),
      username: strOr(s.username),
      password: strOr(s.password),
      script: strOr(s.script),
      label: strOr(s.label),
      priority: intOr(s.priority, 0),
      enabled: boolOr(s.enabled, true),
    };
  });
  const discovery: VodDiscoveryEntry[] = (Array.isArray(o.discovery) ? o.discovery : []).map((x) => {
    const e = asObj(x);
    return {
      id: strOr(e.id),
      kind: strOr(e.kind, 'subscribe_json'),
      url: strOr(e.url),
      enabled: boolOr(e.enabled, true),
      extractRules: (Array.isArray(e.extractRules) ? e.extractRules : [])
        .filter((r): r is string => typeof r === 'string'),
    };
  });
  const probeIn = asObj(o.probe);
  const probe: VodProbeConfig = {
    enabled: boolOr(probeIn.enabled, d.probe.enabled),
    sampleSize: intOr(probeIn.sampleSize, d.probe.sampleSize),
    concurrency: intOr(probeIn.concurrency, d.probe.concurrency),
    intervalMs: intOr(probeIn.intervalMs, d.probe.intervalMs),
    timeoutMs: intOr(probeIn.timeoutMs, d.probe.timeoutMs),
  };
  const dedupIn = asObj(o.dedup);
  const weightsIn = asObj(dedupIn.priorityWeights);
  const weights: Record<string, number> = {};
  for (const [k, v] of Object.entries(weightsIn)) {
    const n = Number(v);
    if (Number.isFinite(n)) weights[k] = Math.trunc(n);
  }
  const dedup: VodDedupConfig = {
    mergeByTitle: boolOr(dedupIn.mergeByTitle, d.dedup.mergeByTitle),
    priorityWeights: Object.keys(weights).length ? weights : d.dedup.priorityWeights,
  };
  const limitsIn = asObj(o.limits);
  const limits: VodLimitsConfig = {
    maxBytesPerSource: intOr(limitsIn.maxBytesPerSource, d.limits.maxBytesPerSource),
    userAgent: strOr(limitsIn.userAgent, d.limits.userAgent),
  };
  return {
    version: VOD_CONFIG_VERSION,
    sources,
    discovery,
    dismissed: (Array.isArray(o.dismissed) ? o.dismissed : []).filter((x): x is string => typeof x === 'string'),
    probe,
    dedup,
    limits,
  };
}

/** 紧凑 JSON 的 UTF-8 字节数（与 Rust `String::len()` 同口径，中文按字节计）。 */
export function configBytes(cfg: unknown): number {
  return new TextEncoder().encode(JSON.stringify(cfg)).length;
}

/** 整份校验（不改只报）：返回空串 = 通过；非空 = 第一条错误（与 `vodhub::validate_config` 同规则）。 */
export function validateVodConfig(cfg: VodHubConfig): string {
  const ids = new Set<string>();
  for (const s of cfg.sources) {
    const id = String(s.id ?? '').trim();
    if (!id) return 'source id 不能为空';
    if (ids.has(id)) return `source id 重复：${id}`;
    ids.add(id);
    const brand = String(s.brand ?? '').toLowerCase();
    if (!(VOD_BRANDS as readonly string[]).includes(brand)) return `source ${id} brand 不支持：${s.brand}`;
    const base = String(s.baseUrl ?? '').trim();
    if (!base) return `source ${id} baseUrl 为空`;
    if (!(base.startsWith('http://') || base.startsWith('https://'))) {
      return `source ${id} baseUrl 必须是 http(s) 地址`;
    }
    if (!Number.isInteger(s.priority) || s.priority < 0 || s.priority > 100) {
      return `source ${id} priority 必须在 0..=100`;
    }
  }
  const dids = new Set<string>();
  let regexCount = 0;
  for (const d of cfg.discovery) {
    const id = String(d.id ?? '').trim();
    if (!id) return 'discovery id 不能为空';
    if (dids.has(id)) return `discovery id 重复：${id}`;
    dids.add(id);
    if (d.kind !== 'subscribe_json' && d.kind !== 'cms_home') {
      return `discovery ${id} kind 不支持：${d.kind}`;
    }
    const url = String(d.url ?? '').trim();
    if (!(url.startsWith('http://') || url.startsWith('https://'))) {
      return `discovery ${id} url 必须是 http(s) 地址`;
    }
    for (const r of d.extractRules ?? []) {
      if (!r) return '正则不能为空';
      if (r.length > 200) return `正则过长（${r.length} > 200 字符）`;
      try {
        new RegExp(r);
      } catch (error) {
        return `正则编译失败：${r}（${msgOf(error)}）`;
      }
      regexCount += 1;
    }
  }
  if (regexCount > 50) return '正则总条数超过 50';
  const p = cfg.probe;
  if (!Number.isInteger(p.sampleSize) || p.sampleSize < 1 || p.sampleSize > 100) {
    return 'probe.sampleSize 必须在 1..=100';
  }
  if (!Number.isInteger(p.concurrency) || p.concurrency < 1 || p.concurrency > 16) {
    return 'probe.concurrency 必须在 1..=16';
  }
  if (!Number.isFinite(p.intervalMs) || p.intervalMs < 0 || p.intervalMs > 5000) {
    return 'probe.intervalMs 必须在 0..=5000';
  }
  if (!Number.isFinite(p.timeoutMs) || p.timeoutMs < 3000 || p.timeoutMs > 120000) {
    return 'probe.timeoutMs 必须在 3000..=120000';
  }
  const l = cfg.limits;
  if (!Number.isFinite(l.maxBytesPerSource) || l.maxBytesPerSource < 4096 || l.maxBytesPerSource > 33554432) {
    return 'limits.maxBytesPerSource 必须在 4096..=33554432';
  }
  const ua = String(l.userAgent ?? '');
  if (!ua.trim() || ua.length > 200) return 'limits.userAgent 不能为空且不超过 200 字符';
  const bytes = configBytes(cfg);
  if (bytes > VOD_CONFIG_MAX_BYTES) {
    return `配置超过上限（${bytes} > ${VOD_CONFIG_MAX_BYTES} 字节）`;
  }
  return '';
}

// ---------------------------------------------------------------------------
// 长生命周期状态
// ---------------------------------------------------------------------------

export const vodConfig = writable<VodHubConfig>(defaultVodConfig());
export const vodConfigLoaded = writable(false);
export const vodProbes = writable<VodProbe[]>([]);
export const vodProbeElapsed = writable(0);
export const vodDiscoverReport = writable<DiscoverReport | null>(null);
/** 片库（壳侧进程内投影的最近一次回包；重启/重建后为空，需要重新探活入库）。 */
export const vodLibrary = writable<VodLibrary>({ sources: [], activeSourceId: null });

export interface VodBrowseState {
  /** 当前浏览的片库源 id（'' = 跟随片库 activeSourceId）。 */
  sourceId: string;
  /** '' = 默认（Xtream 取电影；LibreTV 全部）；'series' = Xtream 剧集总表。 */
  category: string;
  items: VodItem[];
  page: number;
  hasMore: boolean;
  total: number;
  /** 已渲染条数（客户端分片，避免一次挂上万张卡）。 */
  shown: number;
  loading: boolean;
  error: string;
}

const initialBrowse: VodBrowseState = {
  sourceId: '',
  category: '',
  items: [],
  page: 1,
  hasMore: false,
  total: 0,
  shown: 0,
  loading: false,
  error: '',
};

export const vodBrowse = writable<VodBrowseState>(initialBrowse);

export interface VodSearchState {
  active: boolean;
  kw: string;
  items: VodItem[];
  page: number;
  hasMore: boolean;
  total: number;
  shown: number;
  errors: VodSearchError[];
  loading: boolean;
  error: string;
}

const initialSearch: VodSearchState = {
  active: false,
  kw: '',
  items: [],
  page: 1,
  hasMore: false,
  total: 0,
  shown: 0,
  errors: [],
  loading: false,
  error: '',
};

export const vodSearch = writable<VodSearchState>(initialSearch);

// ---------------------------------------------------------------------------
// 命令封装（7 条 source_vod_* + plugin_config_get/set）
// ---------------------------------------------------------------------------

/** 读点播配置（未配过 = 内置默认）；失败抛出（调用方显示），不改状态。 */
export async function readVodConfig(): Promise<VodHubConfig> {
  const r = await bridge.sendCommand<{ config?: Record<string, unknown> | null }>(
    'plugin_config_get',
    { pluginId: VOD_PLUGIN_ID },
  );
  const cfg = normalizeVodConfig(r?.config ?? null);
  vodConfig.set(cfg);
  vodConfigLoaded.set(true);
  return cfg;
}

/** 整份保存（先本地校验，非法不发命令）；成功后才更新本地状态。 */
export async function saveVodConfig(cfg: VodHubConfig): Promise<void> {
  const err = validateVodConfig(cfg);
  if (err) throw new Error(err);
  await bridge.sendCommand('plugin_config_set', { pluginId: VOD_PLUGIN_ID, config: cfg });
  vodConfig.set(normalizeVodConfig(JSON.parse(JSON.stringify(cfg))));
  vodConfigLoaded.set(true);
}

/** 展开启用的发现源（只读、不入库）；失败抛出。 */
export async function discoverVodSources(): Promise<DiscoverReport> {
  const r = await bridge.sendCommand<DiscoverReport>('source_vod_discover', { pluginId: VOD_PLUGIN_ID });
  const rep: DiscoverReport = {
    candidates: Array.isArray(r?.candidates) ? r.candidates : [],
    dismissed: Array.isArray(r?.dismissed) ? r.dismissed : [],
    errors: Array.isArray(r?.errors) ? r.errors : [],
  };
  vodDiscoverReport.set(rep);
  return rep;
}

/** 探活（`selectedIds` 省略 = 全部启用源；只读、不动片库）。 */
export async function probeVodSources(selectedIds?: string[]): Promise<ProbeReport> {
  const args: Record<string, unknown> = { pluginId: VOD_PLUGIN_ID };
  if (selectedIds && selectedIds.length > 0) args.selectedIds = selectedIds;
  const r = await bridge.sendCommand<ProbeReport>('source_vod_probe', args);
  const rep: ProbeReport = {
    probes: Array.isArray(r?.probes) ? r.probes : [],
    elapsedMs: Number(r?.elapsedMs ?? 0) || 0,
  };
  vodProbes.set(rep.probes);
  vodProbeElapsed.set(rep.elapsedMs);
  return rep;
}

/** 入库（探活成功的源才写片库投影；全失败片库不变）；成功后同步 `vodLibrary`。 */
export async function commitVodSources(selectedIds: string[]): Promise<CommitReport> {
  const r = await bridge.sendCommand<CommitReport>('source_vod_commit', {
    pluginId: VOD_PLUGIN_ID,
    selectedIds,
  });
  const lib: VodLibrary = {
    sources: Array.isArray(r?.libraries?.sources) ? r.libraries.sources : [],
    activeSourceId: r?.libraries?.activeSourceId ?? null,
  };
  const rep: CommitReport = {
    committed: Number(r?.committed ?? 0) || 0,
    libraries: lib,
    failed: Array.isArray(r?.failed) ? r.failed : [],
    elapsedMs: Number(r?.elapsedMs ?? 0) || 0,
  };
  if (rep.committed > 0) vodLibrary.set(lib);
  return rep;
}

/** 列表（某一源，`sourceId` 省略跟随片库默认源）→ 重置浏览状态；失败写入 `error`。
 *  请求序号：快速切源/切分类时晚到的旧回包直接丢弃，不覆盖新选择。 */
let browseSeq = 0;
let searchSeq = 0;

export async function loadVodBrowse(override?: { sourceId?: string; category?: string }): Promise<void> {
  const seq = ++browseSeq;
  const cur = get(vodBrowse);
  const sourceId = override?.sourceId ?? cur.sourceId;
  const category = override?.category ?? cur.category;
  vodBrowse.set({ ...initialBrowse, sourceId, category, loading: true });
  try {
    const args: Record<string, unknown> = { pluginId: VOD_PLUGIN_ID, page: 1 };
    if (sourceId) args.sourceId = sourceId;
    if (category) args.category = category;
    const r = await bridge.sendCommand<VodPage>('source_vod_list', args);
    if (seq !== browseSeq) return;
    const items = Array.isArray(r?.items) ? r.items : [];
    vodBrowse.set({
      sourceId: r?.sourceId || sourceId,
      category,
      items,
      page: Number(r?.page ?? 1) || 1,
      hasMore: r?.hasMore === true,
      total: Number(r?.total ?? items.length) || 0,
      shown: Math.min(VOD_PAGE_SIZE, items.length),
      loading: false,
      error: '',
    });
  } catch (error) {
    if (seq !== browseSeq) return;
    vodBrowse.update((s) => ({ ...s, items: [], total: 0, hasMore: false, shown: 0, loading: false, error: msgOf(error) }));
  }
}

/** 片库重排后（入库/切源）回到默认源第一页。 */
export async function reloadVodBrowseFromLibrary(): Promise<void> {
  await loadVodBrowse({ sourceId: '', category: '' });
}

/** 加载更多：先在已取回条目里多露 60 条；露完了且 `hasMore` 才再拉下一页（LibreTV 分页）。 */
export async function showMoreVodBrowse(): Promise<void> {
  const s = get(vodBrowse);
  if (s.loading || s.error) return;
  if (s.items.length > s.shown) {
    vodBrowse.update((x) => ({ ...x, shown: Math.min(x.shown + VOD_PAGE_SIZE, x.items.length) }));
    return;
  }
  if (!s.hasMore) return;
  const seq = browseSeq;
  vodBrowse.update((x) => ({ ...x, loading: true }));
  try {
    const args: Record<string, unknown> = { pluginId: VOD_PLUGIN_ID, page: s.page + 1 };
    if (s.sourceId) args.sourceId = s.sourceId;
    if (s.category) args.category = s.category;
    const r = await bridge.sendCommand<VodPage>('source_vod_list', args);
    if (seq !== browseSeq) return;
    const more = Array.isArray(r?.items) ? r.items : [];
    vodBrowse.update((x) => {
      const items = [...x.items, ...more];
      return {
        ...x,
        items,
        page: Number(r?.page ?? x.page + 1) || x.page + 1,
        hasMore: r?.hasMore === true,
        total: Number(r?.total ?? x.total) || x.total,
        shown: Math.min(x.shown + VOD_PAGE_SIZE, items.length),
        loading: false,
      };
    });
  } catch (error) {
    if (seq !== browseSeq) return;
    vodBrowse.update((x) => ({ ...x, loading: false, error: msgOf(error) }));
  }
}

/** 跨源搜索第 1 页（空关键字 = 清空搜索）；失败写入 `error`。 */
export async function runVodSearch(kw: string): Promise<void> {
  const q = kw.trim();
  if (!q) {
    clearVodSearch();
    return;
  }
  const seq = ++searchSeq;
  vodSearch.set({ ...initialSearch, active: true, kw: q, loading: true });
  try {
    const r = await bridge.sendCommand<VodSearchPage>('source_vod_search', { pluginId: VOD_PLUGIN_ID, kw: q, page: 1 });
    if (seq !== searchSeq) return;
    const items = Array.isArray(r?.items) ? r.items : [];
    vodSearch.set({
      active: true,
      kw: q,
      items,
      page: Number(r?.page ?? 1) || 1,
      hasMore: r?.hasMore === true,
      total: Number(r?.total ?? items.length) || 0,
      shown: Math.min(VOD_PAGE_SIZE, items.length),
      errors: Array.isArray(r?.errors) ? r.errors : [],
      loading: false,
      error: '',
    });
  } catch (error) {
    if (seq !== searchSeq) return;
    vodSearch.update((s) => ({ ...s, items: [], total: 0, hasMore: false, shown: 0, loading: false, error: msgOf(error) }));
  }
}

/** 搜索结果加载更多（同 `showMoreVodBrowse` 口径）。 */
export async function showMoreVodSearch(): Promise<void> {
  const s = get(vodSearch);
  if (s.loading || s.error || !s.active) return;
  if (s.items.length > s.shown) {
    vodSearch.update((x) => ({ ...x, shown: Math.min(x.shown + VOD_PAGE_SIZE, x.items.length) }));
    return;
  }
  if (!s.hasMore) return;
  const seq = searchSeq;
  vodSearch.update((x) => ({ ...x, loading: true }));
  try {
    const r = await bridge.sendCommand<VodSearchPage>('source_vod_search', {
      pluginId: VOD_PLUGIN_ID,
      kw: s.kw,
      page: s.page + 1,
    });
    if (seq !== searchSeq) return;
    const more = Array.isArray(r?.items) ? r.items : [];
    vodSearch.update((x) => {
      const items = [...x.items, ...more];
      return {
        ...x,
        items,
        page: Number(r?.page ?? x.page + 1) || x.page + 1,
        hasMore: r?.hasMore === true,
        total: Number(r?.total ?? x.total) || x.total,
        shown: Math.min(x.shown + VOD_PAGE_SIZE, items.length),
        errors: Array.isArray(r?.errors) ? r.errors : x.errors,
        loading: false,
      };
    });
  } catch (error) {
    if (seq !== searchSeq) return;
    vodSearch.update((x) => ({ ...x, loading: false, error: msgOf(error) }));
  }
}

export function clearVodSearch(): void {
  // 作废在途搜索/翻页回包：清空后不应被晚到的旧结果把搜索态「复活」。
  searchSeq += 1;
  vodSearch.set({ ...initialSearch });
}

/** 详情（`{meta, episodes[]}`）；失败抛出。 */
export async function fetchVodDetail(sourceId: string, id: string): Promise<VodDetail> {
  const r = await bridge.sendCommand<VodDetail>('source_vod_detail', {
    pluginId: VOD_PLUGIN_ID,
    sourceId,
    id,
  });
  return {
    meta: r?.meta ?? { id, title: '' },
    episodes: Array.isArray(r?.episodes) ? r.episodes : [],
  };
}

/** 解析播放地址（`item` 直解 / `episode` 经适配再解）；失败抛出。 */
export async function resolveVodTarget(sourceId: string, target: VodResolveTarget): Promise<VodPlayTarget> {
  const r = await bridge.sendCommand<VodPlayTarget>('source_vod_resolve', {
    pluginId: VOD_PLUGIN_ID,
    sourceId,
    target,
  });
  const url = String(r?.url ?? '');
  if (!url) throw new Error('source_vod_resolve: 没有返回可播放地址');
  const headers: [string, string][] = Array.isArray(r?.headers)
    ? r.headers
        .filter((h): h is [string, string] => Array.isArray(h) && h.length === 2 && typeof h[0] === 'string' && typeof h[1] === 'string')
    : [];
  return { url, headers };
}

// ---------------------------------------------------------------------------
// 纯函数：展示口径 / 下一集（D14）/ 观看记录匹配（R5）
// ---------------------------------------------------------------------------

/** 分集标签：`title` 非空用 `title`，否则 `S{season}E{number}`。 */
export function vodEpisodeLabel(ep: Pick<VodEpisode, 'title' | 'season' | 'number'>): string {
  const t = String(ep.title ?? '').trim();
  return t || `S${ep.season}E${ep.number}`;
}

/** D14：当前集在分集列表里的下一集；已是最后一集 / 不在列表 → null。 */
export function vodNextEpisode(episodes: VodEpisode[], currentId: string): VodEpisode | null {
  const idx = episodes.findIndex((e) => e.id === currentId);
  if (idx < 0 || idx + 1 >= episodes.length) return null;
  return episodes[idx + 1];
}

/** 某分集的观看记录（R5：`vodhub::{sourceId}::{episodeId}`，只按当前集匹配、不串集）。 */
export function vodWatchForEpisode(history: WatchItem[], sourceId: string, episodeId: string): WatchItem | null {
  if (!sourceId || !episodeId) return null;
  return history.find((w) => w.sourceId === sourceId && w.episodeId === episodeId) ?? null;
}

/** 电影（无分集）的观看记录：上下文里 `seriesId = item.id`、`episodeId` 为空。 */
export function vodWatchForMovie(history: WatchItem[], sourceId: string, mediaId: string): WatchItem | null {
  if (!sourceId || !mediaId) return null;
  return history.find((w) => w.sourceId === sourceId && w.seriesId === mediaId && !w.episodeId) ?? null;
}

/** 观看记录的一份可读进度文案（与时间轴右栏同措辞）。 */
export function vodWatchProgressText(w: Pick<WatchItem, 'positionMs' | 'durationMs' | 'finished'>): string {
  if (w.finished) return '已看完 · 再点从头播';
  const pos = Math.max(0, Number(w.positionMs) || 0);
  const dur = Math.max(0, Number(w.durationMs) || 0);
  if (dur > 0) return `已看 ${Math.min(100, Math.round((pos * 100) / dur))}%`;
  return `已看 ${formatDuration(pos)}`;
}
