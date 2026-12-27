# FluxHub 0.6.66 PCM 实时落盘修复（2026-12-22）

## 修复内容

问题：`voice_start` 与 `asr_stream::PcmTailSource` 使用 FFmpeg 将 dshow 音频写入裸 PCM 文件，但未启用包刷新。FFmpeg 默认缓冲可导致文件在录制期间长期为 0 字节，进程被取消或强杀时已采集音频丢失。

改动：

- `windows-shell/src/asr.rs:1253-1265`：新增共享函数 `pcm_out_args(sample_rate)`，统一输出 `-ar/-ac/-f s16le/-flush_packets 1`。
- `windows-shell/src/asr.rs:2054`：语音键录音改用共享参数。
- `windows-shell/src/asr_stream.rs:492`：连续 ASR 采集改用共享参数。
- `windows-shell/src/asr.rs:2367-2394`：新增回归测试 `pcm_out_args_flush_packets_so_pcm_lands_on_disk_live`，同时断言两个采集入口使用共享函数。

## 验证结果

真实 FFmpeg + dshow 麦克风「麦克风 (USBAudio2.0)」，生产同款参数：

| 场景 | 结果 |
|---|---|
| 带 `-flush_packets 1`，正常录制 4 秒 | 文件持续增长，最终 124128 B |
| 带 `-flush_packets 1`，录制中强杀 | 强杀后文件 175968 B，尾部保留 |
| 不带 `-flush_packets 1`，录制中强杀 | 文件全程 0 B，稳定复现旧问题 |

自动检查：

- 新增回归测试：1 passed；临时移除参数后 FAILED，恢复后通过。
- GNU 全量测试单线程：243 passed / 0 failed / 11 ignored。
- 全量默认并发：243 passed 一次通过；另一次 240 passed / 3 failed，失败均为既有 `ai_summary` 全局窗口测试污染，单线程 6 passed，与本改动无关。
- `npm run check`：TypeScript 检查与 Vite 构建通过。
- 积木护栏：91/100，与基线持平；唯一 P0 为未改动的 `scripts/playlist-probe.mjs`。

完整 QA 记录：`E:/AI/.workbuddy/tmp/qa-verify-pcm-flush-20261222.md`。

## 边界与后续

- 本次仅修改源码与测试，未升级版本、未打包、未安装。
- 未在产品 UI 内实际触发语音键；命令行已复刻生产同款 FFmpeg 参数。
- 未覆盖超过 10 秒的长录音及多实例并发录音。
- 建议下一轮先重建安装，再在产品内复核短按、按住和直播字幕三条路径。
