/**
 * 播放队列上下文（运行时状态，不落盘）。
 *
 * 由播放列表在「内置播放」起播时写入：当前筛选出来的那一组条目 + 正在播的下标。
 * 播放页的上一集/下一集动作只读这一份——没有队列就明确置灰，不假装能切。
 * 关播（Esc/返回/宿主 player:closed）或清空列表时清掉，避免切到过期条目。
 */
import { writable, get } from 'svelte/store';

export interface QueueItem {
  title: string;
  url: string;
  /** 频道号（播放列表原始序号，1 起）：遥控数字键/频道键写队列时带上，供 OSD 回显与定位。 */
  ch?: number;
  /**
   * 条目类型（v2.19，来自播放列表 `PlaylistItem.kind`）。
   *
   * 切上/下一条时播放页要用**新条目自己的**类型重新判型：不同条目可以是不同类型，
   * 沿用旧条目的类型会让「从点播切到直播」继续按点播判定。缺省（拿不到类型）时退回归扩展名判型。
   */
  kind?: string;
}

export interface PlayQueue {
  items: QueueItem[];
  index: number;
}

export const playQueue = writable<PlayQueue | null>(null);

export function setPlayQueue(items: QueueItem[], index: number): void {
  if (items.length === 0) {
    playQueue.set(null);
    return;
  }
  playQueue.set({ items, index: Math.min(Math.max(0, index), items.length - 1) });
}

export function clearPlayQueue(): void {
  playQueue.set(null);
}

/** 切换成功后推进下标（命令失败时不要调用，否则队列位置和实际在播不一致）。 */
export function stepQueueIndex(dir: -1 | 1): void {
  const q = get(playQueue);
  if (!q) return;
  const next = q.index + dir;
  if (next < 0 || next >= q.items.length) return;
  playQueue.set({ ...q, index: next });
}

/** 恢复到同频道备用线路后，队列下标必须与实际 URL 一起更新。 */
export function setQueueIndex(index: number): void {
  const q = get(playQueue);
  if (!q || index < 0 || index >= q.items.length) return;
  playQueue.set({ ...q, index });
}
