/**
 * 插件市场会话级状态（不落盘）。
 *
 * MarketView 随视图切换卸载/重挂载（App `{#if view === 'market'}`）：
 * 搜索词、分类、排序与筛选若只放在组件 `$state`，切去设置再回来就全丢了。
 * 这里只保存用户的浏览条件；仓库/已装事实仍每次由宿主命令重新拉取。
 */
import { get, writable } from 'svelte/store';
import type { SortBy } from './marketModel';

export type MarketFilter = 'all' | 'installed' | 'updates';

export const MARKET_SORTS: readonly SortBy[] = ['rating', 'downloads', 'name'];
export const MARKET_FILTERS: readonly MarketFilter[] = ['all', 'installed', 'updates'];

export interface MarketQuery {
  category: string | null;
  text: string;
  sort: SortBy;
  filter: MarketFilter;
}

export function defaultMarketQuery(): MarketQuery {
  return { category: null, text: '', sort: 'rating', filter: 'all' };
}

/** 归一化任意快照：未知排序/筛选回默认值，坏结构不抛错（视图初始化不因旧快照崩溃）。 */
export function normalizeMarketQuery(raw: unknown): MarketQuery {
  const base = defaultMarketQuery();
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return base;
  const row = raw as Record<string, unknown>;
  const categoryRaw = typeof row.category === 'string' ? row.category.trim() : '';
  const category = categoryRaw || null;
  const text = typeof row.text === 'string' ? row.text : '';
  const sort =
    typeof row.sort === 'string' && (MARKET_SORTS as readonly string[]).includes(row.sort)
      ? (row.sort as SortBy)
      : base.sort;
  const filter =
    typeof row.filter === 'string' && (MARKET_FILTERS as readonly string[]).includes(row.filter)
      ? (row.filter as MarketFilter)
      : base.filter;
  return { category, text, sort, filter };
}

export const marketQuery = writable<MarketQuery>(defaultMarketQuery());

/** 写入浏览条件；内容不变时不触发订阅者，避免每次输入产生无意义通知。 */
export function rememberMarketQuery(state: MarketQuery): void {
  const next = normalizeMarketQuery(state);
  const cur = get(marketQuery);
  if (
    cur.category === next.category &&
    cur.text === next.text &&
    cur.sort === next.sort &&
    cur.filter === next.filter
  ) {
    return;
  }
  marketQuery.set(next);
}

/** 清空筛选条件（保留排序偏好）。 */
export function resetMarketQuery(): void {
  const cur = get(marketQuery);
  rememberMarketQuery({ ...defaultMarketQuery(), sort: cur.sort });
}
