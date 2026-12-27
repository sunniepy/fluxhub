# 播放列表页界面减层（0.6.70 源码，未发版）

- 日期：2026-12-23 23:20–23:25；版本不变（**未打包、未安装、未升版本、未真机**）。
- 触发：用户「继续做 PlaylistImport 页面」，沿用 0.6.70 与设置页已确认方案：页头只留标题 + 一句摘要 + 说明；技术说明默认隐藏、按需展开、完整内容集中放置；状态不占独立行。
- 改动文件：`src/lib/components/PlaylistImport.svelte`（仅此一个；`src/App.svelte` 只为预览临时切默认视图，已恢复 chrono）。

## 改动清单

| 部位 | 改动 |
| --- | --- |
| 页头 | 去掉 `S5 · PLAYLIST` 与 `<small>本地 m3u / m3u8</small>`；改为「播放列表」+「导入本地播放列表或媒体目录，选台播放」+ 右上「说明」按钮 |
| 说明面板 | 新增轻量弹出面板（透明遮罩、Esc / 点击外部 / × / 知道了 关闭），集中放：本地导入规格、媒体目录扫描、播放形态、直链下载、快捷键 |
| 空态拖放卡 | 删除就地技术规格行「本地路径支持 ~ 开头 · UTF-8 直读，GBK 转码 · 上限 16 MiB / 5000 条」（已进说明面板） |
| 本地目录行 | 删除就地展示的插件 ID `com.acme.local-file`；该 ID 保留在「扫描目录」按钮 tooltip 中 |
| 列表底部 | 删除独立 `<p class="hint">` 说明行；状态「显示 X / Y 条」由工具栏既有 `hitLabel`（「命中 X/Y」）承担，播放形态说明已进说明面板 |

## 未改动（数据契约与逻辑）

- 导入解析、最近导入、直链下载、换源、清空列表、分组/搜索/排序/输出形态、虚拟滚动、播放与队列、错误提示、快捷键 `/` 与 Esc 的原有逻辑一律未改。
- 新增逻辑仅 `showHelp` 状态与 `onHelpKey`（Esc 优先关闭说明面板；列表搜索框的 Esc 因 `stopPropagation` 仍先清搜索）。
- 样式全部走既有 CSS 令牌与 `--fs-*`，无裸 hex、无 `color-mix()` / `clamp()`，未改 `theme.css`；失效样式 `.drop .meta`、`.row-pid`、`.hint` 与三处 `h3 small` 规则已同步清理，构建无未使用选择器警告。

## 验证

- `npm run check`：tsc + vite build 通过、无警告（193 modules，index 618.49 kB / gzip 194.66 kB）。
- `probe:win` **102 / 0**；`probe:playlist` **ALL PASS**（含页头与提示不出现 RPC/模块名的断言、PlaylistImport 样式令牌约束）。
- Edge 预览截图：`.tmp-verify/playlist-declutter.png`（空态布局）、`.tmp-verify/playlist-help-panel.png`（说明面板展开态，内容完整无溢出）。
- 预览结束后 `App.svelte` 默认视图已恢复 `chrono` 并重新构建 `src-tauri/assets/index.html`；临时 Edge profile 已清理。

## 回滚点

仅需还原 `PlaylistImport.svelte` 本轮编辑：页头换回 `v-eyebrow` + `<small>` 版本并移除说明按钮/面板；恢复 `.drop .meta`、`.row-pid`、底部 `<p class="hint">`；删除 `showHelp` 与 `onHelpKey`，`<svelte:window>` 去掉 `onkeydown`；恢复样式段中 `.drop .meta`、`.row-pid`、`.hint` 与三处 `h3 small` 媒体查询规则。改完 `npm run check` 即可，无后端/数据迁移。

## 已知环境限制

- 安装版正常参数启动仍受 WorkBuddy 注入 `tsbx.dll` 触发的代码完整性拦截而白屏（详见 `change-note-2026-12-23-0.6.70.md`），本轮未做真机安装版回归；预览用 Edge 直接打开构建产物。
