# 设置页界面减层（0.6.70 源码，未发版）

- 日期：2026-12-23 23:08–23:20；版本不变（**未打包、未安装、未升版本、未真机**）。
- 触发：用户「扫描目录，继续」并选定「界面减层扩到设置页」，沿用 0.6.70 已确认方案：页头只留标题 + 一句摘要 + 说明；技术说明默认隐藏、按需展开、完整内容集中放置；状态并入工具栏、不占独立行。
- 改动文件：`src/lib/components/SettingsView.svelte`（仅此一个；`src/App.svelte` 只为预览临时切默认视图，已恢复 chrono）。

## 改动清单

| 部位 | 改动 |
| --- | --- |
| 页头 | 去掉 `v-eyebrow`（S12 · SETTINGS）与长副标题；改为「设置」+「外观、播放、翻译与插件配置」+ 右上「说明」按钮 |
| 说明面板 | 新增轻量弹出面板（透明遮罩、Esc / 点击外部 / × / 知道了 关闭），集中放：快捷键、导入导出、字号口径、设置真值、插件启停与配置口径、诊断信息位置 |
| 工具栏 | 原独立 `v-hud` 的「存储 / 保存于」两只 pill 并入 `v-toolbar` 的 `bar-status`；搜索框 320→240px、placeholder 简化，使宽屏下工具栏保持一行 |
| 外观·字号 | 就地长 note 删除（口径已收进说明面板） |
| 插件卡 | 末尾 4 行技术说明改 `<details>` 折叠「插件启停与配置口径」，默认隐藏、完整内容保留 |
| 存储与诊断 | 常驻只留一行「设置落点」状态；数据目录 / 平台 / 宿主 / 首帧来源收入 `<details>` 折叠，标题直接显示平台与版本 |

## 未改动（数据契约与逻辑）

- 云 AI 开关、今日用量区、中继探测、试译、在线模型配置、AI 状态、插件启停/配置表单、导入导出、恢复默认、搜索过滤、快捷键 `Ctrl+K / F / E / R` 的原有逻辑一律未改。
- 新增逻辑仅两处：`showSettingsInfo` 状态与 `onKey` 中 Esc 优先关闭说明面板（在输入框焦点判断之前，避免 Esc 被搜索框清空逻辑吞掉）。
- 样式全部走既有 CSS 令牌与 `--fs-*`，无裸 hex、无 `color-mix()` / `clamp()`，未改 `theme.css`。

## 验证

- `npm run check`：tsc + vite build 通过、无警告（193 modules，index 616.27 kB / gzip 194.19 kB）。
- `probe:win` **102 / 0**；`probe:playlist` **ALL PASS**。
- Edge 预览截图：`.tmp-verify/settings-refactor-v2.png`（默认布局，页头/工具栏/卡片）、`.tmp-verify/settings-help-panel.png`（说明面板展开态，内容完整无溢出）。
- 预览结束后 `App.svelte` 默认视图已恢复 `chrono` 并重新构建 `src-tauri/assets/index.html`；临时 Edge profile 已清理。

## 回滚点

仅需还原 `SettingsView.svelte` 本轮 7 处编辑：页头 `<div class="vhead settings-head">` 整块换回 `v-eyebrow` + `v-hud` 版本；`bar-status` 块移回 `v-hud`；两处 `<details>` 还原为原 `<p class="note">` / `<dl class="kv">`；恢复搜索框宽度与 placeholder、字号 note、说明面板 dd 文案；删除 `showSettingsInfo` 与 Esc 分支；删除新增样式段并把 `.bar-acts` 的 `margin-left: auto` 加回。改完 `npm run check` 即可，无后端/数据迁移。

## 已知环境限制

- 安装版正常参数启动仍受 WorkBuddy 注入 `tsbx.dll` 触发的代码完整性拦截而白屏（详见 `change-note-2026-12-23-0.6.70.md`），本轮未做真机安装版回归；预览用 Edge 直接打开构建产物，不受该注入影响。
