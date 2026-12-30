/**
 * 性能探针（B 项第一步：采样钩子）。
 *
 * 目的：在没有 GPU 的离屏环境里也能拿到**可比的相对数字**，把「卡不卡」从感觉变成数值。
 *
 * 两种模式，报告里必须带上，否则数字会被误读：
 * - `raf`：有合成器，采的是真实帧间隔（真机 / 有 GPU 的会话）。
 * - `timer`：rAF 不触发（离屏 Xvfb、远程会话、窗口未 map），退化成 4ms 定时器的
 *   **调度漂移**——只反映主线程被占多久，不代表帧率。
 *
 * 开关：只有宿主注入 `window.__FH_PERF_AUTO === true`（`FLUXHUB_PERF=1` 启动）时才自动跑，
 * 日常启动与截图不受影响；手动随时可 `window.__fhPerf.run()`。
 */

import { postTelemetry } from './telemetry';

export type PerfMode = 'raf' | 'timer';

export interface PerfScenario {
  name: string;
  mode: PerfMode;
  frames: number;
  window_ms: number;
  /** 中位间隔，ms。`raf` 下即帧间隔，`timer` 下是调度漂移。 */
  p50: number;
  p95: number;
  max: number;
  /** 超过 2×中位的间隔个数（raf 下≈掉帧数）。 */
  long: number;
}

export interface PerfReport {
  schema: 1;
  at: number;
  mode: PerfMode;
  viewport: string;
  scenarios: PerfScenario[];
}

interface RawSample {
  mode: PerfMode;
  deltas: number[];
  window_ms: number;
}

declare global {
  interface Window {
    __FH_PERF_AUTO?: boolean;
    __fhPerf?: { run: () => Promise<PerfReport | null>; last: PerfReport | null };
  }
}

const RAF_PROBE_MS = 260;
const TIMER_TICK_MS = 4;

const now = () => performance.now();

/** 采一段窗口：优先 rAF；260ms 内一次都没回调就判定无合成器，转定时器漂移。 */
function sample(ms: number, drive?: (elapsed: number) => void): Promise<RawSample> {
  return new Promise<RawSample>((resolve) => {
    const t0 = now();
    const deltas: number[] = [];
    let last = t0;
    let mode: PerfMode = 'raf';
    let rafId = 0;
    let timerId = 0;
    let rafSeen = false;
    let done = false;

    const stop = () => {
      if (done) return;
      done = true;
      if (rafId) cancelAnimationFrame(rafId);
      if (timerId) clearTimeout(timerId);
      resolve({ mode, deltas, window_ms: now() - t0 });
    };

    const stepRaf = () => {
      if (done) return;
      rafSeen = true;
      const t = now();
      deltas.push(t - last);
      last = t;
      drive?.(t - t0);
      if (t - t0 >= ms) {
        stop();
        return;
      }
      rafId = requestAnimationFrame(stepRaf);
    };

    const stepTimer = () => {
      if (done) return;
      const t = now();
      // 减掉本应等待的 4ms，剩下的就是「被主线程占住」的时间。
      deltas.push(Math.max(0, t - last - TIMER_TICK_MS));
      last = t;
      drive?.(t - t0);
      if (t - t0 >= ms) {
        stop();
        return;
      }
      timerId = setTimeout(stepTimer, TIMER_TICK_MS);
    };

    rafId = requestAnimationFrame(stepRaf);
    setTimeout(() => {
      if (rafSeen || done) return;
      mode = 'timer';
      if (rafId) cancelAnimationFrame(rafId);
      rafId = 0;
      last = now();
      stepTimer();
    }, RAF_PROBE_MS);
  });
}

function percentile(sorted: number[], p: number): number {
  if (sorted.length === 0) return 0;
  const idx = Math.min(sorted.length - 1, Math.max(0, Math.round((sorted.length - 1) * p)));
  return sorted[idx];
}

function summarize(name: string, raw: RawSample): PerfScenario {
  const sorted = [...raw.deltas].sort((a, b) => a - b);
  const p50 = percentile(sorted, 0.5);
  return {
    name,
    mode: raw.mode,
    frames: raw.deltas.length,
    window_ms: Math.round(raw.window_ms),
    p50: round2(p50),
    p95: round2(percentile(sorted, 0.95)),
    max: round2(sorted.length ? sorted[sorted.length - 1] : 0),
    long: raw.deltas.filter((d) => d > Math.max(1, p50 * 2)).length,
  };
}

function round2(v: number): number {
  return Math.round(v * 100) / 100;
}

const THEMES = ['A', 'B', 'C'] as const;

/** 三个场景各 ~0.9s：空载基线 / 滚动重排 / 主题切换（CSS 变量重算）。 */
async function runScenarios(): Promise<PerfScenario[]> {
  const out: PerfScenario[] = [];
  out.push(summarize('idle', await sample(700)));

  const scrollY = window.scrollY;
  out.push(
    summarize(
      'scroll',
      await sample(900, () => {
        window.scrollBy(0, 24);
      }),
    ),
  );
  window.scrollTo(0, scrollY);

  const original = document.documentElement.dataset.theme ?? '';
  out.push(
    summarize(
      'theme',
      await sample(900, (elapsed) => {
        const i = Math.min(THEMES.length - 1, Math.floor(elapsed / 300));
        const next = THEMES[i];
        // 只在真的换主题时写 DOM，否则「每帧写同一个值」本身也会算进耗时。
        if (document.documentElement.dataset.theme !== next) {
          document.documentElement.dataset.theme = next;
        }
      }),
    ),
  );
  if (original) document.documentElement.dataset.theme = original;
  else delete document.documentElement.dataset.theme;

  return out;
}

function emit(report: PerfReport): void {
  // 浏览器预览没有宿主 handler：留 console 一份，便于手动核对。
  console.info('[perf]', JSON.stringify(report));
  // 与主题/启动分段同一条单向遥测通道：Linux 走 webkit handler，Windows 走 `ui_telemetry`。
  postTelemetry('perf.report', report as unknown as Record<string, unknown>);
}

let running = false;

/** 跑一轮探针；重入保护，返回 null 表示已在跑。 */
export async function runPerfProbe(): Promise<PerfReport | null> {
  if (running) return null;
  running = true;
  try {
    const scenarios = await runScenarios();
    const report: PerfReport = {
      schema: 1,
      at: Date.now(),
      mode: scenarios[0]?.mode ?? 'timer',
      viewport: `${window.innerWidth}x${window.innerHeight}@${window.devicePixelRatio || 1}`,
      scenarios,
    };
    if (window.__fhPerf) window.__fhPerf.last = report;
    emit(report);
    return report;
  } finally {
    running = false;
  }
}

/**
 * 装上钩子。`auto` 由宿主注入的 `__FH_PERF_AUTO` 决定：
 * 自动跑时延后 2.5s（等首帧、加载屏、首轮布局都过去），避免把启动成本算进稳态。
 */
export function startPerfProbe(auto = false, delayMs = 2500): void {
  window.__fhPerf = { run: runPerfProbe, last: null };
  if (!auto) return;
  setTimeout(() => {
    void runPerfProbe();
  }, delayMs);
}
