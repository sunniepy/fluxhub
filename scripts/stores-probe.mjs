#!/usr/bin/env node
/**
 * 收藏导入/设置备份/播放列表重载的纯逻辑 node 侧单测。
 *
 * 这三块规则（去重合并、上限溢出、坏数据隔离、重载保留选中与分组）全是纯计算，
 * 组件里只能靠人工点击回归；这里用离线 esbuild 打包后在 node 里直接断言边界场景。
 *
 * 用法：`npm run probe:stores`（失败退出码非 0，可直接进 CI）
 */
import { bundleTsModule } from './probe/bundle.mjs';

const mem = new Map();
globalThis.localStorage = {
  getItem: (k) => (mem.has(k) ? mem.get(k) : null),
  setItem: (k, v) => mem.set(k, String(v)),
  removeItem: (k) => mem.delete(k),
  clear: () => mem.clear(),
};

const { load, cleanup } = bundleTsModule(
  'fluxhub-stores-',
  (src) => [
    `export * from '${src}/lib/stores/favoritesStore';`,
    `export * from '${src}/lib/stores/settingsBackup';`,
    `export * from '${src}/lib/stores/playlistReload';`,
    `export * from '${src}/lib/stores/marketSession';`,
    `export * from '${src}/lib/stores/sourceModel';`,
    `export * from '${src}/lib/stores/globalSearchModel';`,
    `export * from '${src}/lib/stores/playlistModel';`,
    `export * from '${src}/lib/stores/playlistLibrary';`,
    `export * from '${src}/lib/stores/liveRecovery';`,
    `export * from '${src}/lib/playerArea';`,
    `export * from '${src}/lib/a11y/spatialFocus';`,
    // R71：EPG ↔ 播放列表的匹配是纯函数，能在这里真跑而不是只读源码字符串。
    `export * from '${src}/lib/stores/epgMatch';`,
    // R73：观看记录判型（含上游类型优先）是纯函数，必须真跑。`watchStore` 本身在模块级
    // `createBridge()` 要 `window`，node 里加载不了，所以判型抽到了 `watchKind.ts`。
    `export * from '${src}/lib/stores/watchKind';`,
    // R80：频道折叠（把同 id 的多条线路折成一个台）是纯函数，真跑「并成一台 / 空 id 不并 /
    // 号连续 / 主线路取 index 最小」这几条规则。`channelSwitch` 本身要 bridge，node 里加载不了。
    `export * from '${src}/lib/stores/channelFold';`,
    // R83：「备线 N/M」徽标的取值规则（首发成功 / 只有一条线 / 脏数据都不显示）。
    `export * from '${src}/lib/stores/lineBadge';`,
    // R87：中枢目录变更明细的人话化（身份键解标题、字段名翻译、空 fields 的两种含义、
    // 截断后「另有 N 条」要把中枢侧超限的也算进去）。
    `export * from '${src}/lib/stores/catalogChange';`,
    // R89：中枢下线的线路若正好在收藏 / 最近播放里，要说出来（不自动删）。
    `export * from '${src}/lib/stores/offlineLink';`,
  ].join('\n'),
);

let M;
let failed = 0;
let checks = 0;
function check(name, actual, expected) {
  checks++;
  const ok = JSON.stringify(actual) === JSON.stringify(expected);
  if (!ok) failed++;
  console.log(`${ok ? 'PASS' : 'FAIL'} ${name}: ${JSON.stringify(actual)}${ok ? '' : ` ≠ ${JSON.stringify(expected)}`}`);
}
function section(title) {
  console.log(`--- ${title}`);
}
function throws(fn, re) {
  try {
    fn();
    return false;
  } catch (e) {
    return re ? re.test(String(e?.message ?? e)) : true;
  }
}

let boom = null;
try {
  M = load();
  let latestFavorites = [];
  M.favorites.subscribe((v) => {
    latestFavorites = v;
  });
  const getFavorites = () => latestFavorites;

  section('收藏导入：旧版裸数组、重复、无效条目');
  M.clearFavorites();
  const r1 = M.importFavorites([
    { url: ' http://a ', title: ' A ', addedAt: 100 },
    { url: 'http://a', title: 'dup' },
    { url: '', title: 'empty' },
    null,
    { url: 'http://b', title: '   ', addedAt: 'bad' },
    { url: 'http://' + 'x'.repeat(4100), title: 'too-long' },
  ]);
  check('裸数组导入统计', [r1.added, r1.duplicate, r1.invalid, r1.overflow, r1.total], [2, 1, 3, 0, 2]);
  const favs1 = getFavorites();
  check('URL 去空白、标题空白回退 URL', favs1.map((f) => [f.url, f.title]), [
    ['http://a', 'A'],
    ['http://b', 'http://b'],
  ]);
  check('非法 addedAt 回退为当前时间', favs1[1].addedAt > 0, true);
  check('落盘到 localStorage', JSON.parse(mem.get('fluxhub.player.favorites')).length, 2);

  section('收藏导入：带壳备份去重合并，不清空现有收藏');
  const r2 = M.importFavorites({
    app: 'FluxHub',
    kind: 'player-favorites',
    version: 1,
    favorites: [
      { url: 'http://a', title: 'A again' },
      { url: 'http://c', title: 'C', addedAt: 500 },
    ],
  });
  check('合并统计', [r2.added, r2.duplicate, r2.invalid, r2.overflow, r2.total], [1, 1, 0, 0, 3]);
  check('现有收藏保留且新条目追加', getFavorites().map((f) => f.url), ['http://a', 'http://b', 'http://c']);

  section('收藏导入：300 条上限与溢出');
  M.clearFavorites();
  const many = Array.from({ length: 305 }, (_, i) => ({ url: `http://u/${i}`, title: `T${i}` }));
  const r3 = M.importFavorites(many);
  check('超上限计数', [r3.added, r3.duplicate, r3.invalid, r3.overflow, r3.total], [300, 0, 0, 5, 300]);
  const r4 = M.importFavorites([{ url: 'http://u/0', title: 'dup' }, { url: 'http://new', title: 'N' }]);
  check('已满时重复计入 duplicate、新条目计入 overflow', [r4.added, r4.duplicate, r4.overflow, r4.total], [0, 1, 1, 300]);

  section('收藏导入：坏结构整份拒绝（不修改现有收藏）');
  check('缺 favorites 数组抛错', throws(() => M.importFavorites({ foo: 1 }), /favorites/), true);
  check('null 抛错', throws(() => M.importFavorites(null), /favorites/), true);
  check('字符串抛错', throws(() => M.importFavorites('oops'), /favorites/), true);
  check('坏结构后收藏仍为 300 条', getFavorites().length, 300);

  section('收藏导出：文件可识别且可回导');
  const exported = JSON.parse(M.exportFavoritesJson());
  check('导入结果提示（含明细）', M.favoritesImportNote({ added: 2, duplicate: 1, invalid: 2, overflow: 1, total: 5 }), '已导入 2 条收藏（跳过重复 1 / 跳过无效 2 / 超出上限 1），共 5 条');
  check('导入结果提示（未新增）', M.favoritesImportNote({ added: 0, duplicate: 3, invalid: 0, overflow: 0, total: 4 }), '未新增收藏（跳过重复 3）');
  check('导出文件名元信息', [exported.app, exported.kind, exported.version, exported.favorites.length], [
    'FluxHub',
    'player-favorites',
    1,
    300,
  ]);
  M.clearFavorites();
  const r5 = M.importFavorites(exported);
  check('导出文件回导', [r5.added, r5.total], [300, 300]);

  section('设置备份：构建剥掉本机最近导入，附带收藏');
  const rawSettings = {
    appearance: { theme: 'B' },
    playback: { mode: 'embedded', relay: true },
    playlist: { recents: ['C:\\Users\\me\\private.m3u'], favOnly: true },
    voice: { announcements: { enabled: true } },
  };
  const backup = M.buildSettingsBackup(
    rawSettings,
    [{ url: 'http://a', title: 'A', addedAt: 1 }, { url: 'http://b', title: 'B', addedAt: 2 }],
    '9.9.9',
    '2026-12-29T00:00:00.000Z',
  );
  check('备份标识', [backup.app, backup.kind, backup.version, backup.exportedAt], [
    'FluxHub',
    'settings',
    '9.9.9',
    '2026-12-29T00:00:00.000Z',
  ]);
  check('导出清空最近导入', backup.settings.playlist, { recents: [], favOnly: true });
  check('不修改原设置对象', rawSettings.playlist.recents.length, 1);
  check('附带收藏数组', backup.favorites.map((f) => f.url), ['http://a', 'http://b']);

  section('设置备份：解析校验与旧格式兼容');
  const p1 = M.parseSettingsBackup(JSON.parse(JSON.stringify(backup)));
  check('解析出设置组', p1.groups, ['appearance', 'playback', 'playlist', 'voice']);
  check('解析出收藏', p1.favorites?.length, 2);
  check('收藏格式合法标记', p1.favoritesInvalid, false);
  check('载荷保留设置且无 recents', [p1.payload.appearance.theme, p1.payload.playlist.favOnly, 'recents' in p1.payload.playlist], [
    'B',
    true,
    false,
  ]);
  const bare = M.parseSettingsBackup({ appearance: { theme: 'A' }, playback: {} });
  check('旧版裸设置对象兼容', [bare.groups, bare.favorites, bare.favoritesInvalid], [['appearance', 'playback'], null, false]);
  const badFav = M.parseSettingsBackup({
    settings: { appearance: { theme: 'C' }, playback: {} },
    favorites: 'not-an-array',
  });
  check('收藏字段坏掉只标记跳过，设置仍可导入', [badFav.favorites, badFav.favoritesInvalid, badFav.payload.appearance.theme], [
    null,
    true,
    'C',
  ]);
  check('坏设置文件拒绝', throws(() => M.parseSettingsBackup({ settings: { foo: 1 } }), /appearance/), true);
  check('数组/空值拒绝', [throws(() => M.parseSettingsBackup([])), throws(() => M.parseSettingsBackup(null))], [true, true]);

  section('设置备份 + 收藏合并：坏数据不覆盖现有收藏');
  M.clearFavorites();
  M.importFavorites([{ url: 'http://a', title: 'A' }]);
  const p2 = M.parseSettingsBackup({
    settings: { appearance: { theme: 'B' }, playback: {} },
    favorites: [{ url: 'http://a' }, { url: 'http://b', title: 'B' }, null, { url: '' }],
  });
  const merged = M.importFavorites(p2.favorites);
  check('合并统计', [merged.added, merged.duplicate, merged.invalid, merged.total], [1, 1, 2, 2]);
  check('现有收藏未被清空', getFavorites().map((f) => f.url), ['http://a', 'http://b']);

  section('设置备份：文件体积边界');
  check('大小上限 2MB', M.SETTINGS_BACKUP_MAX_BYTES, 2 * 1024 * 1024);
  check('空文件与临界值放行', [M.settingsBackupSizeError(0), M.settingsBackupSizeError(M.SETTINGS_BACKUP_MAX_BYTES)], [null, null]);
  check('超限拒绝并给出明确文案', M.settingsBackupSizeError(M.SETTINGS_BACKUP_MAX_BYTES + 1), '文件过大（设置备份应小于 2MB）');

  section('播放列表重载：URL 差异与状态保留');
  const item = (index, url, group) => ({ index, id: String(index), title: `T${index}`, url, group, logo: null });
  const prevItems = [item(0, 'http://a', '央视'), item(1, 'http://b', '央视'), item(2, 'http://c', '卫视')];
  const nextItems = [item(0, 'http://b', '央视'), item(1, 'http://c', '卫视'), item(2, 'http://d', '卫视')];
  check('URL 级新增/移除', M.diffPlaylistUrls(prevItems, nextItems), { added: 1, removed: 1 });
  check('内容相同无差异', M.diffPlaylistUrls(prevItems, prevItems), { added: 0, removed: 0 });

  const plan1 = M.planPlaylistReload(
    { items: prevItems, group: '央视', selectedUrl: 'http://c', deselected: false },
    { items: nextItems, groups: [{ name: '央视', count: 1 }, { name: '卫视', count: 2 }], count: 3 },
  );
  check('保留仍存在的分组', plan1.group, '央视');
  check('按 URL 找回选中（序号随新列表变化）', plan1.selectedIndex, 1);
  check('差异提示', plan1.notice, '已重新加载：3 条（新增 +1 / 移除 -1）');

  const plan2 = M.planPlaylistReload(
    { items: prevItems, group: '已删除分组', selectedUrl: 'http://gone', deselected: false },
    { items: nextItems, groups: [{ name: '卫视', count: 3 }], count: 3 },
  );
  check('分组消失回全部', plan2.group, null);
  check('选中 URL 消失回第一条', plan2.selectedIndex, 0);

  const plan3 = M.planPlaylistReload(
    { items: prevItems, group: null, selectedUrl: 'http://gone', deselected: true },
    { items: nextItems, groups: [{ name: '卫视', count: 3 }], count: 3 },
  );
  check('主动取消选中时不落回第一条', plan3.selectedIndex, null);
  check('无变化提示', M.planPlaylistReload(
    { items: nextItems, group: null, selectedUrl: 'http://b', deselected: false },
    { items: nextItems, groups: [{ name: '卫视', count: 3 }], count: 3 },
  ).notice, '已重新加载：3 条（内容无变化）');
  check('空新列表不选中', M.planPlaylistReload(
    { items: prevItems, group: null, selectedUrl: 'http://a', deselected: false },
    { items: [], groups: [], count: 0 },
  ).selectedIndex, null);
  check('规划不修改旧列表', prevItems.length, 3);

  section('插件市场会话：浏览条件归一化、写入与重置');
  const defaultQuery = { category: null, text: '', sort: 'rating', filter: 'all' };
  check('默认条件', M.defaultMarketQuery(), defaultQuery);
  check('坏结构回默认', [
    M.normalizeMarketQuery(null),
    M.normalizeMarketQuery('oops'),
    M.normalizeMarketQuery([1, 2]),
  ], [defaultQuery, defaultQuery, defaultQuery]);
  check('未知排序/筛选回默认、空白分类回 null', M.normalizeMarketQuery({
    category: '   ', text: '字幕', sort: 'hot', filter: 'weird',
  }), { category: null, text: '字幕', sort: 'rating', filter: 'all' });
  check('合法条件保留并裁分类空白', M.normalizeMarketQuery({
    category: ' source_provider ', text: 'TV', sort: 'downloads', filter: 'installed',
  }), { category: 'source_provider', text: 'TV', sort: 'downloads', filter: 'installed' });
  let latestMarketQuery = M.defaultMarketQuery();
  const unsubMarket = M.marketQuery.subscribe((v) => {
    latestMarketQuery = v;
  });
  M.rememberMarketQuery({ category: 'translate_provider', text: ' 字幕 ', sort: 'name', filter: 'updates' });
  check('remember 写入归一化结果（文本原样保留）', latestMarketQuery, {
    category: 'translate_provider', text: ' 字幕 ', sort: 'name', filter: 'updates',
  });
  M.resetMarketQuery();
  check('reset 清筛选与分类、保留排序偏好', latestMarketQuery, {
    category: null, text: '', sort: 'name', filter: 'all',
  });
  M.rememberMarketQuery({ category: 123, text: 5, sort: 'bad', filter: 'bad' });
  check('非法字段回默认值', latestMarketQuery, defaultQuery);
  unsubMarket();

  section('全局搜索模型：多词 AND、标题优先、分组与截断');
  const ge = (key, kind, title, subtitle, action = { type: 'source' }) => ({
    key, kind, title, subtitle, search: `${title} ${subtitle}`.toLowerCase(), action,
  });
  const entries = [
    ge('v:settings', 'view', '设置', '系统 · 外观 / 播放', { type: 'view', view: 'settings' }),
    ge('s:voice', 'setting', '语音播报开关', '设置 · 语音播报', { type: 'settings', groupId: 'grp-voice' }),
    ge('p:0', 'playlist', 'CCTV-1 综合', '央视 · http://a', { type: 'playlist', query: 'CCTV-1' }),
    ge('e:1', 'epg', '新闻联播', 'CCTV-1 综合 · 19:00–19:30', { type: 'epg', channelId: 'c1', startMs: 1 }),
  ];
  check('空查询返回空结果', M.searchGlobal(entries, '   '), { groups: [], total: 0, shown: 0, terms: [] });
  const gs1 = M.searchGlobal(entries, 'cctv');
  check('大小写不敏感且分类按 KIND_ORDER 排', [gs1.total, gs1.groups.map((g) => g.kind), gs1.shown], [2, ['playlist', 'epg'], 2]);
  const gs2 = M.searchGlobal(entries, 'cctv 新闻');
  check('多词 AND 过滤', [gs2.total, gs2.groups.map((g) => g.kind), gs2.groups[0]?.items[0]?.key], [1, ['epg'], 'e:1']);
  const gs3 = M.searchGlobal(entries, '设置');
  check('视图精确命中优先且设置分类仍保留', [
    gs3.groups[0].items.map((x) => x.key),
    gs3.groups[1]?.items.map((x) => x.key),
  ], [['v:settings'], ['s:voice']]);
  check('动作与 terms 保留', [gs3.groups[0].items[0].action.type, gs3.groups[1].items[0].action.groupId, gs3.terms], ['view', 'grp-voice', ['设置']]);
  const gsMany = Array.from({ length: 10 }, (_, i) => ge(`p:${i}`, 'playlist', `频道 ${i}`, '测试', { type: 'playlist', query: `频道 ${i}` }));
  const gs4 = M.searchGlobal(gsMany, '频道', 3);
  check('分类截断与总数分离', [gs4.total, gs4.shown, gs4.groups[0].items.length], [10, 3, 3]);
  const settingGroups = [...new Set(M.SETTINGS_SEARCH_INDEX.map((s) => s.groupId))];
  check('设置索引覆盖 8 个分组且条目齐全', [M.SETTINGS_SEARCH_INDEX.length >= 28, settingGroups.length], [true, 8]);
  check('索引顺序固定包含 11 个分类（我的播放列表在收藏之后）', [
    M.KIND_ORDER.length,
    M.KIND_ORDER[0],
    M.KIND_ORDER[3],
    M.KIND_ORDER[M.KIND_ORDER.length - 1],
  ], [11, 'view', 'library', 'book']);
  const gs5 = M.searchGlobal(gsMany, '频道', 3, 'playlist');
  check('指定分类展开后放宽到 100 条上限', [gs5.total, gs5.shown, gs5.groups[0].items.length], [10, 10, 10]);
  // R34：小写标题改成索引构建时预存字段；探针条目没填时必须回退现算且结果一致。
  const titled = entries.map((e) => ({ ...e, titleLower: e.title.toLowerCase() }));
  const brief = (r) => JSON.stringify(r.groups.map((g) => [g.kind, g.items.map((x) => x.key)]));
  check('预存 titleLower 与缺失回退结果一致', brief(M.searchGlobal(titled, 'cctv')), brief(M.searchGlobal(entries, 'cctv')));
  check('标题命中优先于仅副标题命中（titleLower 计分）',
    M.searchGlobal([
      { key: 'sub:1', kind: 'playlist', title: '其他', titleLower: '其他', subtitle: '副标题含 体育', search: '其他 副标题含 体育', action: { type: 'source' } },
      { key: 'title:1', kind: 'playlist', title: '体育频道', titleLower: '体育频道', subtitle: '副标题', search: '体育频道 副标题', action: { type: 'source' } },
    ], '体育').groups[0].items.map((x) => x.key),
    ['title:1', 'sub:1']);
  const recentRaw = [' 体育 ', '体育', 'CCTV', 'cctv', '', 3, null, 'a'.repeat(70), '备份', '下载', '节目', '插件', '阅读'];
  const rec = M.normalizeRecentQueries(recentRaw);
  check('最近搜索归一化：去空/去重/截断/上限 6', [rec.length, rec[0], rec[1], rec[2], new Set(rec).size], [6, '体育', 'CCTV', 'a'.repeat(60), 6]);
  check('最近搜索置顶去重', [
    M.pushRecentQuery(['cctv', '备份'], '  CCTV ').join('|'),
    M.pushRecentQuery([], '   '),
    M.pushRecentQuery(['1', '2', '3', '4', '5', '6'], '7').length,
  ], ['CCTV|备份', [], 6]);
  check('非数组最近搜索回空', M.normalizeRecentQueries('bad'), []);

  section('全局搜索：我的播放列表来源库条目');
  const libSeeds = [
    { id: 'l1', name: '央视订阅', kindLabel: '订阅地址', source: 'https://a.com/cctv.m3u', count: 12, failed: false },
    { id: 'l2', name: '本地片库', kindLabel: '本地目录', source: 'E:\\Media', count: null, failed: true },
  ];
  const libEntries = M.libraryEntries(libSeeds);
  check('来源库条目字段、副标题与动作', [
    libEntries.map((e) => [e.key, e.kind, e.title, e.subtitle, e.action.type, e.action.id, e.action.name]),
  ], [[
    ['lib:l1', 'library', '央视订阅', '我的播放列表 · 订阅地址 · 12 条 · https://a.com/cctv.m3u', 'library', 'l1', '央视订阅'],
    ['lib:l2', 'library', '本地片库', '我的播放列表 · 本地目录 · 源不可用 · E:\\Media', 'library', 'l2', '本地片库'],
  ]]);
  check('检索串含来源地址与「我的播放列表」关键词', [
    libEntries[0].search.includes('我的播放列表'),
    libEntries[0].search.includes('https://a.com/cctv.m3u'),
    libEntries[0].search.includes('订阅地址'),
  ], [true, true, true]);
  const libHit = M.searchGlobal([...entries, ...libEntries], 'cctv');
  check('来源库独立成组且排在该分类既有位置', [
    libHit.groups.map((g) => g.kind),
    libHit.groups.find((g) => g.kind === 'library')?.items[0]?.key,
  ], [['playlist', 'library', 'epg'], 'lib:l1']);

  section('收藏结果定位：按 URL 精确命中 / 回退标题筛选 / 空列表');
  const favItems = [
    { index: 0, id: 'a', title: '频道 A', url: 'http://a', group: '默认', logo: null },
    { index: 7, id: 'b', title: '频道 B', url: 'http://b', group: '默认', logo: null },
  ];
  check('按 URL 命中原 index 且不改标题查询', M.planFavoriteJump(favItems, 'http://b', '频道 B'), {
    mode: 'url', index: 7, query: '', notice: '已定位收藏：频道 B',
  });
  check('收藏改名仍按 URL 命中', M.planFavoriteJump(favItems, ' http://b ', '我的新收藏名'), {
    mode: 'url', index: 7, query: '', notice: '已定位收藏：我的新收藏名',
  });
  check('URL 不在列表时回退按标题筛选并提示', M.planFavoriteJump(favItems, 'http://missing', '收藏 X'), {
    mode: 'filter', index: null, query: '收藏 X',
    notice: '当前播放列表未包含该收藏地址，已按标题筛选：收藏 X',
  });
  check('未导入播放列表返回空计划', M.planFavoriteJump(null, 'http://a', '收藏 A'), {
    mode: 'empty', index: null, query: '', notice: '',
  });

  section('我的播放列表：来源名、坏数据归一化、去重与上限');
  check('来源路径取末段（兼容斜杠/反斜杠/尾分隔符）', [
    M.librarySourceName('D:\\Media\\Movies\\'),
    M.librarySourceName('/home/me/tv.m3u'),
    M.librarySourceName('  '),
  ], ['Movies', 'tv.m3u', '未命名播放列表']);
  check('类型标签', [M.libraryKindLabel('m3u'), M.libraryKindLabel('local')], ['M3U 文件', '本地目录']);
  const norm = M.normalizeLibrary([
    null,
    'oops',
    { kind: 'bad', source: 'x' },
    { kind: 'm3u', source: '' },
    { id: 'a', kind: 'm3u', source: ' D:\\a.m3u ', name: '  我的源  ', addedAt: 10, lastCount: 3 },
    { id: 'b', kind: 'm3u', source: 'D:\\a.m3u', name: '重复', addedAt: 99 },
    { id: 'c', kind: 'local', source: 'D:\\Media', addedAt: 20, lastOpenedAt: 50, lastCount: -1, lastError: ' 失败原因 ' },
    { id: 'd', kind: 'local', source: 'E:\\Old', addedAt: 5, lastOpenedAt: 'bad', lastCount: 'bad' },
  ]);
  check('坏项丢弃、重复来源只留首条', norm.map((e) => [e.id, e.kind, e.source]), [
    ['c', 'local', 'D:\\Media'],
    ['a', 'm3u', 'D:\\a.m3u'],
    ['d', 'local', 'E:\\Old'],
  ]);
  check('名称回退路径名、坏计数/时间归一化', [
    norm[0].lastCount,
    norm[0].lastError,
    norm[1].name,
    norm[2].name,
    norm[2].lastOpenedAt,
    norm[2].lastCount,
  ], [null, '失败原因', '我的源', 'Old', null, null]);
  const manyLib = Array.from({ length: 25 }, (_, i) => ({ id: `i${i}`, kind: 'm3u', source: `D:\\f${i}.m3u`, addedAt: i }));
  const capped = M.normalizeLibrary(manyLib);
  check('按最近打开/添加降序并截断 20', [capped.length, capped[0].id, capped[19].id, M.LIBRARY_MAX], [20, 'i24', 'i5', 20]);

  section('我的播放列表：新增/更新/重命名/失效/计数同步');
  const before = M.normalizeLibrary([{ id: 'keep', kind: 'm3u', source: 'D:\\a.m3u', name: '自定义名', addedAt: 1, lastCount: 9, lastError: '旧错' }]);
  const added = M.upsertLibraryEntry(before, { kind: 'local', source: 'D:\\Media', name: '电影', count: 12 }, { now: 100, id: 'n1' });
  check('新增条目置顶并带条数', [added.map((e) => e.id), added[0].lastCount, added[0].name, added[0].lastOpenedAt], [
    ['n1', 'keep'], 12, '电影', 100,
  ]);
  const updated = M.upsertLibraryEntry(added, { kind: 'm3u', source: 'D:\\a.m3u', count: 4 }, { now: 200 });
  check('同来源更新保留 id/自定义名、清错误并置顶', [
    updated.map((e) => e.id), updated[0].name, updated[0].lastCount, updated[0].lastError, updated[0].lastOpenedAt,
  ], [['keep', 'n1'], '自定义名', 4, null, 200]);
  check('空白来源不新增', M.upsertLibraryEntry(updated, { kind: 'm3u', source: '   ' }, { now: 300 }).length, 2);
  check('重命名裁剪空白与截断、空名不改', [
    M.renameLibraryEntry(updated, 'keep', '  新名字  ')[0].name,
    M.renameLibraryEntry(updated, 'keep', 'x'.repeat(60))[0].name.length,
    M.renameLibraryEntry(updated, 'keep', '   ')[0].name,
    M.renameLibraryEntry(updated, 'missing', 'Z').length,
  ], ['新名字', 40, '自定义名', 2]);
  check('移除只删记录', M.removeLibraryEntry(updated, 'keep').map((e) => e.id), ['n1']);
  const opened = M.markLibraryOpened(updated, 'n1', null, 400);
  check('打开记录置顶并保留旧条数（空计数不覆盖）', [opened[0].id, opened[0].lastCount, opened[0].lastOpenedAt, opened[0].lastError], ['n1', 12, 400, null]);
  const failed = M.markLibraryFailed(opened, 'n1', '  文件不存在  ');
  check('标记失效保留其他条目', [failed[0].lastError, failed[1].lastError], ['文件不存在', null]);
  const synced = M.syncLibraryCount(failed, 'local', 'D:\\Media', 7);
  check('同步条数只更新已有条目并清错误、不新增', [synced.length, synced[0].lastCount, synced[0].lastError], [2, 7, null]);
  check('同步未收录来源不新增', M.syncLibraryCount(synced, 'm3u', 'D:\\ghost.m3u', 1).length, 2);

  section('我的播放列表：store 写入落盘与编辑动作');
  M.playlistLibrary.set([]);
  let latestLibrary = [];
  const unsubLib = M.playlistLibrary.subscribe((v) => {
    latestLibrary = v;
  });
  M.savePlaylistToLibrary({ kind: 'm3u', source: 'D:\\live.m3u', count: 3 });
  check('保存后 store 与 localStorage 同步', [
    latestLibrary.length,
    latestLibrary[0].source,
    latestLibrary[0].lastCount,
    JSON.parse(mem.get(M.LIBRARY_STORAGE_KEY)).length,
  ], [1, 'D:\\live.m3u', 3, 1]);
  M.renamePlaylistInLibrary(latestLibrary[0].id, '直播源');
  check('重命名写入 store', latestLibrary[0].name, '直播源');
  M.syncPlaylistLibraryCount('m3u', 'D:\\live.m3u', 8);
  check('重新加载同步条数写入 store', latestLibrary[0].lastCount, 8);
  M.markPlaylistLibraryFailed(latestLibrary[0].id, '源不可用');
  check('失效标记写入 store', latestLibrary[0].lastError, '源不可用');
  M.markPlaylistLibraryOpened(latestLibrary[0].id, 6);
  check('打开成功清错误并刷新条数', [latestLibrary[0].lastError, latestLibrary[0].lastCount], [null, 6]);
  M.deletePlaylistFromLibrary(latestLibrary[0].id);
  check('移除记录清空落盘', [latestLibrary.length, JSON.parse(mem.get(M.LIBRARY_STORAGE_KEY)).length], [0, 0]);
  unsubLib();

  section('我的播放列表：订阅地址、敏感参数与上限淘汰反馈');
  check('URL 识别只认 http(s)', [
    M.isPlaylistUrl('https://a.com/x.m3u'),
    M.isPlaylistUrl(' http://b/x '),
    M.isPlaylistUrl('ftp://a/x.m3u'),
    M.isPlaylistUrl('D:\\a.m3u'),
  ], [true, true, false, false]);
  check('URL 默认名取路径末段并去 query/hash/编码', [
    M.librarySourceName('https://iptv.example.com/sub/china.m3u?token=abc#top'),
    M.librarySourceName('https://iptv.example.com/'),
    M.librarySourceName('https://iptv.example.com/live/%E5%A4%AE%E8%A7%86.m3u8?x=1'),
  ], ['china.m3u', 'iptv.example.com', '央视.m3u8']);
  check('敏感地址判定：查询 token/key/auth 与 userinfo', [
    M.isSensitivePlaylistUrl('https://a.com/x.m3u?token=abc'),
    M.isSensitivePlaylistUrl('https://a.com/x.m3u?user=1&key=abc'),
    M.isSensitivePlaylistUrl('https://user:pass@a.com/x.m3u'),
    M.isSensitivePlaylistUrl('https://a.com/live/china.m3u?group=1'),
    M.isSensitivePlaylistUrl('D:\\live.m3u?token=abc'),
  ], [true, true, true, false, false]);
  check('类型标签含订阅地址', [
    M.libraryKindLabel('url'),
    M.libraryKindLabel('local'),
    M.libraryKindLabel('m3u'),
  ], ['订阅地址', '本地目录', 'M3U 文件']);
  check('坏 URL 类型被丢弃/拒绝', [
    M.normalizeLibrary([{ kind: 'url', source: 'not-a-url' }, { kind: 'url', source: 'https://a.com/x.m3u' }]).length,
    M.upsertLibraryEntry([], { kind: 'url', source: 'ftp://a/x.m3u' }).length,
  ], [1, 0]);
  const fullLibrary = Array.from({ length: 20 }, (_, i) => ({
    id: `old-${i}`,
    kind: 'm3u',
    source: `D:\\old-${i}.m3u`,
    name: `旧${i}`,
    addedAt: i + 1,
    lastOpenedAt: i + 1,
    lastCount: 1,
    lastError: null,
  }));
  M.playlistLibrary.set(fullLibrary);
  let latestEvict = [];
  const unsubEvict = M.playlistLibrary.subscribe((v) => {
    latestEvict = v;
  });
  const evictResult = M.savePlaylistToLibrary({ kind: 'url', source: 'https://new.com/a.m3u', count: 2 });
  const evictResult2 = M.savePlaylistToLibrary({ kind: 'url', source: 'https://new.com/a.m3u', count: 5 });
  check('上限 20 新增淘汰最久未打开并回报', [
    evictResult.created,
    evictResult.evicted,
    evictResult2.created,
    evictResult2.evicted,
    latestEvict.length,
    latestEvict[0].source,
    latestEvict[0].lastCount,
  ], [true, '旧0', false, null, 20, 'https://new.com/a.m3u', 5]);
  check('淘汰后旧0不在库中', latestEvict.some((e) => e.id === 'old-0'), false);
  unsubEvict();

  section('我的播放列表：备份导出、合并导入与上限');
  const backupEntries = M.normalizeLibrary([
    { id: 'keep', kind: 'm3u', source: 'D:\\a.m3u', name: 'A 源', addedAt: 10, lastOpenedAt: 20, lastCount: 5, lastError: null },
  ]);
  const bk = M.buildLibraryBackup(backupEntries, '1.2.3', '2026-12-29T01:02:03.000Z');
  check('备份文件标识与条目副本', [
    bk.app,
    bk.kind,
    bk.version,
    bk.exportedAt,
    bk.entries.length,
    bk.entries[0] !== backupEntries[0],
  ], ['FluxHub', 'playlist-library', '1.2.3', '2026-12-29T01:02:03.000Z', 1, true]);
  const merged1 = M.mergeLibraryEntries(backupEntries, [
    { id: 'keep', kind: 'm3u', source: 'D:\\a.m3u', name: '重复' },
    { id: 'x', kind: 'url', source: 'https://demo.local/live.m3u', name: '订阅', addedAt: 30, lastOpenedAt: 40, lastCount: 3 },
    { id: 'x', kind: 'local', source: 'E:\\媒体', name: '目录', addedAt: 5, lastOpenedAt: null, lastCount: 1 },
    null,
    { kind: 'bad', source: 'x' },
    { kind: 'url', source: 'ftp://bad/x' },
    { kind: 'm3u', source: '   ' },
  ]);
  check('合并统计：重复/无效跳过，id 冲突自动分配', [
    merged1.added,
    merged1.duplicate,
    merged1.invalid,
    merged1.overflow,
    merged1.list.length,
  ], [2, 1, 4, 0, 3]);
  check('已有条目不被覆盖、导入条目按最近打开排序、id 唯一', [
    merged1.list.find((e) => e.source === 'D:\\a.m3u').name,
    merged1.list.map((e) => e.name),
    new Set(merged1.list.map((e) => e.id)).size,
  ], ['A 源', ['订阅', 'A 源', '目录'], 3]);
  check('合并接受裸数组与备份壳', [
    M.mergeLibraryEntries([], {
      app: 'FluxHub',
      kind: 'playlist-library',
      entries: [{ kind: 'm3u', source: 'F:\\x.m3u' }],
    }).added,
    throws(() => M.mergeLibraryEntries([], { foo: 1 }), /entries/),
  ], [1, true]);
  check('导入/恢复仍只认带壳备份（裸数组拒绝且不改现有库）', [
    throws(() => M.importPlaylistLibrary([{ kind: 'm3u', source: 'G:\\x.m3u' }]), /JSON 对象/),
    throws(() => M.restorePlaylistLibrary([{ kind: 'm3u', source: 'G:\\x.m3u' }]), /JSON 对象/),
    M.playlistLibrary && JSON.parse(mem.get(M.LIBRARY_STORAGE_KEY) ?? '[]').some((e) => e.source === 'G:\\x.m3u'),
  ], [true, true, false]);
  const nearFull = Array.from({ length: 19 }, (_, i) => ({
    id: `f${i}`,
    kind: 'm3u',
    source: `D:\\f${i}.m3u`,
    name: `F${i}`,
    addedAt: i + 1,
    lastOpenedAt: i + 1,
    lastCount: 1,
    lastError: null,
  }));
  const mergedOver = M.mergeLibraryEntries(
    nearFull,
    Array.from({ length: 3 }, (_, i) => ({ kind: 'local', source: `E:\\dir${i}`, addedAt: 100 + i })),
  );
  check('已有条目接近上限时只补空位、其余计 overflow', [
    mergedOver.added,
    mergedOver.overflow,
    mergedOver.list.length,
    mergedOver.list.some((e) => e.source === 'D:\\f0.m3u'),
  ], [1, 2, 20, true]);
  check('导入提示文案', [
    M.libraryImportNote({ added: 2, duplicate: 1, invalid: 2, overflow: 1, total: 5 }),
    M.libraryImportNote({ added: 0, duplicate: 2, invalid: 0, overflow: 0, total: 3 }),
  ], [
    '已导入 2 个播放列表来源（跳过重复 1 / 跳过无效 2 / 超出上限 1），共 5 个',
    '未新增播放列表来源（跳过重复 2）',
  ]);

  section('我的播放列表：store 合并导入落盘与设置备份元数据');
  M.playlistLibrary.set(M.normalizeLibrary([{ id: 'keep', kind: 'm3u', source: 'D:\\a.m3u', name: 'A 源', addedAt: 10 }]));
  check('坏结构导入抛错且不改现有库', throws(() => M.importPlaylistLibrary({ foo: 1 }), /entries/), true);
  let afterImport = [];
  const unsubImp = M.playlistLibrary.subscribe((v) => {
    afterImport = v;
  });
  const impRes = M.importPlaylistLibrary(M.buildLibraryBackup([
    { id: 'new1', kind: 'url', source: 'https://demo.local/live.m3u', name: '订阅', addedAt: 50, lastOpenedAt: 60, lastCount: 4, lastError: null },
    { id: 'dup', kind: 'm3u', source: 'D:\\a.m3u', name: '重复' },
  ], '1.0.0'));
  check('导入合并结果与落盘', [
    impRes.added,
    impRes.duplicate,
    impRes.invalid,
    impRes.total,
    afterImport.length,
    JSON.parse(mem.get(M.LIBRARY_STORAGE_KEY)).length,
  ], [1, 1, 0, 2, 2, 2]);
  check('设置备份附带播放列表来源元数据', (() => {
    const b = M.buildSettingsBackup(
      { appearance: { theme: 'B' }, playback: {}, playlist: { recents: ['D:\\r.m3u'] } },
      [],
      '9.9.9',
      '2026-12-29T00:00:00.000Z',
      afterImport,
    );
    const p = M.parseSettingsBackup(JSON.parse(JSON.stringify(b)));
    return [b.playlistLibrary.length, b.playlistLibrary[0].source, p.playlistLibrary?.length, p.playlistLibraryInvalid];
  })(), [2, 'https://demo.local/live.m3u', 2, false]);
  check('设置备份旧文件/坏库字段兼容', (() => {
    const old = M.parseSettingsBackup({ settings: { appearance: {}, playback: {} }, favorites: [] });
    const bad = M.parseSettingsBackup({ settings: { appearance: {}, playback: {} }, playlistLibrary: 'oops' });
    return [old.playlistLibrary, old.playlistLibraryInvalid, bad.playlistLibrary, bad.playlistLibraryInvalid];
  })(), [null, false, null, true]);
  unsubImp();

  section('我的播放列表：导出明文确认、覆盖影响与恢复提示');
  const exportList = M.normalizeLibrary([
    { id: 'a', kind: 'm3u', source: 'D:\\a.m3u', name: '本地源', addedAt: 1 },
    { id: 'b', kind: 'url', source: 'https://a.com/x.m3u?token=abc', name: '带令牌', addedAt: 2 },
    { id: 'c', kind: 'url', source: 'https://a.com/y.m3u', name: '普通订阅', addedAt: 3 },
  ]);
  check('敏感地址计数只算带 token/密钥的订阅地址', M.sensitiveLibraryCount(exportList), 1);
  check('导出提示：含明文 token 时明确告知妥善保管', M.libraryExportNote(exportList),
    '已导出我的播放列表：3 个来源（含 1 个 token/密钥地址明文，请妥善保管）→ fluxhub-playlists.json');
  check('导出提示：无敏感地址时常规口径', M.libraryExportNote(exportList.filter((e) => e.name !== '带令牌')),
    '已导出我的播放列表：2 个来源 → fluxhub-playlists.json');
  const restorePlan = M.planRestoreLibrary({
    app: 'FluxHub',
    kind: 'playlist-library',
    entries: [
      { id: 'a', kind: 'm3u', source: 'D:\\a.m3u', name: '本地源' },
      { id: 'd', kind: 'local', source: 'E:\\媒体', name: '新目录' },
    ],
  });
  const impact = M.libraryReplaceImpact(exportList, restorePlan.list);
  check('覆盖影响：保留交集、列出将被移除的来源名', [impact.kept, impact.dropped, impact.droppedNames], [1, 2, ['普通订阅', '带令牌']]);
  check('覆盖影响：完全重叠时不移除', M.libraryReplaceImpact(exportList, exportList), { kept: 3, dropped: 0, droppedNames: [] });
  check('恢复提示：含跳过计数', M.libraryRestoreNote({ imported: 2, duplicate: 1, invalid: 0, overflow: 0, list: [] }),
    '我的播放列表已按备份恢复：2 个来源（跳过重复 1），现有库已替换（源文件未删除）');
  check('恢复提示：无跳过时简洁', M.libraryRestoreNote({ imported: 1, duplicate: 0, invalid: 0, overflow: 0, list: [] }),
    '我的播放列表已按备份恢复：1 个来源，现有库已替换（源文件未删除）');
  check('恢复提示：无效/超限也计入明细', M.libraryRestoreNote({ imported: 1, duplicate: 0, invalid: 2, overflow: 1, list: [] }),
    '我的播放列表已按备份恢复：1 个来源（跳过无效 2 / 超出上限 1），现有库已替换（源文件未删除）');

  section('我的播放列表：移除后撤销恢复');
  const undoBase = M.normalizeLibrary([
    { id: 'u-a', kind: 'm3u', source: 'D:\\a.m3u', name: 'A', addedAt: 100, lastOpenedAt: 300 },
    { id: 'u-b', kind: 'local', source: 'E:\\媒体', name: 'B', addedAt: 200, lastOpenedAt: 200 },
    { id: 'u-c', kind: 'url', source: 'https://a.com/c.m3u', name: 'C', addedAt: 300, lastOpenedAt: 100 },
  ]);
  const removedB = M.removeLibraryEntry(undoBase, 'u-b');
  check('撤销恢复原条目：排序按最近打开回到原槽位', (() => {
    const restored = M.restoreLibraryEntry(removedB, undoBase.find((e) => e.id === 'u-b'));
    return [restored && restored.length, restored && restored.map((e) => e.id), restored && restored.map((e) => e.lastOpenedAt)];
  })(), [3, ['u-a', 'u-b', 'u-c'], [300, 200, 100]]);
  check('撤销拒绝重复 id / 重复来源 / 坏条目', [
    M.restoreLibraryEntry(undoBase, undoBase[0]),
    M.restoreLibraryEntry(undoBase, { ...undoBase[0], id: 'other' }),
    M.restoreLibraryEntry(undoBase, { kind: 'bad', source: 'x' }),
  ], [null, null, null]);
  check('库已满 20 时撤销拒绝', M.restoreLibraryEntry(fullLibrary, {
    id: 'undo-full', kind: 'm3u', source: 'D:\\undo-full.m3u', name: '满', addedAt: 1, lastOpenedAt: 1, lastCount: 1, lastError: null,
  }), null);
  M.playlistLibrary.set(removedB);
  let afterUndo = [];
  const unsubUndo = M.playlistLibrary.subscribe((v) => {
    afterUndo = v;
  });
  check('撤销落盘：store 与 localStorage 同步', [
    M.undoRemoveFromLibrary(undoBase[1]),
    afterUndo.map((e) => e.id),
    JSON.parse(mem.get(M.LIBRARY_STORAGE_KEY)).length,
  ], [true, ['u-a', 'u-b', 'u-c'], 3]);
  check('重复撤销返回 false 且不改库', [M.undoRemoveFromLibrary(undoBase[1]), afterUndo.length], [false, 3]);
  unsubUndo();

  section('播放语义：直播/点播唯一判定（起播声明优先）');
  check('协议/扩展名：http 无扩展名、rtmp、rtmps 按直播；点播扩展与本地路径按点播',
    [
      M.playbackKind('https://a/x'),
      M.playbackKind('rtmp://a/x'),
      M.playbackKind('rtmps://a/x'),
      M.playbackKind('https://a/movie.mp4'),
      M.playbackKind('D:\\media\\movie.mkv'),
    ],
    ['live', 'live', 'live', 'vod', 'vod']);
  check('起播方声明点播时 m3u8/rtsp 也按点播；未声明时 m3u8 仍按直播',
    [
      M.playbackKind('https://a/movie.m3u8', true),
      M.playbackKind('rtsp://a/ch', true),
      M.playbackKind('https://a/ch.m3u8', false),
    ],
    ['vod', 'vod', 'live']);
  check('R73 上游类型：明确 vod 时 HLS/无扩展名也按点播；live 不推翻地址判断',
    [
      M.playbackKind('https://a/movie.m3u8', false, 'vod'),
      M.playbackKind('https://a/stream/123', false, 'vod'),
      // 反过来不成立：上游说是直播，也不会把「扩展名判不出来」变成直播
      M.playbackKind('https://a/ch.m3u8', false, 'live'),
      M.playbackKind('https://a/x', false, 'live'),
      // 没有类型信息时与升级前完全一致
      M.playbackKind('https://a/stream/123', false, undefined),
    ],
    ['vod', 'vod', 'live', 'live', 'live']);
  check('R73 类型换算只认归一后的 vod（music/other/空都不算点播）',
    [M.kindDeclaresVod('vod'), M.kindDeclaresVod('live'), M.kindDeclaresVod('music'),
      M.kindDeclaresVod('other'), M.kindDeclaresVod(''), M.kindDeclaresVod(undefined)],
    [true, false, false, false, false, false]);
  check('R73 观看记录判型：上游 vod 优先于扩展名，无类型时退回旧口径',
    [
      M.watchKindForUrl('https://a/movie.m3u8', 'vod'),
      M.watchKindForUrl('https://a/stream/123', 'vod'),
      M.watchKindForUrl('https://a/movie.m3u8'),
      M.watchKindForUrl('https://a/movie.mp4'),
      M.watchKindForUrl('https://a/ch.m3u8', 'live'),
    ],
    ['vod', 'vod', 'unknown', 'vod', 'unknown']);

  section('视频区上报：归一化取整、变化判据与同帧合并');
  check('矩形归一化到 0.5px（吸收亚像素抖动）',
    [
      M.normalizeArea({ left: 10.24, top: 56.26, width: 800.13, height: 450.88 }),
      M.normalizeArea({ left: 10.26, top: 56.74, width: 800.26, height: 450.24 }),
    ],
    [
      { x: 10, y: 56.5, w: 800, h: 451 },
      { x: 10.5, y: 56.5, w: 800.5, h: 450 },
    ]);
  check('首次上报一定算变化；<0.5px 视为同一布局；≥0.5px 才重报',
    [
      M.areaChanged(null, { x: 0, y: 0, w: 100, h: 100 }),
      M.areaChanged({ x: 0, y: 0, w: 100, h: 100 }, { x: 0, y: 0, w: 100, h: 100.4 }),
      M.areaChanged({ x: 0, y: 0, w: 100, h: 100 }, { x: 0, y: 0, w: 100, h: 100.5 }),
      M.areaChanged({ x: 0, y: 0, w: 100, h: 100 }, { x: 0, y: 0.5, w: 100, h: 100 }),
    ],
    [true, false, true, true]);
  {
    // 假时钟 + 假定时器：手动决定「稳定窗口」何时到期，验证过渡期间只发最终一条。
    const sent = [];
    let timers = [];
    let clock = 0;
    const coalescer = M.createAreaCoalescer(
      (a) => sent.push(a),
      {
        quietMs: 110,
        maxWaitMs: 320,
        now: () => clock,
        setTimer: (fn, ms) => {
          const t = { fn, due: clock + ms };
          timers.push(t);
          return t;
        },
        clearTimer: (t) => {
          timers = timers.filter((x) => x !== t);
        },
      },
    );
    const areaA = { x: 0, y: 0, w: 640, h: 360 };
    const areaB = { x: 0, y: 0, w: 641, h: 360 };
    // 模拟最大化/全屏过渡：连续 3 次布局变化（每次间隔 10ms）。
    coalescer.submit(areaA);
    clock += 10;
    coalescer.submit(areaB);
    clock += 10;
    coalescer.submit(areaA);
    check('过渡期间连续变化只保留一个待发定时器', [timers.length, sent.length], [1, 0]);
    clock += 110;
    const due = timers.pop();
    due.fn();
    check('稳定后只发最后一条（中间矩形不下发）', sent, [areaA]);
    coalescer.submit(areaA);
    clock += 110;
    timers.pop().fn();
    check('与上次相同：不发重复 player_area', sent.length, 1);
    // 持续拖动超过 maxWait：必须立即跟一次，不能一直等静默。
    clock += 1000;
    coalescer.submit(areaB);
    clock += 330;
    coalescer.submit(areaB);
    check('连续变化超过 maxWait 立即上报一次', [sent.length, timers.length], [2, 0]);
    coalescer.submit(areaA, true);
    check('force=true 立刻发（起播/全屏后宿主可能已挪过子窗）', sent[sent.length - 1], areaA);
    coalescer.submit(areaA, true);
    check('force 语义：即使与上次相同也照发（宿主需要重新对齐）', sent.length, 4);
    coalescer.reset();
    coalescer.submit(areaA);
    clock += 110;
    timers.pop().fn();
    check('reset 后同一矩形会重发（换会话需重新对齐宿主）', sent.length, 5);
  }
  // ── 方向键空间移动（R36）：3×2 网格，行高 40、列间距 20 ─────────────────
  section('方向键空间移动（spatialFocus）');
  {
    const box = (x, y) => ({ x, y, width: 100, height: 40 });
    const grid = {
      A1: box(0, 0), A2: box(120, 0), A3: box(240, 0),
      B1: box(0, 60), B2: box(120, 60), B3: box(240, 60),
    };
    const cands = (skip) =>
      Object.entries(grid)
        .filter(([k]) => k !== skip)
        .map(([value, b]) => ({ box: b, value }));
    const pick = (from, dir, list) => M.pickDirectional(grid[from], list ?? cands(from), dir);

    check('同行的右邻优先于斜下方（重叠零惩罚）', pick('A1', 'right'), 'A2');
    check('同行的左邻', pick('A3', 'left'), 'A2');
    check('正下方的同列优先', pick('A1', 'down'), 'B1');
    check('正上方的同列优先', pick('B3', 'up'), 'A3');
    check('整行没有候选时走斜向，取主轴最近的', pick('A1', 'right', cands('A1').filter((c) => c.value.startsWith('B'))), 'B2');
    check('该方向没有候选时返回 null（不反向乱跳）', pick('A1', 'left'), null);
    check('中心未越过起点的一律不算（防抖回跳）', pick('A2', 'right', [{ box: grid.A2, value: 'self' }]), null);
    check(
      '对齐行压过近处的错行',
      pick('A1', 'right', [
        { box: grid.B2, value: 'B2' },
        { box: grid.A2, value: 'A2' },
      ]),
      'A2',
    );
    const g = (x, y, w, h) => ({ x, y, width: w, height: h });
    check(
      '分组整块跳：取方向上的邻块（左栏 → 右栏）',
      M.pickDirectional(g(0, 0, 200, 400), [
        { box: g(240, 0, 200, 400), value: 'right' },
        { box: g(0, 420, 200, 200), value: 'below' },
      ], 'right'),
      'right',
    );

    // ---- R52：源地址规范化 / 查重 / Relay 中枢输出 ----
    section('sourceModel：地址规范化与 Relay 中枢输出');
    check('裸域名补 https', M.normalizeFeedUrl('example.com/list.m3u'), { url: 'https://example.com/list.m3u', error: '' });
    check('本机地址补 http 并去空白', M.normalizeFeedUrl('  127.0.0.1:8787/base  '), { url: 'http://127.0.0.1:8787/base', error: '' });
    check('非 http(s) 拒收', M.normalizeFeedUrl('ftp://a.com/x.m3u').error.length > 0, true);
    check('空地址拒收', M.normalizeFeedUrl('   ').error.length > 0, true);
    check(
      '私网判定：本机/内网为真、公网为假',
      [M.isPrivateFeedUrl('http://127.0.0.1:8787/x'), M.isPrivateFeedUrl('http://192.168.1.5/x'), M.isPrivateFeedUrl('https://example.com/x.m3u')],
      [true, true, false],
    );
    const relayLocal = M.relayOutputUrl('http://127.0.0.1:8787/', 'relay-abc');
    check('Relay 输出地址（本机）', relayLocal, { url: 'http://127.0.0.1:8787/sub/m3u?key=relay-abc', error: '', needsPrivate: true });
    const relayProxy = M.relayOutputUrl('https://hub.example.com/base/', 'k 1', 'catalog');
    check('Relay 输出地址（反向代理 + 编码）', relayProxy, {
      url: 'https://hub.example.com/base/sub/catalog.json?key=k%201',
      error: '',
      needsPrivate: false,
    });
    check(
      'Relay 缺密钥 / 缺地址给出提示',
      [M.relayOutputUrl('http://127.0.0.1:8787', '  ').error.length > 0, M.relayOutputUrl('', 'k').error.length > 0],
      [true, true],
    );
    check('识别 Relay 输出地址', [M.isRelayOutputUrl(relayLocal.url), M.isRelayOutputUrl('https://example.com/list.m3u')], [true, false]);
    check(
      'Relay 输出预览打码（短 key 全遮，长 key 留前 4 位）',
      [M.maskRelayOutputUrl(relayLocal.url), M.maskRelayOutputUrl('https://hub.example.com/sub/m3u?key=ab')],
      ['http://127.0.0.1:8787/sub/m3u?key=rela…••••', 'https://hub.example.com/sub/m3u?key=••••'],
    );
    check('解析完整 Relay 输出地址（本机 m3u）', M.parseRelayOutputUrl('http://127.0.0.1:8787/sub/m3u?key=relay-abc'), {
      base: 'http://127.0.0.1:8787',
      key: 'relay-abc',
      format: 'm3u',
      ok: true,
    });
    check(
      '解析完整 Relay 输出地址（反代前缀 + catalog + 编码 key）',
      M.parseRelayOutputUrl('https://hub.example.com/base/sub/catalog.json?key=k%201'),
      { base: 'https://hub.example.com/base', key: 'k 1', format: 'catalog', ok: true },
    );
    check(
      '非 Relay 输出 / 缺 key 不误解析',
      [M.parseRelayOutputUrl('https://example.com/list.m3u').ok, M.parseRelayOutputUrl('http://127.0.0.1:8787/sub/m3u').ok],
      [false, false],
    );
    const relayPlaceholder = M.parseRelayOutputUrl('http://127.0.0.1:8787/sub/m3u?key=%3Ckey%3E');
    check(
      '拦截 <key> 占位符并保留中枢地址',
      [relayPlaceholder.ok, relayPlaceholder.placeholder, relayPlaceholder.base],
      [false, true, 'http://127.0.0.1:8787'],
    );
    check(
      'Relay 输出地址可选仅直播（kind=live）',
      M.relayOutputUrl('http://127.0.0.1:8787', 'relay-abc', 'm3u', true).url,
      'http://127.0.0.1:8787/sub/m3u?key=relay-abc&kind=live',
    );
    const relayLiveParsed = M.parseRelayOutputUrl('http://127.0.0.1:8787/sub/m3u?key=relay-abc&kind=live');
    check(
      '解析 Relay 输出地址保留仅直播标记',
      [relayLiveParsed.ok, relayLiveParsed.liveOnly, M.parseRelayOutputUrl(relayLocal.url).liveOnly ?? false],
      [true, true, false],
    );
    check(
      'Relay 探测摘要：在线返回频道数与耗时',
      M.relayProbeSummary({ ok: true, online: true, status: 200, channels: 12, elapsedMs: 34 }),
      '中枢在线 · 返回 12 个频道（34 ms）',
    );
    check(
      'Relay 探测摘要：同频道多线路分别报频道数与线路数 / 无 tvg-id 提示',
      [
        M.relayProbeSummary({ ok: true, online: true, status: 200, format: 'm3u', channels: 2, lines: 4, noTvgId: 0, elapsedMs: 12 }),
        M.relayProbeSummary({ ok: true, online: true, status: 200, format: 'm3u', channels: 2, lines: 2, noTvgId: 2, elapsedMs: 12 }),
        M.relayProbeSummary({ ok: true, online: true, status: 200, format: 'm3u', channels: 3, lines: 5, noTvgId: 1, elapsedMs: 8 }),
      ],
      [
        '中枢在线 · 频道 2 个（同频道多线路共 4 条）（12 ms）',
        '中枢在线 · 返回 2 个频道（12 ms） · 其中 2 条无 tvg-id（按标题建键）',
        '中枢在线 · 频道 3 个（同频道多线路共 5 条）（8 ms） · 其中 1 条无 tvg-id（按标题建键）',
      ],
    );
    check(
      'Relay 探测摘要：失败原因 / 无错误串回退 / 空结果',
      [
        M.relayProbeSummary({ ok: true, online: false, status: 401, channels: 0, elapsedMs: 5, error: 'HTTP 401：订阅密钥无效、已吊销或已过期' }),
        M.relayProbeSummary({ ok: true, online: false, status: 500, channels: 0, elapsedMs: 5 }),
        M.relayProbeSummary({ ok: false, online: false, status: 0, channels: 0, elapsedMs: 0 }),
        M.relayProbeSummary(null),
      ],
      [
        '探测失败：HTTP 401：订阅密钥无效、已吊销或已过期',
        '探测失败：HTTP 500',
        '探测失败：中枢不可达',
        '',
      ],
    );
    check(
      'Relay 探测摘要：目录口径显示直播/备选与状态分布',
      M.relayProbeSummary({
        ok: true,
        online: true,
        status: 200,
        format: 'catalog',
        channels: 12,
        liveChannels: 9,
        withAltChannels: 4,
        statusDist: { ok: 8, pending: 3, bad: 1 },
        elapsedMs: 41,
      }),
      '中枢在线 · 目录 12 条（直播 9 · 带备选 4）（41 ms） · 正常 8 · 待验 3 · 异常 1',
    );
    check(
      '目录状态文案：未知状态原样显示 / 空分布为空串',
      [
        M.catalogStatusText({ ok: 2, future_state: 5 }),
        M.catalogStatusText({}),
        M.catalogStatusText(undefined),
      ],
      ['future_state 5 · 正常 2', '', ''],
    );
    const cfgDup = {
      discovery: [{ id: 'd1', kind: 'm3u', url: 'https://example.com/list.m3u', enabled: true }],
      sources: [{ id: 's1', url: 'http://127.0.0.1:8787/sub/m3u?key=relay-abc', kind: 'm3u', priority: 0, enabled: true }],
    };
    check(
      '查重：发现源 / 已确认源 / 未重复',
      [
        M.findFeedDuplicate(cfgDup, 'https://example.com/list.m3u'),
        M.findFeedDuplicate(cfgDup, 'http://127.0.0.1:8787/sub/m3u?key=relay-abc'),
        M.findFeedDuplicate(cfgDup, 'https://new.example.com/a.m3u'),
      ],
      ['discovery', 'source', null],
    );
  }

  // ---- R71：EPG 频道 ↔ 播放列表条目（身份键优先，名字兜底）----
  // 这段逻辑此前只有「源码里有没有 matchItemById」这种字符串断言，函数写反了照样 PASS。
  // 这里真跑一遍。
  if (M.matchPlaylistForChannel) {
    section('R71 EPG 频道挂播放列表');
    const epgItems = [
      { index: 0, id: 'rh:示例音乐条目|音乐', title: '示例音乐条目', url: 'http://a.example/1', group: '音乐', logo: null },
      { index: 1, id: 'rh:影视演示2|演示频道', title: '影视演示 2', url: 'http://a.example/2', group: '演示频道', logo: null },
      { index: 2, id: 'cctv1', title: 'CCTV-1 综合', url: 'http://a.example/3', group: '央视', logo: null },
      { index: 3, id: 'm3u-abc123', title: '无 ID 台', url: 'http://a.example/4', group: '', logo: null },
    ];
    // 真机案例：中枢 bind=1 的 <display-name> 是「导出重写频道」，播放列表叫「示例音乐条目」，
    // 名字完全对不上，只有 id 相同。
    check(
      '名字对不上但 id 对得上 → 命中（中枢 bind=1 覆盖名）',
      M.matchPlaylistForChannel({ id: 'rh:示例音乐条目|音乐', name: '导出重写频道' }, epgItems)?.url,
      'http://a.example/1',
    );
    // 第三方 EPG：channel id 是 cctv1 之外的东西，播放列表那条又回落成 m3u-{hash}，只能靠名字。
    check(
      'id 对不上时名字兜底',
      M.matchPlaylistForChannel({ id: '51zmt-unknown', name: '无 ID 台' }, epgItems)?.url,
      'http://a.example/4',
    );
    // 归一化：去括号注记、去空白、转小写后互相包含。
    check(
      '名字归一化去括号与空格',
      M.matchPlaylistForChannel({ id: 'nope', name: 'cctv-1（高清）' }, epgItems)?.url,
      'http://a.example/3',
    );
    // 都对不上不能瞎匹配。
    check('都对不上返回 null', M.matchPlaylistForChannel({ id: 'nope', name: '不存在的台' }, epgItems), null);
    // 顺序关键：id 指向 CCTV-1，名字却指向「示例音乐条目」——必须 id 说了算。
    check(
      'id 命中优先于名字命中',
      M.matchPlaylistForChannel({ id: 'cctv1', name: '示例音乐条目' }, epgItems)?.url,
      'http://a.example/3',
    );
    // 空 id 不允许命中任何条目（否则一条空 id 会把整份清单的第一条认成自己）。
    check('空 id 不命中', M.matchPlaylistById('   ', epgItems), null);

    // R75：起播的时段闸门。三种时段分支的文案最容易写反，且左闭右开的边界一旦错半毫秒，
    // 界面上只是「话怪」，点一遍根本看不出来。
    if (M.epgAirtimeHint) {
      section('R75 EPG 起播时段闸门（未开始 / 在播 / 已过播）');
      const air = { start_ms: 1_000, stop_ms: 2_000 };
      check('还没开始给「还没开始」', M.epgAirtimeHint(air, 999), '还没开始：EPG 只能起播正在播的节目');
      check('起始毫秒即在播（左闭）', M.epgAirtimeHint(air, 1_000), '');
      check('结束前一毫秒仍在播（右开）', M.epgAirtimeHint(air, 1_999), '');
      check(
        '到结束毫秒即已过播（右开）',
        M.epgAirtimeHint(air, 2_000),
        '已过播：EPG 只解析时间与标题，没有回看地址',
      );
      check(
        '过播很久同一条理由',
        M.epgAirtimeHint(air, 999_999),
        '已过播：EPG 只解析时间与标题，没有回看地址',
      );
      // 反向：把「未开始」与「已过播」两个分支对调，上面第 1 条和第 4 条必须红。
    }

    // R80：频道号按「台」编，不按「条目」编。
    // Relay 订阅出口对同一频道会给多条线路（缺省上限 3，`tvg-id` 相同），catalog 导入
    // 也会把 `alt_urls` 展开成同 id 多条。沿用条目序号当频道号，一个台会占掉好几个号。
    section('R80 频道折叠：同 id 多条线路折成一个台，号连续');
    const line = (index, id, title, url, group = '演示频道') => ({
      index,
      id,
      title,
      url,
      group,
      logo: null,
      kind: 'live',
    });
    const multi = [
      line(0, 'rh:A|g', '综合 A', 'http://a/1.m3u8'),
      line(1, 'rh:A|g', '综合 A', 'http://a/2.m3u8'),
      line(2, 'rh:B|g', '综合 B', 'http://b/1.m3u8'),
      line(3, 'rh:A|g', '综合 A', 'http://a/3.m3u8'),
    ];
    const folded = M.foldChannels(multi);
    check('折成 2 个台', folded.length, 2);
    check('台号连续且 1 起', folded.map((r) => r.no), [1, 2]);
    check('台的标题取主线路', folded.map((r) => r.title), ['综合 A', '综合 B']);
    check('同台的线路全在这一行', folded[0].lines.map((l) => l.index), [0, 1, 3]);
    check('主线路是 index 最小的那条', folded[0].main.url, 'http://a/1.m3u8');
    check('频道总数不是条目数', M.channelCount(multi), 2);
    // 行序按首次出现：B 虽然 id 更大，但它在数组里排第 3 条 → 第 2 台。
    check('号按首次出现排', M.channelByNo(multi, 2)?.title, '综合 B');
    check('越界返回 null', M.channelByNo(multi, 3), null);
    check('非整数返回 null', M.channelByNo(multi, 1.5), null);
    // 条目 → 台号：备份线路也要回到同一个台。
    check('备份线路回到本台号', M.channelNoOf(multi, multi[3]), 1);
    check('另一台给另一个号', M.channelNoOf(multi, multi[2]), 2);
    check('不在列表里的条目给 null', M.channelNoOf(multi, line(99, 'rh:Z|g', 'Z', 'http://z')), null);

    // 空 id 不合并：判不出「是不是同一个台」时，宁可多一行也不要错并两台。
    const blank = [
      line(0, '', '无 id 甲', 'http://x/1'),
      line(1, '', '无 id 甲', 'http://x/2'),
      line(2, 'rh:C|g', '有 id', 'http://c/1'),
    ];
    check('空 id 各自独立成台', M.foldChannels(blank).length, 3);
    check('空 id 的台号按条目算', M.channelNoOf(blank, blank[1]), 2);

    // 单线路（最常见）必须与改动前完全一致：号 = 条目序号 + 1。
    const single = [line(0, 'rh:1|g', '甲', 'http://1'), line(1, 'rh:2|g', '乙', 'http://2')];
    check('单线路时号不变', M.foldChannels(single).map((r) => r.no), [1, 2]);

    // 空列表不抛、不给行。
    check('空列表折叠为空', M.foldChannels([]), []);
    check('空列表取号返回 null', M.channelByNo([], 1), null);

    // R81：起播失败换下一条时「先试哪条」。用户点的那条排第一，其余同台线路按 index 跟后。
    section('R81 起播重试顺序：点哪条先试哪条，其余同台线路按序跟上');
    const order = (arr) => arr.map((l) => l.index);
    check('点主线路 → 备线按序跟上', order(M.fallbackLines(multi, multi[0])), [0, 1, 3]);
    check('点第 2 条 → 它自己第一', order(M.fallbackLines(multi, multi[1])), [1, 0, 3]);
    check('点第 3 条（index=2 属另一台）→ 只回本台', order(M.fallbackLines(multi, multi[2])), [2]);
    // 空 id / 不在列表：不凭空造备线（宁可只用这一条，也不要切到别的台去）。
    check('空 id 只回自己', order(M.fallbackLines(blank, blank[0])), [0]);
    check('不在列表只回自己', order(M.fallbackLines(multi, line(99, 'rh:Z|g', 'Z', 'http://z'))), [99]);

    // R82：播放列表视图也折成一台一行。行键仍取条目 index（该台第一条），所以
    // `data-row` / `selectedIndex` / 虚拟滚动全部还是原来那套坐标，不引入第二套映射。
    section('R82 视图折叠：一台一行、保持调用方给的排序、行键取首条 index');
    const view = M.foldView(multi);
    check('折成 2 行', view.length, 2);
    check('行键是第一台的 0 和第二台的 2', view.map((r) => r.key), [0, 2]);
    check('同台线路归到同一行', view[0].lines.map((l) => l.index), [0, 1, 3]);
    check('行里的主条目就是那条线的条目本身', view[0].main, multi[0]);
    // 折叠不能重排：按名称排序后 B 在前，折完还必须 B 在前（`foldChannels` 会按 index 重排，
    // 所以视图折叠才单独写成 `foldView`，两件事不能互相顶替）。
    check('保持输入顺序（不按 index 重排）', M.foldView([multi[2], multi[0], multi[1]]).map((r) => r.key), [2, 0]);
    check('空 id 各自独立成行', M.foldView(blank).length, 3);
    check('空列表折成空', M.foldView([]), []);
    // 选中值可能是备线的 index：必须能收敛到该台行键，否则详情条按行键找不到人。
    check('备线 index → 本台行键', M.rowKeyOf(view, 3), 0);
    check('主线路 index → 自己的行键', M.rowKeyOf(view, 2), 2);
    check('不在结果里的 index → null', M.rowKeyOf(view, 99), null);

    // R82：播放队列项只有 id / url，不是 PlaylistItem，要用 fallbackFor 回查备线顺序。
    section('R82 队列换台的备线回查：先认 url、再认 id、都不是就不造备线');
    check('按 url 命中备线 → 它自己第一', order(M.fallbackFor(multi, { url: 'http://a/2.m3u8' })), [1, 0, 3]);
    check('按 url 命中主线 → 主线第一', order(M.fallbackFor(multi, { url: 'http://a/1.m3u8' })), [0, 1, 3]);
    check('只有 id → 本台主线第一', order(M.fallbackFor(multi, { id: 'rh:A|g' })), [0, 1, 3]);
    check('url 不在列表、id 也在不认识 → 空（只试它自己）', M.fallbackFor(multi, { url: 'http://nope', id: 'rh:Z|g' }), []);
    check('空引用 → 空', M.fallbackFor(multi, {}), []);

    // R83：「备线 N/M」徽标只在真的用了备线时出现。四个不该出现的分支都写错了也很难在界面上
    // 看出来（首发成功挂个「备线 1/3」、只有一条线却写「备线 2/1」、脏数据显示「备线 4/3」）。
    section('R83 备线徽标取值：只在该出现的时候出现');
    check('首发成功不显示', M.lineBadge(1, 3), null);
    check('用到第 2 条才显示', M.lineBadge(2, 3), { tried: 2, total: 3 });
    check('用到第 3 条（末条）也显示', M.lineBadge(3, 3), { tried: 3, total: 3 });
    check('只有一条线路不显示', M.lineBadge(2, 1), null);
    check('tried 超过 total（脏数据）不显示', M.lineBadge(4, 3), null);
    check('缺分母不显示', M.lineBadge(2, undefined), null);
    check('缺 tried 不显示', M.lineBadge(undefined, 3), null);
    check('都不是有限数不显示', M.lineBadge(Number.NaN, 3), null);
    check('全缺省不显示', M.lineBadge(), null);

    // R87：中枢目录变动明细。R85 版把 `rh:{标题}|{分组}:{英文字段名}` 直接贴到界面上，
    // 用户看到的是一行编码。这些分支（解不出分组、空 fields 的两种含义、截断口径）
    // 写错了界面上只是「少了半行字」，不真跑根本看不出来。
    section('R87 目录变更明细：身份键解回人话');
    check('标准身份键', M.decodeChannelId('rh:影视演示2|演示频道'), {
      title: '影视演示2',
      group: '演示频道',
    });
    check('标题里带竖线时从右边切，不腰斩标题', M.decodeChannelId('rh:A|B|c'), {
      title: 'A|B',
      group: 'c',
    });
    check('没有分组段', M.decodeChannelId('rh:只有标题'), { title: '只有标题', group: '' });
    check('空分组', M.decodeChannelId('rh:标题|'), { title: '标题', group: '' });
    check('老序号键原样当标题，不猜', M.decodeChannelId('src-demo-1'), {
      title: 'src-demo-1',
      group: '',
    });
    check('空 id 不炸', M.decodeChannelId(''), { title: '', group: '' });
    check('undefined 不炸', M.decodeChannelId(undefined), { title: '', group: '' });

    section('R87 目录变更明细：字段名翻译');
    check('8 维全覆盖的顺序无关', ['title', 'logo', 'status'].map(M.fieldLabel), [
      '标题',
      '台标',
      '探活',
    ]);
    check('alts 说成备线', M.fieldLabel('alts'), '备线');
    check('未知字段原样显示，不吞', M.fieldLabel('mystery'), 'mystery');
    check('空字段名给空串', M.fieldLabel(''), '');

    section('R87 目录变更明细：三条文案分支必须分开');
    check(
      '下线不说字段',
      M.describeChange({ id: 'rh:A|g', op: 'delete', fields: ['title'] }),
      '下线'
    );
    check(
      '空 fields 且 upsert = 明细不可知（不是「无变化」）',
      M.describeChange({ id: 'rh:A|g', op: 'upsert', fields: [] }),
      '明细不可知'
    );
    check(
      '有字段就翻译并保序',
      M.describeChange({ id: 'rh:A|g', op: 'upsert', fields: ['logo', 'title'] }),
      '台标、标题'
    );
    check(
      '重复字段去重（中枢不会给，防脏数据）',
      M.describeChange({ id: 'rh:A|g', op: 'upsert', fields: ['title', 'title'] }),
      '标题'
    );
    check('op 未知原样', M.opLabel('weird'), 'weird');
    check('op=delete', M.opLabel('delete'), '下线');
    check('op=upsert', M.opLabel('upsert'), '更新');

    section('R87 目录变更明细：截断口径');
    const many = Array.from({ length: 8 }, (_, i) => ({
      id: `rh:台${i}|g`,
      op: 'upsert',
      fields: ['logo'],
    }));
    const sum5 = M.summarizeChanges(many);
    check('默认只给 5 行', sum5.rows.length, 5);
    check('本地截断算进「另有」', sum5.more, 3);
    check('第一行解出标题', sum5.rows[0].title, '台0');
    check('第一行字段说人话', sum5.rows[0].detail, '台标');
    const sumBoth = M.summarizeChanges(many, 7);
    check('中枢侧超限的也要加进来（3 + 7）', sumBoth.more, 10);
    check('空列表不报「另有」', M.summarizeChanges([], 0).more, 0);
    check('undefined 不炸', M.summarizeChanges(undefined).rows.length, 0);
    check('limit=0 时一行不给、全算另有', M.summarizeChanges(many, 0, 0).more, 8);

    // ---- R89：下线联动（收藏 / 最近播放指向死链） ----
    section('R89 下线联动：哪些收藏真的失效了');
    const favs = [
      { url: 'http://a/1.m3u8', title: '一台' },
      { url: ' http://b/2.m3u8 ', title: ' 二台 ' },
      { url: 'http://c/3.m3u8', title: '' },
    ];
    const recents = [
      { url: 'http://a/1.m3u8', title: '一台' },
      { url: 'http://d/4.m3u8', title: '四台' },
      { url: 'http://d/4.m3u8', title: '四台（重复）' },
    ];
    const hit = M.hitsOffline(favs, recents, ['http://b/2.m3u8', 'http://d/4.m3u8', 'http://x/9.m3u8']);
    check('收藏命中一条（前后空格也要认）', hit.favorites.length, 1);
    check('空格被清掉再比', hit.favorites[0].url, 'http://b/2.m3u8');
    check('标题去掉空格', hit.favorites[0].title, '二台');
    check('没下线的收藏不报', hit.favorites.some((f) => f.url.includes('/1.m3u8')), false);
    check('最近播放命中且去重', hit.recent.length, 1);
    check('命中总数 = 收藏 + 最近', M.offlineHitCount(hit), 2);
    check('没被任何清单引用的下线地址单独计数', hit.orphans, 1);

    section('R89 下线联动：四种空集不炸、不说谎');
    check('没有下线 → 三处都空', M.offlineHitCount(M.hitsOffline(favs, recents, [])), 0);
    check('没有下线 → 不给文案', M.offlineNotice(M.hitsOffline(favs, recents, [])), '');
    check('清单为空也不炸', M.offlineHitCount(M.hitsOffline([], [], ['u'])) , 0);
    check('undefined 全兜住', M.hitsOffline(undefined, undefined, undefined).orphans, 0);

    section('R89 下线联动：文案说清「不会自动删」');
    const note = M.offlineNotice(hit, 3, 0);
    check('有收藏时提示不会自动删除', note.includes('不会自动删除'), true);
    check('条数取报告总数（不是只算命中）', note.includes('本次下线 3 条线路'), true);
    check('收藏与最近分别报', note.includes('收藏 1 个') && note.includes('最近播放 1 个'), true);
    check('被截断的下线地址要交代', M.offlineNotice(hit, 3, 9).includes('另有 9 条'), true);
    const onlyRecent = M.hitsOffline([], recents, ['http://d/4.m3u8']);
    check('只命中最近播放时也说清', M.offlineNotice(onlyRecent, 1).includes('最近播放'), true);


  }
} catch (e) {
  boom = e;
}

cleanup();
if (boom) {
  console.error(boom?.stack ?? boom);
  console.log(`\n${failed + 1} FAILED（用例抛出异常，未跑完）`);
  process.exit(1);
}
console.log(failed === 0 ? `\nALL PASS（${checks} 项）` : `\n${failed} FAILED（${checks} 项）`);
process.exit(failed === 0 ? 0 : 1);
