/**
 * 遥控频道号落点：把「按出来的频道号」翻成播放列表里的那一条并切过去。
 *
 * 边界（原先的遗留项）：「遥控层不做频道号落点」时数字键只累计回显，提示
 * 「播放列表尚未接入频道号」。现在播放列表会话（`playlistSession`）与播放队列
 * （`playQueue`）都在前端，落点收在这里一处，数字键提交与上一个/下一个频道键共用。
 *
 * 口径（为什么不按可见行号）：
 * - **频道号 = 折叠后的「按台编号」（1 起）**，见 `channelFold`：同一频道的多条线路只占一个号。
 *   它不随分组/搜索/排序变化；当前可见列表的 `#n` 会随过滤漂移，不能当频道号用。
 *   （R80 以前这里是「播放列表原始条目序号」，一个台有 3 条线路就占 3 个号。）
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
import { channelByNo, channelCount, channelNoOf, fallbackFor, fallbackLines, foldChannels } from './channelFold';

export type TuneOutcome =
  | {
      ok: true;
      /** 频道标题（缺标题时回落地址文件名），OSD 主文案用。 */
      title: string;
      url: string;
      /** 频道号（折叠后的按台编号，1 起）；队列项没带频道号时为 null。 */
      ch: number | null;
      /** 播放列表总频道数。 */
      count: number;
      /** `load` = 内置播放页原地切台；`embedded`/`external` = 新起播（内置/外置）。 */
      how: 'load' | 'embedded' | 'external';
      /** 试了几条线路：1 = 第一条就成功；>1 = 用了备线（R81）。OSD 可据此提示「已切备线」。 */
      tried?: number;
    }
  | {
      ok: false;
      code: 'no-playlist' | 'out-of-range' | 'failed';
      /** 失败原因，OSD 次文案照抄即可（不猜、不改写宿主原因）。 */
      message: string;
      count: number;
      /** 试了几条线路（全部失败时 >1 表示备线也试过了）。 */
      tried?: number;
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

/**
 * 折叠后每个频道的主线路，按频道号升序。
 *
 * R80 起「频道号 = 按台编号」而非「按条目编号」：Relay 订阅出口对同一频道会给多条线路
 * （缺省上限 3，`tvg-id` 相同），catalog 导入也会把 `alt_urls` 展开成同 id 多条。
 * 沿用条目序号当频道号，一个台会占掉好几个号，数字键找台会一路撞到它的备份线路。
 * 折叠规则见 `channelFold`。
 */
function channelMains(items: PlaylistItem[]): PlaylistItem[] {
  return foldChannels(items).map((row) => row.main);
}

function displayTitle(title: string, url: string): string {
  const t = title.trim();
  return t && t !== url.trim() ? t : baseName(url) || url;
}

function queueOf(items: PlaylistItem[]): QueueItem[] {
  // 一台一项（R80）：同一频道的多条线路只占一个号，队列项带主线路地址。
  // 逐条带 `kind`（v2.19）：播放页 step() 换台后要按新条目自己的类型重新判型，
  // 沿用旧条目的类型会让「点播台切到直播台」继续按点播判定。
  // 带 `id`（R82）：队列换台起播失败时按它回查同台备线重试。
  return foldChannels(items).map((row) => ({
    title: row.main.title,
    url: row.main.url,
    id: row.main.id,
    ch: row.no,
    kind: row.main.kind,
  }));
}

/**
 * 纯函数：频道号（1 起，**按台编号**）→ 该频道的主线路条目。越界 / 空列表返回 `null`。
 * 导出给 node 侧机检直接钉住口径（按台编号，不受筛选影响）。
 */
export function channelItem(items: PlaylistItem[], n: number): PlaylistItem | null {
  return channelByNo(items, n)?.main ?? null;
}

/** 在播时把一条列表条目原地 load 进当前播放会话，并把队列换成整张播放列表。 */
async function loadIntoPlayer(items: PlaylistItem[], item: PlaylistItem): Promise<TuneOutcome> {
  const title = displayTitle(item.title, item.url);
  // X1′：在播时换台是直播频道切换 → watch_history 不写（audio_session 照旧记录）；顺带复位续播位。
  // `kind` 必须跟着换：不写就会沿用上一个台的类型，播放页会把点播台当成直播台（或反过来）。
  // `lineTried` / `lineTotal` 先清掉（R83）：上一次用过备线，这次首发成功不能还挂着「备线 2/3」。
  setPlayerContext({ startMs: 0, watch: 'none', kind: item.kind, lineTried: undefined, lineTotal: undefined });
  // 队列先换、再发 load：宿主在 load 处理过程中就 emit `player:track`，而事件与 RPC 回包走同一条
  // 通道、回包未必先到。等回包再写队列，播放页就会拿旧队列（往往是上一个片的队列）算台号 →
  // 找不到新 URL → 调台横幅不弹。失败时回滚队列，不留「队列换了、人没切台」。
  const no = channelNoOf(items, item);
  const prev = get(playQueue);
  setPlayQueue(queueOf(items), no === null ? 0 : no - 1);
  try {
    await bridge.sendCommand('player_cmd', { action: 'load', path: item.url, title: item.title || title });
  } catch (e) {
    if (prev) setPlayQueue(prev.items, prev.index);
    else clearPlayQueue();
    return { ok: false, code: 'failed', message: errText(e), count: channelCount(items) };
  }
  setLastPlayed(item.url, item.title);
  return { ok: true, how: 'load', title, url: item.url, ch: no, count: channelCount(items) };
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
    setPlayerContext({
      title: item.title || title,
      url: item.url,
      startMs: 0,
      watch: 'none',
      kind: item.kind,
      // 新起播一轮：上一次的备线痕迹必须清掉，否则横幅会显示不属于这次的「备线 N/M」。
      lineTried: undefined,
      lineTotal: undefined,
    });
  }
  try {
    await bridge.sendCommand('play_open', {
      path: item.url,
      title: item.title || title,
      embedded,
      relay,
    });
  } catch (e) {
    return { ok: false, code: 'failed', message: errText(e), count: channelCount(items) };
  }
  setLastPlayed(item.url, item.title);
  if (embedded) {
    const no = channelNoOf(items, item);
    setPlayQueue(queueOf(items), no === null ? 0 : no - 1);
  } else {
    clearPlayQueue();
  }
  return {
    ok: true,
    how: embedded ? 'embedded' : 'external',
    title,
    url: item.url,
    ch: channelNoOf(items, item),
    count: channelCount(items),
  };
}

/**
 * 起播：先试用户点的那条，失败再按本台其余线路依次重试（R81）。
 *
 * 为什么要重试：同一个台在订阅里有多条线路（Relay 缺省给 3 条），中枢按**它的**探活结果
 * 排了序，但"中枢探活通、本机不通"完全可能——服务器能连、客户端在另一个网络里。这时
 * 客户端手里已经有备线名单（`channelFold` 折出来的 `lines`），却没有一条路能用。
 *
 * 边界（写清，免得以后被当成"万能兜底"）：
 * - 只管**起播命令失败**，不管"播着播着断了"——后者要接播放器错误事件，是另一层。
 * - 只在**内置播放**路径重试。外置播放器只回「命令已下发」，命令成功不代表能播、
 *   命令失败也未必是线路问题，替用户乱切更糟。
 * - 不因为失败去改清单、改状态、改排序：失败自动切换只影响选路。
 */
async function playWithFallback(items: PlaylistItem[], item: PlaylistItem): Promise<TuneOutcome> {
  const embedded = embeddedPlayerOpen();
  const lines = fallbackLines(items, item);
  let last: TuneOutcome | null = null;
  for (let i = 0; i < lines.length; i++) {
    const r = embedded ? await loadIntoPlayer(items, lines[i]) : await openItem(items, lines[i]);
    if (r.ok) {
      // 用上备线就把它写进上下文（R83）：调台横幅据此显示「备线 2/3」，
      // 否则用户只会看到「换了个台」，不知道第一条失败了、是第二条救回来的。
      if (i > 0) setPlayerContext({ lineTried: i + 1, lineTotal: lines.length });
      return i === 0 ? r : { ...r, tried: i + 1 };
    }
    // 不是线路问题（没播放列表 / 越界）就别换线重试，重试也不会好。
    if (r.code !== 'failed') return r;
    if (!embedded) return { ...r, tried: 1 };
    last = r;
  }
  // `fallbackLines` 至少返回一条，所以循环里一定赋过 `last`。
  return last ?? { ok: false, code: 'failed', message: '没有可用线路', count: channelCount(items) };
}

/**
 * 频道号切台：`n` 为 1 起的按台编号（折叠后）。没有播放列表 / 越界 / 宿主拒绝都如实返回原因。
 */
export async function switchToChannel(n: number): Promise<TuneOutcome> {
  const items = playlistItems();
  if (items.length === 0) {
    return { ok: false, code: 'no-playlist', message: '尚未导入播放列表，请先在「播放列表」页导入', count: 0 };
  }
  const item = channelItem(items, n);
  if (!item) {
    const total = channelCount(items);
    return {
      ok: false,
      code: 'out-of-range',
      message: `超出范围：播放列表共 ${total} 个频道`,
      count: total,
    };
  }
  return playWithFallback(items, item);
}

/**
 * 上一个 / 下一个频道（遥控媒体键与频道键共用）。
 *
 * - 在播且有队列：沿当前队列步进（首尾循环，遥控换台习惯）；起播失败按同台备线重试（R82，
 *   复用 R81 的选路口径——队列项带 `id` 之后才查得到备线）；
 * - 未在播：以 `lastPlayed` 定位当前频道，沿整张播放列表步进；没有在播记录时从第一台/最后一台起播。
 */
export async function stepChannel(dir: -1 | 1): Promise<TuneOutcome> {
  const items = playlistItems();
  const q = get(playQueue);
  if (embeddedPlayerOpen() && q && q.items.length > 0) {
    const next = (q.index + dir + q.items.length) % q.items.length;
    const target = q.items[next];
    // 队列步进不走 `loadIntoPlayer`，所以备线痕迹要在这里自己清（R83）。
    setPlayerContext({ lineTried: undefined, lineTotal: undefined });
    // 队列项只有 id / url，不是 PlaylistItem，所以按引用回查（先 url、后 id）。
    const lines = fallbackFor(items, target);
    if (lines.length === 0) {
      // 查不到（列表已换 / 空 id 条目）：只试队列里这一条，不凭空造备线。
      const only = displayTitle(target.title, target.url);
      try {
        await bridge.sendCommand('player_cmd', { action: 'load', path: target.url, title: target.title || only });
      } catch (e) {
        return { ok: false, code: 'failed', message: errText(e), count: q.items.length, tried: 1 };
      }
      setLastPlayed(target.url, target.title);
      playQueue.set({ ...q, index: next });
      return { ok: true, how: 'load', title: only, url: target.url, ch: target.ch ?? null, count: q.items.length, tried: 1 };
    }
    let last: TuneOutcome | null = null;
    for (let i = 0; i < lines.length; i++) {
      const line = lines[i];
      const title = displayTitle(line.title, line.url);
      try {
        await bridge.sendCommand('player_cmd', { action: 'load', path: line.url, title: line.title || title });
      } catch (e) {
        last = { ok: false, code: 'failed', message: errText(e), count: q.items.length, tried: i + 1 };
        continue;
      }
      setLastPlayed(line.url, line.title);
      // 队列仍停在这一台（一台一项），换的只是这一台的线路。
      playQueue.set({ ...q, index: next });
      if (i > 0) setPlayerContext({ lineTried: i + 1, lineTotal: lines.length });
      return { ok: true, how: 'load', title, url: line.url, ch: target.ch ?? null, count: q.items.length, tried: i + 1 };
    }
    return last ?? { ok: false, code: 'failed', message: '没有可用线路', count: q.items.length };
  }
  if (items.length === 0) {
    return { ok: false, code: 'no-playlist', message: '尚未导入播放列表，请先在「播放列表」页导入', count: 0 };
  }
  // 沿「按台折叠」的顺序步进（R80）：同一个台的多条线路只算一个台，不会连续两次停在同台。
  const rows = foldChannels(items);
  const cur = get(lastPlayed)?.url;
  // 在播的可能是某台的备份线路，所以按「本行任意一条线路命中」定位，而不是只比主地址。
  const at = cur ? rows.findIndex((row) => row.lines.some((line) => line.url === cur)) : -1;
  const next = at < 0 ? (dir > 0 ? 0 : rows.length - 1) : (at + dir + rows.length) % rows.length;
  return playWithFallback(items, rows[next].main);
}
