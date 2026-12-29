/**
 * 播放页「收藏」本地库（频道 / 本地文件 / 任意可播 URL 通用）。
 *
 * 存 localStorage `fluxhub.player.favorites`（与设置 store 的 localStorage 约定一致），
 * 不依赖宿主表结构；只做增删查与持久化，不猜可播性。上限 300 条，重复 URL 去重。
 */
import { get, writable } from 'svelte/store';
import { readStorage, writeStorage } from '../storage';

export interface FavoriteItem {
  url: string;
  title: string;
  addedAt: number;
}

const KEY = 'fluxhub.player.favorites';
const MAX_ITEMS = 300;

function clean(raw: unknown): FavoriteItem[] {
  if (!Array.isArray(raw)) return [];
  const out: FavoriteItem[] = [];
  const seen = new Set<string>();
  for (const it of raw) {
    if (!it || typeof it !== 'object') continue;
    const url = String((it as FavoriteItem).url ?? '').trim();
    if (!url || seen.has(url)) continue;
    seen.add(url);
    out.push({
      url,
      title: String((it as FavoriteItem).title ?? '').trim() || url,
      addedAt: Number((it as FavoriteItem).addedAt) || 0,
    });
  }
  return out.slice(0, MAX_ITEMS);
}

function load(): FavoriteItem[] {
  try {
    return clean(JSON.parse(readStorage(KEY) ?? '[]'));
  } catch {
    return [];
  }
}

function persist(list: FavoriteItem[]): void {
  const next = clean(list);
  favorites.set(next);
  writeStorage(KEY, JSON.stringify(next));
}

export const favorites = writable<FavoriteItem[]>(load());

export function isFavorite(url: string): boolean {
  const u = String(url ?? '').trim();
  return !!u && get(favorites).some((f) => f.url === u);
}

/** 收藏/取消收藏当前条目；返回操作后是否处于已收藏。 */
export function toggleFavorite(url: string, title: string): boolean {
  const u = String(url ?? '').trim();
  if (!u) return false;
  const list = get(favorites);
  if (list.some((f) => f.url === u)) {
    persist(list.filter((f) => f.url !== u));
    return false;
  }
  persist([{ url: u, title: String(title ?? '').trim() || u, addedAt: Date.now() }, ...list]);
  return true;
}

export function removeFavorite(url: string): void {
  const u = String(url ?? '').trim();
  if (!u) return;
  persist(get(favorites).filter((f) => f.url !== u));
}

/** 清空全部收藏（二次确认由调用方负责）。 */
export function clearFavorites(): void {
  persist([]);
}

/** 收藏备份文件内容：JSON，带 app/kind/version 便于识别；导入也接受旧版裸数组。 */
export function exportFavoritesJson(): string {
  return JSON.stringify(
    {
      app: 'FluxHub',
      kind: 'player-favorites',
      version: 1,
      exportedAt: new Date().toISOString(),
      favorites: get(favorites),
    },
    null,
    2,
  );
}

export interface FavoritesImportResult {
  added: number;
  duplicate: number;
  invalid: number;
  overflow: number;
  total: number;
}

/** 收藏备份文件大小上限：超过即拒绝，避免把超大非备份 JSON 读进内存。 */
export const FAVORITES_BACKUP_MAX_BYTES = 512 * 1024;

/** 导入结果提示文案（组件与单测共用，重复/无效/超限统一口径）。 */
export function favoritesImportNote(res: FavoritesImportResult): string {
  const extra = [
    res.duplicate ? `跳过重复 ${res.duplicate}` : '',
    res.invalid ? `跳过无效 ${res.invalid}` : '',
    res.overflow ? `超出上限 ${res.overflow}` : '',
  ].filter(Boolean);
  return res.added > 0
    ? `已导入 ${res.added} 条收藏${extra.length ? `（${extra.join(' / ')}）` : ''}，共 ${res.total} 条`
    : `未新增收藏${extra.length ? `（${extra.join(' / ')}）` : ''}`;
}

/**
 * 导入收藏备份：按 URL 去重合并到现有收藏（不清空当前收藏），达到 300 条上限后剩余计入 overflow。
 * 坏条目跳过并计数，不整份作废；结构不对才抛错。
 */
export function importFavorites(raw: unknown): FavoritesImportResult {
  let arr: unknown;
  if (Array.isArray(raw)) arr = raw;
  else if (raw && typeof raw === 'object' && Array.isArray((raw as { favorites?: unknown }).favorites)) {
    arr = (raw as { favorites: unknown[] }).favorites;
  } else {
    throw new Error('不是 FluxHub 收藏备份（缺少 favorites 数组）');
  }
  const list = get(favorites);
  const next = [...list];
  const seen = new Set(list.map((f) => f.url));
  let added = 0;
  let duplicate = 0;
  let invalid = 0;
  let overflow = 0;
  for (const it of arr as unknown[]) {
    if (!it || typeof it !== 'object') {
      invalid++;
      continue;
    }
    const rawUrl = String((it as Partial<FavoriteItem>).url ?? '').trim();
    if (!rawUrl || rawUrl.length > 4096) {
      invalid++;
      continue;
    }
    if (seen.has(rawUrl)) {
      duplicate++;
      continue;
    }
    if (next.length >= MAX_ITEMS) {
      overflow++;
      continue;
    }
    const rawTitle = String((it as Partial<FavoriteItem>).title ?? '').trim();
    const rawAt = Number((it as Partial<FavoriteItem>).addedAt);
    seen.add(rawUrl);
    next.push({
      url: rawUrl,
      title: rawTitle.slice(0, 200) || rawUrl,
      addedAt: Number.isFinite(rawAt) && rawAt > 0 ? rawAt : Date.now(),
    });
    added++;
  }
  if (added > 0) persist(next);
  return { added, duplicate, invalid, overflow, total: added > 0 ? get(favorites).length : list.length };
}
