/**
 * 直播源爬取的前端纯模型：类型、trust 映射、报告格式化、`reason()`、提醒级别映射。
 * 组件与 store 只做编排，可测的纯逻辑都放这里（沿用 marketModel 范式）。
 */

import { stripHostPrefix } from '../format';

export interface DiscoveryEntry {
  id: string;
  kind: string;
  url: string;
  enabled: boolean;
  extractRules?: string[];
}

export interface SourceEntry {
  id: string;
  url: string;
  kind: string;
  priority: number;
  enabled: boolean;
  whitelist?: boolean;
}

export interface HealthEntry {
  h: number;
  s: number;
  n: number;
  t: number;
  last_success_t?: number;
  notified: number;
}

/** 人工编辑项（对应宿主 `ChannelEdit`，camelCase；overlay 在刷新时按 key 重放）。 */
export interface ChannelEdit {
  key: string;
  renamed?: string;
  hidden?: boolean;
  pinned?: boolean;
  group?: string;
}

export interface SourceConfig {
  version: number;
  discovery: DiscoveryEntry[];
  sources: SourceEntry[];
  dismissed: string[];
  blockHosts: string[];
  allowPrivate: boolean;
  aliases: Record<string, string>;
  aliasRegex: string[];
  channelEdits: ChannelEdit[];
  health: HealthEntry[];
  normalize: { keepMaxV4: number; keepMaxV6: number; dropGroups: string[]; dropPatterns: string[]; groupOrder: string[] };
  probe: {
    enabled: boolean;
    level: string;
    contentSniff: boolean;
    tiers: number[];
    perChannelMax: number;
    hostCacheTtlMs: number;
    concurrency: number;
    intervalMs: number;
    failCodes: number[];
    frozenAfter: number;
    freezeTtlMs: number;
  };
  epgAlign: { enabled: boolean; useSubscriptionHint: boolean; logoTemplate: string };
  refreshOnStart: boolean;
  refreshOnStartTtlMs: number;
  limits: { maxBytesPerSource: number; timeoutMs: number; userAgent: string; maxPerDiscover: number };
}

export interface SourceCandidate {
  id: string;
  url: string;
  kind: string;
  label: string;
  trust: 'high' | 'medium' | 'low' | string;
  selected: boolean;
}

export interface DiscoverResult {
  candidates: SourceCandidate[];
  dismissed: string[];
  epgHints?: string[];
  errors?: string[];
}

export interface SourceReportEntry {
  url: string;
  kind: string;
  ok: boolean;
  count: number;
  latencyMs: number;
  error?: string;
}

export interface RefreshReport {
  discovered: number;
  fetched: number;
  failed: number;
  items: number;
  groups: number;
  matchedEpg: number;
  probed: number;
  probePassed: number;
  contentRejected: number;
  frozen: number;
  dismissed: number;
  hiddenByEdits: number;
  perSourceOnly: number;
  sources: SourceReportEntry[];
  elapsedMs: number;
  published: boolean;
  playlist?: {
    path: string;
    encoding: string;
    gbkDetected: boolean;
    warning: string | null;
    count: number;
    total: number;
    truncated: boolean;
    groups: Array<{ name: string; count: number }>;
    items: Array<{ index: number; id: string; title: string; url: string; group: string; logo: string | null }>;
  };
}

/** 与宿主 `plugins/source_iptv.rs` 的 PLUGIN_ID 一致。 */
export const SOURCE_PLUGIN_ID = 'com.fluxhub.source.iptv';

export const TRUST_LABEL: Record<string, string> = {
  high: '高可信',
  medium: '中可信',
  low: '低可信',
};

export function trustLabel(trust: string): string {
  return TRUST_LABEL[trust] ?? trust;
}

/** 源类型下拉（8 类输入格式）。 */
export const DISCOVERY_KINDS: Array<{ kind: string; label: string }> = [
  { kind: 'm3u', label: 'M3U 订阅' },
  { kind: 'm3u_gz', label: 'M3U.gz 订阅' },
  { kind: 'txt', label: 'TXT 列表（频道名,URL）' },
  { kind: 'subscribe_json', label: '订阅 JSON（liveSources）' },
  { kind: 'tvbox', label: 'TVBox JSON' },
  { kind: 'github', label: 'GitHub 仓库/文件' },
  { kind: 'page', label: '聚合页（正则提取）' },
  { kind: 'epg_hint', label: 'EPG 提示（x-tvg-url）' },
];

/** 默认配置与宿主 `SourceConfig::default()` 对齐（首帧缓存未命中时先展示它）。 */
export function defaultSourceConfig(): SourceConfig {
  return {
    version: 2,
    discovery: [],
    sources: [],
    dismissed: [],
    blockHosts: [],
    allowPrivate: false,
    aliases: {},
    aliasRegex: [],
    channelEdits: [],
    health: [],
    normalize: {
      keepMaxV4: 3,
      keepMaxV6: 2,
      dropGroups: [],
      dropPatterns: ['无信号', '广告'],
      groupOrder: [],
    },
    probe: {
      enabled: true,
      level: 'L1',
      contentSniff: true,
      tiers: [500, 2000],
      perChannelMax: 5,
      hostCacheTtlMs: 300000,
      concurrency: 4,
      intervalMs: 200,
      failCodes: [403, 404, 502, 503],
      frozenAfter: 3,
      freezeTtlMs: 86400000,
    },
    epgAlign: {
      enabled: true,
      useSubscriptionHint: false,
      logoTemplate: 'https://live.fanmingming.cn/tv/{}.png',
    },
    refreshOnStart: false,
    refreshOnStartTtlMs: 43200000,
    limits: {
      maxBytesPerSource: 33554432,
      timeoutMs: 15000,
      userAgent: 'FluxHub/0.6',
      maxPerDiscover: 100,
    },
  };
}

/** 剥掉 `source_*:` 前缀（实现与 EpgGrid 的 `reason` 同为 `format.stripHostPrefix`）。 */
export function reason(error: unknown): string {
  return stripHostPrefix(error, /^source_\w+:\s*/);
}

/** 报告一行摘要（报告条主文案）。 */
export function formatReport(r: RefreshReport | null): string {
  if (!r) return '';
  const base = `已采集 ${r.fetched}/${r.fetched + r.failed} 源 · 条目 ${r.items} · 分组 ${r.groups}`;
  if (r.failed > 0) return `${base} · 失败 ${r.failed}`;
  return base;
}

/** 失效提醒级别 → 文案（徽标/浮层共用，文字+颜色双编码）。 */
export function alertText(level: number): string {
  if (level >= 2) return '全部源失效';
  if (level === 1) return '部分源失效';
  return '';
}

export function alertDetail(level: number): string {
  if (level >= 2) return '已保留上一版列表，请检查源后在源管理页确认';
  if (level === 1) return '有源失效且存在独有频道，请检查并在源管理页确认';
  return '';
}

/** 从 `health[].notified` 派生徽标（纯函数：不建第二真值）。 */
export function badgeFromConfig(cfg: SourceConfig | null): { count: number; level: number } {
  if (!cfg?.health?.length) return { count: 0, level: 0 };
  const flagged = cfg.health.filter((h) => h.notified > 0);
  if (flagged.length === 0) return { count: 0, level: 0 };
  return { count: flagged.length, level: Math.max(...flagged.map((h) => h.notified)) };
}

/** 编辑项展示名：改名优先，否则显示 channel key。 */
export function channelEditLabel(e: ChannelEdit): string {
  return e.renamed?.trim() || e.key;
}

/** 编辑项的可读标记（改名 / 隐藏 / 置顶 / 分组），供列表与探针共用。 */
export function channelEditTags(e: ChannelEdit): string[] {
  const tags: string[] = [];
  if (e.renamed?.trim()) tags.push('改名');
  if (e.hidden) tags.push('隐藏');
  if (e.pinned) tags.push('置顶');
  if (e.group?.trim()) tags.push('分组');
  return tags;
}

/** 从最近一次刷新的 playlist 提取可选频道（按 id 去重，带 title/group 供展示）。 */
export function channelOptions(report: RefreshReport | null): Array<{ key: string; title: string; group: string }> {
  const items = report?.playlist?.items ?? [];
  const seen = new Set<string>();
  const out: Array<{ key: string; title: string; group: string }> = [];
  for (const it of items) {
    const key = String(it?.id ?? '').trim();
    if (!key || seen.has(key)) continue;
    seen.add(key);
    out.push({ key, title: it.title, group: it.group });
  }
  return out;
}

/** 规范化一条编辑项：key 必填、空字段省略（与后端 serde(default) 同口径）；无效返回 null。 */
export function normalizeChannelEdit(raw: {
  key?: unknown; renamed?: unknown; hidden?: unknown; pinned?: unknown; group?: unknown;
}): ChannelEdit | null {
  const key = String(raw?.key ?? '').trim();
  if (!key) return null;
  const renamed = String(raw?.renamed ?? '').trim();
  const group = String(raw?.group ?? '').trim();
  const out: ChannelEdit = { key };
  if (renamed) out.renamed = renamed;
  if (group) out.group = group;
  if (raw?.hidden === true) out.hidden = true;
  if (raw?.pinned === true) out.pinned = true;
  return out;
}

/** 按 key upsert（覆盖同 key 的旧项，保持其余顺序）。 */
export function upsertChannelEdit(edits: ChannelEdit[], edit: ChannelEdit): ChannelEdit[] {
  const idx = edits.findIndex((e) => e.key === edit.key);
  if (idx < 0) return [...edits, edit];
  const next = edits.slice();
  next[idx] = edit;
  return next;
}

/** 按 key 删除（不存在时返回原数组，幂等）。 */
export function removeChannelEdit(edits: ChannelEdit[], key: string): ChannelEdit[] {
  if (!edits.some((e) => e.key === key)) return edits;
  return edits.filter((e) => e.key !== key);
}

/** 校验要保存的配置（与宿主同口径的最小前端预检；宿主会再校验一遍）。 */
export function validateConfigDraft(cfg: SourceConfig): string | null {
  if (cfg.normalize.keepMaxV4 < 1 || cfg.normalize.keepMaxV4 > 10) return 'keepMaxV4 必须在 1..10';
  if (cfg.normalize.keepMaxV6 < 1 || cfg.normalize.keepMaxV6 > 10) return 'keepMaxV6 必须在 1..10';
  if (cfg.probe.perChannelMax < 1 || cfg.probe.perChannelMax > 20) return 'perChannelMax 必须在 1..20';
  if (cfg.probe.concurrency < 1 || cfg.probe.concurrency > 16) return 'concurrency 必须在 1..16';
  if (cfg.refreshOnStartTtlMs < 60000 || cfg.refreshOnStartTtlMs > 604800000) {
    return 'refreshOnStartTtlMs 必须在 60000..604800000';
  }
  return null;
}

export const STAGE_LABEL: Record<string, string> = {
  fetch: '采集',
  probe: '验效',
  merge: '择优',
  overlay: '编辑',
  publish: '发布',
};
