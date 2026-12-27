# FluxHub 0.6.76

- 版本：0.6.75 → 0.6.76（patch）。
- 主题：**通用语音播报 P0-A 落地**——SAPI Adapter 真实退出码/实例音量/熔断 + 单线程 Action Executor 与策略门禁。
- 依据：`docs/FluxHub-通用语音播报-技术详设-v1.0.docx` §3.2 / §4.1 / §4.3 / §5.1 / §5.3 / §7（P0-A）。
- 默认行为不变：**无新增自动播报**，未接入设置页试听入口；`com.acme.tts` 未启用时仍拒绝发声。

## 本版改动

| 文件 | 改动 |
| --- | --- |
| `windows-shell/src/tts.rs`（改造） | 新增实例播报音量 `$s.Volume = <0..100>`（默认 80，与播放器 ducking 分离，D12）；`Runtime` 增 `runId / volume / timeoutMs / lastOutcome / lastExitCode / consecutiveFailures / circuitUntilMs / unavailableReason`；`reap_locked` 消费 `ExitStatus`，区分 `completed / failed / timeout / external_stop`，仅 `completed` 更新业务完成态；连续失败 3 次熔断 30 秒，`reset_circuit` 供试听重新探测；`status()` 的 `available` 由插件启用、最近退出码与熔断合成，新增 `exitCode / lastOutcome / unavailableReason / circuitUntilMs / runId`；`speak_raw` 不隐式杀旧进程，须由执行器先发 Stop；启动与退出清本进程遗留 `fluxhub-tts-*.txt`。 |
| `windows-shell/src/announce.rs`（新增） | `AnnouncementRequest` / `Priority` / `Decision` / `Action{Duck,Speak,Stop,Restore,Clear}`；纯策略 `Scheduler`（可注入 `PolicyEnv` 单测）实现同 eventKey 3 秒去重、普通通知每分钟 3 条上限（超限只留最新）、队列容量 2 与同级替换、P0/P1/P2 优先级与 D09 首期不抢占（等待当前句结束最长 3 秒，超时丢弃记 `waitMs`）；单条 `mpsc` + 专用线程 `fluxhub-announce-exec` 严格串行执行，动作执行前二次校验 `requestId / epoch / volumeVersion / cancelled`，过期丢弃记 `staleAction`；结构化日志固定字段齐备且不记播报原文。P0-A 的 `Duck/Restore` 仅建立动作链并记 `deferredToVolumeController`，不写播放器音量。 |
| `windows-shell/src/main.rs` | 注册 `announcement_enqueue / announcement_cancel / announcement_status / announcement_test`；`tts_stop` 先 `announce::cancel_all()` 再 `tts_queue::stop()` 再 `tts::stop()`；启动即 `announce::init()` 清孤儿临时文本并起执行器；`RunEvent::Exit` 顺序 `announce::shutdown → tts_queue::shutdown → tts::shutdown → player::shutdown_from_app`。 |
| `scripts/probe-windows-contract.mjs` | 新增第 10 组 10 条 P0-A 契约断言（`probe:win` 115/0 → **125/0**），锁住命令注册、关闭/退出顺序、`$s.Volume`、`ExitStatus` 四类结果、熔断合成、单线程执行器、去重/限流/不抢占、过时动作与日志字段、Duck 委托边界。 |

## 验证

- `windows-shell` GNU 单线程单测：**295 passed / 0 failed / 11 ignored**（基线 284/11，新增 8 条 announce 策略单测 + 3 条 tts 音量/退出码/熔断单测）；`fluxdown::real_hls_download_with_local_ffmpeg_completes` 首次偶发红，重跑全绿。
- 内核 lib `--no-default-features`：**320 passed / 0 failed**；`npm run check` 通过；`probe:playlist` ALL PASS；`probe:win` **125/0**；改动文件 `cargo clippy` 零告警。
- 发布门禁 5/5 PASS，MSI `FluxHub_0.6.76_x64_en-US.msi`（95.12 MiB）SHA-256 `ECC6308C4E98A286EAC07EB8A1ECD643F23560B36574A74CFCE180A8C017C6CB`。
- 用户级覆盖安装 8 checks 全 PASS，安装 exe SHA-256 `7CC670693CF2B8669F972E902A3F4297CEF1C3E5B446CD41E041CF73BFEA1058`，源码/安装记录/MSI 三方一致。
- Explorer 启动 PID **37200**（临时诊断参数 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--no-sandbox`，`boot.log` 新段 `[window] setup ready`，ERROR/panic=0；环境变量已恢复为空）。

## 边界与下一步

- P0-A 退出条件满足：策略单测通过、`tts_status` 返回真实退出码/熔断/可用性、执行器保证无重叠发声；**未做真机扬声器试听**（设置页试听入口与真机 A01–A20 属 P0-C）。
- 下一步 **P0-B**：唯一 Volume Controller（`volumeVersion` + `remote.ts` / `tts_queue.rs` 接入）、`voice_session_update` 与 captureDrain 300ms / cooldown 150ms、解除 `Duck/Restore` 委托并补 `probe:win` 接线断言。
- 再下一步 **P0-C**：`voice.announcements` 设置迁移、试听与熔断真机验收；P1 内容会话注册表与句级抢占恢复仍独立排期。
- 回退：`voice.announcements.enabled=false`（P0-C 接入后）或回退安装 0.6.75。
