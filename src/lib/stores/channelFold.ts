/**
 * 频道折叠：把「一条线路一行」的播放列表条目折成「一个频道一行」。
 *
 * 为什么需要这一层：Relay 的订阅出口按 `RELAY_SUB_MAX_LINKS_PER_CHANNEL`（缺省 3）给同一频道
 * 多条线路，这些线路的 `tvg-id` / `id` 完全相同；`/sub/catalog.json` 导入时
 * （`parse_catalog_json`）也会把 `alt_urls` 展开成同 id 的多条。遥控频道号一旦按「条目序号」
 * 算，一个台就会占掉好几个号，数字键找台会一路撞到同台的备份线路上。
 *
 * 规则（可解释、可测，不猜）：
 * - 归并键是 `id`（稳定频道键 `rh:{归一标题}|{归一分组}`）。**空 id 不合并**——空 id 判不出
 *   「是不是同一个台」，硬合并会把两个不同的台并成一个，比不合并更糟。
 * - 行序 = 首次出现的顺序（输入先按 `index` 升序排再折，保证稳定）。
 * - `main` = 该频道里 `index` 最小的那条（主线路）；其余按 index 顺序进 `lines`。
 * - `title` / `group` / `logo` / `kind` 都跟 `main` 走：同一频道内不做字段裁决。
 *
 * 这一版只给「频道号」用（`channelSwitch` / EPG 选台）。播放列表视图仍按条目渲染——
 * 把视图也折成一台一行会牵动虚拟滚动的 `data-row`、收藏定位与 `visibleWindow`，
 * 那是另一次改动，不混在这一轮里做。
 */
import type { PlaylistItem } from './playlistModel';

export interface ChannelRow {
  /** 频道号（1 起）：折叠后的位置，不是条目序号。 */
  no: number;
  id: string;
  title: string;
  group: string;
  logo: string | null;
  kind?: PlaylistItem['kind'];
  /** 主线路（`index` 最小的那条）：起播用它。 */
  main: PlaylistItem;
  /** 该频道的全部线路（含 main），按 `index` 升序。 */
  lines: PlaylistItem[];
}

/**
 * 折叠成频道行。空列表返回空数组；不修改入参。
 *
 * 复杂度 O(n)：一次遍历 + 一张 `id → 行` 的 Map，不做嵌套查找。
 */
export function foldChannels(items: PlaylistItem[]): ChannelRow[] {
  const rows: ChannelRow[] = [];
  const byId = new Map<string, ChannelRow>();
  const ordered = [...items].sort((a, b) => a.index - b.index);
  for (const item of ordered) {
    const key = item.id.trim();
    const hit = key ? byId.get(key) : undefined;
    if (hit) {
      hit.lines.push(item);
      continue;
    }
    const row: ChannelRow = {
      no: rows.length + 1,
      id: item.id,
      title: item.title,
      group: item.group,
      logo: item.logo,
      kind: item.kind,
      main: item,
      lines: [item],
    };
    rows.push(row);
    if (key) byId.set(key, row);
  }
  return rows;
}

/** 频道总数（遥控越界提示与 OSD「共 N 个频道」用它，不是条目数）。 */
export function channelCount(items: PlaylistItem[]): number {
  return foldChannels(items).length;
}

/** 频道号 → 频道行。越界 / 非整数 / 空列表返回 `null`。 */
export function channelByNo(items: PlaylistItem[], n: number): ChannelRow | null {
  if (!Array.isArray(items) || items.length === 0) return null;
  if (!Number.isInteger(n) || n < 1) return null;
  return foldChannels(items)[n - 1] ?? null;
}

/**
 * 起播尝试顺序：**用户点的那条排第一，其余同台线路按 `index` 顺序跟在后面**。
 *
 * 用途（R81）：起播命令失败时换下一条线路重试。这里只决定"试的顺序"，不改清单、
 * 不改任何条目状态——"失败自动切换只影响选路，不影响清单"。
 *
 * 空 id 或该条目不在任何台里（理论上不会）→ 只返回它自己，不凭空造备线。
 */
export function fallbackLines(items: PlaylistItem[], item: PlaylistItem): PlaylistItem[] {
  const key = item.id.trim();
  if (!key) return [item];
  const row = foldChannels(items).find((r) => r.id.trim() === key);
  if (!row) return [item];
  const first = row.lines.find((line) => line.index === item.index) ?? row.main;
  return [first, ...row.lines.filter((line) => line.index !== first.index)];
}

/**
 * 按「引用」找起播尝试顺序：给播放队列项用（队列项只有 `id` / `url`，不是 `PlaylistItem`）。
 *
 * 查找优先级：**先按 `url` 精确命中条目**（最可靠——队列里存的就是真实线路地址），
 * 命中后走 `fallbackLines`；没命中再按 `id` 找该台的主线路排第一。
 * 都找不到返回空数组，调用方只管试它自己那一条，不要凭空造备线（列表可能已经换了）。
 */
export function fallbackFor(items: PlaylistItem[], ref: { id?: string; url?: string }): PlaylistItem[] {
  const url = ref.url?.trim();
  const hit = url ? items.find((it) => it.url === url) : undefined;
  if (hit) return fallbackLines(items, hit);
  const key = (ref.id ?? '').trim();
  if (!key) return [];
  const row = foldChannels(items).find((r) => r.id.trim() === key);
  if (!row) return [];
  return [row.main, ...row.lines.filter((line) => line.index !== row.main.index)];
}

/**
 * 条目 → 它所属频道的号。给「从 EPG 选台」「按 URL 定位在播台」这类落点用。
 *
 * 有 id 按 id 匹配；空 id 按 `index` 匹配（空 id 的条目在折叠里各自独立成行，`main` 就是它自己）。
 * 找不到返回 `null`——调用方据此如实报「不在当前播放列表」，不要回落成某个号。
 */
export function channelNoOf(items: PlaylistItem[], item: PlaylistItem | null | undefined): number | null {
  if (!item || !Array.isArray(items) || items.length === 0) return null;
  const key = item.id.trim();
  for (const row of foldChannels(items)) {
    if (key) {
      if (row.id.trim() === key) return row.no;
    } else if (row.main.index === item.index) {
      return row.no;
    }
  }
  return null;
}
