/**
 * Chrono Rail 前端同构模型（规格 v0.6 §7B.1）。
 *
 * 常量与几何算法与 Rust 契约内核 `shell/chrono.rs` 一一对应；
 * `tests/chrono_gate.rs::frontend_mirrors` 锁定这些字符串，防止「内核算、视图画」漂移。
 * 视图只负责把这里算出的 x/width 画成绝对定位，不另写一套几何。
 */

// ── 契约常量（与 chrono.rs 同值，门禁逐字校验）────────────────────────
export const LABEL_W = 90;
export const QUEUE_W = 278;
export const TICK_H = 26;
export const TICK_INSET = 6;
export const TRACK_H = 104;
export const AUDIO_TRACK_H = 82;
export const TRACK_GAP = 12;
export const MIN_PX_PER_MIN = 2;
export const VIEW_MIN_MINUTES = 240;
export const NOW_LINE_W = 2;
export const INTENT_ROW_H = 56;
export const VIRTUAL_PAD_MINUTES = 60;
/** 15min 格 = 900000ms（规格 §7B.1 字面 90000 与「15min」矛盾，取语义值，见 chrono.rs 裁定）。 */
export const FOCUS_STEP_MS = 900_000;
export const DAY_MS = 24 * 60 * 60 * 1000;
/** 时钟唤醒下限（ms），与 chrono.rs `MIN_WAKE_MS` 同值。 */
export const MIN_WAKE_MS = 250;

export type Track = 'live' | 'vod' | 'reading' | 'audio';
export const TRACK_ORDER: Track[] = ['live', 'vod', 'reading', 'audio'];
export const TRACK_LABEL: Record<Track, string> = {
  live: '直播', vod: '点播', reading: '阅读', audio: '音频',
};
/** 跨媒介快速判别色相 token；语义由角标文字承担（禁靠颜色）。 */
export const TRACK_HUE: Record<Track, string> = {
  live: 'var(--accent)', vod: 'var(--accent)',
  reading: 'var(--warning)', audio: 'var(--accent-weak)',
};

export type Phase = 'past' | 'playing' | 'future';
export const BADGE: Record<Phase, string> = {
  past: '', future: '可预约', playing: '▶继续观看',
};
export const PHASE_Z: Record<Phase, number> = { past: 1, future: 2, playing: 3 };

export interface RailCard {
  id: string;
  title: string;
  track: Track;
  start_ts: number;
  end_ts: number;
  progress: number;
}

export interface Focus {
  track: Track;
  t: number;
}

export function pxPerMin(trackW: number): number {
  const usable = trackW - LABEL_W - QUEUE_W;
  return Math.max(MIN_PX_PER_MIN, Math.round((usable / VIEW_MIN_MINUTES) * 1000) / 1000);
}

export function viewMinutes(trackW: number): number {
  const ppm = pxPerMin(trackW);
  return ppm <= 0 ? VIEW_MIN_MINUTES : (trackW - LABEL_W - QUEUE_W) / ppm;
}

/** 卡片绝对定位：start/end → x/width（x 含 90px 标签列）。 */
export function cardGeometry(
  startTs: number, endTs: number, viewStart: number, ppm: number,
): { x: number; w: number } {
  const x = ((startTs - viewStart) / 60_000) * ppm + LABEL_W;
  const w = ((endTs - startTs) / 60_000) * ppm;
  return { x, w: Math.max(2, w) };
}

/** 蓝线每帧按 now 重算；视口平移只改 viewStart。 */
export function nowLineX(now: number, viewStart: number, ppm: number): number {
  return ((now - viewStart) / 60_000) * ppm + LABEL_W;
}

/**
 * 下一次值得重绘的时刻还差多少毫秒（与 chrono.rs `next_wake_ms` 同构）。
 *
 * 视图 4 小时宽、1120 视口下 `ppm≈3.13 px/min`，蓝线约 19 秒才走 1 像素。
 * 按 1Hz 轮询时 19 次里有 18 次写的是同一个视觉位置，却每次都让响应式图失效
 * （24 张卡相位重算 + each 块 diff）。按边界唤醒：3600 次/时 → 约 225 次/时（16×），
 * 且每次唤醒一定有线/文案/角标变化。
 */
export function nextWakeMs(now: number, edges: readonly number[], ppm: number): number {
  const pxStep = Number.isFinite(ppm) && ppm > 0 ? Math.ceil(60_000 / ppm) : 60_000;
  let delay = Math.min(Math.max(pxStep, MIN_WAKE_MS), 60_000);
  delay = Math.min(delay, 60_000 - (now % 60_000));
  for (const e of edges) {
    if (e > now) delay = Math.min(delay, e - now);
  }
  return Math.max(delay, MIN_WAKE_MS);
}

export function timeAtX(x: number, viewStart: number, ppm: number): number {
  if (ppm <= 0) return viewStart;
  return viewStart + Math.round(((x - LABEL_W) / ppm) * 60_000);
}

export function phaseOf(card: RailCard, now: number): Phase {
  if (now < card.start_ts) return 'future';
  if (now >= card.end_ts) return 'past';
  return 'playing';
}

export function contains(card: RailCard, ts: number): boolean {
  return ts >= card.start_ts && ts < card.end_ts;
}

export function alignUpNext(t: number): number {
  return Math.ceil((t + 1) / FOCUS_STEP_MS) * FOCUS_STEP_MS;
}

export function alignDownPrev(t: number): number {
  return Math.floor((t - 1) / FOCUS_STEP_MS) * FOCUS_STEP_MS;
}

function pickAt(cards: RailCard[], track: Track, t: number, now: number): RailCard | null {
  return cards
    .filter((c) => c.track === track && contains(c, t))
    .sort((a, b) => {
      const z = PHASE_Z[phaseOf(b, now)] - PHASE_Z[phaseOf(a, now)];
      return z !== 0 ? z : b.start_ts - a.start_ts;
    })[0] ?? null;
}

function nextStart(cards: RailCard[], track: Track, after: number): number | null {
  const xs = cards.filter((c) => c.track === track && c.start_ts > after).map((c) => c.start_ts);
  return xs.length ? Math.min(...xs) : null;
}

function prevStart(cards: RailCard[], track: Track, before: number): number | null {
  const xs = cards.filter((c) => c.track === track && c.start_ts < before).map((c) => c.start_ts);
  return xs.length ? Math.max(...xs) : null;
}

/** 焦点左右：15min 格对齐，落间隙取下一卡起点。 */
export function focusHorizontal(
  cur: Focus, right: boolean, cards: RailCard[], now: number,
): Focus {
  let t: number;
  if (right) {
    const aligned = alignUpNext(cur.t);
    t = pickAt(cards, cur.track, aligned, now)
      ? aligned
      : (nextStart(cards, cur.track, aligned) ?? aligned);
  } else {
    const aligned = alignDownPrev(cur.t);
    t = pickAt(cards, cur.track, aligned, now)
      ? aligned
      : (prevStart(cards, cur.track, aligned) ?? aligned);
  }
  return { track: cur.track, t };
}

function nextNonemptyTrack(cards: RailCard[], from: Track, dir: number): Track | null {
  const base = TRACK_ORDER.indexOf(from);
  for (let step = 1; step <= TRACK_ORDER.length; step++) {
    const tr = TRACK_ORDER[(base + dir * step + TRACK_ORDER.length * 2) % TRACK_ORDER.length];
    if (tr === from) return null;
    if (cards.some((c) => c.track === tr)) return tr;
  }
  return null;
}

/** 焦点上下：换轨保 t；无覆盖落最近卡（优先 t 之后）；空轨跳过。 */
export function focusVertical(
  cur: Focus, down: boolean, cards: RailCard[], now: number,
): Focus | null {
  const track = nextNonemptyTrack(cards, cur.track, down ? 1 : -1);
  if (!track) return null;
  if (pickAt(cards, track, cur.t, now)) return { track, t: cur.t };
  const t = nextStart(cards, track, cur.t) ?? prevStart(cards, track, cur.t) ?? cur.t;
  return { track, t };
}

export function dayStartOf(t: number, baseDayStart: number): number {
  if (t < baseDayStart) return baseDayStart;
  return baseDayStart + Math.floor((t - baseDayStart) / DAY_MS) * DAY_MS;
}

export function intentMarkerX(timeMs: number, viewStart: number, ppm: number): number {
  return ((timeMs - viewStart) / 60_000) * ppm + LABEL_W;
}

/** 虚拟化时间窗：视口 ±1h。 */
export function virtualWindow(viewStart: number, trackW: number): [number, number] {
  const span = Math.round(viewMinutes(trackW) * 60_000);
  const pad = VIRTUAL_PAD_MINUTES * 60_000;
  return [viewStart - pad, viewStart + span + pad];
}
