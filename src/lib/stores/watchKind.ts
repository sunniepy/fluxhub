/**
 * 播放列表条目的「点播判型」（vod 设计 §3.4 X1′）—— 纯函数，无副作用、不碰宿主。
 *
 * 单独成文件的原因和 `epgMatch.ts` 一样：`watchStore.ts` 在模块级 `createBridge()`，
 * 需要 `window`，在 node 里跑不起来；判型逻辑却是最该被真跑断言盯住的那一段。
 * 抽出来以后 `scripts/stores-probe.mjs` 能直接调它，而不是只比对源码字符串。
 *
 * 判定顺序（v2.19 起）：
 * 1. 上游明确说点播（`itemKind === 'vod'`，来自中枢出口的 `fluxhub-kind` / catalog 的 `hint_kind`）
 *    → 点播。这一层是**唯一**能认出 HLS 点播的地方：它的地址就是 `.m3u8`，扩展名永远判不出来。
 * 2. 否则退回扩展名：常见视频扩展名 → 点播。
 * 3. 都不成立 → `'unknown'`，由调用方决定（不猜）。
 *
 * 反向不成立：`itemKind === 'live'` 不会把 `.mp4` 说成直播，也不会把判不出来的变成直播——
 * 见 `kindDeclaresVod` 的注释（误判方向不对称）。
 */
import { kindDeclaresVod } from './liveRecovery';

const VIDEO_URL_RE = /\.(mp4|mkv|avi|mov|flv|wmv|webm|ts)(?:$|[?#])/i;

export type WatchDeclareKind = 'vod' | 'unknown';

export function watchKindForUrl(url: string, itemKind?: string | null): WatchDeclareKind {
  if (kindDeclaresVod(itemKind)) return 'vod';
  return VIDEO_URL_RE.test(String(url ?? '').trim()) ? 'vod' : 'unknown';
}
