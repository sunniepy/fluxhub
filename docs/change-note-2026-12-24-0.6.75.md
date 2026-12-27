# FluxHub 0.6.75

- 版本：0.6.74 → 0.6.75（patch）。
- 主题：收尾审计——模态命令严格串行化、Esc 统一关闭三类抽屉、探针与进度文档补全。
- 状态：已发布、用户级覆盖安装、真机复核通过。

## 审计发现与修复

### 1. 模态命令此前只是“发起有序”，不是“执行有序”

`host_command` 是 Tauri 异步命令，多次 `invoke` 不保证跨调用执行顺序。0.6.73/0.6.74 的抽屉 effect 虽然按 `pause → video_hidden` 的源码顺序调用，但快速开合时旧命令可能反序落到新状态上。

修复：在 `PlayerView.svelte` 增加单条 `modalCommandChain: Promise<void>`，所有抽屉相关 `pause` / `video_hidden` 命令统一入链、`await` 后下一条。最终保证：

- 打开：`pause:true` 完成后才 `video_hidden:true`。
- 关闭：`video_hidden:false` 完成后才 `pause:false`。
- 快速开合：命令按入链顺序执行，最终状态一致，不会旧隐藏命令覆盖新恢复。

### 2. Esc 只能关闭说明抽屉

原 `onKey` 只为 `helpOpen` 处理 Escape，ASR / 语音抽屉只能点按钮或遮罩。修复为统一按层关闭：

1. `helpOpen`
2. `asrOpen`
3. `voiceOpen`

多个抽屉共存时逐层关闭，只有最后一个关闭才触发 `modalOpen` 下降沿并恢复播放；其余播放器快捷键仍让位给模态层。

### 3. 探针补强

`scripts/probe-windows-contract.mjs` 新增/调整：

- `drawer commands serialize through one promise chain`：锁定单 Promise 链与 `await bridge.sendCommand`。
- `escape closes any drawer before player shortcuts`：锁定 help/asr/voice 三层 Escape 分支。

`probe:win` **114/0 → 115/0**；`probe:playlist` ALL PASS。

### 4. 文档遗留清理

- `.delivery-progress.md` 删除“用户级已装仍为 0.6.71”“P1 待定修复方案”等过期当前态，改为历史记录/已关闭。
- 探针计数约定更新为当前 115/0。
- `change-note-2026-12-24-0.6.72.md` 的“下一步”改为意见 1/2 已闭环。

## 验证与发布

- `npm run check`：tsc + vite build 通过，无警告。
- 发布门禁 5/5 PASS：frontend、`probe:win` **115/0**、`probe:playlist` ALL PASS、MSI build、stale MSI removed；`failed=0`。
- MSI：`windows-shell/target/release/bundle/msi/FluxHub_0.6.75_x64_en-US.msi`（95.06 MiB），SHA-256 `1C2506456986791DC341AC68FB7833841C7A4A65CFBF4CF6FAB8BC8FE7629DC0`。
- 用户级覆盖安装：8 checks 全 PASS，安装 exe `441DBD1052114E1A943E77184DBEC9F7A97B377B749B99FA0C7096DC43EE6DB7`，与 MSI payload 一致；源码/安装记录/MSI 三方一致。
- Explorer 启动 PID **7388**（诊断参数 `--no-sandbox` 下 `setup ready`，无 ERROR/panic；用户环境变量已恢复为空）。

## 真机复核结论：通过 ✅

测试片：2 分钟带音轨本地 MP4；证据 `docs/ui-audit-0.6.41/verify-0.6.75/075-*.png`。

| 场景 | 结果 |
| --- | --- |
| 打开说明抽屉 | pill `已暂停`；日志顺序严格为 `暂停状态设置 value=true` → `视频子窗 隐藏` |
| 关闭说明抽屉 | pill 回 `播放中`；日志顺序严格为 `视频子窗 恢复` → `暂停状态设置 value=false` |
| 打开音频转译抽屉 | pill `已暂停`；同样先暂停后隐藏 |
| 关闭音频转译抽屉 | pill 回 `播放中`；同样先恢复画面后恢复播放 |
| 命令次数 | 两个开合周期共 8 条命令，无重复、无缺漏、无反序 |

Esc 三层关闭由 `probe:win` 静态契约锁定；真机使用 UIA 按钮复核实机命令链与状态恢复，未重复发送键盘事件。

## 收尾

- 已停播、清空测试列表、取消置顶、删除 `.tmp-verify/drawer-test.mp4|m3u` 与临时 `uia-after.png`。
- 无 mpv/ffmpeg 残留，FluxHub 0.6.75 PID 7388 保留运行。
