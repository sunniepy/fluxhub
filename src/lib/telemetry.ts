/**
 * 单向遥测：把界面状态告诉宿主，只为崩溃报告与启动时间线留上下文。
 *
 * 两条通道，语义一致——宿主只落日志/记上下文，不回包、不进命令表，
 * 所以调用方发完就走，不会被它阻塞，也不会多出一条「命令」：
 * - Linux/WebKit：`window.webkit.messageHandlers.fluxhub`（C shim 在命令分发前截住）
 * - Windows/Tauri：`invoke('ui_telemetry')`（`windows-shell/src/main.rs::ui_telemetry`）
 *
 * 早先只写 webkit 分支：Windows 上首帧、启动分段、主题上下文全部静默丢弃，
 * boot.log 里只有宿主的 `[window] setup ...`，JS 那一段永远看不到，
 * 「启动慢」无从定位，崩溃报告也缺「崩在哪个主题下」。
 */

function envelope(name: string, args: Record<string, unknown>): string {
  return JSON.stringify({ id: `telemetry-${name}`, name, args });
}

/** 上报一条单向遥测。无宿主（浏览器预览 / 纯 Vite）时静默丢弃。 */
export function postTelemetry(name: string, args: Record<string, unknown> = {}): void {
  const handler = window.webkit?.messageHandlers?.fluxhub;
  if (handler) {
    handler.postMessage(envelope(name, args));
    return;
  }
  const internals = window.__TAURI_INTERNALS__;
  if (!internals) return;
  // 单向：调用方不等结果；失败也不让它冒泡成未处理的 Promise 拒绝。
  void internals.invoke('ui_telemetry', { name, args }).catch(() => {});
}

/** 当前主题（A/B/C）。崩溃报告里带上它，才能复现「某个主题下才崩」。 */
export function reportTheme(theme: string): void {
  if (theme) postTelemetry('theme.report', { theme });
}

/**
 * 观察根元素 `data-theme`：不管是深链、主题页还是别处切换，都会被抓到，
 * 不需要在每个视图里手动上报。
 */
export function watchTheme(): () => void {
  const root = document.documentElement;
  const push = () => reportTheme(root.dataset.theme ?? 'A');
  push();
  if (typeof MutationObserver === 'undefined') return () => {};
  const observer = new MutationObserver(push);
  observer.observe(root, { attributes: true, attributeFilter: ['data-theme'] });
  return () => observer.disconnect();
}
