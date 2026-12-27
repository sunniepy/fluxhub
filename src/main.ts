import { mount } from 'svelte';
import App from './App.svelte';
import VoiceOsdApp from './osd/VoiceOsdApp.svelte';
import { startPerfProbe } from './lib/perf';
import { watchTheme } from './lib/telemetry';
import './theme.css';
import './shell.css';
import './style.css';

const target = document.getElementById('app');
if (!target) throw new Error('missing #app');

/**
 * 窗口分派：`voice-osd` 是宿主创建的全局语音 OSD 浮窗（`windows-shell/src/voice_osd.rs`），
 * 只挂一块轻量 OSD 页；其余（label `main`）走完整 App。标签取自 Tauri 注入的
 * `window.__TAURI_INTERNALS__.metadata.currentWindow.label`（同 bundle 单入口复用两个窗口）。
 */
const windowLabel = (window as unknown as {
  __TAURI_INTERNALS__?: { metadata?: { currentWindow?: { label?: string } } };
}).__TAURI_INTERNALS__?.metadata?.currentWindow?.label;

if (windowLabel === 'voice-osd') {
  // 浮窗透明：内联深色加载屏不能留（否则先露一块深底）。
  document.getElementById('boot-splash')?.remove();
  mount(VoiceOsdApp, { target });
} else {
  bootMain();
}

function bootMain(): void {
  // 启动分段起点：模块开始求值（bundle 已解析完，Svelte 尚未 mount）。
  const jsStart = performance.now();
  mount(App, { target: target as HTMLElement });
  const jsMounted = performance.now();
  // 采样钩子常驻但默认不跑：宿主以 FLUXHUB_PERF=1 启动时注入 __FH_PERF_AUTO，
  // 才会在首帧稳定后自动采一轮（见 justfile 的 perf 目标）。
  startPerfProbe(window.__FH_PERF_AUTO === true);
  // 主题变化上报宿主，崩溃报告才有「崩在哪个主题下」这一条（单向遥测，不回包）。
  watchTheme();

  const handlers = (window as unknown as {
    webkit?: { messageHandlers?: { fluxhub?: { postMessage?: (m: unknown) => void } } };
  }).webkit?.messageHandlers?.fluxhub;

  let splashReleased = false;
  // 首帧加载态骨架不能在 mount() 后立刻移除：mount 是同步的，但 DOM 要等下一帧
  // 才真正上屏；立刻移除会露出 :root 的浅色空底，正是真机 2s 的「空白窗」。
  // 等两帧（浏览器完成 layout + paint）后再移除，并回报宿主首帧已绘制。
  const releaseSplash = () => {
    if (splashReleased) return;
    splashReleased = true;
    const jsPaint = performance.now();
    document.getElementById('boot-splash')?.remove();
    // 必须发 JSON 字符串：宿主 C shim 用 jsc_value_to_string 取值，
    // 直接发对象会被转成 "[object Object]" 并在 serde 解析时静默丢弃（实测）。
    handlers?.postMessage?.(JSON.stringify({ id: 'boot', name: 'ui_first_frame', args: {} }));
    // 启动分段（与宿主 [boot] 行同一条时间线）：JS 侧只负责自己这一段，
    // 交给宿主统一落 stderr，避免前端另开一条日志通路。
    handlers?.postMessage?.(JSON.stringify({
      id: 'boot-timing',
      name: 'boot.report',
      args: {
        module_ms: round1(jsStart),
        mount_ms: round1(jsMounted),
        paint_ms: round1(jsPaint),
        mount_cost_ms: round1(jsMounted - jsStart),
        paint_cost_ms: round1(jsPaint - jsMounted),
        dom_nodes: document.querySelectorAll('*').length,
      },
    }));
  };
  requestAnimationFrame(() => requestAnimationFrame(releaseSplash));
  // 兜底：无合成器的环境（如离屏 Xvfb / 远程会话）里 rAF 可能不触发，
  // 加载屏会永久盖住界面。超时后无条件移除，避免把用户卡在「正在加载界面」。
  setTimeout(releaseSplash, 1500);
}

function round1(v: number): number {
  return Math.round(v * 10) / 10;
}
