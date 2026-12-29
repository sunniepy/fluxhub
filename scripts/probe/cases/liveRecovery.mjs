/** 直播恢复：当前线路优先、同名备用、去重与卡死阈值；线路健康分数驱动备用排序。 */
export default ({ M, check, section }) => {
  /* 直播恢复：当前线路优先、同名备用、去重与卡死阈值 */
  section('liveRecovery');
  const channels = [
    { title: 'CCTV-13 新闻', url: 'http://a/13.m3u8' },
    { title: 'CCTV-1 综合', url: 'http://a/1.m3u8' },
    { title: 'CCTV-13 新闻', url: 'http://b/13.m3u8' },
    { title: 'CCTV-13 新闻', url: 'http://a/13.m3u8' },
    { title: 'CCTV-13 新闻', url: 'http://c/13.m3u8' },
  ];
  check(
    '播放语义：http/rtmp 直播按直播，点播扩展与本地文件按点播',
    [
      M.playbackKind('https://a/x'),
      M.playbackKind('rtmp://a/x'),
      M.playbackKind('rtmps://a/x'),
      M.playbackKind('https://a/x.mp4'),
      M.playbackKind('C:/x.mp4'),
    ],
    ['live', 'live', 'live', 'vod', 'vod'],
  );
  check(
    '起播方声明点播时 m3u8 也按点播（播完不再被当断流）',
    [
      M.playbackKind('https://a/movie.m3u8', true),
      M.playbackKind('https://a/movie.mp4', true),
      M.playbackKind('https://a/ch.m3u8', false),
      M.playbackKind('rtsp://a/ch', true),
    ],
    ['vod', 'vod', 'live', 'vod'],
  );
  check(
    '当前线路优先且同名备用去重',
    M.recoveryCandidates(channels, 'http://b/13.m3u8', 'CCTV-13 新闻').map((x) => x.url),
    ['http://b/13.m3u8', 'http://a/13.m3u8', 'http://c/13.m3u8'],
  );
  check(
    '标题归一且不误切其它台',
    M.recoveryCandidates(channels, 'http://a/13.m3u8', '  cctv-13 新闻 ').map((x) => x.url),
    ['http://a/13.m3u8', 'http://b/13.m3u8', 'http://c/13.m3u8'],
  );
  const stall = { now: 10_000, lastProgressAt: 0, position: 100, lastPosition: 100, paused: false, ready: true, recovering: false };
  check('进度停滞十秒触发', M.isLiveStalled(stall), true);
  check('未到阈值不触发', M.isLiveStalled({ ...stall, now: 9_999 }), false);
  check('暂停不触发', M.isLiveStalled({ ...stall, paused: true }), false);
  check('恢复中不重复触发', M.isLiveStalled({ ...stall, recovering: true }), false);
  check('统计窗口内欠载次数', M.recentUnderrunCount([1_000, 5_000, 25_000], 26_000, 20_000), 1);
  check('二十秒内三次欠载触发换线', M.shouldRecoverFromUnderruns({ times: [6_000, 10_000, 14_000], now: 15_000, hasAlternate: true }), true);
  check('欠载未达阈值不触发', M.shouldRecoverFromUnderruns({ times: [10_000, 14_000], now: 15_000, hasAlternate: true }), false);
  check('单线路不因欠载反复重启', M.shouldRecoverFromUnderruns({ times: [6_000, 10_000, 14_000], now: 15_000, hasAlternate: false }), false);

  /* 线路健康记忆：播放期结果驱动同名备用排序 */
  section('lineHealth');
  check('未知线路不奖不罚', M.lineHealthScore(undefined), 0);
  check('稳定出画加分', M.lineHealthScore({ ok: 2, fail: 0 }), 4);
  check('故障扣分', M.lineHealthScore({ ok: 0, fail: 1 }), -2);
  check('分数有上下限', [M.lineHealthScore({ ok: 99, fail: 0 }), M.lineHealthScore({ ok: 0, fail: 99 })], [12, -12]);

  const sixLines = [
    { title: 'CCTV-6 电影', url: 'http://a/6.m3u8' },
    { title: 'CCTV-6 电影', url: 'http://b/6.m3u8' },
    { title: 'CCTV-6 电影', url: 'http://c/6.m3u8' },
    { title: 'CCTV-6 电影', url: 'http://d/6.m3u8' },
  ];
  const healthMap = {
    'http://b/6.m3u8': { ok: 2, fail: 0 },
    'http://c/6.m3u8': { ok: 0, fail: 2 },
  };
  check(
    '备用按健康分排序且当前线路仍最先',
    M.recoveryCandidates(sixLines, 'http://a/6.m3u8', 'CCTV-6 电影', healthMap).map((x) => x.url),
    ['http://a/6.m3u8', 'http://b/6.m3u8', 'http://d/6.m3u8', 'http://c/6.m3u8'],
  );
  check(
    '当前线路本身有问题也先重连一次',
    M.recoveryCandidates(sixLines, 'http://c/6.m3u8', 'CCTV-6 电影', healthMap).map((x) => x.url),
    ['http://c/6.m3u8', 'http://b/6.m3u8', 'http://d/6.m3u8', 'http://a/6.m3u8'],
  );
  check(
    '未传健康表时保持队列顺序（向后兼容）',
    M.recoveryCandidates(sixLines, 'http://c/6.m3u8', 'CCTV-6 电影').map((x) => x.url),
    ['http://c/6.m3u8', 'http://d/6.m3u8', 'http://a/6.m3u8', 'http://b/6.m3u8'],
  );

  let table = {};
  table = M.applyLineHealth(table, 'http://a/6.m3u8', true);
  table = M.applyLineHealth(table, 'http://a/6.m3u8', true);
  check('连续成功累加', table['http://a/6.m3u8'], { ok: 2, fail: 0 });
  table = M.applyLineHealth(table, 'http://a/6.m3u8', false);
  check('失败清零成功并计一次故障', table['http://a/6.m3u8'], { ok: 0, fail: 1 });
  table = M.applyLineHealth(table, 'http://b/6.m3u8', true);
  for (let i = 0; i < 7; i++) table = M.applyLineHealth(table, 'http://b/6.m3u8', true);
  check('连续成功封顶 6', table['http://b/6.m3u8'], { ok: 6, fail: 0 });
  table = M.applyLineHealth(table, '', true);
  check('空 URL 不写入', Object.keys(table).length, 2);

  const pruned = M.pruneLineHealth(
    {
      a: { ok: 3, fail: 0 },
      b: { ok: 0, fail: 3 },
      c: { ok: 1, fail: 0 },
      d: { ok: 0, fail: 1 },
      e: { ok: 2, fail: 0 },
    },
    3,
  );
  check('超上限按分数保留高分线路', Object.keys(pruned).sort(), ['a', 'c', 'e']);

  let healthNow = {};
  const offHealth = M.lineHealth.subscribe((v) => (healthNow = v));
  M.clearLineHealth();
  check('清空后健康表为空', healthNow, {});
  M.recordLineHealthy('http://a/6.m3u8');
  check('记录稳定出画', healthNow['http://a/6.m3u8'], { ok: 1, fail: 0 });
  M.recordLineUnhealthy('http://a/6.m3u8');
  check('记录故障', healthNow['http://a/6.m3u8'], { ok: 0, fail: 1 });
  M.clearLineHealth();
  offHealth();
};
