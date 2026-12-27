/**
 * 组件注册表：把插件 manifest 里的 `component` 字符串映射到真实 Svelte 组件。
 *
 * **为什么必须有这张表**：builtin 插件的代码编在宿主二进制里，它只能给一个 id 字符串，
 * 无法在运行时把新组件塞进已编译的前端 bundle。所以「插件贡献 UI」的准确含义是
 * 「插件决定挂不挂、挂哪个、排第几」，而组件实现必须在这里预先注册。
 *
 * 查不到时**不静默留白**——由 `SlotHost` 渲染明确的「未注册组件」占位并显示 id，
 * 因为空白是排查成本最高的一种失败。
 */
import type { Component } from 'svelte';
import PlayerView from './components/PlayerView.svelte';

export interface SlotComponentEntry {
  component: Component<Record<string, unknown>>;
  /** 人类可读名，用于占位与诊断。 */
  label: string;
}

const REGISTRY: Record<string, SlotComponentEntry> = {
  'core.player.view': { component: PlayerView as unknown as Component<Record<string, unknown>>, label: '播放页' },
};

export function lookupComponent(id: string | null | undefined): SlotComponentEntry | null {
  if (!id) return null;
  return REGISTRY[id] ?? null;
}
