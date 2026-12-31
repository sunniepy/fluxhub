/**
 * 语音全局搜索的请求通道（R47）。
 *
 * `remote.ts::apply` 识别白名单动作 `x.fluxhub.search` 后抽取关键词写入本 store，
 * `App.svelte` 消费后把关键词填进顶栏搜索框并展开结果面板（频道 / 收藏 / 播放列表 /
 * 节目单 / 点播 / 插件 / 设置项）。与 `chronoSearch` 同款：遥控层只写请求，
 * 页面层才是真值——不改视图、不自动起播、零出网。
 */
import { writable } from 'svelte/store';

export interface GlobalSearchRequest {
  kw: string;
  seq: number;
}

export const globalSearchRequest = writable<GlobalSearchRequest | null>(null);

let seq = 0;

/** 发起一次语音搜索；空关键词直接忽略（调用方负责给出「没有可用的关键词」提示）。 */
export function requestGlobalSearch(kw: string): void {
  const q = String(kw ?? '').trim();
  if (!q) return;
  globalSearchRequest.set({ kw: q, seq: ++seq });
}
