/** 直播恢复的纯规则：同频道候选排序、网络流识别与卡死判定。 */
export interface RecoveryItem {
  title: string;
  url: string;
}

export interface RecoveryCandidate extends RecoveryItem {
  /** 在播放队列中的位置；切换成功后用于同步队列下标。 */
  index: number;
}

export const LIVE_STALL_MS = 10_000;
export const LIVE_LOAD_TIMEOUT_MS = 12_000;

/** 线路健康记忆：按 URL 记「连续稳定出画次数 / 连续故障次数」（播放期结果，非探活）。 */
export interface LineHealthEntry {
  ok: number;
  fail: number;
}

export type LineHealthTable = Record<string, LineHealthEntry>;

/**
 * 排序分：连续稳定出画加分、连续故障扣分；0 = 未知线路（不奖不罚，保持队列顺序）。
 * 成功与失败互斥清零，所以每条线路只会在「靠谱 / 未知 / 有问题」三档之间移动。
 */
export function lineHealthScore(entry: LineHealthEntry | undefined): number {
  if (!entry) return 0;
  const ok = Math.min(6, Math.max(0, entry.ok || 0));
  const fail = Math.min(6, Math.max(0, entry.fail || 0));
  return ok * 2 - fail * 2;
}

/** 播放语义：`live` 参与换线/卡死恢复；`vod` 走 eof/error 终态与观看记录。 */
export type PlaybackKind = 'live' | 'vod';

/**
 * 上游声明的条目类型能否直接定成点播（v2.19 起中枢在出口带 `fluxhub-kind`，catalog 带 `hint_kind`）。
 *
 * 只认明确的 `'vod'`，依据是**误判方向不对称**：
 * - 把点播当直播 → 播完立刻重播、断流恢复乱跳，用户以为播放器坏了；
 * - 把直播当点播 → 播完就停，点一下重开，损失可见也可控。
 *
 * 所以 `kind` 只允许把条目**往点播拉**；`'live'` 不推翻按地址的判定——`.m3u8` 绝大多数仍是直播，
 * 拿"上游说是 live"去压地址判断不会带来任何收益，只会多一条可能出错的路。
 *
 * `'epg'` 这类不可播条目在解析层就被丢了（`SourceKind::from_hint` 返回 `None`），到不了这里。
 */
export function kindDeclaresVod(itemKind?: string | null): boolean {
  return itemKind === 'vod';
}

/**
 * 播放语义的唯一判定入口：起播方显式声明点播（`playerContext.watch === 'vod'`）或上游 type
 * 明确是 vod 时按点播，否则按协议/扩展名（`isLiveSource`）。故障恢复、eof/error/欠载分支只认它，
 * 不再按「是否 http(s)」一刀切——否则点播 m3u8 / http mp4 播完会被当成断流重播。
 */
export function playbackKind(url: string, vodDeclared = false, itemKind?: string | null): PlaybackKind {
  return !(vodDeclared || kindDeclaresVod(itemKind)) && isLiveSource(url) ? 'live' : 'vod';
}

/**
 * 播放页「直播」判定（按文件类型/协议，不由是否 http 一刀切）：
 * - rtsp/rtmp/rtmps/udp/rtp 协议 → 直播；
 * - http(s) 按路径扩展名：.m3u8/.m3u/.flv/.ts → 直播；常见点播音视频扩展（mp4/mkv/mp3…）→ 点播；
 * - http(s) 无扩展名（常见 IPTV 直链）→ 按直播频道处理；
 * - 本地路径 / file:// → 点播/本地文件。
 * 用于界面「直播」徽标与是否渲染进度行，不改变 liveRecovery 的网络流故障恢复口径。
 */
export function isLiveSource(url: string): boolean {
  const raw = String(url ?? '').trim();
  if (!raw) return false;
  const scheme = (raw.match(/^([a-z][a-z0-9+.-]*):\/\//i)?.[1] ?? '').toLowerCase();
  if (scheme === 'rtsp' || scheme === 'rtmp' || scheme === 'rtmps' || scheme === 'udp' || scheme === 'rtp') return true;
  if (scheme !== 'http' && scheme !== 'https') return false;
  let pathname = raw;
  try {
    pathname = new URL(raw).pathname;
  } catch {
    pathname = raw.split(/[?#]/)[0];
  }
  const p = pathname.toLowerCase();
  if (/\.(mp4|m4v|mkv|avi|mov|wmv|webm|mpg|mpeg|m2ts|mp3|flac|wav|aac|m4a|ogg|opus|wma)$/.test(p)) return false;
  // 其余 http(s)：`.m3u8/.flv/.ts` 与无扩展名直链（常见 IPTV）都按直播。
  return true;
}

/**
 * 当前线路优先重连一次，随后按队列顺序取同名频道的其它线路，并绕回当前项之前。
 * 只认同名频道，避免误切到下一个台；同 URL 去重，防止重复尝试死线路。
 * 给 `health` 时，备用线路按健康分降序稳定排列：靠谱的优先、有问题的垫底，
 * 同分保持队列顺序——不改变「当前线路先重连一次」的语义。
 */
export function recoveryCandidates(
  items: RecoveryItem[],
  currentUrl: string,
  title: string,
  health?: LineHealthTable,
): RecoveryCandidate[] {
  const channel = title.trim().toLowerCase();
  const out: RecoveryCandidate[] = [];
  const seen = new Set<string>();
  const push = (item: RecoveryItem, index: number) => {
    if (seen.has(item.url)) return;
    seen.add(item.url);
    out.push({ ...item, index });
  };
  const current = items.findIndex((item) => item.url === currentUrl);
  if (current >= 0) push(items[current], current);
  if (current < 0) push({ title, url: currentUrl }, -1);
  for (let step = 1; step < items.length; step++) {
    const index = (Math.max(current, 0) + step) % items.length;
    const item = items[index];
    if (item.title.trim().toLowerCase() === channel) push(item, index);
  }
  if (!health || out.length <= 2) return out;
  const [first, ...rest] = out;
  rest.sort((a, b) => lineHealthScore(health[b.url]) - lineHealthScore(health[a.url]));
  return [first, ...rest];
}

/** 统计时间窗内的欠载次数；过期样本由调用方丢弃。 */
export function recentUnderrunCount(times: number[], now: number, windowMs: number): number {
  const cutoff = now - windowMs;
  return times.filter((time) => time > cutoff && time <= now).length;
}

/** 短时间连续欠载且确实存在同名备用线路时，才触发换线；单线路不反复重启。 */
export function shouldRecoverFromUnderruns(input: {
  times: number[];
  now: number;
  hasAlternate: boolean;
  windowMs?: number;
  threshold?: number;
}): boolean {
  if (!input.hasAlternate) return false;
  return recentUnderrunCount(input.times, input.now, input.windowMs ?? 20_000) >= (input.threshold ?? 3);
}

/** 已出画、未暂停、进度连续 10 秒不变，才判为直播卡死。 */
export function isLiveStalled(input: {
  now: number;
  lastProgressAt: number;
  position: number;
  lastPosition: number;
  paused: boolean;
  ready: boolean;
  recovering: boolean;
}): boolean {
  return (
    input.ready &&
    !input.paused &&
    !input.recovering &&
    input.position === input.lastPosition &&
    input.now - input.lastProgressAt >= LIVE_STALL_MS
  );
}
