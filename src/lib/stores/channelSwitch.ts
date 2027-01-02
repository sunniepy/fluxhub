/**
 * 遥控频道号落点：把「按出来的频道号」翻成播放列表里的那一条并切过去。
 *
 * 边界（原先的遗留项）：「遥控层不做频道号落点」时数字键只累计回显，提示
 * 「播放列表尚未接入频道号」。现在播放列表会话（`playlistSession`）与播放队列
 * （`playQueue`）都在前端，落点收在这里一处，数字键提交与上一个/下一个频道键共用。
 *
 * 口径（为什么不按可见行号）：
 * - **频道号 = 播放列表原始序号（M3U 位置，1 起 = `item.index + 1`）**。它不随分组/
 *   搜索/排序变化；当前可见列表的 `#n` 会随过滤漂移，不能当频道号用。
 * - 在播（内置播放页开着）→ `player_cmd load` 原地切台，播放页不重挂载；队列换成
 *   整个播放列表（频道号是全表口径，之后的上一/下一个沿全表走）。
 * - 未在播 → 按默认播放形态 `play_open` 起播（内置/外置），与播放列表点播同一条路径。
 * - 失败不假装切过：返回结构化结果，OSD 文案由调用方给，原因照抄宿主。
 */
import { get } from 'svelte/store';
import { bridge } from '../bridge';
import { playlistSession, lastPlayed, setLastPlayed } from './playlistSession';
import { playQueue, setPlayQueue, clearPlayQueue, type QueueItem } from './playQueue';
import { playerContext, setPlayerContext } from './playerContext';
import { playerMode } from './playerMode';
import { settings } from './settingsStore';
import { baseName, type PlaylistItem } from './playlistModel';

export type TuneOutcome =
  | {
      ok: true;
      /** 频道标题（缺标题时回落地址文件名），OSD 主文案用。 */
      title: string;
      url: string;
      /** 频道号（原始序号，1 起）；队列项没带频道号时为 null。 */
      ch: number | null;
      /** 播放列表总频道数。 */
      count: number;
      /** `load` = 内置播放页原地切台；`embedded`/`external` = 新起播（内置/外置）。 */
      how: 'load' | 'embedded' | 'external';
    }
  | {
      ok: false;
      code: 'no-playlist' | 'out-of-range' | 'failed';
      /** 失败原因，OSD 次文案照抄即可（不猜、不改写宿主原因）。 */
      message: string;
      count: number;
    };

function errText(e: unknown): string {
  return String((e as Error)?.message ?? e);
}

/** 内置播放页开着没有：`playerContext.url` 只在 `player:opened`（内置）/关播时写/清。 */
export function embeddedPlayerOpen(): boolean {
  return get(playerContext).url !== '';
}

/** 当前播放列表条目（原始顺序）。没有导入返回空数组。 */
function playlistItems(): PlaylistItem[] {
  return get(playlistSession)?.data?.items ?? [];
}

/** 原始顺序（index 升序）的副本：频道号按它编号，队列也按它建。 */
function ordered(items: PlaylistItem[]): PlaylistItem[] {
  return [...items].sort((a, b) => a.index - b.index);
}

function displayTitle(title: string, url: string): string {
  const t = title.trim();
  return t && t !== url.trim() ? t : baseName(url) || url;
}

function queueOf(items: PlaylistItem[]): QueueItem[] {
  // 逐条带 `kind`（v2.19）：播放页 step() 换台后要按新条目自己的类型重新判型，
  // 沿用旧条目的类型会让「点播台切到直播台」继续按点播判定。
  return items.map((it) => ({ title: it.title, url: it.url, ch: it.index + 1, kind: it.kind }));
}

/**
 * 纯函数：频道号（1 起）→ 播放列表条目。越界 / 空列表返回 `null`。
 * 导出给 node 侧机检直接钉住口径（原始序号，不受筛选影响）。
 */
export function channelItem(items: PlaylistItem[], n: number): PlaylistItem | null {
  if (!Array.isArray(items) || items.length === 0) return null;
  if (!Number.isInteger(n) || n < 1) return null;
  return items.find((it) => it.index === n - 1) ?? null;
}

/** 在播时把一条列表条目原地 load 进当前播放会话，并把队列换成整张播放列表。 */
async function loadIntoPlayer(items: PlaylistItem[], item: PlaylistItem): Promise<TuneOutcome> {
  const title = displayTitle(item.title, item.url);
  // X1′：在播时换台是直播频道切换 → watch_history 不写（audio_session 照旧记录）；顺带复位续播位。
  // `kind` 必须跟着换：不写就会沿用上一个台的类型，播放页会把点播台当成直播台（或反过来）。
  setPlayerContext({ startMs: 0, watch: 'none', kind: item.kind });
  // 队列先换、再发 load：宿主在 load 处理过程中就 emit `player:track`，而事件与 RPC 回包走同一条
  // 通道、回包未必先到。等回包再写队列，播放页就会拿旧队列（往往是上一个片的队列）算台号 →
  // 找不到新 URL → 调台横幅不弹。失败时回滚队列，不留「队列换了、人没切台」。
  const list = ordered(items);
  const pos = Math.max(0, list.findIndex((it) => it.index === item.index));
  const prev = get(playQueue);
  setPlayQueue(queueOf(list), pos);
  try {
    await bridge.sendCommand('player_cmd', { action: 'load', path: item.url, title: item.title || title });
  } catch (e) {
    if (prev) setPlayQueue(prev.items, prev.index);
    else clearPlayQueue();
    return { ok: false, code: 'failed', message: errText(e), count: items.length };
  }
  setLastPlayed(item.url, item.title);
  return { ok: true, how: 'load', title, url: item.url, ch: item.index + 1, count: items.length };
}

/** 未在播：按默认播放形态起播一条（与播放列表点播同一条 play_open 路径）。 */
async function openItem(items: PlaylistItem[], item: PlaylistItem): Promise<TuneOutcome> {
  const title = displayTitle(item.title, item.url);
  const embedded = get(playerMode) === 'embedded';
  const relay = get(settings).playback.relay;
  // X1′：直播频道起播 → 声明不写观看记录（PlayerView 只认 watch === 'vod'）。
  // `kind` 照写：它只影响「这条是不是直播」的判定，不影响记不记录（`watch: 'none'` 优先级最高）。
  // 只在内置形态写上下文：外置播放不挂播放页，写 url 会让 embeddedPlayerOpen() 误判内置页已开。
  if (embedded) {
    setPlayerContext({ title: item.title || title, url: item.url, startMs: 0, watch: 'none', kind: item.kind });
  }
  try {
    await bridge.sendCommand('play_open', {
      path: item.url,
      title: item.title || title,
      embedded,
      relay,
    });
  } catch (e) {
    return { ok: false, code: 'failed', message: errText(e), count: items.length };
  }
  setLastPlayed(item.url, item.title);
  if (embedded) {
    const list = ordered(items);
    const pos = Math.max(0, list.findIndex((it) => it.index === item.index));
    setPlayQueue(queueOf(list), pos);
  } else {
    clearPlayQueue();
  }
  return { ok: true, how: embedded ? 'embedded' : 'external', title, url: item.url, ch: item.index + 1, count: items.length };
}

/** 按播放状态分派：在播 → 原地切台；未在播 → 起播。 */
async function playItem(items: PlaylistItem[], item: PlaylistItem): Promise<TuneOutcome> {
  return embeddedPlayerOpen() ? loadIntoPlayer(items, item) : openItem(items, item);
}

/**
 * 频道号切台：`n` 为 1 起的原始序号。没有播放列表 / 越界 / 宿主拒绝都如实返回原因。
 */
export async function switchToChannel(n: number): Promise<TuneOutcome> {
  const items = playlistItems();
  if (items.length === 0) {
    return { ok: false, code: 'no-playlist', message: '尚未导入播放列表，请先在「播放列表」页导入', count: 0 };
  }
  const item = channelItem(items, n);
  if (!item) {
    return {
      ok: false,
      code: 'out-of-range',
      message: `超出范围：播放列表共 ${items.length} 个频道`,
      count: items.length,
    };
  }
  return playItem(items, item);
}

/**
 * 上一个 / 下一个频道（遥控媒体键与频道键共用）。
 *
 * - 在播且有队列：沿当前队列步进（首尾循环，遥控换台习惯）；
 * - 未在播：以 `lastPlayed` 定位当前频道，沿整张播放列表步进；没有在播记录时从第一台/最后一台起播。
 */
export async function stepChannel(dir: -1 | 1): Promise<TuneOutcome> {
  const items = playlistItems();
  const q = get(playQueue);
  if (embeddedPlayerOpen() && q && q.items.length > 0) {
    const next = (q.index + dir + q.items.length) % q.items.length;
    const target = q.items[next];
    const title = displayTitle(target.title, target.url);
    try {
      await bridge.sendCommand('player_cmd', { action: 'load', path: target.url, title: target.title || title });
    } catch (e) {
      return { ok: false, code: 'failed', message: errText(e), count: q.items.length };
    }
    setLastPlayed(target.url, target.title);
    playQueue.set({ ...q, index: next });
    return {
      ok: true,
      how: 'load',
      title,
      url: target.url,
      ch: target.ch ?? null,
      count: q.items.length,
    };
  }
  if (items.length === 0) {
    return { ok: false, code: 'no-playlist', message: '尚未导入播放列表，请先在「播放列表」页导入', count: 0 };
  }
  const list = ordered(items);
  const cur = get(lastPlayed)?.url;
  const at = cur ? list.findIndex((it) => it.url === cur) : -1;
  const next =
    at < 0 ? (dir > 0 ? 0 : list.length - 1) : (at + dir + list.length) % list.length;
  return playItem(items, list[next]);
}
