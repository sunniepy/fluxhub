/**
 * 观看记录（点播 vod 设计 §3.6，P1b）：宿主 kv `watch_history` 的前端唯一入口。
 *
 * - 写入只由内嵌播放页 `PlayerView` 发起（且仅当起播方显式声明 `watch: 'vod'`）；
 * - 本 store 不新增定时器，不伪造成功：命令失败只保留旧值 / 返回 null，不抛；
 * - `resumeMs()` 是续播位的唯一口径（§3.5），宿主不判断。
 */
import { writable } from 'svelte/store';
import { bridge } from '../bridge';

export interface WatchItem {
  id: string;
  key?: string;
  title: string;
  url: string;
  kind?: string;
  source?: string;
  sourceId?: string | null;
  seriesId?: string | null;
  episodeId?: string | null;
  episodeLabel?: string;
  startedAt: number;
  lastStartedAt: number;
  endedAt: number | null;
  updatedAt: number;
  positionMs: number;
  durationMs: number;
  plays: number;
  finished: boolean;
}

export interface WatchProgressInput {
  url: string;
  title?: string;
  positionMs: number;
  durationMs?: number;
  ended?: boolean;
  finished?: boolean;
  source?: string;
  sourceId?: string;
  seriesId?: string;
  episodeId?: string;
  episodeLabel?: string;
}

/** 续播门槛（§3.5 / D6′）：至少看 5 秒，且不能落在片尾 10 秒或 90% 之后。 */
export const RESUME_MIN_MS = 5_000;
export const RESUME_TAIL_MS = 10_000;
export const FINISHED_RATIO_NUM = 90;

export const watchHistory = writable<WatchItem[]>([]);
export const watchLoaded = writable(false);

/**
 * 续播位（毫秒）：0 = 从头播。纯函数，宿主不再判断。
 * 1. 已看完 → 0（含时长未知的 eof，P1-3）；
 * 2. 看了不到 5 秒 → 0；
 * 3. 时长已知且位置 ≥ 90% → 0（D6′）；
 * 4. 时长已知且距片尾不足 10 秒 → 0（避免起播即 eof）；
 * 5. 其余 → positionMs。
 */
export function resumeMs(item: Pick<WatchItem, 'positionMs' | 'durationMs' | 'finished'> | null | undefined): number {
  if (!item) return 0;
  if (item.finished === true) return 0;
  const pos = Number(item.positionMs);
  const dur = Number(item.durationMs);
  if (!Number.isFinite(pos) || pos < RESUME_MIN_MS) return 0;
  if (Number.isFinite(dur) && dur > 0) {
    if (pos * 100 >= dur * FINISHED_RATIO_NUM) return 0;
    if (pos > dur - RESUME_TAIL_MS) return 0;
  }
  return Math.floor(pos);
}

/** 点播源（vodhub）条目判定不受扩展名影响；P1 起播点按目标地址判型（X1′）。 */
export type WatchDeclare = 'vod' | 'none' | 'unknown';

/** 播放列表里的点播判型（X1′）：只认常见视频扩展名 → `'vod'`，其余 `'unknown'`（判不出不猜）。 */
const VIDEO_URL_RE = /\.(mp4|mkv|avi|mov|flv|wmv|webm|ts)(?:$|[?#])/i;
export function watchKindForUrl(url: string): 'vod' | 'unknown' {
  return VIDEO_URL_RE.test(String(url ?? '').trim()) ? 'vod' : 'unknown';
}

/** 拉取最近观看记录（新 → 旧）；失败保留旧值并置已加载（不伪造成功）。 */
export async function loadWatchHistory(limit = 30): Promise<void> {
  try {
    const r = await bridge.sendCommand<{ ns: string; items: WatchItem[]; total: number }>(
      'watch_history_recent',
      { limit },
    );
    watchHistory.set(Array.isArray(r.items) ? r.items : []);
    watchLoaded.set(true);
  } catch (error) {
    watchLoaded.set(true);
    console.warn('[watch] 读取观看记录失败，保留上一次结果：', String(error));
  }
}

/** 上报一次进度（进行中 / 结束）；失败返回 null，不抛（写入失败不影响播放、不重试）。 */
export async function reportWatchProgress(p: WatchProgressInput): Promise<WatchItem | null> {
  try {
    const r = await bridge.sendCommand<{ saved: boolean; item: WatchItem | null; total: number }>(
      'watch_progress_save',
      p as unknown as Record<string, unknown>,
    );
    // 每次写入后 fire-and-forget 重读：时间轴 vod 轨与详情随之刷新（不新增定时器）。
    void loadWatchHistory();
    return r?.item ?? null;
  } catch (error) {
    console.warn('[watch] 写入观看记录失败：', String(error));
    return null;
  }
}

/** 移除一条记录（成功后重读）。 */
export async function removeWatchItem(id: string): Promise<boolean> {
  try {
    await bridge.sendCommand('watch_history_remove', { id });
    await loadWatchHistory();
    return true;
  } catch (error) {
    console.warn('[watch] 移除观看记录失败：', String(error));
    return false;
  }
}

/** 清空全部观看记录（成功后重读）。 */
export async function clearWatchHistory(): Promise<boolean> {
  try {
    await bridge.sendCommand('watch_history_remove', { all: true });
    await loadWatchHistory();
    return true;
  } catch (error) {
    console.warn('[watch] 清空观看记录失败：', String(error));
    return false;
  }
}
