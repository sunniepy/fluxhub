import { item } from '../fixtures.mjs';

/** 会话级「上次播放」与工作台快照（播放页卸载后回来仍能恢复）。 */
export default ({ M, check, section }) => {
  /* playlistSession：会话级「上次」 */
  section('playlistSession');
  let current = null;
  const unsubscribe = M.lastPlayed.subscribe((v) => (current = v));
  const read = () => current;
  check('初始为 null', read(), null);
  M.setLastPlayed('http://example.com/cctv1.m3u8', 'CCTV-1 综合');
  check('写入后按 URL 记', read(), { url: 'http://example.com/cctv1.m3u8', title: 'CCTV-1 综合' });
  M.setLastPlayed('http://example.com/cctv2.m3u8', 'CCTV-2 财经');
  check('再次写入覆盖', read(), { url: 'http://example.com/cctv2.m3u8', title: 'CCTV-2 财经' });
  M.setLastPlayed('', '空地址不写');
  check('空 URL 不覆盖', read()?.url, 'http://example.com/cctv2.m3u8');
  M.clearLastPlayed();
  check('清空后为 null', read(), null);
  unsubscribe();

  /* playlistSession：工作台快照（播放页卸载后回来仍能恢复） */
  section('playlistSession 工作台快照');
  let snap = 'unset';
  const offSnap = M.playlistSession.subscribe((v) => (snap = v));
  check('初始无快照', snap, null);
  const snapshot = {
    data: {
      path: 'C:/list.m3u',
      encoding: 'utf-8',
      gbkDetected: false,
      warning: null,
      count: 4,
      total: 4,
      truncated: false,
      groups: [{ name: '默认', count: 4 }],
      items: [item(0, 'CCTV-1 综合', '央视', 'http://example.com/1.m3u8')],
    },
    path: 'C:/list.m3u',
    group: '央视',
    sortBy: 'name',
    query: 'cctv',
    selectedIndex: 0,
    deselected: false,
  };
  M.rememberPlaylist(snapshot);
  check('快照保留列表与工作态', snap, snapshot);
  check('列表条目未丢失', snap?.data.items.length, 1);
  check('分组/排序/搜索/选中一并保留', [snap?.group, snap?.sortBy, snap?.query, snap?.selectedIndex], ['央视', 'name', 'cctv', 0]);
  M.clearPlaylistSession();
  check('清空列表后快照为 null', snap, null);
  offSnap();
};
