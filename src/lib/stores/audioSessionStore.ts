/**
 * P3b R2 / D8：最近播放会话（宿主 kv/ns = audio_session 落盘，`audio_session_recent` 只读）。
 *
 * 只读：失败写 `audioSessionError` 并保留上一次结果；不从 localStorage 另造记录。
 */
import { writable } from 'svelte/store';
import { bridge } from '../bridge';

export interface AudioSessionItem {
  id?: string;
  title: string;
  url?: string | null;
  startedAt: number;
  /** null = 进行中（本次进程内正在播）；数字 = 结束时刻。 */
  endedAt?: number | null;
  kind?: string;
}

export const audioSessions = writable<AudioSessionItem[]>([]);
export const audioSessionError = writable('');

/** 拉取最近播放会话（新 → 旧）。 */
export async function loadAudioSessions(limit = 10): Promise<void> {
  try {
    const r = await bridge.sendCommand<{ ns: string; items: AudioSessionItem[] }>(
      'audio_session_recent',
      { limit },
    );
    audioSessions.set(Array.isArray(r.items) ? r.items : []);
    audioSessionError.set('');
  } catch (error) {
    audioSessionError.set(String(error));
  }
}
