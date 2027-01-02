/**
 * 主页时间轴数据适配层（设计 v0.2 §5.2 / P2 → P3 v0.2 §3.1–3.2 / D7–D9）。
 *
 * 只做「现有 store → RailCard」的映射，不改 RailCard 结构、不新增聚合宿主命令、
 * 不新增数据事件 topic、不新增定时器。刷新时机沿用 store 自身加载与 nextWakeMs 边缘。
 *
 * P3 数据源（D7–D9 定案）：
 * - 直播：EPG（epgChannels / epgProgrammes），空则回落演示；
 * - 点播：观看记录 `watch_history`（vod 设计 v0.6 §4.1；P1c 起不再用 lastPlayed 造时段未知卡）；
 * - 阅读：`book_progress_recent`（跨书每本最近一章）→ 卡片走 navigate 类（`nav` 表），不走 play_open；
 * - 音频：`audio_session_recent`（宿主落盘的播放会话，含起止时间）→ 有可起播 URL 才进 `sources`。
 * 任一轨没有真实卡仍回落演示兜底 + 可见「演示」角标（D1/D6 不变）。
 */
import { derived, writable } from 'svelte/store';
import { formatDuration as fmtWatchDuration } from '../format';
import { readStorage, removeStorage, writeStorage } from '../storage';
import {
  TRACK_ORDER, FOCUS_STEP_MS,
  type Track, type RailCard,
} from './chronoModel';
import { epgChannels, epgProgrammes, epgDayStart, type EpgChannel, type EpgProgramme } from './epgStore';
import { playlistSession, type PlaylistWorkState } from './playlistSession';
import { bookProgressRecent, type BookProgressRecentItem } from './readingStore';
import { audioSessions, type AudioSessionItem } from './audioSessionStore';
import { watchHistory, resumeMs, type WatchItem } from './watchStore';
import type { PlaylistItem } from './playlistModel';

/** 一张真实卡的可起播来源；没有它 activate() 就不发 play_open、不宣称成功。 */
export interface HomeSource {
  url: string;
  title: string;
  /** 详情条/搜索用的来源说明，例：「播放列表 · CCTV1」「观看记录 · 已看 42%」。 */
  label: string;
  /** 续播起播位（毫秒，vod 设计 §4.1 / D9）：resumeMs(item)，仅 >0 时写。 */
  startMs?: number;
  /** 观看记录条 id（= item.id）：详情据此显示续播位与「移除记录」（§4.3）。 */
  watchId?: string;
}

/** navigate 类卡片的目标（D7：阅读卡跳阅读器定位，不发 play_open）。 */
export interface HomeNav {
  view: 'reader';
  bookId: string;
  chapterId: string;
  offset: number;
  /** 详情条/搜索用的来源说明，例：「阅读进度 · 第一章」。 */
  label: string;
}

export interface HomeFeed {
  /** 逐轨真实卡；空数组表示该轨回落演示兜底。 */
  byTrack: Record<Track, RailCard[]>;
  /** 逐轨演示兜底标记（D1：可见角标、页头提示、详情条标记都读它）。 */
  demoFallback: Record<Track, boolean>;
  /** card.id → 可起播来源；演示兜底卡与 navigate 卡永远不在这里。 */
  sources: Record<string, HomeSource>;
  /** card.id → navigate 目标（阅读卡）；与 sources 互斥，activate() 先查它。 */
  nav: Record<string, HomeNav>;
  /** 轨标签副标题（真实轨写来源，演示轨写「演示」）。 */
  labels: Record<Track, string>;
  /**
   * continues_next=true 的节目 end_ts 不进唤醒 edges（§5.2：跨日节目不制造虚假刷新）。
   * 精确到时间戳；组件的 edges 构造式不变，只在末尾按此表过滤。
   */
  wakeExcludes: number[];
  /** 直播轨当前显示的唯一频道（重新设计 v0.3：单频道视图，避免 71 频道同一时刻叠成一张）。 */
  liveChannelId: string;
  /** 直播轨当前频道名（轨标签副标题 / 搜索匹配用）；无 EPG 时为空串。 */
  liveChannelName: string;
}

/**
 * 直播轨「关注频道」选择（重新设计 v0.3）。
 *
 * 71 个频道的节目在同一时刻全部叠进同一条轨，卡片互相覆盖、标题全被截断，
 * 是主页「太乱」的首要来源。改为一次只看一个频道：默认取播放列表能播的频道，
 * 否则取频道表第一个；用户可在控制条的下拉里切换，选择记忆在本机 localStorage。
 */
const LIVE_CHANNEL_KEY = 'fluxhub.chrono.live-channel';

function readLiveChannel(): string {
  return readStorage(LIVE_CHANNEL_KEY) ?? '';
}

/** 记住并切换直播轨频道（空串 = 回到自动选择）。 */
export const homeLiveChannel = writable<string>(readLiveChannel());

export function setHomeLiveChannel(id: string): void {
  homeLiveChannel.set(id);
  if (id) writeStorage(LIVE_CHANNEL_KEY, id);
  else removeStorage(LIVE_CHANNEL_KEY);
}

/** 选直播轨频道：显式选择（仍存在）→ 播放列表可播频道 → 频道表第一个。 */
function pickLiveChannel(
  channels: EpgChannel[],
  programmes: EpgProgramme[],
  items: PlaylistItem[],
  want: string,
): EpgChannel | null {
  if (!channels.length) return null;
  const chosen = want ? channels.find((c) => c.id === want) : undefined;
  if (chosen) return chosen;
  const now = Date.now();
  const living = channels.filter((c) =>
    programmes.some((p) => p.channel_id === c.id && p.start_ms <= now && p.stop_ms > now));
  const pool = living.length ? living : channels;
  return pool.find((c) => matchChannel(c, items)) ?? pool[0];
}

const emptyByTrack = (): Record<Track, RailCard[]> => ({ live: [], vod: [], reading: [], audio: [] });
const emptyFlags = (): Record<Track, boolean> => ({ live: false, vod: false, reading: true, audio: true });

/** 频道名归一化：去空白 / 括号注记 / 大小写，用于 EPG 频道 ↔ 播放列表条目关联。 */
function norm(s: string): string {
  return s.replace(/[\s\u3000]+/g, '').replace(/[（(].*?[)）]/g, '').toLowerCase();
}

/**
 * 按身份键匹配（R71）：EPG 的 `channel id` 与播放列表条目的 `id`（即 M3U 的 `tvg-id`）是同一把键。
 *
 * 这是 R65/R67 在两端把 `tvg-id` 统一成 `rh:{归一标题}|{归一分组}` 之后才成立的能力，
 * 在它之前只能靠名字猜。名字匹配有两个早就存在的坑：
 * - `/sub/epg.xml?bind=1` 的 `<display-name>` 可能是 EPG 侧声明覆盖后的名字（中枢 v1.75 口径：
 *   同一 id 两边都有时展示名取 EPG 的），与播放列表里的名字不同 → 名字匹配落空；
 * - 名字里有括号注记、全角空格、繁简差异时，归一化也救不回来。
 * id 相等则是确定的，不依赖任何一个字。
 */
function matchItemById(id: string, items: PlaylistItem[]): PlaylistItem | null {
  const key = id.trim();
  if (!key) return null;
  return items.find((it) => it.id === key) ?? null;
}

/** EPG 频道名 ↔ 播放列表条目：先精确命中，再退化到互相包含。 */
function matchItem(name: string, items: PlaylistItem[]): PlaylistItem | null {
  const key = norm(name);
  if (!key) return null;
  const exact = items.find((it) => norm(it.title) === key);
  if (exact) return exact;
  return items.find((it) => {
    const k = norm(it.title);
    return k !== '' && (key.includes(k) || k.includes(key));
  }) ?? null;
}

/**
 * EPG 频道 → 播放列表条目：**先按 id，再退到名字**。
 *
 * 名字兜底必须留着：第三方 EPG（如 51zmt）的 `channel id` 是 `cctv1` 这种，
 * 而播放列表若没有 tvg-id（客户端回落成 `m3u-{hash}`），两边只有名字能对上。
 */
function matchChannel(channel: { id: string; name: string }, items: PlaylistItem[]): PlaylistItem | null {
  return matchItemById(channel.id, items) ?? matchItem(channel.name, items);
}

/**
 * 选中频道的 EPG 节目 → live 轨 RailCard（§5.2 字段口径：start_ms / stop_ms / channel_id）。
 * 单频道视图（v0.3）：频道名已由轨标签与频道下拉展示，卡片标题只留节目名，避免每条都被截成
 * 「SE - National ...」；来源标签仍按频道名 ↔ 播放列表条目匹配。
 */
function liveCards(
  channels: { id: string; name: string }[],
  programmes: EpgProgramme[],
  channelId: string,
  items: PlaylistItem[],
  sources: Record<string, HomeSource>,
): { cards: RailCard[]; excludes: number[] } {
  const names = new Map(channels.map((c) => [c.id, c.name]));
  const cards: RailCard[] = [];
  const excludes: number[] = [];
  programmes.forEach((p, i) => {
    if (p.channel_id !== channelId) return;
    if (!Number.isFinite(p.start_ms) || !Number.isFinite(p.stop_ms) || p.stop_ms <= p.start_ms) return;
    const channelName = names.get(p.channel_id) ?? '';
    const title = p.title;
    const id = `epg-${p.channel_id}-${p.start_ms}-${i}`;
    cards.push({ id, title, track: 'live', start_ts: p.start_ms, end_ts: p.stop_ms, progress: 0 });
    // continues_prev：卡片起点不升级「可预约」——phaseOf 仍按 now 算，这里不做任何加工。
    // continues_next：end_ts 只用于几何渲染，不进唤醒 edges。
    if (p.continues_next) excludes.push(p.stop_ms);
    const item = matchItemById(p.channel_id, items) ?? matchItem(channelName || p.title, items);
    if (item?.url) {
      sources[id] = { url: item.url, title: channelName ? `${channelName} · ${title}` : title, label: `播放列表 · ${item.title}` };
    }
  });
  return { cards, excludes };
}

/** vod 轨最多展示的观看记录条数（vod 设计 §4.1 / D8）。 */
const WATCH_TIMELINE_MAX = 20;
/** 观看记录卡时段上限 4 小时（§4.1 / D8：防暂停挂着把卡拉成半屏）。 */
const WATCH_MAX_SPAN_MS = 4 * 3_600_000;

/** 毫秒 → 12:34 / 1:02:03：直接复用 format.ts 的共享时长格式（详情续播位与「已看」文案共用）。 */
export { fmtWatchDuration };

/**
 * 观看记录的详情来源文案（§4.1 / D3′）：
 * 已看完 → 「已看完 · 再点从头播」；进行中 → 「进行中 · 时段按会话墙钟」；
 * 有 durationMs → 「已看 42%」；无 durationMs → 「已看 12:34」。
 */
function watchLabel(item: WatchItem): string {
  if (item.finished === true) return '观看记录 · 已看完 · 再点从头播';
  const ongoing = !(typeof item.endedAt === 'number' && item.endedAt > 0);
  if (ongoing) return '观看记录 · 进行中 · 时段按会话墙钟';
  const dur = Number(item.durationMs);
  const pos = Number(item.positionMs);
  if (Number.isFinite(dur) && dur > 0) {
    const pct = Math.min(100, Math.max(0, Math.round((((Number.isFinite(pos) ? pos : 0) / dur) * 100))));
    return `观看记录 · 已看 ${pct}%`;
  }
  return `观看记录 · 已看 ${fmtWatchDuration(pos)}`;
}

/**
 * 观看记录 → vod 轨（vod 设计 v0.6 §4.1 / D11）。
 * 输入只取 `kind === 'vod'` 的条目，按 updatedAt 倒序取前 WATCH_TIMELINE_MAX 条；
 * 展示门槛 D11：只映射「可续播（resumeMs>0）或已看完」——点开几秒就退的仍落库但不上轨。
 * 时段口径 D8：最小 15min 保底、上限 4h 截顶；进行中锚在 now + 15min。
 */
function vodCards(items: WatchItem[], now: number, sources: Record<string, HomeSource>): RailCard[] {
  const cards: RailCard[] = [];
  items
    .filter((it) => !!it && it.kind === 'vod' && typeof it.url === 'string' && it.url.trim() !== '')
    .filter((it) => resumeMs(it) > 0 || it.finished === true)
    .sort((a, b) => (Number(b.updatedAt) || 0) - (Number(a.updatedAt) || 0))
    .slice(0, WATCH_TIMELINE_MAX)
    .forEach((it) => {
      const start = Number(it.lastStartedAt) || Number(it.startedAt) || Number(it.updatedAt) || now;
      const raw = typeof it.endedAt === 'number' && it.endedAt > 0 ? it.endedAt : now + FOCUS_STEP_MS;
      const end = Math.min(Math.max(raw, start + FOCUS_STEP_MS), start + WATCH_MAX_SPAN_MS);
      const id = `vod-${it.id}`;
      const title = (it.title && it.title.trim()) || it.url;
      // P3 轨道可见进度列（vod D3′ 备选落地）：复用一直闲置的 RailCard.progress（0–100）；
      // 已看完满格；有 durationMs 按 positionMs/durationMs 算；时长未知保持 0＝不画（不伪造进度）。
      const dur = Number(it.durationMs);
      const pos = Number(it.positionMs);
      const watchPct =
        it.finished === true
          ? 100
          : Number.isFinite(dur) && dur > 0
            ? Math.min(100, Math.max(0, ((Number.isFinite(pos) ? pos : 0) / dur) * 100))
            : 0;
      cards.push({
        id,
        title: `最近播放 · ${title}`,
        track: 'vod',
        start_ts: start,
        end_ts: end,
        progress: Math.round(watchPct * 10) / 10,
      });
      const startMs = resumeMs(it);
      sources[id] = {
        url: it.url,
        title,
        label: watchLabel(it),
        watchId: it.id,
        ...(startMs > 0 ? { startMs } : {}),
      };
    });
  return cards;
}

/**
 * 跨书最近阅读 → reading 轨（P3a R1 / D7）。
 * start_ts = 真实 updatedAt，end_ts = updatedAt + 15min 保守窗口（与 vod 同口径）；
 * progress 固定 0（不画伪造进度条）。书名/章名缺失时分别回落 bookId / chapterId。
 */
function readingCards(items: BookProgressRecentItem[], nav: Record<string, HomeNav>): RailCard[] {
  const cards: RailCard[] = [];
  items.forEach((it, i) => {
    if (!Number.isFinite(it.updatedAt) || it.updatedAt <= 0) return;
    const bookLabel = (it.title && it.title.trim()) || it.bookId;
    const chapterLabel = (it.chapterTitle && it.chapterTitle.trim()) || it.chapterId;
    const id = `reading-${it.bookId}-${it.chapterId}-${i}`;
    cards.push({
      id,
      title: `最近阅读 · ${bookLabel}`,
      track: 'reading',
      start_ts: it.updatedAt,
      end_ts: it.updatedAt + FOCUS_STEP_MS,
      progress: 0,
    });
    nav[id] = {
      view: 'reader',
      bookId: it.bookId,
      chapterId: it.chapterId,
      offset: Number.isFinite(it.offset) ? it.offset : 0,
      label: `阅读进度 · ${chapterLabel}`,
    };
  });
  return cards;
}

const AUDIO_KIND_LABEL: Record<string, string> = { live: '直播', audio: '音频', vod: '点播' };

/**
 * 播放会话 → audio 轨（P3b R2 / D8）。
 * 有 `endedAt` 用真实起止；`endedAt = null` 表示本次进程内进行中，给 now + 15min 保守窗口。
 * 只有带可起播 URL 的会话才写 `sources`（无 URL 的会话卡显示「暂无播放源」，不伪造成功）。
 */
function audioCards(items: AudioSessionItem[], now: number, sources: Record<string, HomeSource>): RailCard[] {
  const cards: RailCard[] = [];
  items.forEach((it, i) => {
    // §4.4 / P1-4：音频轨只消费 kind === 'audio' 的会话；vod 改由观看记录在 vod 轨表达，
    // live 由直播轨 EPG 表达（升级后旧会话里的 vod/live 不再渲染，audio_session 仍记录）。
    if ((it.kind ?? '') !== 'audio') return;
    if (!Number.isFinite(it.startedAt) || it.startedAt <= 0) return;
    const title = (it.title && it.title.trim()) || it.url || '未命名播放';
    const kindLabel = AUDIO_KIND_LABEL[it.kind ?? ''] ?? '播放';
    const open = !(typeof it.endedAt === 'number' && it.endedAt > 0);
    const end = open
      ? now + FOCUS_STEP_MS
      : Math.max(it.endedAt as number, it.startedAt + 60_000);
    const id = `audio-${it.id || it.startedAt}-${i}`;
    cards.push({ id, title: `收听 · ${title}`, track: 'audio', start_ts: it.startedAt, end_ts: end, progress: 0 });
    const url = (it.url ?? '').trim();
    if (url) {
      sources[id] = {
        url,
        title,
        label: `播放记录 · ${kindLabel}${open ? ' · 进行中' : ''}`,
      };
    }
  });
  return cards;
}

export const homeFeed = derived(
  [epgChannels, epgProgrammes, epgDayStart, playlistSession, bookProgressRecent, audioSessions, homeLiveChannel, watchHistory],
  ([$channels, $programmes, $dayStart, $session, $reading, $audio, $liveCh, $watch]): HomeFeed => {
    const items: PlaylistItem[] = ($session as PlaylistWorkState | null)?.data?.items ?? [];
    const sources: Record<string, HomeSource> = {};
    const nav: Record<string, HomeNav> = {};
    const byTrack = emptyByTrack();
    const demoFallback = emptyFlags();
    // 副标题写来源；演示态另有角标，这里不再重复写「演示」两个字。
    const labels: Record<Track, string> = {
      live: 'LIVE', vod: 'VOD', reading: 'DEMO', audio: 'DEMO',
    };
    const now = Date.now();

    const liveChannel = pickLiveChannel($channels, $programmes, items, $liveCh);
    const live = liveCards($channels, $programmes, liveChannel?.id ?? '', items, sources);
    byTrack.live = live.cards;
    // 直播轨副标题就是当前频道名（选频道后轨迹标签同步显示）；无频道时回到 LIVE 占位。
    labels.live = liveChannel?.name || 'LIVE';
    // 直播轨只在完全没有 EPG 频道表时才回落演示；有频道表而所选频道本时段无节目 → 留空（见 ChronoRail）。
    demoFallback.live = live.cards.length === 0 && $channels.length === 0;

    byTrack.vod = vodCards($watch, now, sources);
    labels.vod = byTrack.vod.length ? '观看记录' : 'DEMO';
    demoFallback.vod = byTrack.vod.length === 0;

    byTrack.reading = readingCards($reading, nav);
    labels.reading = byTrack.reading.length ? '最近阅读' : 'DEMO';
    demoFallback.reading = byTrack.reading.length === 0;

    byTrack.audio = audioCards($audio, now, sources);
    labels.audio = byTrack.audio.length ? '播放记录' : 'DEMO';
    demoFallback.audio = byTrack.audio.length === 0;

    return {
      byTrack,
      demoFallback,
      sources,
      nav,
      labels,
      wakeExcludes: live.excludes,
      liveChannelId: liveChannel?.id ?? '',
      liveChannelName: liveChannel?.name ?? '',
    };
  },
);

/** 任一轨回落演示时的页头提示（D1）。 */
export function demoTrackNames(feed: HomeFeed): Track[] {
  return TRACK_ORDER.filter((t) => feed.demoFallback[t]);
}
