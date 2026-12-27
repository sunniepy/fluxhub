/**
 * 主题 / 密度的对外接口（适配层）。
 *
 * 真值已经收进 `settingsStore`（方案 §3.1 的「唯一写入点」）。这里只保留
 * 早先的函数名与 store 名，好处是 `ThemeDemo`、`App.svelte`、底栏这些调用点
 * 一行都不用改——改接口名等于把收敛成本转嫁给每个调用方。
 *
 * 早先的问题（保留这段是为了别再犯）：壳体与「主题」视图各写一份
 * `document.documentElement.dataset.theme`，切完 A 再进主题页会被重置回 A，
 * 用户看到的是「切了没用」；密度则是 `ThemeDemo` 的局部 `$state`，一刷新就回去。
 * 两个 bug 形状相同：没有单一真值。
 */
import { derived, get } from 'svelte/store';
import {
  applyAppearanceTo,
  getSettings,
  setSettings,
  settings,
  SETTINGS_KEY,
  type Density,
  type Theme,
} from './settingsStore';

export type { Density, Theme };

export const THEME_NAMES: Record<Theme, string> = {
  A: 'A 纯黑沉浸',
  B: 'B 柔光护眼',
  C: 'C 浅色清爽',
};

/**
 * `derived` 而不是「再建一个 writable 再手动同步」：
 * 后者迟早出现「settings 变了但这个 store 没跟上」的中间态（正是早先的 bug）。
 * 代价是它没有 `.set`，所以外部一律走 `setTheme` / `setDensity`。
 */
export const theme = derived(settings, (s) => s.appearance.theme);
export const density = derived(settings, (s) => s.appearance.density);

/** 主题唯一写入点：落 settings → 广播 → 写根元素属性（顺序保证 UI 与 DOM 同步）。 */
export function setTheme(next: Theme): void {
  setSettings({ appearance: { theme: next } });
  applyAppearanceTo();
}

export function cycleTheme(): void {
  const cur = get(theme);
  setTheme(cur === 'A' ? 'B' : cur === 'B' ? 'C' : 'A');
}

/** 密度唯一写入点（与 `setTheme` 同构）。 */
export function setDensity(next: Density): void {
  setSettings({ appearance: { density: next } });
  applyAppearanceTo();
}

/** 启动时把已存外观（主题 + 密度 + 动效）写到根元素，避免首帧闪浅色/闪回单档。 */
export function applyStoredAppearance(): void {
  applyAppearanceTo();
}

// 任何时候设置被改（设置页、迁移、深链），根元素都跟上——不用每个调用方记得调。
if (typeof document !== 'undefined') {
  settings.subscribe(() => applyAppearanceTo());
}

/** 仅测试/诊断用：确认当前落盘键就是 v1（迁移后旧键仍在，但不再被读）。 */
export const CURRENT_SETTINGS_KEY = SETTINGS_KEY;
export { getSettings };
