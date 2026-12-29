/**
 * 跨组件共用的剪贴板写入（无 Svelte、无 store 依赖）。
 *
 * 两个 WebView 兼容点：
 * 1. `navigator.clipboard` 在无用户手势、权限被拒或非安全上下文下会 reject（甚至不存在）；
 * 2. 回退路径用临时 `textarea` + `execCommand('copy')`，必须在同一事件循环里同步选中，
 *    因此元素挂到 `body`、`readonly` 避免移动端弹键盘，并在 finally 里移除。
 *
 * 返回 `true` / `false` 由调用方决定提示文案，本模块不抛错。
 */
export async function copyText(text: string): Promise<boolean> {
  const payload = String(text ?? '');
  try {
    await navigator.clipboard.writeText(payload);
    return true;
  } catch {
    /* 权限 / 非安全上下文 / 无手势：走回退 */
  }
  let ta: HTMLTextAreaElement | null = null;
  try {
    ta = document.createElement('textarea');
    ta.value = payload;
    ta.setAttribute('readonly', '');
    ta.style.position = 'fixed';
    ta.style.top = '0';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.select();
    return document.execCommand('copy');
  } catch {
    return false;
  } finally {
    ta?.remove();
  }
}
