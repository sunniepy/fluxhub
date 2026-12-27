# FluxHub 0.6.66 变更说明（2026-12-21）

主题：遥控语音键 **P0-4 钩子自愈**（`GetAsyncKeyState` 复位 / 重注册 / `WIN_TAP_GRACE_MS` 可配）。
基线 0.6.65（P0-3 hold/tap + P0-7 定参）。设计依据 `docs/design-voice-key-2026-12-21.md` §4.3 V4 / §5 P0-4。
落地后 **P0（P0-1～P0-7）全部完成**。

## 一、钩子侧 `windows-shell/src/remote_keys.rs`

### 1. 宽限可配（`WIN_TAP_GRACE_MS`）
- 常量拆分 `WIN_TAP_GRACE_DEFAULT_MS=140` / `WIN_TAP_GRACE_MIN_MS=140` / `WIN_TAP_GRACE_MAX_MS=250`；
  `parse_grace_ms(Option<&str>)`：缺失/非法回落 140，越界钳到 [140, 250]；
  `win_tap_grace_ms()` 进程内只读一次环境变量 `FLUXHUB_WIN_TAP_GRACE_MS`（`OnceLock` 缓存，热路径无 env 读取）。
- `schedule_tap_replay` 用生效值；启动日志打印生效参数：
  `[remote-keys] 键盘钩子已安装（…）winTapGraceMs=140 holdMs=500 healPollMs=100`。

### 2. 状态机补时刻字段（自愈判龄）
- `HookState` 增 `win_up_swallow_at` / `win_replayed_at` / `pending_tap_at` / `combo_at: Option<Instant>`，
  在对应置位/清除路径全部同步维护（LWin down/up、H down/up、tap 延时、hold 延时、组合键 down/up）。
- 顺带修一处状态卫生：Win 新按下（`win_down=true`）时清掉上一拍未决的 `pending_tap/pending_tap_at`（被新按下接替的旧点按作废）。

### 3. 自愈判定 `heal_step`（纯函数，锁外执行副作用）
- 入参 `(&mut HookState, PhysKeys{h_down,lwin_down}, foreground, now)` → `Vec<HealAction>`；
  `PhysKeys` 由 `GetAsyncKeyState(VK_H/VK_LWIN)` 高位采样。
- **关键约束（与设计稿字面口径的差异，已写入设计/校准文档）**：被本钩子吞掉的键不会更新异步键态
  （前台按住 H/LWin 时 `GetAsyncKeyState` 恒报「抬起」），因此「物理已抬」采样**只在非前台**（事件已放行给系统）
  时可信；前台只靠时长上限兜底，否则正常长按会被 200ms 误杀。
- 规则：
  1. `voice_held`：非前台且物理 H 已抬（`held_ms ≥ 1` 排除采样竞态）→ 复位并 `VoiceUp{held_ms,"h-released"}`；
     任意前台/后台超过 `VOICE_HEAL_MAX_HOLD_MS=30s` → 复位并 `VoiceUp{held_ms,"max-hold"}`；
  2. `win_up_swallow`：非前台且 LWin 已抬，或存活 ≥ `WIN_SWALLOW_MAX_MS=2s` → 静默清除；
  3. `win_down`：同上（丢 LWin 抬起时复位，避免后续 Win 按下被当自动重复吞掉）；
  4. `pending_tap` 超 `PENDING_TAP_MAX_MS=2s` → `InjectWinTap`（补发 LWin down+up）；
  5. `combo_key` 超 `WIN_REPLAY_MAX_MS=10s` → `InjectComboUp{vk, lwin_up}`（伴随键抬起，必要时连 LWin 抬起；先于 6 处理避免重复补发）；
  6. `win_replayed`（长按 500ms 补发 Win down 路径）超 10s → `InjectLwinUp`。
- 副作用执行（`heal_tick`，锁外）：`VoiceUp` 打日志 `[remote-keys] hook_heal voice_up reason=… mode=… heldMs=…` 并发
  `remote:key` Voice up，payload 为 `{mode, heldMs, healed:true}`（mode/heldMs 仍由原按住时长单源判定；前端只消费 mode，
  与正常 up 同一条路径，不改前端代码）；其余动作打 `hook_heal lwin_up|combo_up|win_tap` 后 `inject()`。

### 4. 钩子线程 housekeeping（注册自愈）
- `install()` 线程不再因首次安装失败退出：装钩后 `SetTimer(NULL, 0, HOOK_HEAL_POLL_MS=100, housekeeping_proc)`，
  WM_TIMER 经本线程 `GetMessageW` 循环派发（保持「低级钩子安装线程自泵消息」约定）。
- 定时器回调（`housekeeping_proc`）：`heal_tick()` → 钩子存活检查：
  - 未装上（`HOOK==0`）：每 `HOOK_RETRY_MS=2s` 调 `try_install_hook(false)` 重试；失败日志 30s 节流
    （`键盘钩子安装失败|重注册失败 err=…；每 2000ms 重试`）；
  - 已装上且距上次注册 ≥ `HOOK_REREG_MS=60s` 且状态机空闲（无任何待决手势）→ `UnhookWindowsHookEx` + 重新
    `SetWindowsHookExW`（系统静默摘钩不通知进程，靠周期重注册自愈）；正常周期重注册静默，异常恢复打
    `[remote-keys] 键盘钩子已恢复（重注册成功）`。
- 定时器创建失败仅打日志（按键功能不受影响，自愈/重试停用）。

## 二、契约与测试

| 项 | 结果 |
|---|---|
| `windows-shell` 单测 | **242 passed / 0 failed / 11 ignored**（+6：宽限 env 解析与钳制 1；非前台丢 H up 补发 Voice up 1；H 仍按住/前台长按不误杀 1；前台 30s 上限 1；`win_down`/`win_up_swallow` 复位与 2s 兜底 1；`win_replayed`/`combo_key`/`pending_tap` 补发 1）。首轮全量跑有 2 例既有并发偶发（`live_state::global_bus_uses_design_capacity`、`translate_online::translate_batch_auto_single_vs_array_body`），`--test-threads=1` 单跑均过、重跑全量 242/0 |
| `s3_remote_gate`（`--no-default-features`） | **6/6**（新增 `hook_self_heal_keeps_single_config_and_logs`：17 个要素齐全、宽限只从 env 进钩子、前端不复制/不依赖 `healed`） |
| 前端/探针回归 | 前端无逻辑改动（仅版本号同步）；`release.ps1` 内 `npm run check`（tsc + vite build）PASS、`probe:win` 102/0、`probe:playlist` ALL PASS |

**真机限制（如实说明）**：低级钩子按设计放行 `LLKHF_INJECTED` 注入事件，语音键/丢抬起场景无法用 SendInput 脚本制造，
`heal_step` 各分支由 6 条拨钟单测覆盖；真机本次核对到钩子安装日志（生效参数）与启动 60s+ 无异常（周期重注册静默）、
`hook_heal` 无告警。物理按压复核（P0-7 手势参数回填 + 按住中切焦点验 `h-released`）仍需手边遥控器按
`docs/g23pro-calibration.md` 复核步骤执行。

## 三、文档

- `docs/g23pro-calibration.md`：P0-7 参数表 `WIN_TAP_GRACE_MS` 行更新为可配口径；新增「钩子自愈参数（P0-4，2026-12-21，0.6.66）」章
  （参数表 / 判定口径 / 日志 / 真机可核对项）；复核步骤第 5 步改为设 `FLUXHUB_WIN_TAP_GRACE_MS`。
- `docs/design-voice-key-2026-12-21.md`：§4.3 增「落地补充（0.6.66，P0-4 钩子自愈）」；§5 落地状态更新为 **P0 全部落地**。

## 四、产物与已装核对（2026-12-21 21:39）

- 版本同步：`release.ps1 -Bump patch`（0.6.65 → 0.6.66，package.json / package-lock.json / Cargo.toml ×3 / tauri.conf.json / marketModel.ts / Cargo.lock ×2）。
- MSI：`windows-shell\target\release\bundle\msi\FluxHub_0.6.66_x64_en-US.msi`，99,672,064 B（95.05 MiB），
  sha256 `EA238743632AD2DB900E462D0BB498F1517B9CE5ADBCD16DBD7F1268C2C6957D`。
- 已装 exe：`%LOCALAPPDATA%\Programs\FluxHub\fluxhub.exe`，29,751,215 B，file version **0.6.66**，
  sha256 `4E555DF7DFC58F9AE8D058AA9A7FD9BCBBAB8C4090CAED70698109BA4796BE86`（user-install 六步全 PASS，MSI 载荷与已装 exe 摘要一致）。
- 真机核对：Explorer 启动 PID **80124**，`boot.log` 该次启动 10 行干净，含
  `[remote-keys] 键盘钩子已安装（仅前台生效：媒体/音量/浏览器键 + Win+H 语音）winTapGraceMs=140 holdMs=500 healPollMs=100`；
  启动 1 分钟后复查仍为 10 行（无自愈告警/无重注册失败）；截图 `docs/ui-audit-0.6.41/verify-0.6.66/boot-0.6.66.png`（左下 v0.6.66、宿主已连接）。
  核对后已还原窗口置顶（未置顶），FluxHub 保持运行；无 mpv/ffmpeg 残留。
