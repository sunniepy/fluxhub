/**
 * EPG 频道 ↔ 播放列表条目的关联（R71）。
 *
 * 抽成独立纯函数模块，**不碰 store、不碰宿主**，目的很实际：`scripts/stores-probe.mjs`
 * 能用 esbuild 把它打进 node 直接跑断言。匹配顺序写反、`===` 写成 `!==` 这类错误，
 * 靠「读源码字符串」的断言是看不出来的。
 */
import type { PlaylistItem } from './playlistModel';

/** 频道名归一化：去空白（含全角空格）/ 去括号注记 / 转小写。 */
export function normChannelName(s: string): string {
  return s.replace(/[\s\u3000]+/g, '').replace(/[（(].*?[)）]/g, '').toLowerCase();
}

/**
 * 按身份键匹配。
 *
 * EPG 的 `channel id` 与播放列表条目的 `id`（即 M3U 的 `tvg-id`）是同一把键——
 * 这是 R65/R67 在两端把 `tvg-id` 统一成 `rh:{归一标题}|{归一分组}` 之后才成立的能力。
 *
 * 名字匹配有两个早就存在的坑：`/sub/epg.xml?bind=1` 的 `<display-name>` 可能是 EPG 侧
 * 声明覆盖后的名字（中枢 v1.75 口径：同一 id 两边都有时展示名取 EPG 的），与播放列表
 * 里的名字天生不必相同；名字里带括号注记、全角空格、繁简差异时，归一化也救不回来。
 * id 相等则是确定的，一个字都不用对。
 */
export function matchPlaylistById(id: string, items: PlaylistItem[]): PlaylistItem | null {
  const key = id.trim();
  if (!key) return null;
  return items.find((it) => it.id === key) ?? null;
}

/**
 * 按名字匹配（兜底）。
 *
 * 必须保留：第三方 EPG（51zmt 这类）的 channel id 是 `cctv1`，而播放列表若没有 tvg-id，
 * 客户端会回落成 `m3u-{hash}`，两边只有名字能对上。去掉兜底等于为了 Relay 牺牲所有非 Relay 场景。
 */
export function matchPlaylistByName(name: string, items: PlaylistItem[]): PlaylistItem | null {
  const key = normChannelName(name);
  if (!key) return null;
  const exact = items.find((it) => normChannelName(it.title) === key);
  if (exact) return exact;
  return (
    items.find((it) => {
      const k = normChannelName(it.title);
      return k !== '' && (key.includes(k) || k.includes(key));
    }) ?? null
  );
}

/** EPG 频道 → 播放列表条目：**身份键优先，名字兜底**。 */
export function matchPlaylistForChannel(
  channel: { id: string; name: string },
  items: PlaylistItem[],
): PlaylistItem | null {
  return matchPlaylistById(channel.id, items) ?? matchPlaylistByName(channel.name, items);
}

/**
 * 节目时段 → 「为什么不能起播」的理由（R75）；在播返回空串。
 *
 * 抽成纯函数的理由与上面那条一样：三种时段分支（未开始 / 在播 / 已过播）的文案最容易写反，
 * 而写反在界面上只显得「话怪」，不逐档点一遍根本发现不了。
 *
 * 边界取左闭右开（`now >= start && now < stop`），与 `EpgGrid.isCurrent` 一致——
 * 一个节目结束的同一毫秒下一个节目就已经在播，不能两档同时"正在播"。
 */
export function epgAirtimeHint(p: { start_ms: number; stop_ms: number }, now: number): string {
  if (now < p.start_ms) return '还没开始：EPG 只能起播正在播的节目';
  if (now >= p.stop_ms) return '已过播：EPG 只解析时间与标题，没有回看地址';
  return '';
}
