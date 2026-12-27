/**
 * 跨组件共用的 DOM 事件目标判断（无 Svelte、无 store 依赖，可单测）。
 */

/** 事件目标是否落在可输入控件里（输入框 / 文本域 / 下拉 / contenteditable）：全局快捷键需让位给打字。 */
export function isTyping(target: EventTarget | null): boolean {
  const el = target as HTMLElement | null;
  if (!el) return false;
  const tag = el.tagName;
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || el.isContentEditable;
}