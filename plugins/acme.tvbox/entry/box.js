// FluxHub TVBox BoxJS 薄壳 · 内置示例脚本
// 宿主提供 getJson(u, h) / post(u, b, h) / req(u, o) / setResult(v) / log(m)；
// 入口按 TVBox 生态惯例自动识别：home|homeContent、categoryContent|category、
// detailContent|detail、searchContent|search、playerContent|play。
// 真实源脚本可在点播页「添加源 → TVBox」里粘贴，或以本文件为模板改写。
var __demoList = [
  { vod_id: 'demo-1', vod_name: 'FluxHub 示例影片', type_name: '演示', vod_pic: '' },
];

function home() {
  setResult({ list: __demoList });
}
function homeContent() {
  home();
}
function categoryContent(tid, pg) {
  setResult({ list: __demoList, page: Number(pg) || 1, pagecount: 1, limit: 20, total: 1 });
}
function detailContent(id) {
  setResult({
    list: [
      {
        vod_id: id || 'demo-1',
        vod_name: 'FluxHub 示例影片',
        type_name: '演示',
        vod_play_from: '示例线路',
        vod_play_url: '正片$https://example.com/demo.m3u8',
      },
    ],
  });
}
function searchContent(wd, quick) {
  var kw = String(wd || '');
  var hit = __demoList.filter(function (x) {
    return !kw || x.vod_name.indexOf(kw) >= 0;
  });
  setResult({ list: hit });
}
function playerContent(id) {
  setResult({ url: 'https://example.com/demo.m3u8' });
}
