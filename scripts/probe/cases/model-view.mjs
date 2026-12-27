import { item, items } from '../fixtures.mjs';

/** 视图派生：虚拟窗口 / 高亮 / 标题与路径取值。 */
export default ({ M, check, section }) => {
  /* visibleWindow：切片与占位 */
  section('visibleWindow');
  check('空列表', M.visibleWindow(0, 0, 600, 52), { start: 0, end: 0, topPad: 0, bottomPad: 0 });
  check('行高未测出（0）时不出切片', M.visibleWindow(100, 0, 600, 0), {
    start: 0,
    end: 0,
    topPad: 0,
    bottomPad: 0,
  });
  const w0 = M.visibleWindow(100, 0, 520, 52, 6);
  check('顶部窗口 start=0', w0.start, 0);
  check('顶部窗口覆盖一屏 + 缓冲', w0.end, 0 + Math.ceil(520 / 52) + 1 + 6);
  check('顶部无上占位', w0.topPad, 0);
  check('下占位 = 剩余行 × 行高', w0.bottomPad, (100 - w0.end) * 52);

  const wMid = M.visibleWindow(100, 52 * 50, 520, 52, 6);
  check('中段窗口 start 含 overscan', wMid.start, 44);
  check('中段上占位', wMid.topPad, 44 * 52);
  check('中段下占位', wMid.bottomPad, (100 - wMid.end) * 52);
  check('窗口内条目数 = end - start', wMid.end - wMid.start, Math.ceil(520 / 52) + 1 + 12);

  const wEnd = M.visibleWindow(100, 52 * 100, 520, 52, 6);
  check('滚过头 end 钳在总数', wEnd.end, 100);
  check('滚过头 start 仍带 overscan', wEnd.start, 94);
  check('滚过头无下占位', wEnd.bottomPad, 0);
  check('滚过头上下占位吻合', wEnd.topPad + wEnd.bottomPad, 94 * 52);
  check('负 scrollTop 视作 0', M.visibleWindow(10, -500, 520, 52, 0).start, 0);

  const wSmall = M.visibleWindow(3, 0, 520, 52, 6);
  check('条数少于窗口时全渲染', [wSmall.start, wSmall.end], [0, 3]);
  check('条数少于窗口时无占位', [wSmall.topPad, wSmall.bottomPad], [0, 0]);

  /* highlightParts：多词、大小写、正则特殊字符、长词优先 */
  section('highlightParts');
  check('无词整段非命中', M.highlightParts('CCTV-1', []), [{ text: 'CCTV-1', hit: false }]);
  check('空文本', M.highlightParts('', ['cctv']), [{ text: '', hit: false }]);
  check('单次命中切三段', M.highlightParts('CCTV-1 综合', ['cctv']), [
    { text: 'CCTV', hit: true },
    { text: '-1 综合', hit: false },
  ]);
  check('多词都高亮', M.highlightParts('CCTV-1 综合', ['cctv', '综合']), [
    { text: 'CCTV', hit: true },
    { text: '-1 ', hit: false },
    { text: '综合', hit: true },
  ]);
  check('长词优先避免被短词切碎', M.highlightParts('CCTV-1', ['cc', 'cctv']), [
    { text: 'CCTV', hit: true },
    { text: '-1', hit: false },
  ]);
  check('正则元字符按字面匹配', M.highlightParts('a.b(c)', ['.b(']), [
    { text: 'a', hit: false },
    { text: '.b(', hit: true },
    { text: 'c)', hit: false },
  ]);
  check('空白词被忽略', M.highlightParts('abc', ['   ']), [{ text: 'abc', hit: false }]);

  /* createHighlighter：预编译复用，与 highlightParts 逐字段一致 */
  section('createHighlighter');
  const hl = M.createHighlighter(['cctv', '综合']);
  check('复用高亮器 标题', hl('CCTV-1 综合'), M.highlightParts('CCTV-1 综合', ['cctv', '综合']));
  check('复用高亮器 地址', hl('http://e.com/CCTV1.m3u8'), [
    { text: 'http://e.com/', hit: false },
    { text: 'CCTV', hit: true },
    { text: '1.m3u8', hit: false },
  ]);
  check('两次调用互不污染', hl('综合频道'), [
    { text: '综合', hit: true },
    { text: '频道', hit: false },
  ]);
  const hlEmpty = M.createHighlighter([]);
  check('空词高亮器整段非命中', hlEmpty('CCTV-1'), [{ text: 'CCTV-1', hit: false }]);
  check('空词高亮器空文本', hlEmpty(''), [{ text: '', hit: false }]);
  check('空词高亮器忽略空白词', M.createHighlighter(['  '])('x'), [{ text: 'x', hit: false }]);

  /* titleIsUrl / itemInitial / baseName */
  section('titleIsUrl / itemInitial / baseName');
  check('标题缺失算 URL', M.titleIsUrl(item(0, '  ', 'g', 'http://e.com/a.m3u8')), true);
  check('标题等于地址算 URL', M.titleIsUrl(item(0, 'http://e.com/a.m3u8', 'g', 'http://e.com/a.m3u8')), true);
  check('正常标题不算 URL', M.titleIsUrl(items[0]), false);

  check('首字取标题', M.itemInitial(items[2]), '湖');
  check('标题是地址时取文件名首字符', M.itemInitial(item(0, '', 'g', 'http://e.com/cctv1.m3u8')), 'c');
  check('文件名带 query 仍取文件名首字符', M.itemInitial(item(0, '', 'g', 'http://e.com/list/a.m3u8?x=1')), 'a');
  check('无标题无文件名回退首个字符', M.itemInitial(item(0, '', 'g', 'http://e.com/')), 'h');

  check('POSIX 路径取文件名', M.baseName('/home/u/music/list.m3u'), 'list.m3u');
  check('Windows 路径取文件名', M.baseName('E:\\AI\\FluxHub\\list.m3u'), 'list.m3u');
  check('末尾斜杠被忽略', M.baseName('/home/u/dir/'), 'dir');
  check('空串原样返回', M.baseName('   '), '   ');

  section('splitPath');
  check('Windows 路径拆目录/文件名', M.splitPath('E:\\AI\\iptv_pack\\中国直播源_合并版.m3u'), {
    dir: 'E:\\AI\\iptv_pack',
    name: '中国直播源_合并版.m3u',
  });
  check('POSIX 路径拆目录/文件名', M.splitPath('/home/u/music/list.m3u'), { dir: '/home/u/music', name: 'list.m3u' });
  check('仅文件名无目录', M.splitPath('list.m3u'), { dir: '', name: 'list.m3u' });
  check('末尾斜杠当目录名', M.splitPath('/home/u/dir/'), { dir: '/home/u', name: 'dir' });
  check('空串', M.splitPath('   '), { dir: '', name: '' });
  check('反斜杠根', M.splitPath('C:\\list.m3u'), { dir: 'C:', name: 'list.m3u' });
};
