/**
 * P3c R5 / D11：语音检索时间轴的一次性请求（纯本地规则，零宿主命令 / 零出网）。
 *
 * `remote.ts::apply` 识别 `x.fluxhub.chrono.search` 后抽取关键词写入本 store；
 * `ChronoRail` 消费后只写主页 `query`（不改 DOM 焦点归属），再按同一 cardList 口径回报命中数。
 */
import { writable } from 'svelte/store';

export interface ChronoSearchRequest {
  /** 抽取后的检索关键词（已去触发词/停用词）。 */
  kw: string;
  /** 会话内递增序号：同一关键词再次说也重新落地（不走重复合并）。 */
  seq: number;
}

export const chronoSearchRequest = writable<ChronoSearchRequest | null>(null);

let seq = 0;

export function requestChronoSearch(kw: string): void {
  chronoSearchRequest.set({ kw, seq: ++seq });
}
