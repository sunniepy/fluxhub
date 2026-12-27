/**
 * P3a R1 / D7：时间轴阅读卡 → 阅读器的一次性定位请求。
 *
 * `activate()` 对阅读卡走 navigate 类：写本 store 再 `onNavigate('reader')`，
 * 由 `ReaderDemo` 挂载时消费（打开该书该章、恢复偏移），不新增宿主命令。
 */
import { writable, get } from 'svelte/store';

export interface ReaderTarget {
  bookId: string;
  chapterId: string;
  offset: number;
}

export const readerTarget = writable<ReaderTarget | null>(null);

/** 请求阅读器定位到指定书章（之后由 ReaderDemo 消费一次）。 */
export function requestReader(target: ReaderTarget): void {
  readerTarget.set({ ...target });
}

/** 取走并清空定位请求；没有请求返回 null（不伪造默认书章）。 */
export function takeReaderTarget(): ReaderTarget | null {
  const t = get(readerTarget);
  if (t) readerTarget.set(null);
  return t;
}
