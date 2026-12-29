/**
 * 播放列表「重新加载」的纯状态规划：从 PlaylistImport 抽出，便于 node 探针直接断言。
 *
 * 规则：保留当前分组（新列表里还有才保留）、按 URL 找回选中（找不到回第一条，
 * 除非用户主动取消过选中）、统计 URL 级新增/移除并生成提示文案；失败路径不在这里
 * （组件捕获异常保留旧列表）。
 */
import type { PlaylistGroup, PlaylistItem } from './playlistModel';

export interface ReloadPlan {
  group: string | null;
  selectedIndex: number | null;
  added: number;
  removed: number;
  notice: string;
}

export function diffPlaylistUrls(
  prevItems: PlaylistItem[],
  nextItems: PlaylistItem[],
): { added: number; removed: number } {
  const oldUrls = new Set(prevItems.map((it) => it.url));
  const newUrls = new Set(nextItems.map((it) => it.url));
  let added = 0;
  let removed = 0;
  for (const u of newUrls) if (!oldUrls.has(u)) added++;
  for (const u of oldUrls) if (!newUrls.has(u)) removed++;
  return { added, removed };
}

export function resolveReloadGroup(groups: PlaylistGroup[], prevGroup: string | null): string | null {
  if (prevGroup === null) return null;
  return groups.some((g) => g.name === prevGroup) ? prevGroup : null;
}

export function resolveReloadSelection(
  items: PlaylistItem[],
  prevSelectedUrl: string | null,
  deselected: boolean,
): number | null {
  const keep = prevSelectedUrl ? items.find((it) => it.url === prevSelectedUrl) : null;
  if (keep) return keep.index;
  return deselected ? null : items[0]?.index ?? null;
}

export function planPlaylistReload(
  prev: {
    items: PlaylistItem[];
    group: string | null;
    selectedUrl: string | null;
    deselected: boolean;
  },
  next: { items: PlaylistItem[]; groups: PlaylistGroup[]; count: number },
): ReloadPlan {
  const { added, removed } = diffPlaylistUrls(prev.items, next.items);
  const notice =
    added || removed
      ? `已重新加载：${next.count} 条（新增 +${added} / 移除 -${removed}）`
      : `已重新加载：${next.count} 条（内容无变化）`;
  return {
    group: resolveReloadGroup(next.groups, prev.group),
    selectedIndex: resolveReloadSelection(next.items, prev.selectedUrl, prev.deselected),
    added,
    removed,
    notice,
  };
}
