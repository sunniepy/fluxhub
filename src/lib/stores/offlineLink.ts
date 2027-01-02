/**
 * 「中枢下线的线路，正好在你的收藏 / 最近播放里」的判定与文案（R89）。
 *
 * 为什么单独抽成纯函数：这条链路跨三处数据（刷新报告里的下线地址、收藏、最近播放），
 * 而三处都由用户自己维护、各自都能为空。写进模板就只能在真机上靠"点开看看"验证，
 * 抽出来就能在 node 里把四种边界（无下线 / 无收藏 / 全命中 / 部分命中）一次跑完。
 *
 * 语义边界（三条，都很容易写错）：
 *
 * 1. **只提示，不清理。** 源抖动一样会造成下线，自动删除收藏等于替用户做一个不可逆的决定。
 *    这里只回答"命中了哪些"，删除动作由用户点按钮触发。
 * 2. **按地址比对，不按标题也不按 id。** 收藏只存了 `url`（`favoritesStore.ts`），
 *    而中枢给的是线路地址；强行按标题猜会把同名的两台台标混成一台。
 * 3. **地址统一去空格再比。** 收藏是用户手输/导入来的，前后空格真实存在；
 *    严格 `===` 会漏掉"同一地址、多个空格"的命中，而这一点在界面上看不出来。
 */

export interface OfflineRef {
  url: string;
  title: string;
}

export interface OfflineHit {
  /** 收藏里指向已下线地址的条目。 */
  favorites: OfflineRef[];
  /** 最近播放里指向已下线地址的条目。 */
  recent: OfflineRef[];
  /** 下线地址里既不在收藏也不在最近的条数（用户看不到，但报告里要说清总量）。 */
  orphans: number;
}

function norm(u: unknown): string {
  return String(u ?? '').trim();
}

/**
 * 比对下线地址与收藏 / 最近播放。
 *
 * `removed` 允许为空（这次没下线，或本次是整包替换）；两份清单也允许为空。
 * 同一地址在同一个清单里重复出现时只报一次——收藏本身按 url 去重，但最近播放可能
 * 因为同名不同源留下两条，重复报会让用户以为有两条要清理。
 */
export function hitsOffline(
  favorites: readonly OfflineRef[] | null | undefined,
  recent: readonly OfflineRef[] | null | undefined,
  removed: readonly string[] | null | undefined,
): OfflineHit {
  const gone = new Set<string>();
  for (const u of removed ?? []) {
    const k = norm(u);
    if (k) gone.add(k);
  }
  if (gone.size === 0) return { favorites: [], recent: [], orphans: 0 };

  const pick = (list: readonly OfflineRef[] | null | undefined): OfflineRef[] => {
    const out: OfflineRef[] = [];
    const seen = new Set<string>();
    for (const it of list ?? []) {
      const k = norm(it?.url);
      if (!k || !gone.has(k) || seen.has(k)) continue;
      seen.add(k);
      out.push({ url: k, title: norm(it?.title) || k });
    }
    return out;
  };

  const favorites_ = pick(favorites);
  const recent_ = pick(recent);
  const matched = new Set<string>([...favorites_, ...recent_].map((x) => norm(x.url)));
  return {
    favorites: favorites_,
    recent: recent_,
    orphans: [...gone].filter((u) => !matched.has(u)).length,
  };
}

/** 命中的总条数（收藏与最近各算一条；同一地址两边都有就计两次，因为要清两处）。 */
export function offlineHitCount(hit: OfflineHit): number {
  return hit.favorites.length + hit.recent.length;
}

/**
 * 一句话说清这次下线对"你"意味着什么；什么都没命中时返回空串（界面不显示这一行）。
 *
 * 刻意分成两档：
 * - 命中了收藏 → 给出条数并提示「不会自动删除」，因为紧接着会出现清理按钮；
 * - 只命中最近播放 → 不说清理（最近播放没有清理入口），只说"点开会播不出来"。
 *
 * `total` 是报告里的下线总数（含被截断的部分），用来说明"不是只下线了你收藏的这两个"。
 * 传 0 或缺省时按命中数算，避免在没有 `catalogRemoved` 的老数据上写出"下线 0 条"。
 */
export function offlineNotice(hit: OfflineHit, total?: number, more?: number): string {
  const fav = hit.favorites.length;
  const rec = hit.recent.length;
  if (fav === 0 && rec === 0) return '';
  const sum = Math.max(total ?? 0, fav + rec + hit.orphans);
  const tail = more && more > 0 ? `（另有 ${more} 条下线地址未列出）` : '';
  const parts: string[] = [];
  if (fav > 0) parts.push(`收藏 ${fav} 个`);
  if (rec > 0) parts.push(`最近播放 ${rec} 个`);
  return `本次下线 ${sum} 条线路，其中${parts.join('、')}已不在清单里${tail}。不会自动删除，需要清理请见下。`;
}
