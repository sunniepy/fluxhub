/**
 * 遥控「返回 / 主页」的一次性请求（R36）。
 *
 * 为什么不在 `remote.ts` 里直接做导航：`remote.ts` 只认识键与动作，不认识视图与焦点；
 * 视图栈与"逐层关闭"的语义都在 `App.svelte`。沿用 `chronoSearch` 的同一套写法——
 * `remote.apply` 只自增一个 seq 写进 store，App 用 `$effect` 消费新序号，
 * 于是"从哪里来回哪里去"这件事完全留在页面层，遥控层不持有任何导航状态。
 */
import { writable } from 'svelte/store';

export interface RemoteNavRequest {
  /** 会话内递增序号：连按两次返回要能各触发一次（不走去重合并）。 */
  seq: number;
}

function createRequest() {
  const store = writable<RemoteNavRequest | null>(null);
  let seq = 0;
  return {
    store,
    request(): void {
      seq += 1;
      store.set({ seq });
    },
  };
}

const home = createRequest();
const back = createRequest();

/** 遥控「主页」：回到默认主页视图。 */
export const remoteHomeRequest = home.store;
export function requestRemoteHome(): void {
  home.request();
}

/** 遥控「返回」：与 Esc 同一套逐层返回。 */
export const remoteBackRequest = back.store;
export function requestRemoteBack(): void {
  back.request();
}
