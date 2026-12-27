/**
 * 直播线路健康记忆（播放期结果，落 localStorage）。
 *
 * 源插件的探活只看「首字节可达 + 延迟」——能连上、响应快，不等于播得稳；
 * 直播中途欠载、断流、PTS 损坏只有真正播过才知道。这里把播放期的结果记下来：
 * - 新线路连续稳定出画（首帧后无故障 8 秒）→ `ok + 1`、`fail` 清零；
 * - 线路故障触发恢复/换线 → `fail + 1`、`ok` 清零。
 * 恢复换线时据此排同名备用线路：靠谱的优先、有问题的垫底、未知保持队列顺序。
 *
 * 上限 300 条：超了先丢「分低、更新时间旧」的，避免 localStorage 无限膨胀。
 */
import { writable, get } from 'svelte/store';
import { readStorage, saveStorage } from '../storage';
import type { LineHealthEntry, LineHealthTable } from './liveRecovery';

const KEY = 'fluxhub.line.health';
const MAX_ENTRIES = 300;
const MAX_STREAK = 6;

function cleanEntry(raw: unknown): LineHealthEntry | null {
  if (!raw || typeof raw !== 'object') return null;
  const r = raw as Record<string, unknown>;
  const ok = typeof r.ok === 'number' && Number.isFinite(r.ok) ? r.ok : 0;
  const fail = typeof r.fail === 'number' && Number.isFinite(r.fail) ? r.fail : 0;
  return {
    ok: Math.max(0, Math.min(MAX_STREAK, Math.floor(ok))),
    fail: Math.max(0, Math.min(MAX_STREAK, Math.floor(fail))),
  };
}

export function loadLineHealth(): LineHealthTable {
  try {
    const raw = readStorage(KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    const out: LineHealthTable = {};
    for (const [url, value] of Object.entries(parsed as Record<string, unknown>)) {
      const entry = cleanEntry(value);
      if (url && entry) out[url] = entry;
    }
    return pruneLineHealth(out, MAX_ENTRIES);
  } catch {
    return {};
  }
}

/** 纯函数：记录一次播放结果，返回新表。成功与失败互斥清零，连续计数封顶 6。 */
export function applyLineHealth(
  table: LineHealthTable,
  url: string,
  healthy: boolean,
): LineHealthTable {
  const key = url.trim();
  if (!key) return table;
  const prev = table[key];
  const next: LineHealthEntry = healthy
    ? { ok: Math.min(MAX_STREAK, (prev?.ok ?? 0) + 1), fail: 0 }
    : { ok: 0, fail: Math.min(MAX_STREAK, (prev?.fail ?? 0) + 1) };
  return { ...table, [key]: next };
}

/** 纯函数：超上限时按「分高优先、同分保留更靠后的键」裁剪。 */
export function pruneLineHealth(table: LineHealthTable, max = MAX_ENTRIES): LineHealthTable {
  const keys = Object.keys(table);
  if (keys.length <= max) return table;
  const score = (entry: LineHealthEntry) => entry.ok - entry.fail;
  const keep = new Set(
    keys
      .map((key, index) => ({ key, index, score: score(table[key]) }))
      .sort((a, b) => b.score - a.score || b.index - a.index)
      .slice(0, max)
      .map((row) => row.key),
  );
  const out: LineHealthTable = {};
  for (const key of keys) if (keep.has(key)) out[key] = table[key];
  return out;
}

export const lineHealth = writable<LineHealthTable>(loadLineHealth());

function commit(table: LineHealthTable): void {
  const pruned = pruneLineHealth(table, MAX_ENTRIES);
  lineHealth.set(pruned);
  saveStorage(KEY, pruned);
}

/** 线路连续稳定出画：记为靠谱。 */
export function recordLineHealthy(url: string): void {
  commit(applyLineHealth(get(lineHealth), url, true));
}

/** 线路故障（断流/超时/连续欠载）：记为有问题，恢复排序时往后放。 */
export function recordLineUnhealthy(url: string): void {
  commit(applyLineHealth(get(lineHealth), url, false));
}

/** 清空健康记忆（诊断/测试用）。 */
export function clearLineHealth(): void {
  lineHealth.set({});
  saveStorage(KEY, {});
}
