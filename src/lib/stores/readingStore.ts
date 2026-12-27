/**
 * P3a R1：阅读进度最近记录（跨书每本取最近一章）。
 *
 * 只读：`book_progress_recent`（默认 8，钳制 1..20，只读不写库）。
 * 与 epgStore 同构：失败写 `readingError` 并保留上一次结果，不由前端伪造空数据。
 */
import { writable } from 'svelte/store';
import { bridge } from '../bridge';

export interface BookProgressRecentItem {
  bookId: string;
  chapterId: string;
  offset: number;
  updatedAt: number;
  /** 只来自 book_open 同源书卡；未知 book_id 为 null（前端回填 bookId，不猜书名）。 */
  title?: string | null;
  chapterTitle?: string | null;
}

export const bookProgressRecent = writable<BookProgressRecentItem[]>([]);
export const readingError = writable('');

/** 拉取跨书最近阅读（只读）。 */
export async function loadBookProgressRecent(limit = 8): Promise<void> {
  try {
    const r = await bridge.sendCommand<{ table: string; items: BookProgressRecentItem[] }>(
      'book_progress_recent',
      { limit },
    );
    bookProgressRecent.set(Array.isArray(r.items) ? r.items : []);
    readingError.set('');
  } catch (error) {
    readingError.set(String(error));
  }
}
