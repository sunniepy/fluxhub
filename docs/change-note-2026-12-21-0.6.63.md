# 0.6.63 变更说明 —— 遥控语音键 P0：会话看门狗 + 取消路径

日期：2026-12-21 ｜ 基线：0.6.62 ｜ 设计依据：`docs/design-voice-key-2026-12-21.md` §5（P0-1、P0-2）

## 改了什么

语音键此前只有「按下起录 / 松开停止并识别」一条直路：`Voice up` 丢失时 FFmpeg 一直录、`VOICE` 单例永远占着（之后每次按下都报「已在录音中」，只能重启）；聆听中也没有任何取消手段，识别中再按语音键被静默吞掉。本次把这条链路的两个必做兜底补齐，不触碰识别/仲裁算法，不新增 crate。

### P0-1 会话看门狗（`windows-shell/src/asr.rs`）

- `VoiceSession` 扩字段：`id`（会话 token，单调递增）、`ended`、`ended_reason`、`ended_at`。
- `voice_start` 起录即挂看门狗线程（200ms 轮询，随会话结束自然退出）：按住超过 `VOICE_MAX_HOLD_MS = 20s` 自动停采集（kill+wait FFmpeg）、置 `ended`、推白名单事件 `voice.ended {id, reason:"timeout", durationMs}`；随后宽限 `VOICE_REAP_GRACE_MS = 8s` 等前端来取结果，到期无人取走则删临时 PCM 并释放单例（日志 `voice_reaped`）。
- 决策逻辑抽成纯函数 `voice_watch_step(id, now, max_hold, grace) -> VoiceWatch{Continue|Exit|TimedOut|Reaped}`，时钟由参数传入，单测可把时间拨快验证「未到点不动 → 到点停采集留 PCM → 宽限内继续等 → 期满回收删 PCM → 下一步退出」与「旧轮 id 的残留线程不得误停新一轮」。
- 新一轮按下时若旧会话处于「已自动收尾但没人取走」状态，直接顶掉（删旧 PCM，日志 `voice_supersede`），不再报「已在录音中」。
- `voice_stop` 支持取走 `ended` 会话；找不到会话时由原来的 `Err(...)` 改为同形结构化回包 `code:"no-session"`（`voice_no_session_reply()`），前端不把它当异常弹「识别失败」。
- `voice_start` / `voice_stop` 回包新增 `id`（`voice_start` 另带 `maxMs`）。
- 白名单 `live_state::LIVE_TOPICS` 增 `voice.ended`（`ai_voice` 的 `voice.intent` 等不动）；`asr_stream` 白名单断言同步。

### P0-2 取消路径（`asr.rs` / `main.rs` / `remote.ts`）

- 新增宿主命令 `asr_voice_cancel {}`：停采集、删临时 PCM、不识别、释放单例；没有会话时幂等返回 `{ok:true, cancelled:false}`（取消晚到不弹错）。
- 前端 `remote.ts`：
  - 聆听中按 **菜单键（ContextMenu/Apps）/ Esc / 返回（BrowserBack，仅 2.4G 上报）** = 取消：DOM `onKeyDown` 与 `remote:key` 订阅两处均在页面/宿主之前拦下（`preventDefault`），取消时被吞掉的菜单抬起不再结算（`voiceSwallowUp`），不会取消完又弹一次菜单。
  - 取消先等 `asr_voice_start` 落地再发 `asr_voice_cancel`（避免取消跑在起录前面留下无人管的会话），随后 OSD transient「已取消」。
  - 轮次号 `voiceRound`：每次开始/取消 +1，`asr_voice_stop` 旧回包晚到时直接丢弃，不覆盖当前 OSD；识别中再按语音键可正常开启新一轮（旧结果作废）；`voice.ended` 按 `voiceId` 对轮，只收当前会话的事件。
  - 收到 `voice.ended`（看门狗超时）：前端替用户「松手」调 `asr_voice_stop` 取已录结果识别并落地；之后的 `Voice up` 不再重复识别。
  - 聆听 OSD 改为先 `clearOsd('voice')` 再登记 sticky：修复「上一轮『正在识别…』transient 尚在屏时新一轮按下，D22 下 sticky 底图不打断 transient，屏上仍显示『正在识别…』」。
- `main.rs`：`asr_voice_start` 改为传 `&app`（看门狗要 emit 事件），新增 `asr_voice_cancel`。

## 验证

| 项 | 结果 |
|---|---|
| `windows-shell` 单测（GNU 工具链） | **225 passed / 0 failed / 11 ignored**（+5：`stop_voice_child_reaps_child_and_is_idempotent`、`voice_cancel_frees_session_removes_pcm_and_is_idempotent`、`voice_watchdog_times_out_then_reaps`、`voice_watchdog_exits_when_session_gone_or_replaced`、`voice_stop_no_session_reply_is_structured`；全局 `VOICE` 单例测试用 `VOICE_TEST_LOCK` 串行） |
| 前端机检 `voice_verify.mjs`（真实 `remote.ts` + bridge 替身） | **21/21 ALL PASS**：正常一轮 / Esc 取消、随后 up 不识别 / 菜单键取消且抬起不结算 / 轮次作废（旧 stop 回包不覆盖新聆听）/ `voice.ended` 自动取结果且不再重复识别 / 空闲时 `voice.ended` 忽略 / `no-session` 不弹误导文案 / 启动失败 OSD 且 up 不调 stop |
| `osd_verify.mjs`（重建 `remote.mjs` 后） | 42 passed / 0 failed |
| `channel_verify.mjs` | ALL PASS |
| `osd_static_check.py` | 28 passed / 0 failed |
| `npm run check` | 193 modules，0 错 |
| `probe:playlist` / `probe:win` | ALL PASS / 102 passed, 0 failed |

> 说明：真机自动化按键为注入事件（`LLKHF_INJECTED`），按设计被键盘钩子放行、到不了 `remote:key`，因此语音键的超时/取消无法由脚本在真机上触发；本次以单测（含看门狗时钟拨快）+ 前端机检覆盖，真机只做已装 exe 的启动与无回归核对。真机物理按键复测（按住 >20s 自动收尾、聆听中按菜单取消）留待下一次有人手边有遥控器时补。

## 产物与版本

- 版本 0.6.63（`package.json` / `Cargo.toml` x2 / `tauri.conf.json` / `marketModel.ts` 同步）。
- 既有发版流程：`release.ps1 -Bump patch -SkipInstall` → `user-install.ps1 -Msi ...` → Explorer 启动核对（详见下方补充记录）。

## 对照设计文档的偏差（如实记录）

- `voice.ended` 由看门狗超时触发时**不绑代次**（用 `emit_live_state` 盖当前 gen）：它通知的是「会话被壳侧收尾」这一事实，换台与否前端都要清聆听态并来取结果（取到的结果仍由 `recognize_arbitrated` 的代次判 `Stale`）。
- `asr_voice_level` 与 tap/VAD 收尾属 P0-3/P1-1，本次未做。
- 取消手势只覆盖聆听态；识别中（`asr_voice_stop` 在途）不可取消，按设计只能再按开新一轮（旧回包作废）。
- 「已取消」为 transient（2.2s）；超时自动收尾后识别结果的 OSD 与手动松手同口径（识别文本 + 指令，随后由动作反馈 OSD 覆盖，如「播放/暂停」——属既有反馈口径）。

## 产物与已装核对（2026-12-21 20:50）

- MSI：`windows-shell\target\release\bundle\msi\FluxHub_0.6.63_x64_en-US.msi`，99,655,680 B（95.04 MiB），sha256 `05D9F2E5947D90DA41C9E7F7192604710BCE89EF9BE57F567AF95CE366734608`。
- 已装 exe：`%LOCALAPPDATA%\Programs\FluxHub\fluxhub.exe`，29,637,345 B，file version **0.6.63**，sha256 `6ADE4A8A6DCC74EE8DA7B09CCB1B98DD25FF7BE5FB2DA75A2CD2D25853B89186`（与 MSI 载荷一致，user-install.ps1 全项 PASS）。
- 真机核对：Explorer 启动 PID **71128**；`boot.log` 该次启动 10 行无 panic，含 `[remote-keys] 键盘钩子已安装`；截图 `docs/ui-audit-0.6.41/verify-0.6.63/boot-0.6.63.png`（左下 v0.6.63）、`settings-0.6.63.png`（切到设置页正常）。核对后已还原窗口置顶、无 mpv/ffmpeg 残留、FluxHub 保持运行。
- 未在真机触发的部分见上「验证」说明：语音键超时/取消需物理按键（注入事件按设计被钩子放行），由 5 条 Rust 单测 + 21 条前端机检覆盖。
