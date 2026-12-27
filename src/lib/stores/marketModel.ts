/**
 * 插件市场前端同构模型（S11 · §4.10 / O8 / §661）。
 *
 * 与 `shell/market.rs` 逐条对应：semver 比较、索引校验、浏览筛选排序、
 * 「能不能装 / 要不要更新」的判定、下载完整性校验。
 * 视图只渲染这里算出的结论，不在 Svelte 里重写规则——`market_gate` 会扫这份文件。
 */

// ── 规格常量（与内核一字不差；改动须同步 market.rs 与门禁） ──
export const MARKET_SIDEBAR_W = 220;
export const MARKET_CARD_COLS = 3;
export const MARKET_ICON = 42;
export const MARKET_DANGER_BAR = 2;
export const MAX_PACKAGE_BYTES = 67108864;

/** 侧栏分类（与内核 `Category::as_str` 10 项严格对齐，不多不少）。 */
export const CATEGORIES: { key: string; label: string }[] = [
  { key: 'play_engine', label: '播放引擎' },
  { key: 'source_provider', label: '内容源' },
  { key: 'storage_provider', label: '存储' },
  { key: 'input_provider', label: '输入设备' },
  { key: 'ui_extension', label: '视图扩展' },
  { key: 'translate_provider', label: '双语翻译' },
  { key: 'tts_provider', label: '语音朗读' },
  { key: 'epg_provider', label: 'EPG 节目单' },
  { key: 'download_provider', label: '下载' },
  { key: 'asr_provider', label: '语音识别' },
];

export const DANGEROUS_PERMISSIONS = ['device', 'system'];

// ── semver ──
export interface Semver {
  major: number;
  minor: number;
  patch: number;
  pre: string[] | null;
}

export function parseSemver(raw: string): Semver | null {
  const s = raw.trim();
  if (!s) return null;
  const corePre = s.split('+')[0];
  const dash = corePre.indexOf('-');
  const core = dash < 0 ? corePre : corePre.slice(0, dash);
  const preRaw = dash < 0 ? null : corePre.slice(dash + 1);
  const parts = core.split('.');
  if (parts.length !== 3) return null;
  const nums = parts.map((p) => (/^\d+$/.test(p) && !(p.length > 1 && p.startsWith('0')) ? Number(p) : NaN));
  if (nums.some((n) => Number.isNaN(n))) return null;
  let pre: string[] | null = null;
  if (preRaw !== null) {
    pre = preRaw.split('.');
    if (pre.some((x) => !x || !/^[0-9A-Za-z-]+$/.test(x))) return null;
  }
  return { major: nums[0], minor: nums[1], patch: nums[2], pre };
}

function cmpPre(a: string[], b: string[]): number {
  for (let i = 0; i < Math.min(a.length, b.length); i++) {
    const na = /^\d+$/.test(a[i]) ? Number(a[i]) : null;
    const nb = /^\d+$/.test(b[i]) ? Number(b[i]) : null;
    let d = 0;
    if (na !== null && nb !== null) d = na - nb;
    else if (na !== null) d = -1;
    else if (nb !== null) d = 1;
    else d = a[i] < b[i] ? -1 : a[i] > b[i] ? 1 : 0;
    if (d !== 0) return d;
  }
  return a.length - b.length;
}

/** 返回 -1 / 0 / 1；正式版高于同号预发布版（semver §11）。 */
export function cmpSemver(a: Semver, b: Semver): number {
  if (a.major !== b.major) return a.major - b.major;
  if (a.minor !== b.minor) return a.minor - b.minor;
  if (a.patch !== b.patch) return a.patch - b.patch;
  if (!a.pre && !b.pre) return 0;
  if (!a.pre) return 1;
  if (!b.pre) return -1;
  return cmpPre(a.pre, b.pre);
}

// ── 索引模型 ──
export interface MarketEntry {
  id: string;
  name: string;
  version: string;
  summary: string;
  category: string;
  tags: string[];
  rating: number;
  downloads: number;
  publisher: string;
  min_kernel: string;
  permissions: string[];
  trust: string;
  sha256: string;
  size: number;
  depends_on: string[];
  conflicts_with: string[];
  /** 包来源：'repo' = 本地仓库（编译期嵌入的 .fxp）；'local' = 可选本机目录源（FLUXHUB_LOCAL_REPO_DIR，未上架）。 */
  source?: 'repo' | 'local';
  /** 清单 runtime（宿主 plugin_repo_list 下发：Builtin / QuickJs / Process / Resource）。
   *  内核安装器第 ⑧ 步当前只接受 builtin，其余运行时在商品页直接判 blocked，不让人走到报错。 */
  runtime?: string;
}

export interface MarketIndex {
  schema_version: number;
  generated_at: string;
  entries: MarketEntry[];
}

// ── 浏览 ──
export type SortBy = 'rating' | 'downloads' | 'name';

export interface BrowseQuery {
  category?: string | null;
  text?: string | null;
  sort?: SortBy;
}

export function browse(entries: MarketEntry[], q: BrowseQuery = {}): MarketEntry[] {
  const needle = (q.text ?? '').trim().toLowerCase();
  const by = q.sort ?? 'rating';
  const hits = entries.filter((e) => {
    if (q.category && e.category !== q.category) return false;
    if (!needle) return true;
    return (
      e.name.toLowerCase().includes(needle) ||
      e.summary.toLowerCase().includes(needle) ||
      e.id.toLowerCase().includes(needle) ||
      e.tags.some((t) => t.toLowerCase().includes(needle))
    );
  });
  const byId = (a: MarketEntry, b: MarketEntry) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
  return hits.sort((a, b) => {
    if (by === 'rating') return b.rating - a.rating || b.downloads - a.downloads || byId(a, b);
    if (by === 'downloads') return b.downloads - a.downloads || byId(a, b);
    return a.name < b.name ? -1 : a.name > b.name ? 1 : byId(a, b);
  });
}

// ── 可装性 ──
export type UpdateLevel = 'patch' | 'minor' | 'major';

export type BlockReason =
  | { kind: 'downgrade'; from: string; to: string }
  | { kind: 'kernelTooOld'; need: string; current: string }
  | { kind: 'depsMissing'; missing: string[] }
  | { kind: 'conflict'; conflicts: string[] }
  | { kind: 'runtimeUnsupported'; runtime: string }
  | { kind: 'badEntry'; detail: string };

/** 运行时展示名（与内核 manifest `Runtime` 枚举一致；未知值原样返回）。 */
export function runtimeLabel(runtime: string): string {
  switch (runtime.trim().toLowerCase()) {
    case 'builtin':
      return '内置';
    case 'quickjs':
      return 'QuickJS';
    case 'process':
      return '进程';
    case 'resource':
      return '资源';
    default:
      return runtime.trim() || '未知';
  }
}

/** 宿主内核已支持的运行时：`builtin`（内置/通用壳）与 `quickjs`（内核 vendored QuickJS 脚本宿主，
 *  Linux / Windows 同一份实现）。`process` / `resource` 仍在内核第 ⑧ 步拒装，这里提前拦住。 */
export const SUPPORTED_RUNTIMES: readonly string[] = ['builtin', 'quickjs'];

export type Decision =
  | { kind: 'install' }
  | { kind: 'upToDate' }
  | { kind: 'update'; level: UpdateLevel }
  | { kind: 'blocked'; reason: BlockReason };

/** 与内核 `decide` 同序：非法 → 内核门槛 → 运行时 → 依赖 → 冲突 → 未装/最新/更新/降级。
 *  运行时判定对应内核安装器第 ⑧ 步的硬边界（builtin + quickjs 可装）：
 *  仍不支持的运行时在卡片上就显示为不可安装，不再走完预检再在提交阶段报错。 */
export function decide(
  entry: MarketEntry,
  installed: string | null,
  installedIds: string[],
  kernel: string,
): Decision {
  const cand = parseSemver(entry.version);
  const min = parseSemver(entry.min_kernel);
  const kern = parseSemver(kernel);
  if (!cand) return { kind: 'blocked', reason: { kind: 'badEntry', detail: 'bad version' } };
  if (!min) return { kind: 'blocked', reason: { kind: 'badEntry', detail: 'bad min_kernel' } };
  if (!kern) return { kind: 'blocked', reason: { kind: 'badEntry', detail: 'bad kernel version' } };
  if (cmpSemver(min, kern) > 0)
    return { kind: 'blocked', reason: { kind: 'kernelTooOld', need: entry.min_kernel, current: kernel } };

  const rt = (entry.runtime ?? 'builtin').trim().toLowerCase();
  if (!SUPPORTED_RUNTIMES.includes(rt))
    return { kind: 'blocked', reason: { kind: 'runtimeUnsupported', runtime: rt } };

  const missing = entry.depends_on.filter((d) => !installedIds.includes(d));
  if (missing.length) return { kind: 'blocked', reason: { kind: 'depsMissing', missing } };

  const conflicts = entry.conflicts_with.filter((c) => installedIds.includes(c));
  if (conflicts.length) return { kind: 'blocked', reason: { kind: 'conflict', conflicts } };

  if (!installed) return { kind: 'install' };
  const inst = parseSemver(installed);
  if (!inst) return { kind: 'blocked', reason: { kind: 'badEntry', detail: 'bad installed version' } };
  const d = cmpSemver(cand, inst);
  if (d < 0) return { kind: 'blocked', reason: { kind: 'downgrade', from: installed, to: entry.version } };
  if (d === 0) return { kind: 'upToDate' };
  const level: UpdateLevel =
    cand.major !== inst.major ? 'major' : cand.minor !== inst.minor ? 'minor' : 'patch';
  return { kind: 'update', level };
}

export interface RiskSummary {
  permissions: number;
  dangerous: number;
  unsigned: boolean;
  needsConfirm: boolean;
}

export function risk(entry: MarketEntry): RiskSummary {
  const dangerous = entry.permissions.filter((p) => DANGEROUS_PERMISSIONS.includes(p)).length;
  const unsigned = entry.trust === 'unsigned';
  return {
    permissions: entry.permissions.length,
    dangerous,
    unsigned,
    needsConfirm: unsigned || dangerous > 0,
  };
}

export type VerifyResult =
  | { ok: true }
  | { ok: false; reason: 'size'; expected: number; got: number }
  | { ok: false; reason: 'hash'; expected: string; got: string }
  | { ok: false; reason: 'crypto-unavailable' };

/**
 * 下载完整性：体积先判，再比 sha256。
 * 非安全上下文（file://）下 `crypto.subtle` 不可用——此时明确回报「无法校验」，
 * 不假装通过（宁可挡住安装，也不放行未校验的包）。
 */
export async function verifyPackage(entry: MarketEntry, bytes: Uint8Array): Promise<VerifyResult> {
  if (bytes.length !== entry.size) {
    return { ok: false, reason: 'size', expected: entry.size, got: bytes.length };
  }
  const subtle = globalThis.crypto?.subtle;
  if (!subtle) return { ok: false, reason: 'crypto-unavailable' };
  // 拷贝进自有 ArrayBuffer：既满足 BufferSource 类型，也避免外部视图 offset 影响摘要
  const owned = new Uint8Array(bytes.length);
  owned.set(bytes);
  const digest = await subtle.digest('SHA-256', owned);
  const got = Array.from(new Uint8Array(digest))
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('');
  return got === entry.sha256 ? { ok: true } : { ok: false, reason: 'hash', expected: entry.sha256, got };
}

// ── 展示用词表（只在视图里读，不参与内核判定） ──

export interface PermissionInfo {
  key: string;
  label: string;
  desc: string;
  dangerous: boolean;
}

/** 五类权限的人话解释：与内核 `Permission` 枚举一一对应，顺序也按枚举来。 */
export const PERMISSION_INFO: Record<string, PermissionInfo> = {
  network: { key: 'network', label: '网络', desc: '发起出站 HTTP/HTTPS 请求：拉取节目单、翻译、下载；不开放入站监听。', dangerous: false },
  local_file: { key: 'local_file', label: '本地文件', desc: '读取你选择的文件与媒体目录；写入仅限下载落盘与导入导出目标。', dangerous: false },
  local_config: { key: 'local_config', label: '本地配置', desc: '读写本插件自己的配置项（plugin_config 表，单份上限 32 KB）。', dangerous: false },
  device: { key: 'device', label: '设备', desc: '访问输入设备（遥控 / 手柄 / 红外）与设备标识，可能读到按键序列。', dangerous: true },
  system: { key: 'system', label: '系统', desc: '系统级能力：调用外部进程、系统集成与开机项，权限面最大。', dangerous: true },
};

export function permissionInfo(key: string): PermissionInfo {
  return PERMISSION_INFO[key] ?? {
    key,
    label: key,
    desc: '未在内核权限表里的能力（索引校验会以 bad_permission 拒收）。',
    dangerous: DANGEROUS_PERMISSIONS.includes(key),
  };
}

export interface TrustInfo {
  label: string;
  desc: string;
  tone: 'ok' | 'accent' | 'warn';
}

/** 信任等级的说法与后果；tampered 永远不该上架，这里只用于兜底展示。 */
export function trustInfo(trust: string): TrustInfo {
  if (trust === 'official') return { label: '官方', desc: '随内核团队发布并在仓库内锁定摘要；安装前仍要过体积与 sha256 校验。', tone: 'ok' };
  if (trust === 'signed') return { label: '已签名', desc: '发布者签名在安装链里校验；下载后仍以索引 sha256 为准。', tone: 'accent' };
  if (trust === 'unsigned') return { label: '未签名', desc: '无法验证发布者；安装前必须二次确认，装后默认禁用。', tone: 'warn' };
  return { label: '已篡改', desc: '摘要与索引不符，内核一律拒装。', tone: 'warn' };
}

/** 升级幅度的人话解释：major 要在确认条里额外提醒。 */
export const UPDATE_LEVEL_LABEL: Record<UpdateLevel, { label: string; hint: string }> = {
  patch: { label: '补丁更新', hint: '修 bug 与小改动，向后兼容。' },
  minor: { label: '次版本更新', hint: '新增能力，向后兼容；更新后建议过一遍相关功能。' },
  major: { label: '主版本更新', hint: '可能含不兼容变更；更新后请复测依赖它的源与视图。' },
};

export function updateLevelLabel(level: UpdateLevel): string {
  return UPDATE_LEVEL_LABEL[level]?.label ?? level;
}

export interface RefState {
  id: string;
  installed: boolean;
}

/** 依赖逐条标出装没装：详情页据此把「缺少」高亮，而不是只给一串 id。 */
export function dependencyStates(entry: MarketEntry, installedIds: string[]): RefState[] {
  return entry.depends_on.map((id) => ({ id, installed: installedIds.includes(id) }));
}

/** 互斥项逐条标出是否命中已装集合。 */
export function conflictStates(entry: MarketEntry, installedIds: string[]): RefState[] {
  return entry.conflicts_with.map((id) => ({ id, installed: installedIds.includes(id) }));
}

/** 当前内核版本（构建时由 VERSION 经 vite define 注入；真实壳另由 host_info 下发）。 */
export const KERNEL_VERSION = __APP_VERSION__;
