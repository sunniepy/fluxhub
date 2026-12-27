# 播放页 / 源管理 / 下载面板界面减层（0.6.70 源码，未发版）

- 日期：2026-12-23 23:24–23:32；版本不变（**未打包、未安装、未升版本、未真机**）。
- 触发：用户「继续做 PlayerView 页面」，随后追加「继续做 SourceManager、DownloadPanel 页面」，沿用 0.6.70 与设置页/播放列表页已确认方案：页头只留标题 + 一句摘要 + 说明；技术说明默认隐藏、按需展开、完整内容集中放置；状态不占独立行。
- 改动文件：`PlayerView.svelte`、`SourceManager.svelte`、`DownloadPanel.svelte`（`App.svelte` 只为预览临时切视图/播放态，已恢复 chrono / player=null）。

## 改动清单

### PlayerView.svelte

| 部位 | 改动 |
| --- | --- |
| 页头 `.pbar` | 去掉 `S2 · PLAYER` 小标；`.ppills` 收敛为「队列 / 中继·直连 / 播放状态」，「贡献方」「硬解 开启」「丢帧」诊断收进说明；新增「说明」按钮 |
| 说明抽屉 | 复用 `.vscrim` + `.vsheet` 底部抽屉样式（Esc / 点击遮罩 / 知道了 关闭，打开时走 `openSheet('help')` 清瞬时 OSD），集中放状态含义、播放信息真值、快捷键、手机手势、字幕与翻译入口 |
| 手机 `.pinfo` | `pi-stats` 引擎/硬解/丢帧/轨道、`pi-gesture`、`pi-note` 收入 `<details class="pi-more">`「播放信息与手势」，默认隐藏 |
| 样式 | 删 `.p-eyebrow` 与其手机媒体查询规则；新增 `.help-sheet` / `.help-kv` / `.pi-more` 样式 |

- 布局与播放契约未动：`grid-template-rows: 56px minmax(0, 1fr) auto 68px`、`44px auto auto 64px minmax(0, 1fr)`、`.banner-slot`、`relayPill`、`statusText`、控制条与虚拟滚动均无改动。
- Esc 行为：说明打开时先关说明再让位给全屏/关播；列表搜索框与下拉的既有优先级不变。

### SourceManager.svelte

| 部位 | 改动 |
| --- | --- |
| 页头 | 去掉 `SOURCE CRAWL · 直播源爬取` 与长副标题；改为「源管理」+「发现、采集、验效并发布直播源」+「说明」轻量面板（Esc / 遮罩 / × / 知道了 关闭） |
| 说明面板 | 集中放流程口径、启动刷新、网络与安全（SSRF 放行范围）、编辑映射、刷新报告与回滚口径 |
| 就地长说明 | 删除三段长 `.hint`（启动刷新、SSRF 私网门禁、编辑映射），完整内容已进说明面板 |
| 刷新报告条 | `.meta` 诊断串改 `<details class="rep-meta">` 折叠，标题直接显示耗时与发布状态，完整指标按需展开 |

- 探针契约全保持：`开机自动刷新一次`、`允许私网地址`、`编辑映射`、`saveChannelEdit`、`deleteChannelEdit`、`$sourcePendingNotice` 与样式令牌约束（无裸 hex、无 `.v-pill {` / `.v-eyebrow {` 定义）均未破坏。

### DownloadPanel.svelte

| 部位 | 改动 |
| --- | --- |
| 标题行 | 去掉就地插件 ID `com.acme.download-direct`；长技术副标题改为「链接直落本机，统一进度与取消」，「下载中 N」状态保留 |
| 输入框 | placeholder 简化为「粘贴直链 / .m3u8 / 图站链接…」 |
| 保存与引擎说明 | 改为 `<details class="dl-more">`「保存位置与引擎」折叠，默认隐藏；默认保存目录、FluxDown / gallery-dl 分工、暂停续传、HLS 转 MP4、插件 ID 完整保留在折叠区 |

- 下载任务、引擎选择、暂停/继续/取消/撤销/重试/直接播放/入库逻辑零改动。

## 验证

- `npm run check`：tsc + vite build 通过、无警告（193 modules，index 623.29 kB / gzip 195.74 kB）。
- `probe:win` **102 / 0**；`probe:playlist` **ALL PASS**。
- Edge 预览截图：`.tmp-verify/player-declutter.png`、`player-help-panel.png`、`source-declutter.png`、`source-help-panel.png`、`download-declutter.png`，页头、说明抽屉/面板与折叠区均正常无裁切。
- 预览结束后 `App.svelte` 默认视图与 `player` 已恢复（chrono / null），`helpOpen` / `showHelp` 均恢复 false，已重新构建 `src-tauri/assets/index.html`；临时 Edge profile 已清理。

## 回滚点

三份组件文件各自独立，按「改动清单」逐处还原即可，`npm run check` 后生效，无后端/数据迁移。注意 PlayerView 若还原 `.pbar` 三项诊断 pill，需同步恢复 `.p-eyebrow` 样式与手机媒体查询规则；Esc 分支需从 `onKey` 移除并把 `openSheet` 类型收回到 `'voice' | 'asr'`。

## 已知环境限制

- 安装版正常参数启动仍受 WorkBuddy 注入 `tsbx.dll` 触发的代码完整性拦截而白屏（详见 `change-note-2026-12-23-0.6.70.md`）；本轮未做真机安装版回归。播放说明抽屉与既有语音/ASR 抽屉同属网页层，播放时若原生视频子窗覆盖该区域，需以真机复核为准。
