# FluxHub 0.6.66 语音键 P0-A 变更说明（2026-12-22）

## 目标

修复语音轮次、取消和统一收尾问题，确保旧录音、旧停止请求、旧语义结果不会影响新一轮或换台后的播放。

## 壳侧改动

- `windows-shell/src/asr.rs`：新增独立 `VOICE_EPOCH`，不复用播放代次；会话保存 epoch；start 回包携带 `voiceId/voiceEpoch`。
- `voice_stop`、tap 自动收尾：锁内先校验 id/epoch，再取走会话；旧 stop 不会误取新会话。识别前、识别后、语义路由前均复核令牌。
- `voice_cancel`：锁内先判过期请求；旧 id/旧 epoch 一律不递增纪元、不停止新会话。无会话时也校验 id 是否为最新一轮，避免旧取消作废在途识别。
- 所有终态回包统一携带 `voiceId/voiceEpoch`；失效结果返回 `cancelled`、`recognized:false`、`action:null`、`semanticPending:false`。
- `windows-shell/src/ai_voice.rs`：推理去重、提交和事件下发均校验 id/epoch/播放代次；失效结果只记 stale，不发 `voice.intent`。
- `windows-shell/src/main.rs`：`play_open` 前取消语音。
- `windows-shell/src/player.rs`：load/stop 前取消语音。
- `windows-shell/src/remote_keys.rs`：钩子最长按住时间由 30 秒对齐为壳层 20 秒。

## 前端改动

- `src/lib/stores/remote.ts`：引入 `starting/listening/recognizing/awaiting-intent` 显式阶段；`finalizeVoice` 作为唯一收尾出口。
- 启动、停止、取消、看门狗结束、语义结果全部带轮次令牌；旧事件不得覆盖新 OSD，旧 intent 不得执行动作。
- 取消覆盖准备、监听、识别和等待语义四阶段；空语义动作也会正常收尾。
- 换台、换片、停播、卸载和播放器关闭先取消语音；duck 恢复保留轮次守卫且幂等。
- `App.svelte`、`PlayerView.svelte`、`PlaylistImport.svelte`、`DownloadPanel.svelte` 的播放入口先取消在途语音。

## 验证结果

- 语音测试：42 passed / 0 failed / 1 ignored。
- GNU 全量单线程：253 passed / 0 failed / 11 ignored。
- 默认并发：最终复跑 253 passed；此前出现 1 条既有 `ai_summary` 偶发红，重跑即绿，单线程不红。
- `npm run check`：TypeScript 检查与 Vite 构建通过。
- `windows-shell/src` 积木护栏：100/100。
- `src + scripts` 护栏：91/100，与基线持平；唯一 P0 为未改动的 `scripts/playlist-probe.mjs`。

完整 QA 记录：`E:/AI/.workbuddy/tmp/fluxhub-voice-p0a-qa-20261222.md`。

## 遗留与边界

- P2：启动取消窗口内快速再按一次，可能提示“正在处理上一个语音”；无数据丢失。
- P2：旧壳无 id 的兜底取消仍使用无参 `asr_voice_cancel`。
- 既有 `ai_summary` 测试共享全局状态，默认并发偶发失败，建议后续加串行锁。
- 未进行真机 GUI、Win+H 物理按压、看门狗真实计时和多遥控器并发验证。
- 本轮未升级版本、未打包、未安装、未初始化 Git、未触碰密钥或数据库。
