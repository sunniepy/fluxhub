/** isHiddenRecentPath：最近导入过滤隐藏目录段。 */
export default ({ M, check, section }) => {
  section('isHiddenRecentPath');
  check('仓库内测试临时目录被拦', M.isHiddenRecentPath('E:/AI/FluxHub/.tap-verify/list.m3u'), true);
  check('通用隐藏目录被拦', M.isHiddenRecentPath('/home/u/.config/iptv.m3u'), true);
  check('Windows 隐藏目录被拦', M.isHiddenRecentPath('C:\\Users\\u\\.cache\\list.m3u'), true);
  check('普通目录放行', M.isHiddenRecentPath('E:/AI/iptv_pack/list.m3u'), false);
  check('仅文件名放行', M.isHiddenRecentPath('list.m3u'), false);
  check('隐藏文件名但目录普通放行', M.isHiddenRecentPath('E:/AI/iptv_pack/.hidden.m3u'), false);
  check('空路径被拦', M.isHiddenRecentPath('   '), true);
};
