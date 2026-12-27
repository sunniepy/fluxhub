# 播放列表页二次减层（0.6.70 源码，未发版）

- 日期：2026-12-23 23:32–23:38；版本不变（**未打包、未安装、未升版本、未真机**）。
- 触发：用户「播放列表页也按这个思路减一层」。该页 23:20–23:25 已完成首轮减层（见 `change-note-2026-12-23-playlist-declutter.md`），本轮按播放页 / 源管理 / 下载面板的最新做法再收一层：重复状态收敛、诊断折叠、就地技术提示降级。
- 改动文件：`src/lib/components/PlaylistImport.svelte`（仅此一个；`src/App.svelte` 只为预览临时切默认视图，已恢复 chrono）。

## 改动清单

| 部位 | 改动 |
| --- | --- |
| 页头状态 pill | `文件名 · 编码 · N 条` → 只留 `N 条`（`truncated` 仍标 warn）；完整路径、编码、截断总数保留在 `title` tooltip，文件名与编码常驻信息在侧栏已有 |
| 侧栏文件信息 | 诊断行「编码 · N 条 · 未截断」改 `<details class="src-meta">` 折叠：标题常驻「N 条 · 未截断 / 共 X（已截断）」，展开显示编码与完整路径；文件名 `b` 不变 |
| 空态拖放卡 | `.drop .sub`「把 .m3u / .m3u8 拖到这里，或点击选择文件 · 本地解析，不上传」→「拖入文件，或点击选择」（导入规格与「本地解析，不上传」在「说明」面板） |
| 空态输入框 | 路径 placeholder「粘贴本地 m3u / m3u8 路径…」→「粘贴播放列表路径…」；目录 placeholder「或填本地媒体目录路径（递归扫描视频/音频）…」→「或填本地媒体目录…」（递归深度与上限在说明面板与按钮 tooltip） |
| 搜索框 | 删除就地 `/` 快捷键徽标（已在「说明」面板快捷键条目）；同步清理 `.sbox kbd` 与手机媒体查询中的对应规则 |

## 未改动（数据契约与逻辑）

- 导入解析、最近导入、直链下载、换源、清空列表、分组/搜索/排序/输出形态、虚拟滚动、播放与队列、错误提示、`showHelp` 面板与键盘逻辑一律未改。
- 所有颜色与字号仍走既有 CSS 令牌与 `--fs-*`，无裸 hex、无 `color-mix()` / `clamp()`，未改 `theme.css`。

## 验证

- `npm run check`：tsc + vite build 通过、无警告（193 modules，index 623.14 kB / gzip 195.69 kB）。
- `probe:win` **102 / 0**；`probe:playlist` **ALL PASS**。
- Edge 预览截图：`.tmp-verify/playlist-empty-v2.png`（空态）、`playlist-declutter-v2.png`（有列表、无分组侧栏）、`playlist-declutter-v2-side.png`（有列表与分组侧栏，含 `.src-meta` 折叠态），均无裁切或溢出。
- 预览时临时注入过演示 `data` 与切过 `App.svelte` 默认视图，**均已恢复**（`restored?.data ?? null`、`chrono`）并重建 `src-tauri/assets/index.html`；临时 Edge profile 已清理。

## 回滚点

仅需还原 `PlaylistImport.svelte` 本轮 7 处编辑：页头 pill 换回 `baseName(data.path) · {编码} · {N} 条`；侧栏 `<details class="src-meta">` 换回原 `<span>` 诊断串；恢复 `.drop .sub` 与两处 placeholder；恢复搜索框 `<kbd>/</kbd>` 与 `.sbox kbd` 两条样式；删除 `.src-meta` 样式。改完 `npm run check` 即可，无后端/数据迁移。

## 已知环境限制

- 安装版正常参数启动仍受 WorkBuddy 注入 `tsbx.dll` 触发的代码完整性拦截而白屏（详见 `change-note-2026-12-23-0.6.70.md`），本轮未做真机安装版回归；预览用 Edge 直接打开构建产物。
