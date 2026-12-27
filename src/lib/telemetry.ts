/**
 * 单向遥测：把界面状态告诉宿主，只为崩溃报告留上下文。
 *
 * 与 `perf.report` / `boot.report` 同一条通道——宿主在命令分发之前就截住，
 * 不回包、不进命令表，所以UI 不会被它阻塞，也不会多出一条「命令」。
 */

function post(name: string, args: Record<string, unknown>): void {
  const handler = window.webkit?.messageHandlers?.fluxhub;
  handler?.postMessage(JSON.stringify({ id: `telemetry-${name}`, name, args }));
}

/** 当前主题（A/B/C）。崩溃报告里带上它，才能复现「某个主题下才崩」。 */
export function reportTheme(theme: string): void {
  if (theme) post('theme.report', { theme });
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
