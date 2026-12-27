import { writable } from 'svelte/store';

/**
 * 播放被拒时的可见提示（"启停贯穿播放链路"的最后一环）。
 *
 * 停用播放驱动后 `play_open` 会被宿主明确拒绝（返回 `E_PLAY_DRIVER_DISABLED`
 * 的文字原因）。后端判据和文案都是单一且现成的，缺口曾经在前端：调试壳只把
 * 错误写进底部日志、播放列表只写一行小字——用户点了没反应，也不知道去哪恢复。
 *
 * 两个播放入口（调试壳的 run、播放列表的 play）捕获到 `play_open` 失败后写这里，
 * App 顶层渲染醒目提示条，给出回退路径。文案照抄宿主，`playDriver` 与导航都靠
 * 宿主事实，前端不自己判断"是不是驱动停用"——只要 play_open 失败就如实呈现原因。
 */
export const playbackDenied = writable<string>('');

/** 供两个播放入口调用：传入宿主返回的错误文字。 */
export function denyPlayback(reason: string): void {
  playbackDenied.set(reason || '播放已被宿主拒绝');
}

export function clearPlaybackDenied(): void {
  playbackDenied.set('');
}
