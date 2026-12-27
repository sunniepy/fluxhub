/**
 * 跨 store 共用的 localStorage 落盘薄封装（无 Svelte、无 store 依赖）。
 */

/** 读 localStorage 原始字符串；无 localStorage / 隐私模式异常时回退 null。 */
export function readStorage(key: string): string | null {
  try {
    return typeof localStorage === 'undefined' ? null : localStorage.getItem(key);
  } catch {
    return null;
  }
}

/** 写 localStorage 原始字符串；隐私模式 / 配额满时静默忽略。 */
export function writeStorage(key: string, value: string): void {
  try {
    if (typeof localStorage !== 'undefined') localStorage.setItem(key, value);
  } catch {
    /* 隐私模式/配额满：忽略落盘失败 */
  }
}

/** 删除 localStorage 键；无 localStorage / 异常时静默忽略。 */
export function removeStorage(key: string): void {
  try {
    if (typeof localStorage !== 'undefined') localStorage.removeItem(key);
  } catch {
    /* 隐私模式：忽略 */
  }
}

/**
 * 写 localStorage（JSON 序列化）；隐私模式 / 配额满时静默忽略：
 * 内存态仍生效，不因落盘失败打断操作。
 */
export function saveStorage(key: string, value: unknown): void {
  try {
    if (typeof localStorage !== 'undefined') localStorage.setItem(key, JSON.stringify(value));
  } catch {
    /* 隐私模式/配额满：忽略落盘失败 */
  }
}