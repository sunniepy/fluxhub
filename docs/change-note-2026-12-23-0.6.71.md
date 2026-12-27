# FluxHub 0.6.71

- 版本：0.6.70 → 0.6.71（patch）。
- 主题：五轮界面减层汇总发版 + 播放说明抽屉真机复核（发现视频子窗遮挡问题）。

## 本版改动（五轮减层汇总）

| 页面 | 改动 | 说明文档 |
| --- | --- | --- |
| 设置页 | 页头去模块小标与长副标题，状态并入工具栏，插件技术说明与诊断改 `<details>` 折叠 | `change-note-2026-12-23-settings-declutter.md` |
| 播放列表页（两轮） | 去小标/技术规格/插件 ID/底部 hint；说明面板 + 页头 pill 收敛 + 侧栏诊断折叠 + 精简 placeholder 与快捷键徽标 | `...playlist-declutter.md`、`...playlist-declutter-v2.md` |
| 播放页 | 去 `S2 · PLAYER`；诊断 pill 收进底部「说明」抽屉；手机 `.pinfo` 统计与手势折叠 | `...player-source-download-declutter.md` |
| 源管理 | 页头改标题+摘要+说明面板；三段长 hint 收敛；报告诊断串折叠 | 同上 |
| 下载面板 | 去就地插件 ID；引擎/保存位置说明改折叠 | 同上 |

全部为界面层收敛，数据契约、播放/导入/刷新/下载业务逻辑未改。

## 验证与发布

- `npm run check`：tsc + vite build 通过，无警告（193 modules，index 623.14 kB / gzip 195.69 kB）。
- 发布门禁 5/5 PASS：`probe:win` **102/0**、`probe:playlist` **ALL PASS**、MSI build、旧 MSI 清理。
- MSI：`windows-shell/target/release/bundle/msi/FluxHub_0.6.71_x64_en-US.msi`（95.07 MiB），SHA-256 `7C535DB77512372ADB5195099312E0F4CB7B8123CF89F00DD7B97CC1E9035198`。
- 用户级覆盖安装：8 checks 全 PASS，安装 exe FileVersion/ProductVersion=0.6.71，哈希与 MSI 一致。
- 真机启动：Explorer 启动 PID **105656**（23:39:47），`boot.log` 新段到 `[window] setup ready`；正常参数仍受 WorkBuddy 注入 `tsbx.dll` 触发代码完整性 3033 影响，本轮在临时诊断参数 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--no-sandbox` 下完成复核，复核后已删除该用户环境变量。

## 真机复核结论：播放说明抽屉被视频子窗覆盖 ❌

| 项 | 结果 |
| --- | --- |
| 触发路径 | 播放列表导入本地测试片 → 内置播放 → mpv `--wid` 视频子窗建立（`area=1111x621+138,83`，首帧 993ms）→ 页头「说明」按钮打开 `.vsheet.help-sheet` |
| 实际表现 | 抽屉上半部（标题「播放说明」、正文、诊断 kv）**完全被视频子窗盖住**；仅视频区下边缘以下露出「手机手势 / 字幕与翻译」与「知道了」按钮；`.vscrim` 遮罩同样只覆盖视频区外 |
| 根因 | `windows-shell/src/player.rs` 采用「主窗口客户区创建 Win32 子窗口 + mpv `--wid` 嵌入」，子窗口天然叠在 WebView2 内容之上；网页层 `.vsheet` 的 `z-index: 21` 只在 WebView2 文档内生效，无法越过原生子窗 |
| 影响范围 | 同一 `.vsheet` 样式的「语音指令」「音频转译（ASR）」抽屉同样受影响，属既有结构性问题，非本次新增抽屉独有 |

证据截图（`docs/ui-audit-0.6.41/verify-0.6.66/`）：`071-home.png`（0.6.71 首页）、`071-uia-playlist.png`（减层后的播放列表页）、`071-play-again2.png`（视频子窗在播）、**`071-drawer-vs-video.png`（抽屉被遮挡的关键证据）**、`071-drawer-closed.png`（Esc 关闭抽屉后）。

### 修复方向（待用户定，未改代码）

1. **复用原生 OSD 层**（推荐）：项目已有原生 OSD 覆盖能力（`osd_verify` 42/0），能把内容画在视频子窗之上；把说明/语音/ASR 抽屉内容改由原生 OSD 渲染或打开抽屉时切到 OSD 层。
2. **抽屉打开时临时隐藏视频子窗**：壳侧对 `--wid` 子窗 `ShowWindow(SW_HIDE)`，关闭抽屉后 `SW_SHOW`，并同步处理暂停/恢复与 `player_area` 重算；改动小但播放画面会短暂消失。
3. **把抽屉移出视频区**：视频区下方仅约 100px 空白带，放不下完整说明，需同时压缩内容或改页头下拉，不推荐。

## 收尾状态

- 已按 Esc 关闭说明抽屉、停止播放、清空测试列表与最近导入记录、取消窗口置顶（`win_restore.py`）。
- `win_restore.py` 后确认无 mpv/ffmpeg 残留；临时测试片 `.tmp-verify/drawer-test.mp4` 与 `drawer-test.m3u` 已删除；用户级诊断环境变量已恢复为空。
- FluxHub 0.6.71 进程 105656 保留运行（未置顶），用户从 WorkBuddy 外部 Explorer 正常启动可避开注入。
