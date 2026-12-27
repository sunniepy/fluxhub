/**
 * 共享意图队列（时间轴右栏 ↔ 内容场「加入队列」共用一份）。
 *
 * 时间轴上的焦点事件与内容场里「稍后看」的节点都落到同一个队列：
 * - 只存用户明确加入的意图，不预置演示行（空队列就是空的）；
 * - 新意图插队首（规格 §7B.1「原行 0 位移」——列表重排不改时间轴几何）；
 * - 落 localStorage，刷新/切壳后还在；上限 20 条，超出丢最旧。
 */
import { writable, get } from 'svelte/store';
import { readStorage, saveStorage } from '../storage';

export interface IntentRow {
  id: string;
  /** 目标时刻（毫秒时间戳）；0 表示「暂无具体时刻」。 */
  time_ms: number;
  action: string;
  condition: string;
}

const KEY = 'fluxhub.intent.queue';
const MAX = 20;

function load(): IntentRow[] {
  try {
    const raw = readStorage(KEY);
    if (!raw) return [];
    const arr = JSON.parse(raw) as unknown;
    if (!Array.isArray(arr)) return [];
    return arr
      .filter((r): r is Record<string, unknown> => !!r && typeof r === 'object')
      .filter((r) => typeof r.id === 'string' && typeof r.action === 'string')
      .map((r) => ({
        id: r.id as string,
        time_ms: typeof r.time_ms === 'number' ? r.time_ms : 0,
        action: r.action as string,
        condition: typeof r.condition === 'string' ? r.condition : '',
      }))
      .slice(0, MAX);
  } catch {
    return [];
  }
}

export const intents = writable<IntentRow[]>(load());

let seq = 0;

/** 插队首：返回刚加入的行。 */
export function pushIntent(input: Omit<IntentRow, 'id'>): IntentRow {
  const row: IntentRow = { ...input, id: `intent-${Date.now().toString(36)}-${seq++}` };
  const next = [row, ...get(intents)].slice(0, MAX);
  intents.set(next);
  saveStorage(KEY, next);
  return row;
}

export function removeIntent(id: string): void {
  const next = get(intents).filter((r) => r.id !== id);
  intents.set(next);
  saveStorage(KEY, next);
}
