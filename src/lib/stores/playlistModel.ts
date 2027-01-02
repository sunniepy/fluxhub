/**
 * 播放列表纯模型（S5 · 设计定稿 2026-12-16）。
 *
 * 这里只做「数据 → 显示什么」的纯计算：分组过滤、多词 AND 搜索、三种排序、
 * 分组命中统计、搜索片段高亮、可见窗口切片。Svelte 组件只负责把结果画出来、
 * 把用户动作转成状态变化；不把过滤 / 排序 / 序号规则散落在模板里。
 *
 * 独立成文件还有一个目的：这些规则可以在 node 里直接单测（`npm run probe:playlist`），
 * 不依赖浏览器或宿主。
 */

export interface PlaylistItem {
  /** 后端 m3u 位置（0 起），排序 / 分组过滤后仍保留，用于「原始 #n」。 */
  index: number;
  id: string;
  /**
   * 条目类型（v2.19 起由后端 `kind` 字段给出）。
   *
   * 来源是中枢出口的 `fluxhub-kind` / `hint_kind`：`epg` 这类不可播条目在解析层就被丢掉，
   * 不会出现在这里；`music` 落成 `vod`（内核没有独立音频类型）。**老数据可能没有这个字段**
   * （后端升级前写入的播放列表），所以是可选的，缺省按 `live` 理解——这也是客户端一直以来的口径。
   */
  kind?: 'live' | 'vod' | 'book' | 'file';
  title: string;
  url: string;
  group: string;
  logo: string | null;
}

export interface PlaylistGroup {
  name: string;
  count: number;
}

export type PlaylistSort = 'original' | 'name' | 'group';

export const SORT_LABELS: Record<PlaylistSort, string> = {
  original: '原始顺序',
  name: '按名称 A→Z',
  group: '按分组',
};

export interface FavoriteJumpPlan {
  mode: 'url' | 'filter' | 'empty';
  /** `mode='url'` 时命中条目的后端 index（`data-row` 与 `selectedIndex` 都用它）。 */
  index: number | null;
  query: string;
  notice: string;
}

/**
 * 全局搜索点收藏结果的定位计划：
 * - 播放列表里存在该 URL → 精确按 URL 定位原条目（不靠标题，改名/重名都能命中）；
 * - URL 不在当前列表 → 回退按标题筛选并如实提示；
 * - 尚未导入播放列表 → 空计划（只切到播放列表）。
 */
export function planFavoriteJump(
  items: PlaylistItem[] | null | undefined,
  url: string,
  title: string,
): FavoriteJumpPlan {
  const cleanUrl = url.trim();
  const label = title.trim() || cleanUrl || '该收藏';
  if (!items || items.length === 0) return { mode: 'empty', index: null, query: '', notice: '' };
  const hit = cleanUrl ? items.find((it) => it.url === cleanUrl) : undefined;
  if (hit) {
    return { mode: 'url', index: hit.index, query: '', notice: `已定位收藏：${label}` };
  }
  return {
    mode: 'filter',
    index: null,
    query: label,
    notice: `当前播放列表未包含该收藏地址，已按标题筛选：${label}`,
  };
}

/** 搜索词按空白拆成多词 AND；空串返回空数组。 */
export function splitTerms(query: string): string[] {
  const q = query.trim().toLowerCase();
  return q ? q.split(/\s+/).filter(Boolean) : [];
}

/**
 * 每条的搜索串只拼一次：导入后条目不可变，搜索框每敲一个字都要对全量条目
 * 过滤 + 分组统计（各扫一遍），重复模板拼接与 toLowerCase 是白白浪费。
 */
const HAYSTACK = new WeakMap<PlaylistItem, string>();

function haystack(item: PlaylistItem): string {
  let h = HAYSTACK.get(item);
  if (h === undefined) {
    h = `${item.title} ${item.group} ${item.url}`.toLowerCase();
    HAYSTACK.set(item, h);
  }
  return h;
}

function matchesTerms(item: PlaylistItem, terms: string[]): boolean {
  if (terms.length === 0) return true;
  const h = haystack(item);
  return terms.every((t) => h.includes(t));
}

/** 当前分组 + 搜索词过滤后的条目（保持原始顺序，排序由 sortItems 负责）。 */
export function filterItems(
  items: PlaylistItem[],
  group: string | null,
  terms: string[],
): PlaylistItem[] {
  return items.filter((item) => {
    if (group !== null && item.group !== group) return false;
    return matchesTerms(item, terms);
  });
}

export interface GroupHit extends PlaylistGroup {
  /** 当前搜索词在该组内的命中数；无搜索词时等于组内条目数。 */
  hits: number;
  zero: boolean;
}

/**
 * 分组列表 + 命中计数。
 *
 * - 无搜索词：直接沿用后端 `groups`（数量降序、同数按名字升序），不前端重排；
 * - 有搜索词：计数切为命中数，按命中数降序（同数保持后端顺序），0 命中的组
 *   保留位置并清零（`zero=true`），避免侧栏跳动；
 * - 后端遗漏的分组（理论不会）按首次出现补在末尾，保证条目不会「无组可选」。
 */
export function groupHits(
  items: PlaylistItem[],
  groups: PlaylistGroup[],
  terms: string[],
): GroupHit[] {
  const counts = new Map<string, number>();
  if (terms.length === 0) {
    for (const item of items) addCount(counts, item.group);
  } else {
    for (const item of items) {
      if (matchesTerms(item, terms)) addCount(counts, item.group);
    }
  }
  return assembleGroupHits(items, groups, counts, terms.length > 0);
}

function addCount(counts: Map<string, number>, group: string): void {
  counts.set(group, (counts.get(group) ?? 0) + 1);
}

/**
 * 由「组 → 命中数」拼出分组栏（groupHits 与 buildPlaylistView 共用，避免同一套
 * 0 命中保留位置 / 缺组补末尾 / 稳定排序规则写两份）。
 */
function assembleGroupHits(
  items: PlaylistItem[],
  groups: PlaylistGroup[],
  counts: Map<string, number>,
  hasTerms: boolean,
  favoriteFilter = false,
): GroupHit[] {
  const seen = new Set(groups.map((g) => g.name));
  let out: GroupHit[];
  if (!hasTerms) {
    // 无搜索词：直接沿用后端 groups（数量降序、同数按名字升序），不前端重排。
    out = groups.map((g) => {
      // 收藏筛选下没有收藏的组不在 counts 里，必须显示 0 而不是全量 g.count。
      const hits = counts.get(g.name) ?? (favoriteFilter ? 0 : g.count);
      return { name: g.name, count: g.count, hits, zero: hits === 0 };
    });
    for (const item of items) {
      if (seen.has(item.group)) continue;
      seen.add(item.group);
      const hits = counts.get(item.group) ?? 0;
      out.push({ name: item.group, count: hits, hits, zero: hits === 0 });
    }
    return out;
  }
  out = groups.map((g) => {
    const hits = counts.get(g.name) ?? 0;
    return { name: g.name, count: g.count, hits, zero: hits === 0 };
  });
  for (const item of items) {
    if (seen.has(item.group)) continue;
    seen.add(item.group);
    const hits = counts.get(item.group) ?? 0;
    out.push({ name: item.group, count: hits, hits, zero: hits === 0 });
  }
  // Array.prototype.sort 是稳定排序：同命中数保持后端顺序。
  return out.sort((a, b) => b.hits - a.hits);
}

/** 名称排序共用一个 collator：每次 localeCompare(locale) 都会重建比较器。 */
let nameCollator: Intl.Collator | null = null;

function compareName(a: PlaylistItem, b: PlaylistItem): number {
  if (!nameCollator) nameCollator = new Intl.Collator('zh-Hans-CN');
  return nameCollator.compare(a.title, b.title) || a.index - b.index;
}

function isOrdered(items: PlaylistItem[], cmp: (a: PlaylistItem, b: PlaylistItem) => number): boolean {
  for (let i = 1; i < items.length; i++) {
    if (cmp(items[i - 1], items[i]) > 0) return false;
  }
  return true;
}

/** 三种排序；均以原始 index 作为稳定的最终次序，避免同名条目抖动。 */
export function sortItems(
  items: PlaylistItem[],
  sort: PlaylistSort,
  groupOrder: string[] = [],
): PlaylistItem[] {
  const out = [...items];
  // 常见路径（刚导入 / 刚筛选完的原始顺序）本来就是有序的：只花一遍 O(n) 确认就返回，
  // 不做 n log n 排序；乱序才真正排序。
  if (sort === 'name') {
    if (!isOrdered(out, compareName)) out.sort(compareName);
    return out;
  }
  if (sort === 'group') {
    const rank = new Map(groupOrder.map((name, i) => [name, i] as const));
    const unknown = groupOrder.length;
    const rankOf = (name: string) => rank.get(name) ?? unknown;
    const cmp = (a: PlaylistItem, b: PlaylistItem) => rankOf(a.group) - rankOf(b.group) || a.index - b.index;
    if (!isOrdered(out, cmp)) out.sort(cmp);
    return out;
  }
  const byIndex = (a: PlaylistItem, b: PlaylistItem) => a.index - b.index;
  if (!isOrdered(out, byIndex)) out.sort(byIndex);
  return out;
}

export interface PlaylistView {
  /** 当前分组 + 搜索 + 排序后的完整结果（播放队列与可见窗口都基于它）。 */
  visible: PlaylistItem[];
  /** 仅按搜索词（跨分组）的命中条目：侧栏「全部」与「命中 x/y」用。 */
  allMatches: PlaylistItem[];
  /** 仅按搜索词（跨分组）的命中数：等于 `allMatches.length`，保留是为了既有调用点不改。 */
  allHits: number;
  groups: GroupHit[];
}

export function buildPlaylistView(
  items: PlaylistItem[],
  groups: PlaylistGroup[],
  group: string | null,
  query: string,
  sort: PlaylistSort,
  /** 传 Set 时只保留已收藏 URL（“收藏”筛选）；跨组命中、分组计数与可见列表同口径。 */
  favoriteUrls?: Set<string> | null,
): PlaylistView {
  const terms = splitTerms(query);
  const hasTerms = terms.length > 0;
  // 一次遍历同时得到：跨组命中、按组命中计数、当前分组结果。
  // 旧写法 filterItems 扫一遍、scoped 再扫一遍、groupHits 又扫一遍（有搜索词时三次全量）。
  const allMatches: PlaylistItem[] = [];
  const counts = new Map<string, number>();
  for (const item of items) {
    if (favoriteUrls && !favoriteUrls.has(item.url)) continue;
    if (hasTerms && !matchesTerms(item, terms)) continue;
    allMatches.push(item);
    addCount(counts, item.group);
  }
  let scoped = allMatches;
  if (group !== null) {
    scoped = [];
    for (const item of allMatches) {
      if (item.group === group) scoped.push(item);
    }
  }
  const visible = sortItems(scoped, sort, groups.map((g) => g.name));
  return {
    visible,
    allMatches,
    allHits: allMatches.length,
    groups: assembleGroupHits(items, groups, counts, hasTerms, !!favoriteUrls),
  };
}

/**
 * 播放列表视图行：把「一条线路一行」折成「一个频道一行」后的那一行（R82）。
 *
 * 与 `channelFold.ChannelRow` 的区别（两者不合并，因为口径不同）：
 * - `ChannelRow.no` 是**全表**按台编号（遥控数字键用），与筛选无关；
 * - `ViewRow.key` 是**行键**，取该台在当前可见结果里的第一条的 `index`，用来替代原来的
 *   `data-row={item.index}` / `selectedIndex`——行键仍然是条目 `index`，所以虚拟滚动、
 *   收藏定位、roving tabindex 全部不用引入第二套坐标。
 *
 * 为什么取「当前排序下的第一条」而不是「全表 index 最小那条」：同一频道的各条线路
 * `title` 与 `group` 相同，三种排序下它们必然彼此相邻、且同台内按 `index` 升序
 * （`compareName` 相等时回落 `index`，`按分组` 与 `原始顺序` 亦然），所以取第一条
 * 就等于取 index 最小的那条。这样折叠只需一次线性归并，不重排、不打乱用户选的排序。
 */
export interface ViewRow {
  /** 行键 = 该台在可见结果里第一条的 `index`。 */
  key: number;
  /** 主线路：标题 / 分组 / logo / 地址 / 播放都取它。 */
  main: PlaylistItem;
  /** 该台在可见结果里的全部线路（含 main），按输入顺序（同 `index` 升序）。 */
  lines: PlaylistItem[];
}

/**
 * 折成视图行：**保持输入顺序**（不排序，排序是调用方的事），按 `id` 首现归并。
 *
 * - 空 `id` 不合并：判不出「是不是同一个台」时宁可多一行，也不要把两个台并成一个。
 * - 复杂度 O(n)，一次遍历 + 一张 `id → 行` 的 Map。
 */
export function foldView(items: PlaylistItem[]): ViewRow[] {
  const rows: ViewRow[] = [];
  const byId = new Map<string, ViewRow>();
  for (const item of items) {
    const key = item.id.trim();
    const hit = key ? byId.get(key) : undefined;
    if (hit) {
      hit.lines.push(item);
      continue;
    }
    const row: ViewRow = { key: item.index, main: item, lines: [item] };
    rows.push(row);
    if (key) byId.set(key, row);
  }
  return rows;
}

/**
 * 条目 `index` → 它所在行的行键。命中备线时返回该台主线路的 `index`。
 *
 * 什么时候需要它：`selectedIndex` / `planFavoriteJump` / `lastPlayed` 拿到的可能是
 * **备线**的 `index`（上次播的就是第二条线、收藏的是备线地址），而行键只有主线路那一个。
 * 找不到（不在当前结果里）返回 `null`，调用方自己决定回落，不要瞎猜一个行键。
 */
export function rowKeyOf(rows: ViewRow[], index: number): number | null {
  for (const row of rows) {
    if (row.lines.some((line) => line.index === index)) return row.key;
  }
  return null;
}

export interface RowWindow {
  start: number;
  end: number;
  topPad: number;
  bottomPad: number;
}

/**
 * 虚拟滚动窗口：按首行实测高度 `rowH` 与容器视口高度 `viewportH` 切出可见条目。
 * 上下留 `overscan` 行缓冲，返回渲染范围与占位高度（上下 padding 或 spacer）。
 */
export function visibleWindow(
  total: number,
  scrollTop: number,
  viewportH: number,
  rowH: number,
  overscan = 6,
): RowWindow {
  if (total <= 0 || rowH <= 0) return { start: 0, end: 0, topPad: 0, bottomPad: 0 };
  const first = Math.floor(Math.max(0, scrollTop) / rowH);
  const count = Math.ceil(Math.max(0, viewportH) / rowH) + 1;
  const start = Math.max(0, Math.min(total, first - overscan));
  const end = Math.max(start, Math.min(total, first + count + overscan));
  return {
    start,
    end,
    topPad: start * rowH,
    bottomPad: (total - end) * rowH,
  };
}

export interface HighlightPart {
  text: string;
  hit: boolean;
}

function escapeRegExp(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/**
 * 为一组搜索词预编译高亮器：正则与词集合只建一次，视图按行渲染时复用。
 * 逐行逐字段调 `highlightParts` 会为同一组词反复 new RegExp（每屏几十次）。
 */
export type Highlighter = (text: string) => HighlightPart[];

export function createHighlighter(terms: string[]): Highlighter {
  const clean = terms.map((t) => t.trim()).filter(Boolean);
  if (clean.length === 0) return (text) => [{ text, hit: false }];
  const sorted = [...new Set(clean)].sort((a, b) => b.length - a.length);
  let re: RegExp;
  try {
    re = new RegExp(`(${sorted.map(escapeRegExp).join('|')})`, 'gi');
  } catch {
    return (text) => [{ text, hit: false }];
  }
  const lower = new Set(sorted.map((t) => t.toLowerCase()));
  return (text) => {
    if (!text) return [{ text: '', hit: false }];
    const parts = text.split(re).filter((s) => s.length > 0);
    return parts.map((part) => ({ text: part, hit: lower.has(part.toLowerCase()) }));
  };
}

/**
 * 把文本按搜索词切成片段供高亮（`--accent-weak` + 700，不引入新色）。
 * 多词时按最长优先匹配，大小写不敏感；无搜索词返回整段非命中。
 */
export function highlightParts(text: string, terms: string[]): HighlightPart[] {
  return createHighlighter(terms)(text);
}

/** 标题缺失或与地址相同时，列表行只显示等宽地址一行（edges 04）。 */
export function titleIsUrl(item: PlaylistItem): boolean {
  const t = item.title.trim();
  const u = item.url.trim();
  return !t || t === u;
}

/** 无 logo 时的首字：标题与地址不同取标题首字，否则取地址文件名首字符。 */
export function itemInitial(item: PlaylistItem): string {
  const t = item.title.trim();
  const u = item.url.trim();
  if (t && t !== u) return Array.from(t)[0] ?? '?';
  const filename = u.replace(/[?#].*$/, '').split(/[\\/]/).pop()?.trim() ?? '';
  return Array.from(filename)[0] ?? Array.from(u)[0] ?? '?';
}

/** 路径只留文件名（页头胶囊 / 详情标题用），兼容 / 与 \。 */
export function baseName(path: string): string {
  const clean = path.trim().replace(/[\\/]+$/, '');
  if (!clean) return path;
  const parts = clean.split(/[\\/]/);
  return parts[parts.length - 1] || clean;
}

/**
 * 「最近导入」准入：跳过路径里的隐藏目录段（`.xxx`，例如仓库内测试临时目录
 * `.tap-verify`），避免这类本机开发路径被记住、再随设置导出带出去。
 * 只看目录段，不拦用户自己的隐藏文件（如 `.m3u` 结尾的文件名）。
 */
export function isHiddenRecentPath(path: string): boolean {
  const clean = path.trim().replace(/[\\/]+$/, '');
  if (!clean) return true;
  const parts = clean.split(/[\\/]/);
  return parts.slice(0, -1).some((seg) => seg.startsWith('.') && seg !== '.' && seg !== '..');
}

/**
 * 拆成「文件名 + 所在目录」：空态「最近导入」用文件名做主行、目录做次行，
 * 一眼分辨同名文件，长路径也不会把文件名一起截掉。
 */
export function splitPath(path: string): { dir: string; name: string } {
  const raw = path.trim();
  const clean = raw.replace(/[\\/]+$/, '');
  if (!clean) return { dir: '', name: raw };
  const cut = Math.max(clean.lastIndexOf('/'), clean.lastIndexOf('\\'));
  if (cut < 0) return { dir: '', name: clean };
  return { dir: clean.slice(0, cut), name: clean.slice(cut + 1) };
}
