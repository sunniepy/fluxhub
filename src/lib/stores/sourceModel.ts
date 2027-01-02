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

/**
 * 中枢对一条变更的字段级说明（R87）。
 *
 * `fields` 为空不是「没变」：`op === 'delete'` 时是整条下线，`op === 'upsert'` 时是
 * 中枢说改了但说不清哪项（delete / 新增 / 老库升级后的首变都会这样）。
 */
export interface CatalogFieldNote {
  id: string;
  op: string;
  fields: string[];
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
  /** R70：拿到中枢线路结论的条数（只有 catalog 源会给）。 */
  relayHinted: number;
  /** R70：其中中枢判 bad 的条数。 */
  relayBad: number;
  /** R70：中枢判 bad、本机探活却通过的条数——大于 0 说明中枢那台的判断在本机不成立。 */
  relayBeatsHint: number;
  /** R85：本次走了几次 Relay 目录增量（0 = 全量兜底或没配 catalog 源）。 */
  catalogDelta: number;
  /** R85：同步到的中枢目录版本（0 = 只有 `/sub/catalog.json` 全量，没有版本信息）。 */
  catalogRev: number;
  /** R85：本机目录快照的线路行数。 */
  catalogLines: number;
  catalogUpserted: number;
  catalogDeleted: number;
  /**
   * R87：中枢给出的字段级说明，**结构化**（`{id, op, fields}` 列表，按 id 排序）。
   *
   * v1 版这里是一行机器串（`rh:A|G:status; rh:B|G:title+url`），界面只能原样贴出来。
   * 字符串在 Rust 侧拼好、再在 TS 侧解析回来是最容易腐烂的写法：任一侧改个分隔符，
   * 另一侧只会「少一半明细」而不会报错。
   *
   * 空数组有三种含义，界面上必须分开说：**没有变更**、**中枢说改了但明细不可知**
   * （`fields: []` 且 `op !== 'delete'`）、**这条被下线**（`op === 'delete'`）。
   * 把中间那种显示成「无变化」等于替中枢撒谎。
   */
  catalogFields: CatalogFieldNote[];
  /** R87：字段说明超上限被截掉的条数（界面说「另有 N 条」）。 */
  catalogFieldsMore?: number;
  /** R85：本次整包替换（首次同步 / 中枢回 `reset`）。 */
  catalogReplaced: boolean;
  /**
   * R88：本地快照超限被丢弃、本次已重新整包打底。
   *
   * 与 `catalogReplaced` 分开：那个是「中枢要求的整包」（首次 / `reset`），
   * 这个是「本地快照自己不合格、被迫重打」。混在一起会让人以为中枢回了一次 reset。
   * 正常不该出现（上限已按中枢最坏情况倒推），一旦出现就说明中枢的条目数或线路数被调到了上限之外。
   */
  catalogOverflow: boolean;
  /**
   * R89：本次刷新后离开清单的线路地址（排序去重，最多 80 条）。
   *
   * 收藏与最近播放按 `url` 存，中枢撤掉一条线路后它们就指向死链：用户点开播不出来，
   * 还得自己猜是订阅源坏了还是网络问题。有了这份地址，界面才说得清
   * 「本次下线 M 条，其中 2 个在你的收藏里」。
   *
   * 空数组有两种来源，界面不要混：**这次没有下线**，以及**本次是整包替换**
   * （首次 / `reset` / 快照超限重打 —— 那是「以这份为准」，不是「中枢说下架了」）。
   */
  catalogRemoved: string[];
  /** R89：下线地址超上限被截掉的条数（界面说「另有 N 条」）。 */
  catalogRemovedMore?: number;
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

/** 源类型下拉（9 类输入格式）。 */
export const DISCOVERY_KINDS: Array<{ kind: string; label: string }> = [
  { kind: 'm3u', label: 'M3U 订阅' },
  { kind: 'm3u_gz', label: 'M3U.gz 订阅' },
  { kind: 'txt', label: 'TXT 列表（频道名,URL）' },
  { kind: 'subscribe_json', label: '订阅 JSON（liveSources）' },
  { kind: 'catalog', label: '目录 JSON（items/alt_urls，Relay 中枢输出）' },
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

// ---------------------------------------------------------------------------
// R52：左栏地址规范化 / 重复检测 / Relay 中枢输出（纯函数，组件与探针共用）
// ---------------------------------------------------------------------------

export interface FeedUrlCheck {
  url: string;
  error: string;
}

/** 文本里是否像本机 / 内网地址（只用于给无协议输入挑 http 还是 https）。 */
function looksLocalText(s: string): boolean {
  const hostPart = s.split('/')[0].toLowerCase();
  const host = hostPart
    .replace(/^[^@]*@/, '')
    .replace(/:\d+$/, '')
    .replace(/^\[|\]$/g, '');
  return (
    host === 'localhost' ||
    host === '::1' ||
    host.startsWith('127.') ||
    host.startsWith('10.') ||
    host.startsWith('192.168.') ||
    host.startsWith('169.254.') ||
    /^172\.(1[6-9]|2\d|3[01])\./.test(host) ||
    host.endsWith('.local') ||
    host.endsWith('.lan')
  );
}

/** 规范化直播源地址：去空白、补协议（本机/内网 http，其余 https），只放行 http(s)。 */
export function normalizeFeedUrl(raw: string): FeedUrlCheck {
  let s = String(raw ?? '').trim();
  if (!s) return { url: '', error: '请填写地址' };
  if (/^(ftp|file|javascript|data):/i.test(s)) {
    return { url: '', error: '仅支持 http:// 或 https:// 地址' };
  }
  if (s.startsWith('//')) s = `https:${s}`;
  else if (!/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(s)) {
    s = `${looksLocalText(s) ? 'http' : 'https'}://${s}`;
  }
  let u: URL;
  try {
    u = new URL(s);
  } catch {
    return { url: '', error: '地址格式不正确（示例：https://example.com/list.m3u）' };
  }
  if (u.protocol !== 'http:' && u.protocol !== 'https:') {
    return { url: '', error: '仅支持 http:// 或 https:// 地址' };
  }
  if (!u.hostname) return { url: '', error: '地址缺少主机名' };
  return { url: u.href, error: '' };
}

/** 是否本机 / 局域网地址：本机 Relay 中枢在开启「允许私网地址」前会被 SSRF 门禁拦住。 */
export function isPrivateFeedUrl(raw: string): boolean {
  const check = normalizeFeedUrl(raw);
  if (check.error) return false;
  let host = '';
  try {
    host = new URL(check.url).hostname.toLowerCase().replace(/^\[|\]$/g, '');
  } catch {
    return false;
  }
  if (host === 'localhost' || host === '::1') return true;
  if (host.endsWith('.local') || host.endsWith('.lan')) return true;
  const m = host.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/);
  if (!m) return false;
  const a = Number(m[1]);
  const b = Number(m[2]);
  return (
    a === 127 ||
    a === 10 ||
    (a === 192 && b === 168) ||
    (a === 172 && b >= 16 && b <= 31) ||
    (a === 169 && b === 254)
  );
}

/** 在发现源 / 已确认源里查重（按规范化后的 URL 比对）。 */
export function findFeedDuplicate(
  cfg: Pick<SourceConfig, 'discovery' | 'sources'>,
  rawUrl: string,
): 'discovery' | 'source' | null {
  const target = normalizeFeedUrl(rawUrl).url || String(rawUrl ?? '').trim();
  if (!target) return null;
  const same = (u: string) => (normalizeFeedUrl(u).url || String(u ?? '').trim()) === target;
  if ((cfg.discovery ?? []).some((d) => same(d.url))) return 'discovery';
  if ((cfg.sources ?? []).some((s) => same(s.url))) return 'source';
  return null;
}

export interface RelayOutputResult {
  url: string;
  error: string;
  /** 中枢在本机 / 局域网：需要「允许私网地址」才能刷新。 */
  needsPrivate: boolean;
}

/**
 * Relay 中枢订阅出口（R52）：中枢地址 + 订阅密钥 → `/sub/m3u?key=…`（或 `catalog.json`）。
 * 对应 D 盘 Relay 后台「输出预览 / 订阅密钥」页；地址可带反向代理前缀。
 */
export type RelayProbeReply = {
  ok?: boolean;
  online?: boolean;
  status?: number;
  channels?: number;
  elapsedMs?: number;
  error?: string;
  /** R65：本次探测使用的口径（m3u / catalog）。 */
  format?: 'm3u' | 'catalog' | '';
  /** R65：catalog 口径下的直播条目数（`hint_kind=live`）。 */
  liveChannels?: number;
  /** R65：catalog 口径下带备选线路的频道数（`alt_urls` 非空）。 */
  withAltChannels?: number;
  /** R65：catalog 口径下的状态分布（键为中枢原样状态）。 */
  statusDist?: Record<string, number>;
  /** R66：m3u 口径下的 `#EXTINF` 行数（线路数）。同一频道可有多行，故可能与 `channels` 不等。 */
  lines?: number;
  /** R66：m3u 口径下没写 tvg-id 的行数（这些行会按标题建键，故各算一个频道）。 */
  noTvgId?: number;
};

/**
 * R65：只翻译已知状态，出现未登记状态**原样显示**——不假设中枢的状态枚举，
 * 否则中枢新增一种状态就会被这里吞掉或错译。
 */
const CATALOG_STATUS_LABEL: Record<string, string> = {
  ok: '正常',
  pending: '待验',
  bad: '异常',
  unknown: '未标',
};

/** R65：把目录状态分布压成一行（数量降序，最多三项）。 */
export function catalogStatusText(dist?: Record<string, number> | null): string {
  if (!dist) return '';
  return Object.entries(dist)
    .filter(([, n]) => Number(n) > 0)
    .sort((a, b) => Number(b[1]) - Number(a[1]))
    .slice(0, 3)
    .map(([k, n]) => `${CATALOG_STATUS_LABEL[k] ?? k} ${n}`)
    .join(' · ');
}

/** R59：把 `source_relay_probe` 的回报整理成一行可读文案（在线 / 失败原因）。R65 增加目录口径。 */
export function relayProbeSummary(r: RelayProbeReply | null | undefined): string {
  if (!r) return '';
  if (r.online) {
    const ch = Math.max(0, Math.floor(Number(r.channels ?? 0) || 0));
    const ms = Math.max(0, Math.round(Number(r.elapsedMs ?? 0) || 0));
    if (r.format === 'catalog') {
      const live = Math.max(0, Math.floor(Number(r.liveChannels ?? 0) || 0));
      const alt = Math.max(0, Math.floor(Number(r.withAltChannels ?? 0) || 0));
      const dist = catalogStatusText(r.statusDist);
      const tail = dist ? ` · ${dist}` : '';
      return `中枢在线 · 目录 ${ch} 条（直播 ${live} · 带备选 ${alt}）（${ms} ms）${tail}`;
    }
    // R66：中枢对同一频道可给多行，客户端内核按 tvg-id 合并成一个频道多线路。
    // 只报行数会让用户以为「探测到 3 个」而导入后列表只有 1 个——两个数都报清楚。
    const lines = Math.max(0, Math.floor(Number(r.lines ?? ch) || 0));
    const noId = Math.max(0, Math.floor(Number(r.noTvgId ?? 0) || 0));
    const noIdHint = noId > 0 ? ` · 其中 ${noId} 条无 tvg-id（按标题建键）` : '';
    if (lines > ch) {
      return `中枢在线 · 频道 ${ch} 个（同频道多线路共 ${lines} 条）（${ms} ms）${noIdHint}`;
    }
    return `中枢在线 · 返回 ${ch} 个频道（${ms} ms）${noIdHint}`;
  }
  const err = String(r.error ?? '').trim();
  if (err) return `探测失败：${err}`;
  const status = Number(r.status ?? 0);
  return status > 0 ? `探测失败：HTTP ${status}` : '探测失败：中枢不可达';
}

export function relayOutputUrl(
  baseRaw: string,
  keyRaw: string,
  format: 'm3u' | 'catalog' = 'm3u',
  liveOnly = false,
): RelayOutputResult {
  const baseCheck = normalizeFeedUrl(baseRaw);
  if (baseCheck.error) {
    return { url: '', error: `中枢地址：${baseCheck.error}`, needsPrivate: false };
  }
  const key = String(keyRaw ?? '').trim();
  if (!key) {
    return { url: '', error: '请填写中枢订阅密钥（中枢后台「订阅密钥」页签发）', needsPrivate: false };
  }
  let base = '';
  try {
    const u = new URL(baseCheck.url);
    u.search = '';
    u.hash = '';
    base = `${u.origin}${u.pathname.replace(/\/+$/, '')}`;
  } catch {
    return { url: '', error: '中枢地址格式不正确', needsPrivate: false };
  }
  const tail = format === 'catalog' ? 'catalog.json' : 'm3u';
  // R58：可选仅导出直播流（Relay 支持 kind=live；不传时全量 live/vod/music）。
  const kindQuery = liveOnly ? '&kind=live' : '';
  const url = `${base}/sub/${tail}?key=${encodeURIComponent(key)}${kindQuery}`;
  return { url, error: '', needsPrivate: isPrivateFeedUrl(url) };
}

/** 界面预览用：把 `key=` 只留前 4 位，其余打码（密钥输入框是 password，预览不泄露明文）。 */
export function maskRelayOutputUrl(url: string): string {
  return url.replace(/([?&]key=)([^&]+)/i, (_m: string, prefix: string, key: string) => {
    if (key.length <= 4) return `${prefix}••••`;
    return `${prefix}${key.slice(0, 4)}…••••`;
  });
}

export interface ParsedRelayOutput {
  base: string;
  key: string;
  format: 'm3u' | 'catalog' | '';
  ok: boolean;
  /** R55：是 Relay 输出地址，但 key 仍为输出预览里的 `<key>` 占位符（未替换订阅密钥）。 */
  placeholder?: boolean;
  /** R58：输出地址带 `kind=live`（仅直播流）。 */
  liveOnly?: boolean;
}

/** R53：从完整的中枢输出地址反解「中枢地址 + 订阅密钥」（用户从 Relay 输出预览直接粘贴）。 */
export function parseRelayOutputUrl(raw: string): ParsedRelayOutput {
  const bad: ParsedRelayOutput = { base: '', key: '', format: '', ok: false };
  const text = String(raw ?? '').trim();
  if (!text) return bad;
  let u: URL;
  try {
    u = new URL(text);
  } catch {
    return bad;
  }
  if (u.protocol !== 'http:' && u.protocol !== 'https:') return bad;
  const m = u.pathname.match(/^(.*)\/sub\/(m3u|catalog\.json)$/i);
  if (!m) return bad;
  const prefix = m[1].replace(/\/+$/, '');
  const base = `${u.origin}${prefix}`;
  const format: 'm3u' | 'catalog' = m[2].toLowerCase() === 'catalog.json' ? 'catalog' : 'm3u';
  const key = (u.searchParams.get('key') ?? '').trim();
  if (!key) return { base, key: '', format, ok: false };
  // R55：Relay 输出预览的「复制」按钮给的是 `?key=<key>` 占位符，不能当成真密钥使用。
  if (/[<>]/.test(key)) {
    return { base, key: '', format, ok: false, placeholder: true };
  }
  const liveOnly = u.searchParams.get('kind') === 'live';
  return liveOnly ? { base, key, format, ok: true, liveOnly: true } : { base, key, format, ok: true };
}

/** 识别 Relay 中枢输出地址（列表里打「Relay」标签用）。 */
export function isRelayOutputUrl(raw: string): boolean {
  const check = normalizeFeedUrl(raw);
  if (check.error) return false;
  try {
    const u = new URL(check.url);
    return /\/sub\/(m3u|catalog\.json)$/.test(u.pathname) && u.searchParams.has('key');
  } catch {
    return false;
  }
}
