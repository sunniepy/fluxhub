/**
 * 我的播放列表库（永久保存「来源引用」而非频道副本）。
 *
 * - 本地 m3u / 媒体目录 / 网络订阅地址：保存来源引用，打开时由宿主重新读取；
 * - 拖入/选择的 File 没有稳定路径，仅本次使用，不进库；
 * - 带 token / 密钥参数的订阅地址由调用方默认按「仅本次使用」处理；
 * - 上限 20 个来源；删除只删记录，不碰磁盘文件；
 * - 持久化到 localStorage `fluxhub.playlist.library`，带坏数据归一化与去重。
 */
import { writable } from 'svelte/store';
import { readStorage, writeStorage } from '../storage';

export type PlaylistLibKind = 'm3u' | 'local' | 'url';

export interface PlaylistLibraryEntry {
  id: string;
  name: string;
  kind: PlaylistLibKind;
  source: string;
  addedAt: number;
  lastOpenedAt: number | null;
  lastCount: number | null;
  lastError: string | null;
}

export const LIBRARY_STORAGE_KEY = 'fluxhub.playlist.library';
export const LIBRARY_MAX = 20;
export const LIBRARY_NAME_MAX = 40;
export const LIBRARY_SOURCE_MAX = 4096;
export const LIBRARY_BACKUP_MAX_BYTES = 256 * 1024;

export function libraryKindLabel(kind: PlaylistLibKind): string {
  if (kind === 'local') return '本地目录';
  if (kind === 'url') return '订阅地址';
  return 'M3U 文件';
}

/** 是否 http(s) 播放列表订阅地址（与宿主 `m3u_url_import` 同口径）。 */
export function isPlaylistUrl(raw: string): boolean {
  return /^https?:\/\//i.test(raw.trim());
}

const SENSITIVE_URL_PARAM =
  /[?&](?:token|access[_-]?token|refresh[_-]?token|auth|authorization|key|api[_-]?key|apikey|secret|password|passwd|pwd|pass|sign|signature|sig|credential|credentials|session|sessionid|uid|user|username|account|expires?|exp|mac|md5)(?:=|&|$)/i;

/** 地址是否疑似携带 token / 密钥等敏感参数：命中时默认不落盘，避免写进最近导入/播放列表库。 */
export function isSensitivePlaylistUrl(raw: string): boolean {
  const clean = raw.trim();
  if (!isPlaylistUrl(clean)) return false;
  if (/^https?:\/\/[^/?#]*@/i.test(clean)) return true;
  return SENSITIVE_URL_PARAM.test(clean);
}

/** 从路径或订阅地址提取默认显示名（URL 去掉 query/hash 与路径解码，本地兼容 / 与 \）。 */
export function librarySourceName(source: string): string {
  const clean = source.trim();
  if (isPlaylistUrl(clean)) {
    try {
      const url = new URL(clean);
      const last = url.pathname.split('/').filter(Boolean).pop() ?? '';
      let decoded = last;
      try {
        decoded = decodeURIComponent(last);
      } catch {
        /* 非法百分号编码按原文显示 */
      }
      return decoded || url.hostname || clean;
    } catch {
      /* 非法 URL 回退通用路径取末段 */
    }
  }
  const trimmed = clean.replace(/[\\/]+$/, '');
  const parts = trimmed.split(/[\\/]+/).filter(Boolean);
  return parts[parts.length - 1] || trimmed || '未命名播放列表';
}

function cleanError(raw: unknown): string | null {
  if (typeof raw !== 'string') return null;
  const text = raw.trim().slice(0, 140);
  return text || null;
}

function normalizeName(raw: unknown, fallback: string): string {
  const text = typeof raw === 'string' ? raw.trim().slice(0, LIBRARY_NAME_MAX) : '';
  return text || fallback;
}

function sortRecent(list: PlaylistLibraryEntry[]): PlaylistLibraryEntry[] {
  return [...list].sort(
    (a, b) => (b.lastOpenedAt ?? b.addedAt) - (a.lastOpenedAt ?? a.addedAt) || b.addedAt - a.addedAt,
  );
}

/** 单条外部数据归一化：结构/类型不合法返回 null；不改动已有列表。 */
function sanitizeLibraryEntry(item: unknown, fallbackIndex: number): PlaylistLibraryEntry | null {
  if (!item || typeof item !== 'object') return null;
  const r = item as Record<string, unknown>;
  if (r.kind !== 'local' && r.kind !== 'm3u' && r.kind !== 'url') return null;
  const kind: PlaylistLibKind = r.kind;
  const source = typeof r.source === 'string' ? r.source.trim() : '';
  if (!source || source.length > LIBRARY_SOURCE_MAX) return null;
  if (kind === 'url' && !isPlaylistUrl(source)) return null;
  const addedAt = typeof r.addedAt === 'number' && Number.isFinite(r.addedAt) ? r.addedAt : 0;
  const lastOpenedAt =
    typeof r.lastOpenedAt === 'number' && Number.isFinite(r.lastOpenedAt) ? r.lastOpenedAt : null;
  const lastCount =
    typeof r.lastCount === 'number' && Number.isFinite(r.lastCount) && r.lastCount >= 0
      ? Math.floor(r.lastCount)
      : null;
  const rawId = typeof r.id === 'string' && r.id.trim() ? r.id.trim().slice(0, 120) : '';
  return {
    id: rawId || `lib-${kind}-${fallbackIndex}`,
    name: normalizeName(r.name, librarySourceName(source)),
    kind,
    source,
    addedAt,
    lastOpenedAt,
    lastCount,
    lastError: cleanError(r.lastError),
  };
}

/** 归一化持久化/外部数据：拒绝坏项、按 kind+source 去重、按最近打开排序、截断上限。 */
export function normalizeLibrary(raw: unknown): PlaylistLibraryEntry[] {
  if (!Array.isArray(raw)) return [];
  const out: PlaylistLibraryEntry[] = [];
  const seen = new Set<string>();
  for (const item of raw) {
    const entry = sanitizeLibraryEntry(item, out.length);
    if (!entry) continue;
    const key = `${entry.kind}:${entry.source}`;
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(entry);
  }
  return sortRecent(out).slice(0, LIBRARY_MAX);
}

/** 新增或更新同来源条目：保留原 id 与自定义名称，刷新条数、最近打开时间并清除上次错误。 */
export interface PlaylistLibraryBackup {
  app: 'FluxHub';
  kind: 'playlist-library';
  version: string;
  exportedAt: string;
  entries: PlaylistLibraryEntry[];
}

/** 构建库备份文件：只含来源引用元数据，不含任何频道副本。 */
export function buildLibraryBackup(
  list: PlaylistLibraryEntry[],
  version: string,
  exportedAt = new Date().toISOString(),
): PlaylistLibraryBackup {
  return {
    app: 'FluxHub',
    kind: 'playlist-library',
    version,
    exportedAt,
    entries: list.map((e) => ({ ...e })),
  };
}

/** 严格校验库备份外壳：只接受 `{ app, kind: 'playlist-library', entries: [...] }` 结构。 */
function extractBackupEntries(raw: unknown): unknown[] {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
    throw new Error('不是 FluxHub 播放列表库备份（应为 JSON 对象）');
  }
  const rec = raw as Record<string, unknown>;
  if ('app' in rec && rec.app !== 'FluxHub') {
    throw new Error('不是 FluxHub 播放列表库备份（app 不匹配）');
  }
  if ('kind' in rec && rec.kind !== 'playlist-library') {
    throw new Error('不是 FluxHub 播放列表库备份（kind 不匹配）');
  }
  if (!Array.isArray(rec.entries)) {
    throw new Error('不是 FluxHub 播放列表库备份（缺少 entries 数组）');
  }
  return rec.entries;
}

export interface LibraryImportResult {
  added: number;
  duplicate: number;
  invalid: number;
  overflow: number;
  total: number;
}

export interface MergedLibrary {
  list: PlaylistLibraryEntry[];
  added: number;
  duplicate: number;
  invalid: number;
  overflow: number;
}

/**
 * 合并入口接受条目裸数组（面板预览可能已自行取过 entries）或带壳备份；
 * 真正落盘的 `importPlaylistLibrary` / `restorePlaylistLibrary` 仍只认带壳备份。
 */
function entriesForMerge(raw: unknown): unknown[] {
  return Array.isArray(raw) ? raw : extractBackupEntries(raw);
}

/**
 * 把外部备份条目合并进现有库：不覆盖已有条目、按 kind+source 去重、不挤掉现有条目；
 * 超过上限的新条目计入 overflow。缺 id / id 冲突时自动分配新 id。
 */
export function mergeLibraryEntries(list: PlaylistLibraryEntry[], raw: unknown): MergedLibrary {
  const arr = entriesForMerge(raw);
  const next = [...list];
  const seen = new Set(list.map((e) => `${e.kind}:${e.source}`));
  const usedIds = new Set(list.map((e) => e.id));
  let added = 0;
  let duplicate = 0;
  let invalid = 0;
  let overflow = 0;
  for (let i = 0; i < arr.length; i++) {
    const entry = sanitizeLibraryEntry(arr[i], next.length + i);
    if (!entry) {
      invalid++;
      continue;
    }
    const key = `${entry.kind}:${entry.source}`;
    if (seen.has(key)) {
      duplicate++;
      continue;
    }
    if (next.length >= LIBRARY_MAX) {
      overflow++;
      continue;
    }
    let id = entry.id;
    if (usedIds.has(id)) {
      let n = 1;
      while (usedIds.has(`${entry.id}-${n}`)) n++;
      id = `${entry.id}-${n}`;
    }
    usedIds.add(id);
    seen.add(key);
    next.push({ ...entry, id });
    added++;
  }
  return { list: added > 0 ? sortRecent(next) : list, added, duplicate, invalid, overflow };
}

export interface RestoreLibraryPlan {
  list: PlaylistLibraryEntry[];
  imported: number;
  duplicate: number;
  invalid: number;
  overflow: number;
}

/** 预览「覆盖恢复」结果：只归一化备份条目本身，不读取/不修改现有库。 */
export function planRestoreLibrary(raw: unknown): RestoreLibraryPlan {
  const arr = extractBackupEntries(raw);
  const out: PlaylistLibraryEntry[] = [];
  const seen = new Set<string>();
  const usedIds = new Set<string>();
  let duplicate = 0;
  let invalid = 0;
  let overflow = 0;
  for (let i = 0; i < arr.length; i++) {
    const entry = sanitizeLibraryEntry(arr[i], i);
    if (!entry) {
      invalid++;
      continue;
    }
    const key = `${entry.kind}:${entry.source}`;
    if (seen.has(key)) {
      duplicate++;
      continue;
    }
    if (out.length >= LIBRARY_MAX) {
      overflow++;
      continue;
    }
    seen.add(key);
    let id = entry.id;
    if (usedIds.has(id)) {
      let n = 1;
      while (usedIds.has(`${entry.id}-${n}`)) n++;
      id = `${entry.id}-${n}`;
    }
    usedIds.add(id);
    out.push({ ...entry, id });
  }
  return { list: sortRecent(out), imported: out.length, duplicate, invalid, overflow };
}

/** 备份里会以明文写出的 token/密钥地址数量（导出前提示用）。 */
export function sensitiveLibraryCount(list: PlaylistLibraryEntry[]): number {
  return list.filter((e) => e.kind === 'url' && isSensitivePlaylistUrl(e.source)).length;
}

/** 导出成功提示：含敏感地址时明确告知明文落盘，提醒妥善保管。 */
export function libraryExportNote(list: PlaylistLibraryEntry[]): string {
  const sensitive = sensitiveLibraryCount(list);
  return sensitive > 0
    ? `已导出我的播放列表：${list.length} 个来源（含 ${sensitive} 个 token/密钥地址明文，请妥善保管）→ fluxhub-playlists.json`
    : `已导出我的播放列表：${list.length} 个来源 → fluxhub-playlists.json`;
}

export interface LibraryReplaceImpact {
  /** 备份里也有、恢复后保留的来源数（按 kind+source 计）。 */
  kept: number;
  /** 现有库里有、备份里没有、恢复后会被移除的来源数。 */
  dropped: number;
  /** 会被移除的来源名称（最多列出前 3 个，供确认条提示）。 */
  droppedNames: string[];
}

/** 覆盖恢复影响：只比较来源引用，不读取任何源文件。 */
export function libraryReplaceImpact(
  current: PlaylistLibraryEntry[],
  planList: PlaylistLibraryEntry[],
): LibraryReplaceImpact {
  const incoming = new Set(planList.map((e) => `${e.kind}:${e.source}`));
  const dropped = current.filter((e) => !incoming.has(`${e.kind}:${e.source}`));
  return {
    kept: current.length - dropped.length,
    dropped: dropped.length,
    droppedNames: dropped.slice(0, 3).map((e) => e.name),
  };
}

/** 覆盖恢复成功提示（含跳过计数与「现有库已替换」口径）。 */
export function libraryRestoreNote(plan: RestoreLibraryPlan): string {
  const extra = [
    plan.duplicate ? `跳过重复 ${plan.duplicate}` : '',
    plan.invalid ? `跳过无效 ${plan.invalid}` : '',
    plan.overflow ? `超出上限 ${plan.overflow}` : '',
  ].filter(Boolean);
  return `我的播放列表已按备份恢复：${plan.imported} 个来源${
    extra.length ? `（${extra.join(' / ')}）` : ''
  }，现有库已替换（源文件未删除）`;
}

/** 合并结果提示文案（与收藏导入提示同口径）。 */
export function libraryImportNote(res: LibraryImportResult): string {
  const extra = [
    res.duplicate ? `跳过重复 ${res.duplicate}` : '',
    res.invalid ? `跳过无效 ${res.invalid}` : '',
    res.overflow ? `超出上限 ${res.overflow}` : '',
  ].filter(Boolean);
  if (res.added > 0) {
    return `已导入 ${res.added} 个播放列表来源${extra.length ? `（${extra.join(' / ')}）` : ''}，共 ${res.total} 个`;
  }
  return `未新增播放列表来源${extra.length ? `（${extra.join(' / ')}）` : ''}`;
}

export function upsertLibraryEntry(
  list: PlaylistLibraryEntry[],
  input: { kind: PlaylistLibKind; source: string; name?: string; count?: number | null },
  opts: { now?: number; id?: string } = {},
): PlaylistLibraryEntry[] {
  const source = input.source.trim();
  if (!source) return normalizeLibrary(list);
  if (input.kind === 'url' && !isPlaylistUrl(source)) return normalizeLibrary(list);
  const now = opts.now ?? Date.now();
  const count =
    typeof input.count === 'number' && Number.isFinite(input.count) && input.count >= 0
      ? Math.floor(input.count)
      : null;
  const idx = list.findIndex((e) => e.kind === input.kind && e.source === source);
  let next: PlaylistLibraryEntry[];
  if (idx >= 0) {
    const prev = list[idx];
    const updated: PlaylistLibraryEntry = {
      ...prev,
      name: normalizeName(input.name, prev.name),
      lastOpenedAt: now,
      lastCount: count ?? prev.lastCount,
      lastError: null,
    };
    next = [updated, ...list.slice(0, idx), ...list.slice(idx + 1)];
  } else {
    const entry: PlaylistLibraryEntry = {
      id: opts.id ?? `lib-${now.toString(36)}-${Math.random().toString(36).slice(2, 6)}`,
      name: normalizeName(input.name, librarySourceName(source)),
      kind: input.kind,
      source,
      addedAt: now,
      lastOpenedAt: now,
      lastCount: count,
      lastError: null,
    };
    next = [entry, ...list];
  }
  return normalizeLibrary(next);
}

export function removeLibraryEntry(list: PlaylistLibraryEntry[], id: string): PlaylistLibraryEntry[] {
  return list.filter((e) => e.id !== id);
}

/**
 * 撤销移除：把原条目连同 id / 时间戳放回（排序仍按最近打开，位置与移除前一致）。
 * 库已满、同 id 或同来源已存在、条目结构坏了都返回 null（调用方提示，不改库）。
 */
export function restoreLibraryEntry(
  list: PlaylistLibraryEntry[],
  entry: PlaylistLibraryEntry,
): PlaylistLibraryEntry[] | null {
  const clean = sanitizeLibraryEntry(entry, list.length);
  if (!clean) return null;
  if (list.length >= LIBRARY_MAX) return null;
  if (list.some((e) => e.id === clean.id || (e.kind === clean.kind && e.source === clean.source))) return null;
  return normalizeLibrary([...list, clean]);
}

/** 重命名：空名/超长自动收口；找不到 id 返回原列表。 */
export function renameLibraryEntry(list: PlaylistLibraryEntry[], id: string, rawName: string): PlaylistLibraryEntry[] {
  const name = rawName.trim().slice(0, LIBRARY_NAME_MAX);
  if (!name) return list;
  return list.map((e) => (e.id === id ? { ...e, name } : e));
}

export function markLibraryOpened(
  list: PlaylistLibraryEntry[],
  id: string,
  count: number | null,
  now = Date.now(),
): PlaylistLibraryEntry[] {
  const idx = list.findIndex((e) => e.id === id);
  if (idx < 0) return list;
  const updated: PlaylistLibraryEntry = {
    ...list[idx],
    lastOpenedAt: now,
    lastCount: count ?? list[idx].lastCount,
    lastError: null,
  };
  return [updated, ...list.slice(0, idx), ...list.slice(idx + 1)];
}

export function markLibraryFailed(
  list: PlaylistLibraryEntry[],
  id: string,
  reason: string,
): PlaylistLibraryEntry[] {
  const error = cleanError(reason) ?? '打开失败';
  return list.map((e) => (e.id === id ? { ...e, lastError: error } : e));
}

/** 重新加载当前源成功后同步已存在条目的条数并清错误（不新增、不改名、不置顶）。 */
export function syncLibraryCount(
  list: PlaylistLibraryEntry[],
  kind: PlaylistLibKind,
  source: string,
  count: number,
): PlaylistLibraryEntry[] {
  const clean = source.trim();
  return list.map((e) =>
    e.kind === kind && e.source === clean
      ? { ...e, lastCount: Math.max(0, Math.floor(count)), lastError: null }
      : e,
  );
}

function loadLibrary(): PlaylistLibraryEntry[] {
  const raw = readStorage(LIBRARY_STORAGE_KEY);
  if (!raw) return [];
  try {
    return normalizeLibrary(JSON.parse(raw));
  } catch {
    return [];
  }
}

function saveLibrary(list: PlaylistLibraryEntry[]): void {
  writeStorage(LIBRARY_STORAGE_KEY, JSON.stringify(list));
}

export const playlistLibrary = writable<PlaylistLibraryEntry[]>(loadLibrary());

function updateLibrary(mutator: (list: PlaylistLibraryEntry[]) => PlaylistLibraryEntry[]): void {
  playlistLibrary.update((list) => {
    const next = mutator(list);
    saveLibrary(next);
    return next;
  });
}

export interface SavePlaylistResult {
  created: boolean;
  /** 达到上限被挤掉的最久未打开条目名称；未挤掉为 null。 */
  evicted: string | null;
}

export function savePlaylistToLibrary(input: {
  kind: PlaylistLibKind;
  source: string;
  name?: string;
  count?: number | null;
}): SavePlaylistResult {
  let result: SavePlaylistResult = { created: false, evicted: null };
  playlistLibrary.update((list) => {
    const source = input.source.trim();
    const existing = list.find((e) => e.kind === input.kind && e.source === source);
    const next = upsertLibraryEntry(list, input);
    const nextIds = new Set(next.map((e) => e.id));
    const evicted = list.find((e) => !nextIds.has(e.id));
    result = {
      created: !existing && next.some((e) => e.kind === input.kind && e.source === source),
      evicted: evicted?.name ?? null,
    };
    saveLibrary(next);
    return next;
  });
  return result;
}

/** 打开/重新加载成功后的条数同步（仅更新已有条目）。 */
export function syncPlaylistLibraryCount(kind: PlaylistLibKind, source: string, count: number): void {
  const clean = source.trim();
  playlistLibrary.update((list) => {
    if (!list.some((e) => e.kind === kind && e.source === clean)) return list;
    const next = syncLibraryCount(list, kind, clean, count);
    saveLibrary(next);
    return next;
  });
}

export function markPlaylistLibraryOpened(id: string, count: number | null): void {
  updateLibrary((list) => markLibraryOpened(list, id, count));
}

export function markPlaylistLibraryFailed(id: string, reason: string): void {
  updateLibrary((list) => markLibraryFailed(list, id, reason));
}

export function renamePlaylistInLibrary(id: string, name: string): void {
  updateLibrary((list) => renameLibraryEntry(list, id, name));
}

export function deletePlaylistFromLibrary(id: string): void {
  updateLibrary((list) => removeLibraryEntry(list, id));
}

/** 撤销移除（落盘）：恢复失败返回 false，库保持原样。 */
export function undoRemoveFromLibrary(entry: PlaylistLibraryEntry): boolean {
  let restored = false;
  playlistLibrary.update((list) => {
    const next = restoreLibraryEntry(list, entry);
    if (!next) return list;
    saveLibrary(next);
    restored = true;
    return next;
  });
  return restored;
}

/** 导入库备份（合并式）：结构非法直接抛错且不改现有库；返回各项计数。 */
export function importPlaylistLibrary(raw: unknown): LibraryImportResult {
  const arr = extractBackupEntries(raw);
  let merged: MergedLibrary | null = null;
  playlistLibrary.update((list) => {
    const m = mergeLibraryEntries(list, arr);
    merged = m;
    if (m.added > 0) saveLibrary(m.list);
    return m.list;
  });
  const m = merged ?? { list: [], added: 0, duplicate: 0, invalid: 0, overflow: 0 };
  return {
    added: m.added,
    duplicate: m.duplicate,
    invalid: m.invalid,
    overflow: m.overflow,
    total: m.list.length,
  };
}

/** 覆盖恢复：用备份里的有效来源替换整个库（不删任何源文件）；备份里没有有效来源时拒绝，避免清空库。 */
export function restorePlaylistLibrary(raw: unknown): RestoreLibraryPlan {
  const plan = planRestoreLibrary(raw);
  if (plan.imported === 0) {
    throw new Error('备份中没有可恢复的播放列表来源，现有库未改动');
  }
  playlistLibrary.update(() => {
    saveLibrary(plan.list);
    return plan.list;
  });
  return plan;
}
