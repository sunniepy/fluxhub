/**
 * 全局搜索的纯模型：结果类型、分类元信息、设置项静态索引与排序/截断规则。
 *
 * 不依赖 DOM / 宿主 / Svelte store —— `globalSearch.ts` 负责把各模块数据聚成
 * `GlobalEntry[]`，App 只做输入框与动作分发；规则可在 node 侧单测（probe:stores）。
 */
import type { ViewId } from '../shortcuts';

export type GlobalKind =
  | 'view'
  | 'playlist'
  | 'favorite'
  | 'library'
  | 'epg'
  | 'vod'
  | 'history'
  | 'plugin'
  | 'setting'
  | 'source'
  | 'book';

export type GlobalAction =
  | { type: 'view'; view: ViewId }
  | { type: 'settings'; groupId: string }
  | { type: 'playlist'; query: string }
  | { type: 'favorite'; url: string; title: string }
  | { type: 'library'; id: string; name: string }
  | { type: 'market'; query: string }
  | { type: 'epg'; channelId: string; startMs?: number }
  | { type: 'source' }
  | { type: 'vod'; query: string }
  | { type: 'book'; bookId: string; chapterId: string; offset: number };

export interface GlobalEntry {
  /** 全索引唯一键（`view:settings` / `epg:ch:start` / `pl:3` …）。 */
  key: string;
  kind: GlobalKind;
  title: string;
  subtitle: string;
  /** 预拼好的小写检索串：标题 + 副标题 + 额外关键词。 */
  search: string;
  /**
   * 小写标题（与 `title` 同步）。
   *
   * 为什么单独存：`searchGlobal` 每个条目每按键都要比标题。早先用 WeakMap 现取现算，
   * 2.9 万条索引时 WeakMap 查找本身就占掉约一半耗时（实测 7.5ms → 3.8ms）；
   * 索引在构建时就已知标题，直接落成字段是零成本读。
   * 外部（探针/基准）构造的条目可以不填，`searchGlobal` 会退回现算。
   */
  titleLower: string;
  action: GlobalAction;
}

export interface GlobalSearchGroup {
  kind: GlobalKind;
  label: string;
  /** 该分类命中总数（可能大于 items.length）。 */
  total: number;
  items: GlobalEntry[];
}

export interface GlobalSearchResult {
  groups: GlobalSearchGroup[];
  /** 所有分类命中总数。 */
  total: number;
  /** 实际展示的条目数（各分类截断后之和）。 */
  shown: number;
  /** 归一后的检索词（用于高亮）。 */
  terms: string[];
}

export const KIND_META: Record<GlobalKind, { label: string; order: number }> = {
  view: { label: '视图', order: 0 },
  playlist: { label: '播放列表', order: 1 },
  favorite: { label: '收藏', order: 2 },
  library: { label: '我的播放列表', order: 3 },
  epg: { label: '节目单', order: 4 },
  vod: { label: '点播', order: 5 },
  history: { label: '观看记录', order: 6 },
  plugin: { label: '插件', order: 7 },
  setting: { label: '设置', order: 8 },
  source: { label: '直播源', order: 9 },
  book: { label: '阅读', order: 10 },
};

export const KIND_ORDER: GlobalKind[] = (Object.keys(KIND_META) as GlobalKind[]).sort(
  (a, b) => KIND_META[a].order - KIND_META[b].order,
);

export const DEFAULT_SEARCH_LIMIT = 8;
export const EXPANDED_SEARCH_LIMIT = 100;
export const RECENT_SEARCH_MAX = 6;

export interface SettingsSearchSeed {
  groupId: string;
  group: string;
  title: string;
  keywords: string;
}

/** 设置页字段索引（卡片标题 id 与 SettingsView 的 `#grp-*` 对齐）。 */
export const SETTINGS_SEARCH_INDEX: SettingsSearchSeed[] = [
  { groupId: 'grp-appearance', group: '外观', title: '主题', keywords: 'A 纯黑 B 柔光 C 浅色 配色 theme' },
  { groupId: 'grp-appearance', group: '外观', title: '界面密度', keywords: '单列 紧凑 density single compact' },
  { groupId: 'grp-appearance', group: '外观', title: '字号缩放', keywords: '文字 大小 textScale 缩放' },
  { groupId: 'grp-appearance', group: '外观', title: '界面动效', keywords: '减少动效 动画 motion 系统' },
  { groupId: 'grp-playback', group: '播放', title: '播放方式', keywords: '内置 外置 播放器 embedded external playerMode' },
  { groupId: 'grp-playback', group: '播放', title: '硬件解码', keywords: 'hwdec 硬解 视频解码' },
  { groupId: 'grp-playback', group: '播放', title: '续播与记忆', keywords: 'resume 播放位置 记忆' },
  { groupId: 'grp-playback', group: '播放', title: '播放音量', keywords: 'volume 声音 音量' },
  { groupId: 'grp-playback', group: '播放', title: 'FFmpeg 本地中继', keywords: 'relay 直播 重封装 HLS' },
  { groupId: 'grp-voice', group: '语音播报', title: '语音播报开关', keywords: 'announcements 启用 播报' },
  { groupId: 'grp-voice', group: '语音播报', title: '播报级别', keywords: '仅严重 重要 全部 preset 预设' },
  { groupId: 'grp-voice', group: '语音播报', title: '播报场景', keywords: '任务 播放 直播 系统 scenes' },
  { groupId: 'grp-voice', group: '语音播报', title: '播报音色', keywords: 'voice SAPI 神经 离线 音色' },
  { groupId: 'grp-voice', group: '语音播报', title: '语速与音量', keywords: 'rate 语速 播报音量' },
  { groupId: 'grp-voice', group: '语音播报', title: '压低播放器音量', keywords: 'duck 闪避 ducking 压低比例' },
  { groupId: 'grp-voice', group: '语音播报', title: '免打扰时段', keywords: 'quiet hours 安静 时段' },
  { groupId: 'grp-pet', group: '桌宠', title: '桌宠显示与尺寸', keywords: 'pet 桌宠 开关 大小 置顶' },
  { groupId: 'grp-pet', group: '桌宠', title: '桌宠语音', keywords: 'pet tts 语音包 预录 离线' },
  { groupId: 'grp-reader', group: '阅读', title: '阅读主题', keywords: '暖色 夜间 reader theme' },
  { groupId: 'grp-reader', group: '阅读', title: '阅读字号', keywords: 'fontScale 字体 大小' },
  { groupId: 'grp-translation', group: '翻译与 AI', title: '翻译后端', keywords: 'translation backend 自动 本地 在线 auto local online' },
  { groupId: 'grp-translation', group: '翻译与 AI', title: '直播双语语种', keywords: 'liveFrom liveTo 源语言 目标语言 翻译' },
  { groupId: 'grp-translation', group: '翻译与 AI', title: '云端 AI', keywords: 'ai cloudEnabled 云端 开关 外发' },
  { groupId: 'grp-plugin', group: '插件', title: '插件与配置', keywords: 'plugin 已装 配置 plugin_config' },
  { groupId: 'grp-plugin', group: '插件', title: '插件市场', keywords: 'market 插件 安装 本地仓库 fxp' },
  { groupId: 'grp-storage', group: '存储与诊断', title: '隐私与日志', keywords: 'telemetry 遥测 日志级别 logLevel privacy' },
  { groupId: 'grp-storage', group: '存储与诊断', title: '设置与收藏备份', keywords: 'backup export import 导出 导入 备份 收藏' },
  { groupId: 'grp-storage', group: '存储与诊断', title: '存储与诊断', keywords: 'storage 数据库 诊断 调试 debug' },
];

/** 统一生成小写检索串。 */
export function entrySearch(...parts: Array<string | null | undefined>): string {
  return parts.filter((x): x is string => !!x).join(' ').toLowerCase();
}

/** 「我的播放列表」来源库条目的最小事实（由调用方从 playlistLibrary 映射）。 */
export interface LibrarySeed {
  id: string;
  name: string;
  /** 类型人话（M3U 文件 / 本地目录 / 订阅地址）。 */
  kindLabel: string;
  source: string;
  count: number | null;
  failed: boolean;
}

/**
 * 来源库搜索条目：点结果等于在面板里打开该来源（不是按标题过滤频道），
 * 所以 action 带 id + 名称，由播放列表视图消费 globalJump 后重新读取来源。
 */
export function libraryEntries(seeds: LibrarySeed[]): GlobalEntry[] {
  return seeds.map((s) => ({
    key: `lib:${s.id}`,
    kind: 'library',
    title: s.name,
    titleLower: s.name.toLowerCase(),
    subtitle: `我的播放列表 · ${s.kindLabel}${s.failed ? ' · 源不可用' : s.count !== null ? ` · ${s.count} 条` : ''} · ${s.source}`,
    search: entrySearch(s.name, s.source, s.kindLabel, '我的播放列表 来源库 播放列表'),
    action: { type: 'library', id: s.id, name: s.name } satisfies GlobalAction,
  }));
}

function tokenize(raw: string): string[] {
  return raw.trim().toLowerCase().split(/\s+/).filter(Boolean);
}

/**
 * 全局搜索：多词 AND；标题命中优先于副标题/关键词命中；同分保持原索引顺序。
 * 每个分类最多取 `limitPerKind` 条；`expandedKind` 指定的分类放宽到 `EXPANDED_SEARCH_LIMIT`。
 *
 * 两段扫描（R34）：先用 `search`（已含标题）判是否命中，命中后才读小写标题算分。
 * 大多数条目在第一段就被排除，省掉对全表的标题取值；标题统一读 `titleLower` 字段，
 * 不再对 2 万条索引做 WeakMap 查找。
 */
export function searchGlobal(
  entries: GlobalEntry[],
  rawQuery: string,
  limitPerKind = DEFAULT_SEARCH_LIMIT,
  expandedKind?: GlobalKind,
): GlobalSearchResult {
  const terms = tokenize(rawQuery);
  if (terms.length === 0) return { groups: [], total: 0, shown: 0, terms: [] };
  const buckets = new Map<GlobalKind, Array<{ entry: GlobalEntry; score: number; order: number }>>();
  const phrase = terms.join(' ');

  for (let i = 0; i < entries.length; i++) {
    const entry = entries[i];
    const hay = entry.search;
    let matched = true;
    for (const term of terms) {
      if (!hay.includes(term)) {
        matched = false;
        break;
      }
    }
    if (!matched) continue;
    // 外部构造的条目可能没填 titleLower（探针/基准）：退回现算，语义不变。
    const title = entry.titleLower ?? entry.title.toLowerCase();
    let score = 0;
    for (const term of terms) {
      if (title === term || title.startsWith(term)) score += 0;
      else if (title.includes(term)) score += 1;
      else score += 3;
    }
    if (title === phrase) score -= 2;
    const list = buckets.get(entry.kind);
    const item = { entry, score, order: i };
    if (list) list.push(item);
    else buckets.set(entry.kind, [item]);
  }

  const groups: GlobalSearchGroup[] = [];
  let total = 0;
  let shown = 0;
  for (const kind of KIND_ORDER) {
    const list = buckets.get(kind);
    if (!list || list.length === 0) continue;
    list.sort((a, b) => a.score - b.score || a.order - b.order);
    const cap =
      kind === expandedKind
        ? Math.max(limitPerKind, EXPANDED_SEARCH_LIMIT)
        : Math.max(1, limitPerKind);
    const items = list.slice(0, cap).map((x) => x.entry);
    total += list.length;
    shown += items.length;
    groups.push({ kind, label: KIND_META[kind].label, total: list.length, items });
  }
  return { groups, total, shown, terms };
}

/** 归一化最近搜索：去空、去重（忽略大小写）、截断超长、上限 6 条。 */
export function normalizeRecentQueries(raw: unknown): string[] {
  if (!Array.isArray(raw)) return [];
  const out: string[] = [];
  const seen = new Set<string>();
  for (const item of raw) {
    if (typeof item !== 'string') continue;
    const q = item.trim().slice(0, 60);
    if (!q) continue;
    const k = q.toLowerCase();
    if (seen.has(k)) continue;
    seen.add(k);
    out.push(q);
    if (out.length >= RECENT_SEARCH_MAX) break;
  }
  return out;
}

/** 记录一次搜索：置顶、去重（忽略大小写）、最多保留 6 条。 */
export function pushRecentQuery(list: string[], raw: string): string[] {
  const q = raw.trim().slice(0, 60);
  if (!q) return normalizeRecentQueries(list);
  return normalizeRecentQueries([q, ...list]);
}
