/**
 * 统一的文件下载（Blob → 临时 `<a download>` → click）。
 *
 * 两个 WebView 兼容点（WebKitGTK / WebView2）：
 * 1. 锚点先挂到 `document.body` 再点：脱离文档的 `a.click()` 在部分 WebKit 不触发下载；
 * 2. object URL 延迟回收：下载是异步接管的，点完立刻 `revokeObjectURL` 可能让下载中断或落成 0 字节。
 */

/** object URL 延迟回收时长（毫秒）：等下载接管后再释放。 */
const REVOKE_DELAY_MS = 1_500;

export function downloadBlob(filename: string, blob: Blob): void {
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  a.style.display = 'none';
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), REVOKE_DELAY_MS);
}

/** 下载格式化 JSON（2 空格缩进，与各备份文件现有格式一致）。 */
export function downloadJson(filename: string, payload: unknown): void {
  downloadBlob(filename, new Blob([JSON.stringify(payload, null, 2)], { type: 'application/json' }));
}
