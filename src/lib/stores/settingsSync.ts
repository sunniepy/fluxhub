/**
 * L1 设置同步：localStorage ⇄ 内核持久库（`settings_get` / `settings_set`）。
 *
 * 为什么单独一个文件，而不是塞进 `settingsStore`：
 * `settingsStore` 必须是**同步**的——首帧就要拿到主题/密度，否则会闪一下默认外观。
 * 宿主命令是异步的，混进去就得把整条读取链路改成 async，代价远大于收益。
 * 所以这里的分工是：localStorage 是「首帧缓存」，内核库是「跨壳/可备份的真值」，
 * 由本文件在启动后补一次对账，之后每次写入双写。
 *
 * 三条边界（别越过）：
 *   1. **不建真值**：内存里那份仍然只有 `settingsStore.settings` 一份，这里只做搬运；
 *   2. **不猜**：库不可用（浏览器预览、临时库、命令报错）就整体停用，只留 localStorage，
 *      绝不把「这次运行没落盘」说成「已保存」；
 *   3. **不抢**：两份都有时按 `rev` 裁决，相同就什么都不做——避免启动即写、把
 *      另一台壳刚写的值盖上。
 */
import { writable } from 'svelte/store';
import { bridge } from '../bridge';
import {
  settings,
  getSettings,
  adoptSettings,
  applyAppearanceTo,
  type AppSettings,
} from './settingsStore';

/** `host_api::settings_get` 的回包。 */
export interface HostSettingsReply {
  settings: AppSettings | null;
  storage: 'persistent' | 'ephemeral';
  path: string | null;
}

/**
 * 对账结果，给设置页/诊断用。
 *
 * 为什么要暴露给界面：用户问「我的设置存哪了」时，答案必须是事实
 * （`~/.local/share/fluxhub/fluxhub.db` 还是「本次没落盘」），
 * 而不是一句「已自动保存」。`unknown` = 还没对过账。
 */
export type StorageState = {
  storage: 'persistent' | 'ephemeral' | 'unknown';
  path: string | null;
  reason: string;
};

export const storageInfo = writable<StorageState>({
  storage: 'unknown',
  path: null,
  reason: '尚未对账',
});

/** 合并窗口：连续改值（拖音量、连点主题）只写一次库。 */
const PUSH_DEBOUNCE_MS = 400;

let started = false;
/** 对账完成前不推送：否则会用启动默认值盖掉库里的真值。 */
let ready = false;
/** 宿主侧根本落不了盘时整体停用（有日志，不静默）。 */
let enabled = true;
let lastPushedRev = -1;
let timer: ReturnType<typeof setTimeout> | null = null;
let warned = false;

function note(reason: string): void {
  if (warned) return;
  warned = true;
  // 用 debug 而不是 warn：浏览器预览天天会走到这里，那不是故障。
  console.debug(`[settings] 本次只写 localStorage：${reason}`);
}

function mark(storage: StorageState['storage'], path: string | null, reason: string): void {
  storageInfo.set({ storage, path, reason });
}

async function push(snapshot: AppSettings): Promise<void> {
  if (!enabled) return;
  lastPushedRev = snapshot.rev;
  try {
    await bridge.sendCommand('settings_set', { settings: snapshot });
  } catch (error) {
    // 写失败不回滚内存值：用户看到的界面必须与他的操作一致，
    // 只是这一份活不过进程——下次对账时库里的旧值会重新赢回来。
    const why = error instanceof Error ? error.message : String(error);
    note(`settings_set 失败（${why}）`);
    mark('ephemeral', null, `写入内核库失败：${why}`);
  }
}

function schedule(): void {
  if (!ready || !enabled) return;
  if (timer !== null) return;
  timer = setTimeout(() => {
    timer = null;
    const snapshot = getSettings();
    if (snapshot.rev === lastPushedRev) return;
    void push(snapshot);
  }, PUSH_DEBOUNCE_MS);
}

/**
 * 启动对账。幂等：调多次只有第一次生效。
 *
 * 顺序是「先读库、后允许推送」，否则首帧的默认值会先一步写进库，
 * 把用户上次的设置冲掉——这正是很多「设置偶尔自己变回默认」的来源。
 */
export function initSettingsSync(): void {
  if (started) return;
  started = true;
  settings.subscribe(schedule);
  void reconcile().finally(() => {
    ready = true;
    // 对账期间用户可能已经点过主题（首屏就能点），补一次推送。
    if (getSettings().rev !== lastPushedRev) schedule();
  });
}

async function reconcile(): Promise<void> {
  let reply: HostSettingsReply;
  try {
    reply = await bridge.sendCommand<HostSettingsReply>('settings_get');
  } catch (error) {
    enabled = false;
    const why = error instanceof Error ? error.message : String(error);
    note(`宿主没有 settings_get（${why}）`);
    mark('ephemeral', null, `宿主未提供设置命令：${why}`);
    return;
  }
  if (!reply || reply.storage !== 'persistent') {
    // 壳没打开持久库（降级为临时库）：这次运行写的东西活不过进程，
    // 更不能把库里的旧值当成「用户的当前设置」搬进来。
    enabled = false;
    note('存储为 ephemeral（库没打开或不可写）');
    mark('ephemeral', null, '内核库没打开或不可写，本次运行不会落盘');
    return;
  }

  const host = reply.settings;
  const local = getSettings();
  if (!host) {
    // 库里没有：把本地这份当种子写进去（首次升级到 L1 的用户走这条）。
    await push(local);
    mark('persistent', reply.path, '库里原本为空，已用本机设置初始化');
    return;
  }

  const hostRev = typeof host.rev === 'number' ? host.rev : 0;
  if (hostRev > local.rev) {
    adoptSettings(host);
    applyAppearanceTo();
    mark('persistent', reply.path, '已采用库中的设置（比本机新）');
  } else if (local.rev > hostRev) {
    await push(local);
    mark('persistent', reply.path, '已把本机较新的设置写回库');
  } else {
    mark('persistent', reply.path, '两侧一致');
  }
}

/** 「重新对账」按钮用：无视上次的停用状态，再问一次宿主。 */
export async function reconcileNow(): Promise<void> {
  enabled = true;
  warned = false;
  ready = true;
  await reconcile();
}

/** 测试/调试用：把内部状态复位，免得单测之间串味。 */
export function __resetSettingsSync(): void {
  started = false;
  ready = false;
  enabled = true;
  lastPushedRev = -1;
  warned = false;
  storageInfo.set({ storage: 'unknown', path: null, reason: '尚未对账' });
  if (timer !== null) {
    clearTimeout(timer);
    timer = null;
  }
}
