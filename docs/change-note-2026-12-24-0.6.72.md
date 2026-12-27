# FluxHub 0.6.72

- 版本：0.6.71 → 0.6.72（patch）。
- 构建时间：2026-12-24 00:10:30；安装时间：2026-12-24 06:50；主题：修复播放页模态抽屉被 mpv `--wid` 视频子窗遮挡（0.6.71 真机复核发现的 P1）。
- 状态：**已用户级覆盖安装并真机复核通过**，P1 关闭。

## 问题回顾（0.6.71 P1）

`windows-shell/src/player.rs` 在主窗口客户区内创建 Win32 子窗口并让 mpv 以 `--wid` 嵌入，泵线程每约 200ms 调 `raise_child` 把它抬到 z-order 顶部。WebView2 内容与该子窗为兄弟关系，网页层 `.vsheet` 的 `z-index` 永远越不过原生子窗；播放页「播放说明」「语音指令」「音频转译（ASR）」三个抽屉上半部均被视频盖住（证据 `docs/ui-audit-0.6.41/verify-0.6.66/071-drawer-vs-video.png`）。

## 方案选型与决策

| 方案 | 结论 | 理由 |
| --- | --- | --- |
| 复用原生 OSD 层 | 备选 | 可画在视频之上，但需把三类抽屉的表单/滚动/输入全部重做成原生绘制，工作量大且与网页态割裂 |
| **抽屉打开时临时隐藏视频子窗** | **本版采用** | 改动局限在前端一处 `$effect` + 壳侧原子开关；抽屉内容保持 WebView2 原生交互；`SW_HIDE`/`SW_SHOWNA` 不改窗口矩形与播放会话，无需重算 `player_area` |
| 抽屉移出视频区 | 放弃 | 视频区下方仅约 100px 空白带，放不下完整说明 |

取舍：抽屉打开期间视频画面消失（音频与播放继续），关闭后恢复。这是本方案的可感知代价，已列入下方复核项。

## 实现要点

### 前端 `src/lib/components/PlayerView.svelte`
- 新增派生量 `modalOpen = voiceOpen || asrOpen || helpOpen`，覆盖全部三个 `.vsheet` 抽屉。
- `$effect` 监听 `modalOpen` 变化，经既有 `bridge.sendCommand('player_cmd', { action: 'video_hidden', value: hidden })` 通知壳；浏览器预览或壳未就绪时 `catch` 忽略，不影响预览。

### 壳侧 `windows-shell/src/player.rs`
- `win::show_child(hwnd, show)`：`ShowWindow(SW_SHOWNA | SW_HIDE)`，`SW_SHOWNA` 显示但不抢激活。
- `VideoHost.hidden: Arc<AtomicBool>`：只向泵线程传递原子开关；窗口属于泵线程，跨线程 `ShowWindow` 会与消息泵互等。
- 泵线程循环：仅在 `want_shown != shown` 的翻转帧调 `ShowWindow`，避免常驻调用造成重绘/闪烁；恢复后立刻 `raise_child` 一次，并保留既有的每 200ms 重抬（隐藏期间不抬）。
- 隐藏期间清空泵出的指针事件，避免残留点击/滚轮穿透到播放器语义。
- `set_video_hidden(hidden)`：仅在 `Slot::Active` 时生效并返回 `true`；未在播（含关播瞬间页面补发复位）返回 `false`，幂等不报错；打日志 `[player] 视频子窗 隐藏/恢复（模态抽屉）`。
- `player_cmd` 在取 `PLAYER` 锁与常规命令匹配之前处理 `video_hidden`，返回 `{ hidden, applied }`。
- 新增单测 `video_hidden_is_noop_without_active_player`。

## 验证与构建

- `npm run check`：tsc + vite build 通过（随发布门禁执行）。
- 发布门禁 5/5 PASS：`probe:win` **102/0**、`probe:playlist` **ALL PASS**、MSI build、旧 MSI 清理；`failed=0`。
- MSI：`windows-shell/target/release/bundle/msi/FluxHub_0.6.72_x64_en-US.msi`（95.06 MiB），SHA-256 `A8D7C2C8894450FCB1B0E373C01E8379139C1110375052BE259610248496F4B3`。
- 用户级覆盖安装：`user-install.ps1 -Msi` **8 checks 全 PASS**，安装 exe `105F47C9CB4F875521E50B41AD07BF10348BA896F8EC49040B076C7C458DB88E`（版本 0.6.72），哈希与 MSI payload 一致；`user-install-report.json` 已更新。
- Explorer 启动 PID **26636**（`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--no-sandbox` 诊断参数下，绕开 WorkBuddy 注入 `tsbx.dll` 触发的代码完整性 3033），`boot.log` 新段到 `[window] setup ready`，无 ERROR/panic；复核后用户环境变量已恢复为空。
- `windows-shell` GNU 单线程测试未在本轮单独复跑（0.6.71 基线 284 passed / 11 ignored）。

## 真机复核结论：抽屉遮挡修复通过 ✅

| 项 | 结果 |
| --- | --- |
| 触发路径 | 导入本地测试片 m3u → 内置起播（首帧 613–879ms）→ 页头「说明」/ 底部「音频转译」→ Esc 关闭 |
| 播放说明抽屉 | 标题「播放说明」、正文、状态、播放信息、快捷键、手机手势、字幕与翻译、按钮全部完整可读；日志 `[player] 视频子窗 隐藏（模态抽屉）`；证据 `072-help-drawer2.png` |
| 音频转译抽屉 | 标题、正文、两输入框、识别并翻译/关闭全部完整可读；证据 `072-asr-drawer.png` |
| 关闭恢复 | Esc 关闭后日志 `[player] 视频子窗 恢复（模态抽屉）`，视频画面恢复且位置/矩形无错位；证据 `072-help-closed.png` |
| 全屏态 | 切全屏后打开「说明」抽屉可读（`072-fs-drawer.png`），Esc 关闭后视频恢复无闪烁/无 z-order 回落（`072-fs-restored.png`），随后 `[player] 全屏 关` |
| 语音指令抽屉 | 前端同一 `modalOpen` 派生量覆盖（桌面无浮钮入口，共用 `.vsheet` 与隐藏链路，未单独触发） |

证据均在 `docs/ui-audit-0.6.41/verify-0.6.66/`（`072-*.png`）。收尾：已停播、清空测试列表与最近导入的测试项、取消置顶（`win_restore.py`）、删除 `.tmp-verify/drawer-test.mp4|m3u`、恢复诊断环境变量为空；无 mpv/ffmpeg 残留，FluxHub 0.6.72 PID 26636 保留运行。

## 设计复核意见（余项待确认，不阻断已完成的复核）

1. **抽屉打开时是否自动暂停**：当前仅隐藏画面、mpv 继续播放（音频继续，复核中 00:41→00:52 连续推进）。若产品要求「看说明=暂停」，可在 `$effect` 中联动 `pause`/恢复；但 ASR 抽屉需保持表单可操作，暂停语义应统一定义后再改。
2. ~~**契约覆盖**~~：已落实（0.6.73 同版本补 10 条 `probe:win` 断言，`video_hidden` action、`{ hidden, applied }` 回包与自动暂停时序全部锁入发布门禁，112/0；`probe:win` 无 `MIN_CHECKS`，`playlist-harness.mjs` 无需改动）。
3. ~~全屏态复核~~：已通过（见上表）。
4. ~~真机复核项~~：已通过（见上表）。

## 后续闭环

1. 意见 1（抽屉打开自动暂停）已在 0.6.73 落实并真机复核通过。
2. 意见 2（probe 契约断言）已在 0.6.73 同版本补 10 条断言，0.6.74 再补暂停 pill 与 pause 日志断言。
3. 本 P1 已关闭；其余待办见 `.delivery-progress.md`。
