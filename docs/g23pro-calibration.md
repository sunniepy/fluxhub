# G23 Pro 遥控器 BLE HID 真机校准记录（2026-12-19）

设备：`BTHLE\DEV_699898244E17`（蓝牙 HID，HOGP），Raw Input 设备路径
`HID#{00001812-...}_Dev_VID&011d5a_PID&c081_REV&0000_699898244e17&Col01..05`。
抓包工具：`E:\AI\.workbuddy\tmp\g23_rawinput.py`（全设备 Raw Input，含键盘/鼠标/Consumer/Vendor/System 页）。

## 结论总表（普通遥控模式，键盘集合 `&Col01`，usage 0x0001/0x0006，input 9 字节）

| 物理键 | DOM key | VK | scan(make) | flags | 备注 |
|---|---|---|---|---|---|
| 上 | ArrowUp | 0x26 | 0x48 | 0x0002(E0) | 标准键盘键，页面直接收得到 |
| 下 | ArrowDown | 0x28 | 0x50 | 0x0002(E0) | |
| 左 | ArrowLeft | 0x25 | 0x4B | 0x0002(E0) | 飞鼠模式下左右也走这两个键 |
| 右 | ArrowRight | 0x27 | 0x4D | 0x0002(E0) | |
| OK | Enter | 0x0D | 0x1C | 0x0000 | |
| 菜单 | ContextMenu(Apps) | 0x5D | 0x5D | 0x0002(E0) | |
| 数字 1 | 1 | 0x31 | 0x02 | 0x0000 | |
| 数字 2 | 2 | 0x32 | 0x03 | 0x0000 | 3–9、0 未逐键抓，按标准数字码推定 |
| 红（学习键 1） | F1 | 0x70 | 0x3B | 0x0000 | 三连按证实 F1×3 |
| 绿（学习键 2） | F2 | 0x71 | 0x3C | 0x0000 | 三连按证实 |
| 黄（学习键 3） | F3 | 0x72 | 0x3D | 0x0000 | 三连按证实 |
| 蓝（学习键 4） | F4 | 0x73 | 0x3E | 0x0000 | 三连按证实 |
| 语音 | —（Win+H） | LWin 0x5B(E0) 点按 + 孤立 H(0x48,scan 0x23) break | | | 触发 Windows 语音输入弹窗（用户确认） |
| 返回 | 无上报 | — | — | — | 蓝牙 HID 完全静默，系统无任何反应 |
| 主页 | 无上报 | — | — | — | 同上 |
| 音量+ / 音量− / 静音 | 无上报 | — | — | — | 同上（Windows 音量条不弹） |

## 飞鼠模式（鼠标集合 `&Col03`，usage 0x0001/0x0002，input 5 字节）

| 事件 | 上报 |
|---|---|
| 空鼠移动 | 相对位移 dx/dy ~90Hz，单条最大 ±66 |
| 左键 | `btn=0x00000001` 按下 → `0x00000002` 抬起 |
| 右键 | `0x00000004` → `0x00000008` |
| 中键 | `0x00000010` → `0x00000020` |
| 滚轮上 | `btn=0x00780400`（RI_MOUSE_WHEEL 0x0400，delta +120） |
| 滚轮下 | `btn=0xFF880400`（delta −120） |
| 左右方向键 | 仍走键盘集合 ArrowLeft/ArrowRight（0x25/0x27） |

## 静默集合（全程 0 条上报）

- `&Col02` Consumer（UP000C/U0001，5 字节）
- `&Col04` Vendor（UPFF01/U0001，21 字节）
- `&Col05` System（UP0001/U0080，2 字节）

## 对 FluxHub 接入的含义

1. **能直接用**：方向/OK/菜单/数字 → 标准 `keydown`；红绿黄蓝 → `F1..F4`；飞鼠移动/左中右键/滚轮 → 标准鼠标事件（指针移动、点击、滚动）。
2. **需要壳拦截**：语音键 = `Win+H`，系统会弹语音输入弹窗，WebView 收不到；只能由壳的键盘钩子前台拦截转 `remote:key`。
3. **接不了**：返回 / 主页 / 音量+ / 音量− / 静音 —— 固件根本不经蓝牙 HID 发送（大概率是红外直发电视或厂商私有通道），PC 侧只能归为设备级。删掉 g23pro profile 里这些键的「待校准」，改注「BLE 无上报」。
4. 早期 r3/r4 里出现的 `0x5B` 曾误判为「返回=左 Win」，实际是**语音键 Win+H** 的残留（LWin 点按 + 孤立 H break），r6 三连按已定案。

## 2.4G USB 接收器模式（2026-12-19 19:53 r9 实测）

接收器：`USB\VID_4842&PID_0001`（复合设备，含键盘/鼠标/媒体/系统/厂商 5 个 HID 集合 + `USBAudio2.0` 纯麦克风）。
关闭蓝牙、遥控器走 2.4G 时，**按键全部能到 PC**（比 BLE 多了 5 个键）：

| 物理键 | 上报 | 说明 |
|---|---|---|
| 上/下/左/右/OK | 0x26/0x28/0x25/0x27(E0)/0x0D | 与 BLE 相同（`MI_02&Col01`，rawinput 标为 V4842P0001） |
| 返回 | **VK 0xA6 BrowserBack**（E0, make=0x00） | BLE 下无上报；系统层原生键 |
| 主页 | **VK 0xAC BrowserHome**（E0） | BLE 下无上报 |
| 音量+ | **VK 0xAF VolumeUp** | BLE 下无上报；会被系统吃掉，需 remote_keys 钩子 |
| 音量− | **VK 0xAE VolumeDown** | 同上 |
| 静音 | **VK 0xAD VolumeMute** | 同上 |
| 语音 | LWin(0x5B) 点按 + 孤立 H(0x48) break → **Win+H** | 与 BLE 一致 |
| 红/绿/黄/蓝 | F1/F2/F3/F4（0x70–0x73） | 与 BLE 一致 |
| 飞鼠移动 | `MI_03` 鼠标集合 dx/dy ~90Hz | 与 BLE 一致 |
| 飞鼠左键 | btn 0x1→0x2 | 已实测；右/中键与滚轮本轮未按（BLE 实测为 0x4→0x8 / 0x10→0x20 / ±120，2.4G 应按同一格式待补验） |

消费/系统集合（`MI_02&Col02` 用户控制、`Col03` 系统控制）的按键被 Windows 翻成 VK 后经 rawinput 上报时 hDevice=0（脚本标 `SYS`）。

## 2.4G 补充实测（2026-12-19 19:55–19:57 r9 后段）

| 物理键 | 上报 | 备注 |
|---|---|---|
| 数字 3–9、0 | 0x33–0x39、0x30（make 0x04–0x0B） | 与 1/2 连成标准数字行 |
| ESC | 0x1B（make 0x01） | |
| 删除(退格) | 0x08（make 0x0E） | |
| 空格 | 0x20（make 0x39） | |
| PageUp / PageDown | 0x21 / 0x22（E0，make 0x49 / 0x51） | |
| 媒体：上一曲 / 播放暂停 / 下一曲 | SYS VK：0xB1 / 0xB3 / 0xB0 | 标准 VK（VK_MEDIA_PREV_TRACK / PLAY_PAUSE / NEXT_TRACK），经系统翻译后 hDevice=0 |
| 飞鼠右键 / 中键 | btn 0x4→0x8 / 0x10→0x20 | 与 BLE 一致 |
| 飞鼠滚轮（2.4G） | **未观测到**（V4842 全程 0 条 wheel 事件；同期 V046d 是物理罗技鼠标） | BLE 下为 ±120（0x00780400/0xFF880400）；2.4G 是否需另测待定 |
| Win+Tab / Win+D / Win+E / Win+X | LWin(0x5B) 点按 + 次键仅 **up**（0x09/0x44/0x45/0x58） | 次键的 down 被系统热键吃掉，Raw Input 只见 up；要拦截需键盘钩子 |
| 电源键 / 红外学习键 | 19:56:51 出现一次 SYS 0xA6（BrowserBack），无法与「返回」区分 | 电源/学习键无可区分独立码 |

## 2.4G 滚轮复测（2026-12-19 20:00 r10）

- 接收器滚轮 **正常上报**，与蓝牙格式一致：上滚 `btn=0x00780400`（+120）×60、下滚 `btn=0xFF880400`（−120）×60（20:00:44–47，每次滚动连发多帧）。
- 同轮按键：左键 0x1→0x2、右键 0x4→0x8、中键 0x10→0x20，各 1 次；飞鼠位移 20:00:37–20:01:12（约 90Hz）。
- 电源键、两个红外学习键：**全程无任何 KBD/SYS/MOU 事件**（r10 后段 0 条），属纯红外/设备级，PC 侧不可见。
- 备注：r10 开头 ~90 秒遥控器仍处于蓝牙连接态（Windows 显示 G23 PRO 已连），期间无 2.4G 事件；切到 2.4G 后立即正常。

## 媒体三键复核（2026-12-19 20:46 r11，2.4G）

- 设备注册行只在会话中段出现一次：`V4842P0001-MI??[UP0000/U0000] ...VID_4842&PID_0001&MI_02&Col02`（用户控制集合），全程无该设备的原始 KBD/MOU 报文，三键全部以 `SYS KBD vk=... make=0 flags=0x0002/0x0003` 形式到达（hDevice=0，被系统翻译成 VK）。
- 6 次按压（20:46:43.791 / 45.625 / 46.919 / 51.464 / 52.667 / 54.715）对应 VK 序列：**0xB1、0xB3、0xB0、0xB0、0xB3、0xB1**（去程+回程对称）。
- 映射：**上一曲 = 0xB1（VK_MEDIA_PREV_TRACK）、播放/暂停 = 0xB3（VK_MEDIA_PLAY_PAUSE）、下一曲 = 0xB0（VK_MEDIA_NEXT_TRACK）**，与标准 VK 定义一致；此前表格把 0xB0/0xB1 记反，已更正。
- **架构结论**：媒体键（同 2.4G 的返回/主页/音量±/静音、Win+Tab/D/E/X 一样）在 Raw Input 层拿不到 G23 设备报文，只能靠 WH_KEYBOARD_LL 低级键盘钩子拦截；Raw Input 仅用于飞鼠（位移/左右中键/滚轮，均来自 V4842 的鼠标集合）。

## 电源键（2026-12-19 20:18 用户实测）

- **白色电源键**：按下后电脑进入睡眠 → 走 HID 系统控制/ACPI 电源键（usage page 0x01, Power Button），由 Windows 直接处理，**不产生 Raw Input 键盘/系统键事件**（与 r10 日志 0 条 SYS 一致）。FluxHub 若要接管只能拦睡眠（麻烦且无必要），按「系统级电源键」处理即可。
- **红色电源键**：无任何反应 → 纯红外学习键（面向电视），PC 侧不可见。
- 结论：两个电源键都不需要、也无法按普通键位接入；`g23pro` 配置中保持「无 HID 码值」标注。

## 语音键手势参数（P0-7，2026-12-21 定参）

> **抓包限制**：本机键盘钩子按设计放行注入事件（`LLKHF_INJECTED`），「按住遥控语音键」无法用脚本伪造，
> 物理按压需手边有遥控器时补做。钩子已内置每次手势的计时日志（见下），按完直接用脚本汇总即可复核/复调。
> 默认值不是拍脑袋：来自 2026-12-19 BLE/2.4G 实测（r6/r9：语音键只报「LWin 点按 + 孤立 H」，
> Raw Input 只见 H up，LWin up → H up 仅差 1ms）与人类按键时长常识。

### 默认参数表（单源位置）

| 参数 | 值 | 位置 | 依据 |
|---|---|---|---|
| `VOICE_HOLD_MIN_MS` | **150 ms** | `windows-shell/src/remote_keys.rs` | 固件瞬时拍 ≈1ms；人手有意按住通常 ≥300ms；150 居中，边界单测 149→tap / 150→hold |
| `WIN_TAP_GRACE_MS`（默认 140，**P0-4 起可配**） | 140 ms，范围 140–250 | 同上 `win_tap_grace_ms()` | 实测 LWin→H 延迟 1–6ms 量级，余量充足；需调大时设环境变量 `FLUXHUB_WIN_TAP_GRACE_MS=<140..250>`（越界钳制、非法回落 140），启动日志 `winTapGraceMs=` 打印生效值；日志 `lwinToHMs` 逼近它即调大 |
| `VOICE_MAX_HOLD_MS` | 20 000 ms | `windows-shell/src/asr.rs` | 沿用 P0-1 看门狗上限 |
| `VOICE_MAX_TAP_MS` | 10 000 ms | 同上 | tap 从松手进入自动收尾起算；连续说话不停顿到 10s 强制收尾并识别 |
| `VOICE_TAP_SILENCE_MS` | 1 200 ms | 同上 | 中文短口令句间停顿通常 <0.6s；尾静音 1.2s 不截断，松手到出结果约 1.2–1.4s（轮询 100ms） |
| `VOICE_TAP_MIN_SPEECH_MS` | 200 ms | 同上 | 咳嗽/碰麦/瞬时噪声不触发提前收尾 |
| `VOICE_TAP_IDLE_MS` | 3 000 ms | 同上 | 空按/纯静音 3s 收尾（`no-speech` → 不调引擎直接回未识别），不空等 10s、不产生幻觉文本 |
| VAD 帧长 | 20 ms（320 采样 / 640 B） | 同上 | 16k / mono / s16le，与 FFmpeg 输出一致 |
| VAD 阈值 | `max(350, 底噪 × 3)` | 同上 | 绝对下限 + 相对底噪双条件；底噪只在非人声帧慢速跟踪（0.9/0.1 低通） |

### 手势判定与日志口径

- 钩子记录 H 按下→抬起时长 `heldMs`，松手时按阈值定 `mode=hold|tap`，随 `remote:key` 的 `Voice up` 下发
  `{key:"Voice", state:"up", mode, heldMs}`；前端只消费 `mode`，不自建阈值表（`s3_remote_gate` 契约断言）。
- 每次松手写一行日志（`%LOCALAPPDATA%\FluxHub\boot.log`）：
  ```
  [remote-keys] voice_gesture mode=hold heldMs=812 repeats=0 lwinToHMs=3
  ```
  `repeats` = H 按住期间收到的自动重复次数（判固件按住时是否发重复）；`lwinToHMs` = LWin down → H down 延迟。

### 真机复核步骤（拿到遥控器后 5 分钟）

1. Explorer 启动已装 FluxHub 并保持前台；
2. **短按**语音键 5 次（每次 <0.1s）：日志应全为 `mode=tap`，OSD 切「正在聆听… / 说完自动结束」，说一句后停 1–2s 自动识别；
3. **按住**语音键 1–2s 松开 5 次：
   - `heldMs` 随按住时长变长 → 正常 `mode=hold`，松手即识别；
   - `heldMs` 恒 ≈1ms / `repeats=0` → 固件只报瞬时 H，全部落 tap 属预期，按住说话由 VAD 自动收尾兜底，**无需改阈值**；
4. 运行 `npm run probe:voice-gesture`（或 `node scripts/voice-gesture-report.mjs <boot.log>`）看汇总与自动结论；
5. 需调整判据：tap 最大与 hold 最小间隔 <50ms → 按报告建议值改 `VOICE_HOLD_MIN_MS` 并补边界单测；`lwinToHMs` 逼近 140ms → 设 `FLUXHUB_WIN_TAP_GRACE_MS`（140–250，如 `200`）后重启 FluxHub，启动日志 `[remote-keys] 键盘钩子已安装… winTapGraceMs=200` 核对生效值；
6. 把实测汇总数值回填到本节。

## 钩子自愈参数（P0-4，2026-12-21，0.6.66）

> 目标（设计稿 V4）：前台吞键期间的丢事件（焦点被切走、系统超时静默摘钩）不再把钩子状态机卡死；
> 宽限窗口可配以覆盖 BLE 延迟。钩子线程自带 100ms `SetTimer` housekeeping（WM_TIMER 经本线程消息循环派发，仍满足低级钩子同线程安装/重注册要求）。

### 参数表（单源：`windows-shell/src/remote_keys.rs`）

| 常量 | 默认值 | 作用 |
|---|---|---|
| `WIN_TAP_GRACE_DEFAULT_MS` / `WIN_TAP_GRACE_MIN_MS` / `WIN_TAP_GRACE_MAX_MS` | 140 / 140 / 250 ms | 宽限窗口默认值与钳制区间；环境变量 `FLUXHUB_WIN_TAP_GRACE_MS` 只读一次，非法回落 140，越界钳到 [140, 250] |
| `HOOK_HEAL_POLL_MS` | 100 ms | housekeeping 周期（设计稿「200ms 内复位」→ 取 100ms 使最坏 ≤200ms） |
| `VOICE_HEAL_MAX_HOLD_MS` | 30 000 ms | `voice_held` 在前台（异步键态不可信）的兜底上限：超过强制复位并补发 `Voice up`（远大于有意按住，也大于壳侧 20s 看门狗） |
| `WIN_SWALLOW_MAX_MS` | 2 000 ms | `win_up_swallow` / `win_down` 这类瞬时状态最长存活，超时强制清除，避免永久吞 Win |
| `WIN_REPLAY_MAX_MS` | 10 000 ms | 已向系统注入的按下（`win_replayed` 长按补发 / `combo_key` 组合键）丢抬起时的兜底上限：补发对应抬起 |
| `PENDING_TAP_MAX_MS` | 2 000 ms | `pending_tap` 兜底：140ms 延时线程被代次作废/丢失时补发一次 Win 点按 |
| `HOOK_REREG_MS` | 60 000 ms | 装好后的周期重注册间隔（仅状态机空闲时做），防系统静默摘钩 |
| `HOOK_RETRY_MS` | 2 000 ms | 安装失败/重注册失败后的重试间隔（失败日志 30s 节流） |

### 自愈判定口径（`heal_step` 纯函数，单测覆盖）

- **关键约束**：被本钩子吞掉的键不会更新异步键态（前台按住 H/LWin 时 `GetAsyncKeyState` 恒报「抬起」），
  因此「物理已抬」采样只在**非前台**（事件已放行给系统）时可信；前台只靠时长上限兜底。
- 非前台且物理键已抬、状态未复位 → 立即复位：`voice_held` 复位并补发 `Voice up`（`{mode,heldMs,healed:true}`，
  `mode/heldMs` 仍由原按住时长单源判定，前端与正常 `Voice up` 同一条路径消费）；`win_up_swallow` / `win_down` 静默清除。
- 注入给系统的按下（`win_replayed` / `combo_key`）与 `pending_tap` 物理采样看不出丢抬起（系统里就是按下状态），
  只按上表上限补发对应抬起/点按。
- 日志（boot.log）：成功复位/补发各打一行 `[remote-keys] hook_heal voice_up reason=h-released|max-hold mode=… heldMs=…`、
  `hook_heal lwin_up`、`hook_heal combo_up vk=0x.. lwinUp=…`、`hook_heal win_tap`；
  钩子异常/恢复：`键盘钩子安装失败|重注册失败 err=…；每 2000ms 重试`、`键盘钩子已恢复（重注册成功）`；周期重注册成功且无异常时静默。
- 启动日志新增生效参数：`[remote-keys] 键盘钩子已安装（…）winTapGraceMs=140 holdMs=500 healPollMs=100`。

### 真机可核对项

- 前台按住语音键 1–2s：不得出现 `hook_heal voice_up reason=max-hold`（正常长按保护：前台 30s 内不误杀）。
- 按住语音键期间把焦点切到别的窗口再松手：≤200ms 内出现 `hook_heal voice_up reason=h-released`（或随后补发），
  回到 FluxHub 后 Win 键单击、语音键再次按压均正常。
- 钩子注册失败场景（如被安全软件拦截）仅能日志核对：`键盘钩子安装失败…每 2000ms 重试` → 解除后 `键盘钩子已恢复`。
