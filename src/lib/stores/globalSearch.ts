/**
 * 全局搜索的跨模块索引：把各 store 的事实聚成可检索条目，并提供跨组件跳转通道。
 *
 * 覆盖：视图（App 合并） / 播放列表 / 收藏 / 节目单（频道+节目） / 点播（源+片库+搜索结果）
 * / 观看记录 / 插件（已装+仓库） / 设置项 / 直播源 / 阅读进度。
 * 列表 / 节目单这类大数据按引用做缓存，避免播放列表改搜索词时重算上万条索引。
 */
import { derived, get, writable } from 'svelte/store';
import { bridge } from '../bridge';
import { favorites } from './favoritesStore';
import { playlistSession } from './playlistSession';
import { sourceConfig } from './sourceStore';
import { pluginStore } from './pluginStore';
import { vodBrowse, vodLibrary, vodSearch } from './vodStore';
import { watchHistory } from './watchStore';
import { bookProgressRecent } from './readingStore';
import { playlistLibrary, libraryKindLabel } from './playlistLibrary';
import { CATEGORIES } from './marketModel';
import {
  entrySearch,
  libraryEntries,
  SETTINGS_SEARCH_INDEX,
  type GlobalAction,
  type GlobalEntry,
} from './globalSearchModel';
import type { EpgChannel, EpgProgramme } from './epgStore';
import type { PlaylistImportResult } from './playlistSession';
import type { VodItem } from './vodStore';

interface RepoSearchInfo {
  id: string;
  name: string;
  version: string;
  category: string;
}

/** 插件仓库条目（`plugin_repo_list`），懒加载并缓存；失败可下次重试。 */
export const marketSearchRepo = writable<RepoSearchInfo[]>([]);
let repoLoaded = false;
let repoLoad: Promise<void> | null = null;

export function ensureMarketSearchRepo(): Promise<void> {
  if (repoLoaded) return Promise.resolve();
  if (repoLoad) return repoLoad;
  repoLoad = bridge
    .sendCommand<RepoSearchInfo[]>('plugin_repo_list')
    .then((items) => {
      marketSearchRepo.set(Array.isArray(items) ? items : []);
      repoLoaded = true;
    })
    .catch(() => {
      // 宿主暂不可用时保持空仓库索引，下次聚焦搜索再重试。
    })
    .finally(() => {
      repoLoad = null;
    });
  return repoLoad;
}

const CATEGORY_LABELS: Record<string, string> = Object.fromEntries(CATEGORIES.map((c) => [c.key, c.label]));

function pad2(n: number): string {
  return n < 10 ? `0${n}` : String(n);
}

function hhmm(ms: number): string {
  const d = new Date(ms);
  return `${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
}

const settingsEntries: GlobalEntry[] = SETTINGS_SEARCH_INDEX.map((seed) => ({
  key: `setting:${seed.groupId}:${seed.title}`,
  kind: 'setting',
  title: seed.title,
  titleLower: seed.title.toLowerCase(),
  subtitle: `设置 · ${seed.group}`,
  search: entrySearch(seed.title, seed.group, seed.keywords),
  action: { type: 'settings', groupId: seed.groupId } satisfies GlobalAction,
}));

let lastPlaylistData: PlaylistImportResult | null = null;
let cachedPlaylistEntries: GlobalEntry[] = [];
let lastEpgChannels: EpgChannel[] | null = null;
let lastEpgProgrammes: EpgProgramme[] | null = null;
let cachedEpgEntries: GlobalEntry[] = [];
let lastBrowseItems: VodItem[] | null = null;
let cachedBrowseEntries: GlobalEntry[] = [];

/**
 * 节目单索引按需构建（App 只在搜索面板打开或有关键词时调用）：
 * 避免 EPG 数据加载时在主线程白白构造上万条节目条目；按两数组引用缓存。
 * 时间文案按「分钟桶」缓存，19k 档 15 分钟节目只做 ~96 次 Date 格式化。
 */
export function epgSearchEntries(chs: EpgChannel[], progs: EpgProgramme[]): GlobalEntry[] {
  if (chs === lastEpgChannels && progs === lastEpgProgrammes) return cachedEpgEntries;
  lastEpgChannels = chs;
  lastEpgProgrammes = progs;
  const minuteLabels = new Map<number, string>();
  const timeLabel = (ms: number): string => {
    const bucket = Math.floor(ms / 60_000);
    let label = minuteLabels.get(bucket);
    if (label === undefined) {
      label = hhmm(ms);
      minuteLabels.set(bucket, label);
    }
    return label;
  };
  const chName = new Map(chs.map((ch) => [ch.id, ch.name]));
  const out: GlobalEntry[] = [];
  for (const ch of chs) {
    out.push({
      key: `epg:ch:${ch.id}`,
      kind: 'epg',
      title: ch.name,
      titleLower: ch.name.toLowerCase(),
      subtitle: `节目单频道 · ${ch.id}`,
      search: entrySearch(ch.name, ch.id),
      action: { type: 'epg', channelId: ch.id } satisfies GlobalAction,
    });
  }
  for (const p of progs) {
    const name = chName.get(p.channel_id) || p.channel_id;
    const time = `${timeLabel(p.start_ms)}–${timeLabel(p.stop_ms)}`;
    out.push({
      key: `epg:${p.channel_id}:${p.start_ms}`,
      kind: 'epg',
      title: p.title,
      titleLower: p.title.toLowerCase(),
      subtitle: `${name} · ${time}`,
      search: entrySearch(p.title, name, p.channel_id),
      action: { type: 'epg', channelId: p.channel_id, startMs: p.start_ms } satisfies GlobalAction,
    });
  }
  cachedEpgEntries = out;
  return out;
}

export const globalSearchIndex = derived(
  [
    favorites,
    playlistSession,
    playlistLibrary,
    sourceConfig,
    pluginStore,
    vodLibrary,
    vodBrowse,
    vodSearch,
    watchHistory,
    bookProgressRecent,
    marketSearchRepo,
  ],
  ([
    favs,
    session,
    libs,
    srcCfg,
    plugins,
    vlib,
    browse,
    search,
    history,
    books,
    repo,
  ]) => {
    const entries: GlobalEntry[] = [...settingsEntries];

    // 播放列表（按 data 引用缓存，改搜索词/排序不重建上万条）
    const data = session?.data ?? null;
    if (data !== lastPlaylistData) {
      lastPlaylistData = data;
      cachedPlaylistEntries = data
        ? data.items.map((item, idx) => {
            const title = item.title || item.url;
            const group = item.group || '未分组';
            return {
              key: `pl:${idx}`,
              kind: 'playlist',
              title,
              titleLower: title.toLowerCase(),
              subtitle: `${group} · ${item.url}`,
              search: entrySearch(title, group, item.url),
              action: { type: 'playlist', query: title } satisfies GlobalAction,
            };
          })
        : [];
    }
    entries.push(...cachedPlaylistEntries);

    // 我的播放列表（来源库）：点结果重新读取该来源，而不是按标题过滤频道
    entries.push(
      ...libraryEntries(
        libs.map((e) => ({
          id: e.id,
          name: e.name,
          kindLabel: libraryKindLabel(e.kind),
          source: e.source,
          count: e.lastCount,
          failed: !!e.lastError,
        })),
      ),
    );

    // 收藏
    for (const f of favs) {
      const title = f.title || f.url;
      entries.push({
        key: `fav:${f.url}`,
        kind: 'favorite',
        title,
        titleLower: title.toLowerCase(),
        subtitle: `收藏 · ${f.url}`,
        search: entrySearch(title, f.url),
        action: { type: 'favorite', url: f.url, title } satisfies GlobalAction,
      });
    }

    // 点播：片库源（点开进点播页）+ 已加载片库/搜索结果（打开时自动按标题搜索）
    for (const s of vlib.sources) {
      entries.push({
        key: `vod:src:${s.id}`,
        kind: 'vod',
        title: s.label || s.id,
        titleLower: (s.label || s.id).toLowerCase(),
        subtitle: `点播源 · ${s.brand} · ${s.itemCount} 条`,
        search: entrySearch(s.label, s.id, s.brand, s.categories.join(' ')),
        action: { type: 'view', view: 'vod' } satisfies GlobalAction,
      });
    }
    if (browse.items !== lastBrowseItems) {
      lastBrowseItems = browse.items;
      cachedBrowseEntries = browse.items.map((item) => ({
        key: `vod:item:${item.sourceId ?? ''}:${item.id}`,
        kind: 'vod' as const,
        title: item.title,
        titleLower: item.title.toLowerCase(),
        subtitle: `点播 · ${item.group || '片库'}`,
        search: entrySearch(item.title, item.group ?? '', item.sourceId ?? ''),
        action: { type: 'vod', query: item.title } satisfies GlobalAction,
      }));
    }
    entries.push(...cachedBrowseEntries);
    if (search.items !== browse.items) {
      for (const item of search.items) {
        entries.push({
          key: `vod:search:${item.sourceId ?? ''}:${item.id}`,
          kind: 'vod',
          title: item.title,
          titleLower: item.title.toLowerCase(),
          subtitle: `点播搜索 · ${item.group || '结果'}`,
          search: entrySearch(item.title, item.group ?? '', item.sourceId ?? ''),
          action: { type: 'vod', query: item.title } satisfies GlobalAction,
        });
      }
    }

    // 观看记录
    for (const w of history) {
      const extra = [w.episodeLabel, w.source].filter(Boolean).join(' · ');
      entries.push({
        key: `watch:${w.id}`,
        kind: 'history',
        title: w.title || w.url,
        titleLower: (w.title || w.url).toLowerCase(),
        subtitle: `观看记录${extra ? ` · ${extra}` : ''}`,
        search: entrySearch(w.title, w.episodeLabel ?? '', w.source ?? '', w.url),
        action: { type: 'vod', query: w.title || w.url } satisfies GlobalAction,
      });
    }

    // 插件：已装（事实） + 仓库（未装的补齐）
    const installed = new Set<string>();
    for (const p of plugins) {
      installed.add(p.id);
      entries.push({
        key: `plugin:installed:${p.id}`,
        kind: 'plugin',
        title: p.name || p.id,
        titleLower: (p.name || p.id).toLowerCase(),
        subtitle: `已安装插件 · v${p.version} · ${p.enabled ? '已启用' : '已停用'}`,
        search: entrySearch(p.name, p.id, p.category, p.version, p.enabled ? '启用' : '停用'),
        action: { type: 'market', query: p.name || p.id } satisfies GlobalAction,
      });
    }
    for (const r of repo) {
      if (installed.has(r.id)) continue;
      const catLabel = CATEGORY_LABELS[r.category] || r.category;
      entries.push({
        key: `plugin:repo:${r.id}`,
        kind: 'plugin',
        title: r.name || r.id,
        titleLower: (r.name || r.id).toLowerCase(),
        subtitle: `插件市场 · ${catLabel} · v${r.version}`,
        search: entrySearch(r.name, r.id, r.category, catLabel, r.version),
        action: { type: 'market', query: r.name || r.id } satisfies GlobalAction,
      });
    }

    // 直播源：发现源 + 已确认源
    for (const d of srcCfg.discovery) {
      entries.push({
        key: `source:d:${d.id}`,
        kind: 'source',
        title: d.url,
        titleLower: d.url.toLowerCase(),
        subtitle: `发现源 · ${d.kind}${d.enabled ? '' : ' · 已停用'}`,
        search: entrySearch(d.url, d.kind, d.id, d.enabled ? '启用' : '停用'),
        action: { type: 'source' } satisfies GlobalAction,
      });
    }
    for (const s of srcCfg.sources) {
      entries.push({
        key: `source:s:${s.id}`,
        kind: 'source',
        title: s.url,
        titleLower: s.url.toLowerCase(),
        subtitle: `直播源 · ${s.kind} · 优先级 ${s.priority}${s.enabled ? '' : ' · 已停用'}`,
        search: entrySearch(s.url, s.kind, s.id, s.enabled ? '启用' : '停用'),
        action: { type: 'source' } satisfies GlobalAction,
      });
    }

    // 阅读进度
    for (const b of books) {
      entries.push({
        key: `book:${b.bookId}:${b.chapterId}`,
        kind: 'book',
        title: b.title || b.bookId,
        titleLower: (b.title || b.bookId).toLowerCase(),
        subtitle: `阅读进度${b.chapterTitle ? ` · ${b.chapterTitle}` : ''}`,
        search: entrySearch(b.title ?? '', b.bookId, b.chapterTitle ?? '', b.chapterId),
        action: {
          type: 'book',
          bookId: b.bookId,
          chapterId: b.chapterId,
          offset: b.offset,
        } satisfies GlobalAction,
      });
    }

    return entries;
  },
);

/** 跨组件跳转通道：目标视图挂载（或已挂载）后消费一次。 */
export type GlobalJump =
  | { seq: number; kind: 'playlist'; query: string; url?: string }
  | { seq: number; kind: 'library'; id: string; name: string }
  | { seq: number; kind: 'market'; query: string }
  | { seq: number; kind: 'epg'; channelId: string; startMs?: number };

export const globalJump = writable<GlobalJump | null>(null);
let jumpSeq = 0;

export function requestGlobalJump(
  jump:
    | { kind: 'playlist'; query: string; url?: string }
    | { kind: 'library'; id: string; name: string }
    | { kind: 'market'; query: string }
    | { kind: 'epg'; channelId: string; startMs?: number },
): void {
  globalJump.set({ ...jump, seq: ++jumpSeq });
}

export function takeGlobalJump<K extends GlobalJump['kind']>(kind: K): Extract<GlobalJump, { kind: K }> | null {
  const cur = get(globalJump);
  if (!cur || cur.kind !== kind) return null;
  globalJump.set(null);
  return cur as Extract<GlobalJump, { kind: K }>;
}
