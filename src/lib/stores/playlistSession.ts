/**
 * 播放列表会话级状态（不落盘）。
 *
 * 两份：
 * 1. `lastPlayed`：按 URL 记最近一次起播的条目，切视图重挂载仍在，退出即失。
 *    导入新列表 / 清空列表时清掉（旧条目已不在当前列表里，标了也会指错行）。
 * 2. `playlistSession`：当前工作台快照（导入结果 + 路径 + 分组/搜索/排序/选中）。
 *    内置播放页打开时 `App.svelte` 会整屏换掉 shell，PlaylistImport 随之卸载，
 *    组件内 `$state` 全部销毁——所以列表与工作态必须放在模块级 store，mpv 退出回来才不丢。
 *
 * v1.1 若要接「在播」，把这里扩成 `{ last, playing }` 即可，消费方仍只读这个 store。
 */
import { writable } from 'svelte/store';
import type { PlaylistGroup, PlaylistItem, PlaylistSort } from './playlistModel';

export interface LastPlayed {
  url: string;
  title: string;
}

export const lastPlayed = writable<LastPlayed | null>(null);

export function setLastPlayed(url: string, title: string): void {
  if (!url) return;
  lastPlayed.set({ url, title });
}

export function clearLastPlayed(): void {
  lastPlayed.set(null);
}

/** 宿主 `m3u_import` 的返回（与 shell/playlist.rs 契约一致）。 */
export interface PlaylistImportResult {
  path: string;
  encoding: string;
  gbkDetected: boolean;
  warning: string | null;
  count: number;
  total: number;
  truncated: boolean;
  groups: PlaylistGroup[];
  items: PlaylistItem[];
  preview?: boolean;
}

/** 当前列表的来源类型：决定页头「重新加载」能否重读来源并保留工作态。 */
export type PlaylistSourceKind = 'm3u' | 'local' | 'url' | 'file' | 'download';

/** PlaylistImport 卸载后仍需保留的工作台状态：列表本身 + 用户正在看的那一屏。 */
export interface PlaylistWorkState {
  data: PlaylistImportResult;
  path: string;
  group: string | null;
  sortBy: PlaylistSort;
  query: string;
  selectedIndex: number | null;
  deselected: boolean;
  /** 只显示已收藏频道；旧快照缺省视为 false。 */
  favOnly?: boolean;
  /** 列表来源；缺省（旧快照）不显示「重新加载」。 */
  sourceKind?: PlaylistSourceKind;
}

export const playlistSession = writable<PlaylistWorkState | null>(null);

export function rememberPlaylist(state: PlaylistWorkState): void {
  playlistSession.set(state);
}

export function clearPlaylistSession(): void {
  playlistSession.set(null);
}
