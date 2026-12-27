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
