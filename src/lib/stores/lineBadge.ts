/**
 * 「备线 N/M」徽标的取值规则（R83）：纯函数，供调台横幅与探针共用。
 *
 * 为什么单独抽出来：这条规则有三个容易写错又难在界面上看出来分支——
 * 首发成功不该显示、只有一条线路时不该显示、`tried > total` 这种脏数据不该显示成
 * 「备线 4/3」。写在模板里只能靠肉眼，抽出来就能在 node 里真跑。
 *
 * 语义边界：这里只管「怎么显示」，不管「怎么重试」——重试顺序在 `channelFold.fallbackLines`，
 * 重试动作在 `channelSwitch.playWithFallback`，两者都不认识这个模块。
 */
export interface LineBadge {
  /** 实际成功的是第几条（1 起）。 */
  tried: number;
  /** 该频道一共几条线路。 */
  total: number;
}

/**
 * `tried > 1` 且 `total > 1` 且 `tried <= total` 才给出徽标，其余一律 `null`。
 *
 * - `tried === 1`：第一条就成功了，没什么可说的，不显示（否则每台都挂个「备线 1/3」）；
 * - `total <= 1`：这台只有一条线，「备线 2/1」是自相矛盾的；
 * - `tried > total`：数据本身矛盾（队列换了、上下文残留），宁可不说也不要给出错的数字。
 */
export function lineBadge(tried?: number, total?: number): LineBadge | null {
  if (tried === undefined || total === undefined) return null;
  if (!Number.isFinite(tried) || !Number.isFinite(total)) return null;
  if (tried <= 1 || total <= 1 || tried > total) return null;
  return { tried, total };
}
