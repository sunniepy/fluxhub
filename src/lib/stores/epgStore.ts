import { get, writable } from 'svelte/store';
import { bridge } from '../bridge';
import { isPrivateFeedUrl } from './sourceModel';

export interface EpgChannel {
  id: string;
  name: string;
}

export interface EpgProgramme {
  channel_id: string;
  title: string;
  start_ms: number;
  stop_ms: number;
  continues_prev: boolean;
  continues_next: boolean;
}

/** 本地零点的 epoch 毫秒。后端不猜时区，日边界由前端算。 */
export function localMidnight(d = new Date()): number {
  const x = new Date(d);
  x.setHours(0, 0, 0, 0);
  return x.getTime();
}

export const epgChannels = writable<EpgChannel[]>([]);
export const epgProgrammes = writable<EpgProgramme[]>([]);
export const epgDayStart = writable<number>(localMidnight());
export const epgError = writable('');
export const epgLoading = writable(false);

/** 候选 A：派生域「一句话看点」，按 `channel_id:start_ms` 回挂到原节目，绝不写回源表。 */
export const epgHighlights = writable<Record<string, string>>({});

export interface EpgEnrichResult {
  dayStartMs: number;
  scanned: number;
  cached: number;
  fresh: number;
  unavailable: number;
  failed: number;
  items: Array<{ viewKey: string; key: string; highlight: string }>;
}

/** 按需整理当前日节目看点：无 Key / 超时后端里只是计数，不抛错、不影响原始 EPG。 */
export async function enrichEpg(dayStart: number, limit = 24): Promise<EpgEnrichResult> {
  const r = await bridge.sendCommand<EpgEnrichResult>('ai_epg_enrich', {
    day_start_ms: dayStart,
    limit,
  });
  epgHighlights.update((prev) => {
    const next = { ...prev };
    for (const it of r.items ?? []) {
      if (it.highlight) next[it.viewKey] = it.highlight;
    }
    return next;
  });
  return r;
}

/** 只读恢复已整理的派生项（换日/刷新后回挂，不触发任何推理）。 */
export async function loadEpgHighlights(limit = 128): Promise<void> {
  const r = await bridge.sendCommand<{
    items: Array<{ key: string; value: { channelId: string; startMs: number; highlight: string } }>;
  }>('ai_epg_status', { limit });
  const next: Record<string, string> = {};
  for (const it of r.items ?? []) {
    const v = it.value;
    if (v?.highlight && Number.isFinite(v.startMs)) {
      next[`${v.channelId}:${v.startMs}`] = v.highlight;
    }
  }
  epgHighlights.set(next);
}

/** 拉指定日的频道与节目。查询失败要带原因，不返回空数组糊过去。 */
let dayLoadSeq = 0;
export async function loadEpgDay(dayStart?: number): Promise<void> {
  const day = dayStart ?? get(epgDayStart);
  const seq = ++dayLoadSeq;
  epgDayStart.set(day);
  epgLoading.set(true);
  try {
    const ch = await bridge.sendCommand<{ channels: EpgChannel[] }>('epg_channels', {});
    if (seq !== dayLoadSeq) return;
    epgChannels.set(ch.channels ?? []);
    const q = await bridge.sendCommand<{ programmes: EpgProgramme[] }>('epg_query', {
      day_start_ms: day,
    });
    if (seq !== dayLoadSeq) return;
    epgProgrammes.set(q.programmes ?? []);
    epgError.set('');
  } catch (error) {
    if (seq === dayLoadSeq) epgError.set(String(error));
  } finally {
    if (seq === dayLoadSeq) epgLoading.set(false);
  }
}

export interface EpgImportResult {
  parsed: number;
  stored: number;
  channels: number;
}

/** 导入 XMLTV 文本（全量替换），随后重载当前日。 */
export async function importEpgXml(xml: string): Promise<EpgImportResult> {
  const result = await bridge.sendCommand<EpgImportResult>('epg_import', { xml });
  await loadEpgDay();
  return result;
}

/**
 * 导入本地 XMLTV 文件的字节（WebView2 选文件拿不到真路径，只拿得到 base64）。
 * `.xml.gz` 由宿主按魔数自动解压；编码 UTF-8 优先、GB18030 兜底。
 */
export async function importEpgFileBase64(base64: string, fileName: string): Promise<EpgImportResult> {
  const result = await bridge.sendCommand<EpgImportResult>('epg_import', { base64, fileName });
  await loadEpgDay();
  return result;
}

/**
 * 从地址导入（Windows 壳 `epg_fetch`：WinHTTP 下载，跟随重定向，走系统代理）。
 * 地址可指向 `.xml` 或 `.xml.gz`。
 *
 * `allowPrivate`（R69）：中枢默认跑在 `127.0.0.1:8787`，不放开私网，两家在节目单上根本接不通。
 * 不传时按地址判断——这个地址是用户自己填的，与直播源订阅同一口径；公网地址照旧过 SSRF 门禁。
 */
export async function importEpgFromUrl(url: string, allowPrivate?: boolean): Promise<EpgImportResult> {
  const priv = allowPrivate ?? isPrivateFeedUrl(url);
  const result = await bridge.sendCommand<EpgImportResult>('epg_fetch', { url, allowPrivate: priv });
  await loadEpgDay();
  return result;
}

/**
 * 从 Relay 中枢导入节目单（R69）。
 *
 * 两件中枢侧的口径决定了这个入口必须专门写，不能拿通用地址导入凑：
 * 1. `/sub/epg.xml?bind=1` 的 `<channel id>` 是出口稳定键 `rh:…`，与 m3u 的 `tvg-id` 同键
 *    → 导入后能按 tvg-id 直查命中，不必掉进名称模糊匹配；
 * 2. 中枢默认窗口只有 `[now-1h, now+24h]`——对播放器订阅是合理默认，对「把节目单导进库」
 *    就是「导入成功但只看得见今天」。所以这里显式要一个宽窗口（默认前天到后七天）。
 *
 * 地址是用户自己填的本机/局域网中枢，故 `allowPrivate` 恒为 true。
 */
export async function importRelayEpgFromUrl(
  base: string,
  key: string,
  opts: { sinceMs?: number; untilMs?: number } = {},
): Promise<EpgImportResult> {
  const now = Date.now();
  const since = Math.floor((opts.sinceMs ?? now - 2 * 86_400_000) / 1000);
  const until = Math.floor((opts.untilMs ?? now + 7 * 86_400_000) / 1000);
  const root = base.trim().replace(/\/+$/, '');
  const url = `${root}/sub/epg.xml?bind=1&key=${encodeURIComponent(key)}&since=${since}&until=${until}`;
  return importEpgFromUrl(url, true);
}

/**
 * 清空整份节目单（epg_clear：删库表 + 清内存投影）。这里直接把两个 store
 * 置空而不重新查询——清空后本来就该是空态，再走一次 epg_channels / epg_query
 * 只会徒增一次 IPC。
 */
export async function clearEpg(): Promise<number> {
  const r = await bridge.sendCommand<{ deleted: number }>('epg_clear', {});
  epgChannels.set([]);
  epgProgrammes.set([]);
  epgHighlights.set({});
  epgError.set('');
  epgLoading.set(false);
  return r.deleted ?? 0;
}

/** 节目块坐标：按秒换算 x，绝对定位。 */
export function programmeGeometry(
  p: EpgProgramme,
  dayStart: number,
  hourWidth: number,
): { x: number; width: number } {
  const x = ((p.start_ms - dayStart) / 3_600_000) * hourWidth;
  const width = ((p.stop_ms - p.start_ms) / 3_600_000) * hourWidth;
  return { x, width: Math.max(2, width) };
}
