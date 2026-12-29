import { item, items, groups, names } from '../fixtures.mjs';

/** 纯模型部分：分词 / 筛选 / 分组命中 / 排序 / 组合视图。 */
export default ({ M, check, section }) => {
  /* splitTerms：空白分词 / 小写 / 空串 */
  section('splitTerms');
  check('空串', M.splitTerms('   '), []);
  check('多个空格拆开', M.splitTerms('  CCTV   财经 '), ['cctv', '财经']);
  check('大小写归一', M.splitTerms('Hunan'), ['hunan']);

  /* filterItems：分组 / 多词 AND / 无词 */
  section('filterItems');
  check('无分组无词全留', names(M.filterItems(items, null, [])), [0, 1, 2, 3]);
  check('只按分组', names(M.filterItems(items, '央视', [])), [0, 1]);
  check('多词取 AND：cctv + 财经', names(M.filterItems(items, null, ['cctv', '财经'])), [1]);
  check('搜索覆盖标题/分组/地址', names(M.filterItems(items, null, ['卫视'])), [2, 3]);
  check('分组 + 搜索叠加', names(M.filterItems(items, '卫视', ['cctv'])), [3]);
  check('无命中为空', names(M.filterItems(items, null, ['不存在'])), []);

  /* groupHits：无词沿用后端顺序，有词按命中数降序且 0 保留位置 */
  section('groupHits');
  const g0 = M.groupHits(items, groups, []);
  check('无词沿用顺序', g0.map((g) => g.name), ['央视', '卫视']);
  check('无词 hits = count', g0.map((g) => g.hits), [2, 2]);
  check('无词 zero 全 false', g0.map((g) => g.zero), [false, false]);

  const g1 = M.groupHits(items, groups, ['cctv']);
  check('有词按命中数降序', g1.map((g) => g.name), ['央视', '卫视']);
  check('命中数：央视 2 / 卫视 1', g1.map((g) => g.hits), [2, 1]);
  check('count 仍是组总数', g1.map((g) => g.count), [2, 2]);
  check('无零命中', g1.map((g) => g.zero), [false, false]);

  const g2 = M.groupHits(items, groups, ['hunan']);
  check('0 命中组保留位置', g2.map((g) => g.name), ['卫视', '央视']);
  check('命中数排序：卫视 1 / 央视 0', g2.map((g) => g.hits), [1, 0]);
  check('0 命中组 zero=true', g2.map((g) => g.zero), [false, true]);

  const extra = M.groupHits(
    [...items, item(4, '未知台', '纪录片', 'http://example.com/doc.m3u8')],
    groups,
    [],
  );
  check('后端遗漏的分组补末尾', extra.map((g) => g.name), ['央视', '卫视', '纪录片']);
  check('补出的分组计数正确', extra[2].hits, 1);

  /* sortItems：三种排序 + 稳定性 */
  section('sortItems');
  const shuffled = [items[2], items[3], items[0], items[1]];
  check('original 按 index', names(M.sortItems(shuffled, 'original')), [0, 1, 2, 3]);
  const byGroup = M.sortItems(shuffled, 'group', ['央视', '卫视']);
  check('group 按后端组顺序并在组内保 index', names(byGroup), [0, 1, 2, 3]);
  const byGroupRev = M.sortItems(shuffled, 'group', ['卫视', '央视']);
  check('group 换组序结果跟随', names(byGroupRev), [2, 3, 0, 1]);
  const unknownGroup = M.sortItems([...shuffled, item(4, 'X', '无组', 'http://example.com/x')], 'group', ['央视', '卫视']);
  check('未列出的组排最后', names(unknownGroup).at(-1), 4);
  const byName = M.sortItems(shuffled, 'name');
  check('name 不丢条目', byName.length, 4);
  check(
    'name 同名按 index 稳定',
    names(byName.filter((i) => i.title === 'CCTV-1 综合')),
    [0, 3],
  );
  check('name 确实重排', names(byName), names(M.sortItems([...shuffled].reverse(), 'name')));
  check('不修改入参数组', names(shuffled), [2, 3, 0, 1]);

  /* buildPlaylistView：组合结果 */
  section('buildPlaylistView');
  const v0 = M.buildPlaylistView(items, groups, null, '', 'original');
  check('全部：4 条', names(v0.visible), [0, 1, 2, 3]);
  check('全部 allHits=4', v0.allHits, 4);
  check('全部给出 2 组', v0.groups.length, 2);

  const v1 = M.buildPlaylistView(items, groups, '央视', 'cctv', 'name');
  check('组内搜索', names(v1.visible), [0, 1]);
  check('allHits 是跨组命中数（含卫视同名条）', v1.allHits, 3);

  const v2 = M.buildPlaylistView(items, groups, '卫视', 'cctv-1', 'original');
  check('组内搜索只留本组命中', names(v2.visible), [3]);

  const v3 = M.buildPlaylistView(items, groups, null, '不存在', 'original');
  check('无命中 visible 为空', v3.visible.length, 0);
  check('无命中 allHits=0', v3.allHits, 0);
  check('无命中组计数清零', v3.groups.map((g) => g.hits), [0, 0]);

  // 单遍聚合重构等价性：后端遗漏的分组在有/无搜索词时都要补在末尾；
  // 有搜索词且该组 0 命中时保留并标 zero，无搜索词时沿用后端顺序不重排。
  const itemsExtra = [...items, item(4, '纪录片 一', '纪录片', 'http://example.com/doc.m3u8')];
  const v4 = M.buildPlaylistView(itemsExtra, groups, null, 'cctv', 'original');
  check('缺组在搜索下补末尾', v4.groups.map((g) => g.name), ['央视', '卫视', '纪录片']);
  check('缺组 0 命中标 zero', v4.groups.map((g) => g.zero), [false, false, true]);
  check('缺组 0 命中 hits=0', v4.groups[2].hits, 0);
  const v5 = M.buildPlaylistView(itemsExtra, groups, '纪录片', '', 'original');
  check('无词时按所选缺组过滤', names(v5.visible), [4]);
  check('无词时缺组计数正确', v5.groups.map((g) => g.hits), [2, 2, 1]);
  check('无词时缺组 zero=false', v5.groups.map((g) => g.zero), [false, false, false]);
  const v6 = M.buildPlaylistView([...itemsExtra].reverse(), groups, null, '', 'original');
  check('original 排序不依赖入参顺序', names(v6.visible), [0, 1, 2, 3, 4]);
  check('sortItems 不改入参数组', names([...itemsExtra].reverse()), [4, 3, 2, 1, 0]);
  check('buildPlaylistView 不改入参数组', names(itemsExtra), [0, 1, 2, 3, 4]);

  // 收藏筛选：与分组/搜索/分组计数同一口径；没有收藏的分组必须归零而不是回落到全量 count。
  const favSet = new Set(['http://example.com/cctv1.m3u8', 'http://example.com/hunan.m3u8']);
  const v7 = M.buildPlaylistView(items, groups, null, '', 'original', favSet);
  check('收藏筛选只留收藏条目', names(v7.visible), [0, 2]);
  check('收藏筛选 allHits', v7.allHits, 2);
  check('收藏筛选组计数', v7.groups.map((g) => g.hits), [1, 1]);
  const v8 = M.buildPlaylistView(items, groups, null, 'cctv', 'original', favSet);
  check('收藏 + 搜索叠加', names(v8.visible), [0]);
  check('收藏 + 搜索 allHits', v8.allHits, 1);
  const noneFav = M.buildPlaylistView(items, groups, null, '', 'original', new Set(['http://none']));
  check('无收藏组计数归零', noneFav.groups.map((g) => g.hits), [0, 0]);
  check('无收藏组 zero=true', noneFav.groups.map((g) => g.zero), [true, true]);
};
