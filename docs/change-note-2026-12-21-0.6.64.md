# 0.6.64 变更说明：遥控语音键 P0-6 错误码 + P0-5 聆听期 ducking

日期：2026-12-21
基线：0.6.63（P0-1 看门狗 / P0-2 取消）
设计：`docs/design-voice-key-2026-12-21.md` §4.7 / §4.8、§5 P0-5 / P0-6

## 一、P0-6 错误结构化 `code` + 前端映射

### 壳侧（`windows-shell/src/asr.rs`）
- 新增 `voice_error(code, message)`：错误串 = `{"code","message"}` JSON（传输层仍是 `Result<_, String>`，不新增命令字段）；`voice_fail` 同时写 `[asr] voice_fail code=… message` 日志，原始 message 保留不丢。
- 起录五类失败各自稳定错误码（`start_fail_code`，纯函数可单测）：
  | 场景 | code |
  |---|---|
  | 插件未启用 | `plugin-disabled` |
  | 无可用识别引擎 | `no-engine` |
  | 未找到 FFmpeg / 启动 FFmpeg 失败 | `no-ffmpeg` |
  | dshow 无采集设备 | `mic-unavailable` |
  | 已在录音中 | `busy` |
- `asr_voice_stop` 回包补 `code`：
  - 说话时间太短：`too-short`（保留旧 `reason:"说话时间太短"`，单独 `voice_too_short_reply`）；
  - 换台丢弃：`stale`；
  - 空文本：`unrecognized`；
  - 识别成功：`null`；空会话仍为 `no-session`；取消/回收正常收尾。
- 错误码与映射表逐字对齐设计 §4.7（`device-fallback` 预留，设备选择属 P1-5，暂不产出）。

### 前端（`src/lib/stores/remote.ts`）
- 新增 `VOICE_ERR_TEXT` 映射表（10 条：主文案 + 去处）与 `parseVoiceError` / `voiceErrOsd`：
  | code | OSD 主文案 | detail |
  |---|---|---|
  | `plugin-disabled` | 语音识别未启用 | 设置 → 插件 → 本地 ASR 开启 |
  | `no-engine` | 没有可用的识别引擎 | 设置 → 识别引擎 检查 |
  | `no-ffmpeg` | 缺少 FFmpeg 录音组件 | 安装或修复 FFmpeg |
  | `mic-unavailable` | 麦克风不可用 | 检查系统麦克风权限或是否被占用 |
  | `device-fallback` | 已切回默认麦克风 | 原设备不可用 |
  | `too-short` | 说话时间太短 | 按住说完再松开 |
  | `unrecognized` | 未识别到语音 | 请靠近麦克风再说一次 |
  | `stale` | 换台，语音结果已丢弃 | — |
  | `cancelled` | 已取消 | — |
  | `busy` | 正在处理上一个语音 | 稍候再按 |
- 已知 code 用人话 + 去处，原始 `message` 只 `console.warn` / 日志；未知码与旧壳纯文本仍退回「语音识别不可用 / 识别失败 + 原始 message」，不吞真相。
- `finishVoice` 按 `code` 优先落 OSD（`too-short` / `stale` / `unrecognized` 不再靠文案猜）；`no-session` / `cancelled` 正常收尾不弹误导。

## 二、P0-5 聆听期 ducking（`remote.ts` + `PlayerView.svelte`）

- 触发：语音键按下且**内嵌播放页**开着、未暂停、音量 > 0 → 记下原音量，临时压到 `VOICE_DUCK_FACTOR = 0.25`（130 上限内取整）。复用现有 `player_cmd {action:'volume'}`，不写设置、不弹音量 OSD。
- 终态一律还原：结果、取消（Esc/菜单/返回）、看门狗超时 `voice.ended`、启动失败、播放器关闭、监听卸载，全部经 `finally` / 显式 `duckRestore` 回到原值；`duck` 记录归属轮次，重叠新轮不误还原。
- 用户接管：duck 期间按遥控音量键（以原值为基数叠加，如 100→25 后按 + 得 105 而非 30）、静音键、播放页滑块/静音按钮（导出 `yieldVoiceDuck()`）或 `player:state` 快照发现音量被改（400ms 回声宽限后），立即退出 duck 不再还原，以用户值为准。
- 不参与：外置播放窗口（`player:opened` 带 `embedded:false` 不置 open；无快照）、暂停态、音量为 0。
- `remote.ts` 补齐播放器状态来源：`player:opened`（含 `embedded` 判定）/ `player:closed` 维护 `open/paused`，`player:state` 增加 `paused` 并保留 `open` 兼容字段（Windows 快照本身不含 open）。

## 三、验证

| 项 | 结果 |
|---|---|
| `windows-shell` 单测 | **227 passed / 0 failed / 11 ignored**（+2：`voice_error_codes_cover_start_failures`、`voice_stop_result_codes_match_contract`；另 2 条既有并发/回环偶发红单跑即过） |
| `s3_remote_gate` | **4/4**（+`voice_error_codes_match_between_shell_and_frontend`：8 个码在壳与前端逐字一致 + 结构化错误/解析函数存在） |
| 前端机检 `voice_verify.mjs` | **42/42 ALL PASS**（原 22 + P0-6 启动失败 5 码/结果码 2 项 + P0-5 ducking 13 项：正常 3/暂停 1/取消 2/超时 1/启动失败 2/用户音量 2/回声接管 1/外置窗 1） |
| 既有回归 | `npm run check` 193 modules 0 错；`probe:playlist` ALL PASS；`probe:win` 102/0；`osd_verify` 42/0；`channel_verify` ALL PASS；`osd_static_check` 28/0；几何 PASS |

## 四、已知边界 / 后续

- `device-fallback` 已备文案但当前不会产出（等 P1-5 设备选择实现）。
- duck 系数固定 0.25，未做设置项（Q4 可配排 P1）。
- 语音键超时/取消/Ducking 依赖物理按键触发，自动注入键被钩子按 `LLKHF_INJECTED` 放行，真机只做启动无回归核对。
- 未做 P0-3 双模、P0-4 钩子自愈、P0-7 真机抓包；P1 命令词扩充按评审表待做。

## 五、产物与已装核对（2026-12-21 21:10）

- MSI：`windows-shell\target\release\bundle\msi\FluxHub_0.6.64_x64_en-US.msi`，99,659,776 B（95.04 MiB），sha256 `95F78D540C2CE763C7990D94C336A025C6727BA42B00B4884255370627951667`。
- 已装 exe：`%LOCALAPPDATA%\Programs\FluxHub\fluxhub.exe`，29,657,745 B，file version **0.6.64**，sha256 `8BC0995AE0C5EB908C784D61437E7EFCE5F83A8DE5697B271FE0E826CC0AD827`（user-install.ps1 六步全 PASS，MSI 载荷与安装 exe 摘要一致）。
- 真机核对：Explorer 启动 PID **60028**；`boot.log` 该次启动 10 行无 panic，含 `[remote-keys] 键盘钩子已安装`；截图 `docs/ui-audit-0.6.41/verify-0.6.64/boot-0.6.64.png`（左下 v0.6.64）、`settings-0.6.64.png`（切到设置页正常）。核对后已还原窗口置顶、无 mpv/ffmpeg 残留、FluxHub 保持运行。
- 真机限制同 0.6.63：自动注入按键被钩子按 `LLKHF_INJECTED` 放行，语音键/ducking 物理路径由单测（227）+前端机检（42/42）覆盖，真机只做启动无回归核对。
