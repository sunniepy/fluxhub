# FluxHub 0.6.74

- 版本：0.6.73 → 0.6.74（patch）。
- 主题：暂停时页头 pill 显示「已暂停」+ `pause` 命令日志 + 真机复核模态抽屉防重复触发。
- 状态：已发布、用户级覆盖安装、真机复核通过。

## 改动

### 1. 页头状态 pill 如实反映暂停

`src/lib/components/PlayerView.svelte` 的 `statusText` 在 `ready` 分支读取引擎快照 `state.paused`：

- 播放中：`已暂停` 不再误报 `播放中`。
- 恢复播放：回到 `播放中`。
- 状态优先级保持不变：`出错 > 恢复中 > 已结束 > 已暂停/播放中 > 载入中`。
- 播放说明抽屉中的状态清单同步补上 `已暂停`。

### 2. `pause` 命令增加可审计日志

`windows-shell/src/player.rs` 的 `player_cmd` 对显式 `pause` 命令记录：

```text
[player] 暂停状态设置 value=true|false
```

抽屉自动暂停/恢复与后续防重复触发复核均以此日志为准；`toggle` 命令行为不变。

### 3. `probe:win` 新增 2 条断言

`scripts/probe-windows-contract.mjs` 在 `video_hidden` 契约组中新增：

- `paused header pill reflects engine paused state`：锁定 `statusText` 的暂停分支与状态优先级。
- `pause command logs value for duplicate-trigger audit`：锁定 `pause` 日志与 `EngineCommand::Pause(on)` 下发。

`probe:win` **112/0 → 114/0**；`probe:playlist` 仍 ALL PASS。

## 验证与发布

- `npm run check`：tsc + vite build 通过，无警告。
- 发布门禁 5/5 PASS：frontend、`probe:win` **114/0**、`probe:playlist` ALL PASS、MSI build、stale MSI removed；`failed=0`。
- 最终 MSI：`windows-shell/target/release/bundle/msi/FluxHub_0.6.74_x64_en-US.msi`（95.06 MiB），SHA-256 `F0FC96BEDD75AF78EA2BD6D9F52E58D7878DEC8387CDC044B3576BC216D93AD6`。
- 用户级覆盖安装：8 checks 全 PASS，安装 exe `93532E8A5D42099F6C263D2F07E42235C48AA942129CAC94F355AE76B6A0B246`，与 MSI payload 一致；源码/安装记录/MSI 三方一致。
- Explorer 启动 PID **31928**（诊断参数 `--no-sandbox` 下 `setup ready`，无 ERROR/panic；用户环境变量已恢复为空）。

## 真机复核结论：通过 ✅

测试片：3 分钟带音轨本地 MP4；证据 `docs/ui-audit-0.6.41/verify-0.6.74/074-*.png`。

| 场景 | 结果 |
| --- | --- |
| 手动暂停 | 页头 pill 显示 `已暂停`，进度停在 `00:22`；证据 `074-manual-paused.png` |
| 手动恢复 | pill 回到 `播放中`，进度继续；证据 `074-manual-resumed.png` |
| 播放中打开说明抽屉 | pill 显示 `已暂停`；日志恰好 1 条 `暂停状态设置 value=true` + 1 条 `视频子窗 隐藏` |
| 关闭说明抽屉 | pill 恢复 `播放中`；日志恰好 1 条 `视频子窗 恢复` + 1 条 `暂停状态设置 value=false` |
| 连续 3 次开合 | 每次均恰好上述 2 条命令，无重复下发 |
| 说明抽屉打开期间再打开音频转译 | 两个抽屉共存时 `modalOpen` 保持 true，日志不新增，pill 保持 `已暂停` |
| 先关说明、再关音频转译 | 关说明时不恢复；关闭最后一个抽屉时才恰好恢复一次，pill 回 `播放中` |

日志复核区间为 `boot.log` 中 `===== fluxhub start pid=12852 =====` 之后：3 个开合周期各 4 条命令，共 12 条；抽屉切换未产生额外命令。最终同版本重建后 PID 31928 仅做启动级核对，运行期逻辑与真机复核版本一致。

## 收尾

- 已停播、清空测试列表（测试项未残留）、取消置顶、删除 `.tmp-verify/drawer-test.mp4|m3u` 与临时 `uia-after.png`。
- 无 mpv/ffmpeg 残留，FluxHub 0.6.74 PID 31928 保留运行。
- 0.6.73 记录的「暂停时页头 pill 仍显示播放中」展示细节已在本版关闭。
