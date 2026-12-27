# FluxHub 0.6.73

- 版本：0.6.72 → 0.6.73（patch）。
- 主题：落实 0.6.72 设计复核意见 1——**模态抽屉打开自动暂停、关闭按打开前状态恢复**。
- 状态：已发布并用户级覆盖安装、真机复核通过。

## 设计决策

仅改 `src/lib/components/PlayerView.svelte`（壳侧零改动，复用 `player_cmd` 既有 `pause` 与 `video_hidden`）。

| 决策 | 实现 | 理由 |
| --- | --- | --- |
| 只响应 `modalOpen` 边沿 | `lastModalOpen` 记录上次状态，`hidden === lastModalOpen` 直接返回 | 抽屉间切换不重复暂停/恢复，避免抖动 |
| 不因状态同步重跑 | `untrack` 读 `state.paused` / `ready` / `ended` / `error` | `pause:true` 生效后 `state.paused` 变 true，若被 effect 追踪会重跑并重复下发命令 |
| 保守判断打开前是否在播 | `!ended && !error && (state ? !state.paused : ready)` | 已暂停/已结束/出错不记恢复；快照未到但已起播（`ready`）按在播处理 |
| 恢复条件二次确认 | 关闭时 `resumeOnClose && !ended && !error` 才发 `pause:false` | 抽屉打开期间播放自然结束/出错/关播时不误启动 |
| 命令顺序 | 打开：`pause:true` → `video_hidden:true`；关闭：`video_hidden:false` → `pause:false` | 先停画面再隐藏；先恢复子窗再恢复播，避免声音先起、画面后出 |
| 不走 `send()` 包装 | 直接 `bridge.sendCommand(...).catch(() => {})` | `send()` 失败会弹「命令失败」红字；未在播/关播瞬间补发复位应静默忽略 |
| 模态期间快捷键让位 | `onKey` 在 `helpOpen` 的 Escape 分支后加 `if (modalOpen) return;` | 防止空格/箭头/F 在画面隐藏时偷偷改变播放状态、破坏自动暂停语义 |
| 挂载/卸载无冗余命令 | 初始化时 `hidden=false === lastModalOpen`，不发复位 | 0.6.72 起播时日志里那条多余的「视频子窗 恢复」不再出现 |

## 验证与发布

- `npm run check`：tsc + vite build 通过，无警告（193 modules，index 623.51 kB / gzip 195.84 kB）。
- 发布门禁 5/5 PASS：`probe:win` **102/0**（同版本补契约断言后 **112/0**）、`probe:playlist` **ALL PASS**、`failed=0`。
- MSI：`windows-shell/target/release/bundle/msi/FluxHub_0.6.73_x64_en-US.msi`（95.06 MiB），SHA-256 `D4D510889EED7AC3A62AB0BF611E99806F7AB9662A2D01C95040CECA9A213C13`（07:18 同版本重建后为 `16E948F225202F8BFFA5D8F2F417DAE3E7397AA1706D2E2EE8F0B0E5FC14B335`）。
- 用户级覆盖安装：8 checks 全 PASS，安装 exe `B6CAC605FCE8661F71E37339985F0B35530C83DF9131019A8CA1BAB7109FF8F0`（07:19 同版本重装后为 `818E78379A7A321486381B13C4AE9B4CC1414EA96961B04F7DB1D764BF80E03E`），哈希与 MSI payload 一致。
- Explorer 启动 PID **29676**（07:19 同版本重装后 PID **25052**；诊断参数 `--no-sandbox` 下 `setup ready`，无 ERROR/panic；复核后用户环境变量已恢复为空）。

## 真机复核结论：通过 ✅

测试片：3 分钟带音轨本地 MP4；证据 `docs/ui-audit-0.6.41/verify-0.6.66/073-*.png`。

| 场景 | 结果 |
| --- | --- |
| 播放中打开「说明」抽屉 | 自动暂停：左下按钮变 ▶，进度冻结在 `00:39`；间隔 2s 两张截图逐像素一致；抽屉上半部仍完整可读；日志 `[player] 视频子窗 隐藏（模态抽屉）`。证据 `073-drawer-paused1.png` / `073-drawer-paused2.png` |
| Esc 关闭抽屉 | 自动恢复：按钮回 ‖，进度 `00:39 → 00:41 → 00:45` 连续推进，视频无错位；日志 `[player] 视频子窗 恢复（模态抽屉）`。证据 `073-resumed1.png` / `073-resumed2.png` |
| 打开前已手动暂停 | 打开抽屉、模态期间按空格、Esc 关闭后仍保持暂停（▶，`01:04` 未推进），不误恢复播放。证据 `073-manual-paused.png` / `073-modal-space.png` / `073-manual-paused-after.png` |

**已知展示细节（非 0.6.73 回归，已在 0.6.74 关闭）**：暂停时页头状态 pill 仍显示「播放中」——`statusText` 由 `ready` 决定，手动暂停时也是同样表现。0.6.74 已改为按 `state.paused` 显示「已暂停」并补探针断言，见 `docs/change-note-2026-12-24-0.6.74.md`。

## 收尾与下一步

- 收尾：已停播、清空测试列表与最近导入测试项、取消置顶、删除 `.tmp-verify/drawer-test.mp4|m3u` 与临时截图、恢复诊断环境变量为空；无 mpv/ffmpeg 残留，FluxHub 0.6.73 PID 29676 保留运行。
## 同版本补契约断言（07:18 重建 / 07:19 覆盖安装，落实 0.6.72 意见 2）

仅改 `scripts/probe-windows-contract.mjs`，新增第 9 组 **10 条**静态契约断言（`probe:win` 102/0 → **112/0**），把 0.6.72/0.6.73 的前后端链路锁进发布门禁：

| 断言 | 锁定内容 |
| --- | --- |
| `video_hidden handled before PLAYER lock` | `player_cmd` 在取 `PLAYER` 锁前分流 `video_hidden`，未在播也能回包 |
| `video_hidden reads bool value and replies hidden/applied` | 读 `args.value` 布尔，回包 `{ hidden, applied }` |
| `set_video_hidden only applies to active session` | 仅 `Slot::Active` 生效，其余返回 `false`（幂等 no-op） |
| `video pump toggles SW_HIDE/SW_SHOWNA on atomic flag` | `VideoHost.hidden: Arc<AtomicBool>` + 泵线程翻转帧 `show_child` |
| `video_hidden has no-active-player unit test` | 壳侧单测覆盖无在播会话 |
| `frontend modalOpen covers all three drawers` | `voiceOpen \|\| asrOpen \|\| helpOpen` |
| `frontend sends video_hidden only on modal edge` | `lastModalOpen` 边沿触发，抽屉间切换不重复下发 |
| `drawer open auto-pauses and restores prior playing state` | `untrack` + `resumeOnClose` + 关闭时 `!ended && !error` 二次确认 |
| `drawer command order avoids sound before picture` | 开：`pause:true` → `video_hidden:true`；关：`video_hidden:false` → `pause:false` |
| `drawer modal suppresses player shortcuts` | `onKey` 模态让位，Escape 关说明优先 |

计数约定核对：`probe:win` 是逐条静态枚举、无 `MIN_CHECKS` 下限；`scripts/probe/playlist-harness.mjs` 的 `MIN_CHECKS=137` 只约束 `probe:playlist`，本轮无需改动。`release.ps1 -Bump none -SkipInstall` 5 gates 全 PASS（probe:win 112/0、probe:playlist ALL PASS），同版本 MSI 哈希 `16E948F2…14B335`；`user-install.ps1` 8 checks 全 PASS，安装 exe `818E7837…80E03E`；Explorer 启动 PID **25052**、`boot.log setup ready`、无 ERROR/panic，诊断环境变量已恢复为空。运行期源码未变，无需再次真机播放复核。
