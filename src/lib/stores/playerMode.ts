/**
 * 播放形态的对外接口（适配层）。
 *
 * 语义只有一个：**默认形态**（下次启动用哪个）。「本次用哪个」由
 * `PlaylistImport` 的局部状态管，不落盘——早先两者混在一个键里，
 * 结果「这次临时外置」被记成永久默认，用户下次启动还以为自己选过外置。
 *
 * 真值在 `settingsStore.playback.mode`；这里保留旧名字，调用点不用改。
 */
import { derived } from 'svelte/store';
import { setSettings, settings, type PlayMode } from './settingsStore';

export type { PlayMode };

/** 默认内置：页面里有视频区与控制条；外置留给「多屏/独占」场景。 */
export const playerMode = derived(settings, (s) => s.playback.mode);

/** 设为默认形态（唯一写入点）。只改默认，不影响正在播的这一次。 */
export function setPlayerMode(mode: PlayMode): void {
  setSettings({ playback: { mode } });
}
