/**
 * 播放页「视频区矩形上报」的纯几何层。
 *
 * 为什么需要它：画面是宿主在**视频区矩形**上开的原生 mpv 子窗口，页面每发一条
 * `player_area`，宿主就要 `SetWindowPos` 一次子窗口。窗口缩放 / 最大化 / 全屏过渡
 * 期间 `ResizeObserver` 与 `window.resize` 会连续触发（同一帧可能来两次以上），
 * 每条都发就会让原生子窗口逐条挪动/缩放——看起来就是画面抖动。
 *
 * 这里只做三件事：
 *   1. 把浮点矩形取整到 0.5 CSS px（吸收亚像素抖动）；
 *   2. 布局「稳定后」才提交（窗口过渡期间连续变化只在最后发一条，最多等 maxWait）；
 *   3. 与上次已报矩形相同则不发（宿主侧也有同样的去重，这里是第一道闸）。
 */

/** 上报给宿主的视频区矩形（CSS 像素，字段名与 `player_area` 参数一致）。 */
export type StageArea = { x: number; y: number; w: number; h: number };

/**
 * `getBoundingClientRect()` 结果 → 上报矩形。
 * 取整到 0.5px：亚像素抖动（如 flex 居中出现的 .25px 差）不会被当成真实变化，
 * 而 1px 级别的真实变化仍然保留（宿主再按 DPI 换算成物理像素）。
 */
export function normalizeArea(rect: {
  left: number;
  top: number;
  width: number;
  height: number;
}): StageArea {
  const q = (v: number) => Math.round(v * 2) / 2;
  return { x: q(rect.left), y: q(rect.top), w: q(rect.width), h: q(rect.height) };
}

/** 两次矩形是否构成「可见变化」：差异 < 0.5px 视为同一布局。 */
export function areaChanged(prev: StageArea | null, next: StageArea): boolean {
  if (!prev) return true;
  return (
    Math.abs(prev.x - next.x) >= 0.5 ||
    Math.abs(prev.y - next.y) >= 0.5 ||
    Math.abs(prev.w - next.w) >= 0.5 ||
    Math.abs(prev.h - next.h) >= 0.5
  );
}

export type AreaSender = (area: StageArea) => void;

export type AreaCoalescerOptions = {
  /** 静默窗口：最后一次变化后等这么久才上报（窗口过渡会连续变化，只在稳定后发一条）。 */
  quietMs?: number;
  /** 最长等待：连续变化（如手动拖窗口）时最多这么久必须上报一次，避免画面长时间不跟随。 */
  maxWaitMs?: number;
  now?: () => number;
  setTimer?: (fn: () => void, ms: number) => unknown;
  clearTimer?: (id: unknown) => void;
};

/**
 * 合并器：默认「同帧一条 + 只报变化」；给定 `quietMs` 后变成「稳定后才报」。
 *
 * - `submit(area)`：记录最新矩形；`quietMs` 内若还有新变化就顺延，稳定后发一条；
 * - `maxWaitMs`：连续变化时最多等这么久（拖窗口时画面仍会按此节奏跟随）；
 * - `submit(area, true)`：立刻强制上报（起播/全屏切换后宿主可能已自行挪过子窗口）；
 * - `reset()`：忘掉「上次已报」，下一次 `submit` 一定是强制上报。
 *
 * 为什么需要「稳定后才报」：最大化/全屏的系统过渡会在几十毫秒内连续改布局，
 * 每帧一条会让原生 mpv 子窗口在几个中间矩形之间来回跳（实测全屏开关会下发
 * 2–3 个非最终矩形）。只在稳定后报一条，子窗口一次到位。
 */
export function createAreaCoalescer(send: AreaSender, opts: AreaCoalescerOptions = {}) {
  const quietMs = Math.max(0, opts.quietMs ?? 0);
  const maxWaitMs = Math.max(0, opts.maxWaitMs ?? 0);
  const now = opts.now ?? (() => Date.now());
  const setTimer =
    opts.setTimer ?? ((fn: () => void, ms: number) => setTimeout(fn, ms));
  const clearTimer =
    opts.clearTimer ?? ((id: unknown) => clearTimeout(id as ReturnType<typeof setTimeout>));

  let last: StageArea | null = null;
  let pending: StageArea | null = null;
  let timer: unknown = null;
  /** 本轮连续变化里第一次 submit 的时刻（maxWait 的起算点）。 */
  let firstAt: number | null = null;

  const stop = () => {
    if (timer !== null) {
      clearTimer(timer);
      timer = null;
    }
  };

  const flush = (force: boolean) => {
    timer = null;
    firstAt = null;
    const next = pending;
    pending = null;
    if (!next) return;
    if (!force && !areaChanged(last, next)) return;
    last = next;
    send(next);
  };

  const arm = (delay: number) => {
    stop();
    timer = setTimer(() => flush(false), delay);
  };

  return {
    submit(area: StageArea, force = false) {
      pending = area;
      if (force) {
        stop();
        flush(true);
        return;
      }
      const t = now();
      if (firstAt === null) firstAt = t;
      if (maxWaitMs > 0 && t - firstAt >= maxWaitMs) {
        stop();
        flush(false);
        return;
      }
      arm(quietMs);
    },
    reset() {
      stop();
      last = null;
      pending = null;
      firstAt = null;
    },
    /** 上一次真正发出去的矩形（诊断/测试用）。 */
    lastSent: () => last,
  };
}
