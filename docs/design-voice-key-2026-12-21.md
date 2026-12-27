# FluxHub 遥控器语音键设计与优化

日期：2026-12-21 ｜ 基线：0.6.62（遥控数字键/频道切换已接入）｜ 状态：**设计稿，待评审**（P0/P1/P2 均未开工）

> 与既有文档的关系：手势与 OSD 展示分别沿用 `docs/design-osd-2026-12-20.md`（D17–D22 的 sticky/transient/critical 分级）与 `docs/bilingual-scenario-design-2026-12-19.md` §13（候选 C 语义兜底、候选 D 双引擎仲裁）。本文只补**语音键这一条会话链路**的设计与优化，不另起展示层、不另起识别层。

---

## 1. 结论摘要

语音键主链路在 0.6.57–0.6.61 已打通：钩子拦 Win+H → 壳 FFmpeg 录音 → 仲裁识别 → 规则优先/语义兜底路由 → OSD 回显。它现在**能用**，但有九处缺口让它**不敢放心用**，其中三处是会直接卡死的：

1. **没有会话看门狗**：`asr_voice_stop` 若没被调用（抬起事件丢失、前端异常），FFmpeg 继续录、`VOICE` 单例永远占着，之后每次按下都报「已在录音中」，只能重启应用（V1）。
2. **没有取消路径**：聆听中按菜单/返回只能等松手，识别中再按语音键被静默忽略（V2）。
3. **hold/tap 未区分**：校准记录语音键上报是「LWin 点按 + 孤立 H」（`docs/g23pro-calibration.md:23,66`），若固件不产生 H 自动重复，「按住说话」会被 0.15s 太短门槛一律判「说话时间太短」（V3）。
4. **「换台丢弃在途结果」的防线可能没通电**：`live_gen_bump` 命令存在（`windows-shell/src/main.rs:259`）但全仓检索不到调用方，`player.rs`/`engine.rs` 也不推进 gen；频道切换（`player_cmd load`）若不推 gen，候选 D 的 `Stale` 在换台时不会触发（V9，需评审确认）。

优化方向不是堆功能，而是四件事：**把状态机收成闭环**（所有终态回 Idle、不留残留）、**把手势判定下沉到壳**（hold/tap 双模 + 真机定参）、**把聆听期的声学环境管起来**（ducking + 设备优先 2.4G 麦克风）、**把反馈和错误做成可操作的人话**（两段式就绪、电平/计时、结构化错误码）。

落地形态：壳侧集中在 `remote_keys.rs` / `asr.rs` / `main.rs`，前端集中在 `remote.ts`，**不新增 crate、不改识别与仲裁算法本身、不动 mpv 配置**（ducking 只复用现有音量命令）。

---

## 2. 现状盘点

### 2.1 端到端链路与源码定位

| 阶段 | 位置 | 现状 |
|---|---|---|
| 硬件 | `docs/g23pro-calibration.md:23,66` | 语音键在 BLE 与 2.4G 下都上报 LWin 点按 + 孤立 H（Win+H）；BLE 下系统会弹自带语音输入，WebView 收不到 |
| 钩子 | `windows-shell/src/remote_keys.rs:42-44,148-226` | `WIN_TAP_GRACE_MS=140`、`WIN_HOLD_MS=500`；吞 LWin，H 按下置 `voice_held` 并 `emit_key("Voice","down")`（:207-215），H 抬起发 `up`（:224），H 自动重复被吞（:199） |
| 手势→动作 | `src-tauri/src/shell/remote.rs:318-331` | `Voice` 按 profile 的 `hold` 手势解析为 `voice_trigger`；无 profile 走核心键表兜底 |
| 前端入口 | `src/lib/stores/remote.ts:684-690` | 订阅 `remote:key`，`state==='up'` 调 `handleVoice('up')`，否则 `'down'` |
| 会话编排 | `src/lib/stores/remote.ts:558-603` | down：置 `voiceActive`，先渲染 sticky OSD「正在聆听… / 松开结束」（:563），再 `asr_voice_start`；up：清 OSD →「正在识别…」（:586）→ `asr_voice_stop` → 有 `actionId` 且非 `voice_trigger` 则 `apply` |
| 语义兜底 | `src/lib/stores/remote.ts:611-618`、`windows-shell/src/ai_voice.rs:48,245-289` | 规则未命中 → 后台推理，`MIN_CONFIDENCE=0.75` + 白名单枚举 + 代次校验，命中经 `voice.intent` 下发 |
| 录音 | `windows-shell/src/asr.rs:1665-1733` | `VOICE: Mutex<Option<VoiceSession>>` 单例；FFmpeg dshow → 16k 单声道 s16le 裸 PCM 落盘；`started` 计时；`gen = current_gen()` |
| 收尾识别 | `windows-shell/src/asr.rs:1736-1806` | kill FFmpeg → 读 PCM → 删临时文件 → 不足 4800 字节（0.15s）判「说话时间太短」→ 补 WAV 头 → `recognize_arbitrated`（:964，候选 D）→ `route_json_with_fallback`（:813） |
| 规则路由 | `src-tauri/src/plugins/s7_ai_chain.rs:541-597` | `normalize_voice`：去空白/标点/小写 → 复合词 contains → 扩展动作 → 纯方向词整句相等 |
| 命令入口 | `windows-shell/src/main.rs:262-263` | `asr_voice_start` / `asr_voice_stop`；**无 cancel、无 level、无状态推送** |

### 2.2 已有防线（本次设计必须保持）

- 规则命中零推理、零模型调用；语义兜底只收白名单枚举 + 置信度 ≥ 0.75 + 同代次去重（`ai_voice.rs`）。
- 候选 D：主引擎高置信快通、双引擎并发仲裁、只交内核 `arbitrate` 取唯一胜者、换台 `Stale` 整轮丢弃、规则先验置信度（88/84/80/空 −60/循环 −45）。
- 候选 C：规则未命中才起后台语义，结果走 `voice.intent` 白名单事件，前端旧代次丢弃。
- 降级：`VoiceRouter` 在 ASR 不可用时只关语音指令，键盘/遥控不受影响；`shutdown()` 收尾杀 FFmpeg 删临时文件。
- OSD：聆听态用 `sticky`，结果用 transient（D22 下 sticky 是常驻底图，不会吞掉音量/频道反馈）。

### 2.3 硬件事实对设计的三个约束

1. 语音键在系统眼里就是 `Win+H`：钩子必须吞干净，既不能让系统弹语音输入，也不能把真正的 Win 组合键吞掉（现已有 `win_replayed` / 组合伴键注入逻辑）。
2. **2.4G 接收器自带 `USBAudio2.0` 纯麦克风**（校准文档 2.4G 段），BLE 模式没有——录音设备必须可配置、可回退，且 2.4G 下应优先选它。
3. 遥控器没有能上报的「返回」键（BLE 静默；2.4G 才是 BrowserBack），**菜单键（ContextMenu）两种模式都能上报**——取消手势只能选它和键盘 Esc，不能依赖返回键。

---

## 3. 缺口清单 V1–V9

| 编号 | 缺口 | 位置 | 后果 |
|---|---|---|---|
| V1 | 录音会话无超时看门狗 | `asr.rs:1701-1733`、`1675` | `Voice up` 丢失（钩子被摘、焦点切换、前端异常）→ FFmpeg 常驻、`VOICE` 永远 `Some`、临时 PCM 残留；此后每次按下都报「已在录音中」，**只能重启** |
| V2 | 无取消路径、识别中不可打断 | `remote.ts:558-603`、`main.rs:262-263` | 聆听中按菜单/返回无反应，只能等松手；识别中再按语音键被 `voiceActive/voiceStarting` 静默吞掉，用户以为没反应 |
| V3 | hold/tap 未分，OSD 文案写死「松开结束」 | `remote_keys.rs:196-226`、`remote.ts:563` | 若固件按住时不发 H 自动重复，按下抬起是瞬时 down/up → 录音 <0.15s → 恒「说话时间太短」，功能不可用 |
| V4 | 钩子宽限与状态复位缺口 | `remote_keys.rs:42,120-144,203-224` | 140ms 宽限对 BLE 延迟偏紧：超窗先补发 Win 点按（`win_replayed=true`），随后的 H 不再被拦截，系统语音输入弹窗接走；`voice_held`/`win_up_swallow` 只靠后续抬起复位，丢事件后可能残留吞 Win |
| V5 | 聆听期不 ducking | `remote.ts:558-567` | 播放中录麦直收节目声 → 掩蔽 + 回声，命令词识别率显著下降 |
| V6 | 反馈薄、错误不可操作 | `remote.ts:563,570,586-598` | 无电平、无计时、无提示音；`errText(e)` 把「asr_voice_start: 语音键录音需要 FFmpeg 采集麦克风（未找到 FFmpeg）」整串丢 OSD |
| V7 | 每次冷启采集、设备不选 | `asr.rs:773,1708-1713,1744-1745` | 每次按下现 `find_ffmpeg` + 枚举 dshow + spawn；PCM 写盘再整读；不优先 2.4G 麦克风，插拔不处理 |
| V8 | 命令词覆盖与口径 | `s7_ai_chain.rs:541-597` | 无「频道 N / 第 N 台」；「下一频道/上一频道」映射 `PageNext/PagePrev`（翻页）而非 0.6.62 的频道切换（`channelSwitch.stepChannel`）；无字幕/双语/翻译/静音口令 |
| V9 | 代次源与频道切换脱节（**待确认**） | `main.rs:259`、`player.rs`/`engine.rs` 无 gen 推进 | `live_gen_bump` 无调用方；换台若不走 gen+1，候选 D 的 `Stale` 与语义兜底代次校验在换台时形同虚设，旧台语音结果可能落到新台 |

---

## 4. 设计蓝图

### 4.1 分层职责与不变量

| 层 | 归属 | 唯一职责 | 不变量 |
|---|---|---|---|
| 手势层 | `remote_keys.rs` + `remote.rs` | 物理键 → 语义手势 | **I1** 不吞真正 Win 组合；丢事件可自愈 |
| 会话层 | `asr.rs`（`VOICE` 单例） | 录音生命周期、代次、VAD、看门狗 | **I2** 单飞：同一时刻至多一个会话；**I3** 终态必清：停采集、删临时文件、释放单例；**I4** stop/cancel 幂等 |
| 智能层 | `recognize_arbitrated` + `normalize_voice` + `ai_voice` | 识别、仲裁、路由 | **I5** 规则优先；**I6** 不猜：非白名单/低置信只回显不执行；**I7** 旧代次结果一律丢弃 |
| 呈现层 | `remote.ts` + `RemoteOsd` | OSD、提示音、动作落点 | **I8** 按下即反馈；**I9** 失败给可操作原因；**I10** 不抢焦点、不进 Tab 序 |

### 4.2 状态机

```
            Voice down                 up(hold) / up(tap) 后 VAD 静音到点
  ┌──────┐ ───────────▶ ┌──────────┐ ─────────────────────────────▶ ┌──────────┐
  │ Idle │              │ Listening │                               │Recognizing│
  └──────┘ ◀─────────── └──────────┘                               └──────────┘
     ▲       取消 / 超时 / 启动失败      │ 录音线程写内存 + RMS           │ 规则命中 / 语义后台
     │                                 ▼                               ▼
     │                          ┌──────────────┐  结果/失败/取消   ┌──────────┐
     └──────────────────────────│ AutoEnd(仅tap)│ ───────────────▶ │ Result   │
        OSD 到期或显式 clear     └──────────────┘                  └──────────┘
```

转移表（评审重点看「谁触发、壳做什么、前端做什么」）：

| 当前态 | 事件 | 壳侧动作 | 前端动作 | 终态 |
|---|---|---|---|---|
| Idle | `Voice down`（钩子） | 记录手势起点；前端调 `asr_voice_start` | 立即渲染 sticky OSD「准备中…」→ 壳返回就绪后改「正在聆听…」 | Listening |
| Idle | `Voice down` 且启动失败 | 返回结构化错误 `{code, args}`；不建会话 | OSD「语音不可用」+ 可操作 detail + 提示音；复位 | Idle |
| Listening | `Voice up`，按住 ≥150ms（hold） | 杀 FFmpeg → 内存 PCM 补 WAV → `recognize_arbitrated` | OSD「正在识别…」 | Recognizing |
| Listening | `Voice up`，按住 <150ms（tap） | **不停止**，会话转 `AutoEnd`：尾静音 ≥1.2s 或累计到 10s 自动结束 | OSD「正在聆听 · 说完自动结束」 | Listening(AutoEnd) |
| Listening | 菜单键 / Esc | `asr_voice_cancel` 杀 FFmpeg、删缓冲、清单例 | 清聆听 OSD → transient「已取消」1.2s | Idle |
| Listening | 看门狗到点（hold 20s / tap 10s） | 自动停采集，会话标 `ended`，推送 `voice.ended{reason}`；宽限 8s 内等前端取结果，超时丢弃并释放 | 收到事件后调 `asr_voice_stop` 取结果（或直接清 OSD） | Recognizing / Idle |
| Recognizing | 新 `Voice down` | 新会话可开（旧结果回包带 `round`，前端丢弃非当前轮） | 忽略旧回包，仅按 `round` 认当前轮 | Listening |
| Recognizing | 换台（gen+1，见 Q7） | `recognize_arbitrated` 判 `Stale` | OSD「换台，语音结果已丢弃」 | Idle |
| Result | OSD 到期 / 新 OSD 覆盖 | 无 | 自适应 | Idle |

### 4.3 手势协议与 hold/tap 双模（V3、V4）

- 钩子新增计时：H 按下记 `h_down_at`，H 抬起算 `held_ms` 并在 `remote:key` 的呼吸里带 `mode: "hold" | "tap"`、`heldMs`（`remote.rs` 的 `Voice` 手势解析仍走 profile `hold` → `voice_trigger`，不变）。
- 阈值 `VOICE_HOLD_MIN_MS = 150`（真机抓包定参，见 P0-7）；`up` 距 `down` 小于阈值判 tap。
- 兼容两种模式：hold 走现有「按住说话」；tap 进 `AutoEnd`，由壳侧 RMS 能量 VAD 收尾（尾静音 1.2s，最长 10s，最短语音 0.2s）。阈值用「相对底噪 + 绝对下限」双条件，避免环境噪声误判。
- 钩子自愈（V4）：`voice_held` 与 `win_up_swallow` 增加 200ms 周期的 `GetAsyncKeyState(VK_H/VK_LWIN)` 校验，物理键已抬起而状态未复位则强制复位并补发 `Voice up`；`WIN_TAP_GRACE_MS` 提为可配常量，实测 BLE 延迟后定 140–250ms 区间；钩子注册失败/被系统摘除时重注册（沿用现有 watchdog 机制）。
- 兼容：`Voice up` 缺 `mode` 字段一律按 hold 处理，旧前端与新壳、新前端与旧壳都不破。
- **落地补充（0.6.65 实际口径）**：
  - 阈值 `VOICE_HOLD_MIN_MS = 150` 在 `remote_keys.rs` 单源；`classify_voice_gesture` 纯函数，`Voice up` 带 `{mode, heldMs}`，
    每次松手写 `[remote-keys] voice_gesture mode= heldMs= repeats= lwinToHMs=` 日志；参数表与真机复核步骤回写 `docs/g23pro-calibration.md`。
  - **tap 不在 `voice_start` 时定**：按下时未知手势，统一先 `asr_voice_start`；松手 `mode:"tap"` 时前端调
    `asr_voice_stop {mode:"tap"}`，壳侧**不立即停录**，回 `{pending:true, autoEnd:true, id, maxMs, silenceMs}` 并把会话交看门狗：
    - 看门狗 100ms 轮询、增量读 PCM（20ms 帧）喂 `TapVad`；尾静音 1.2s 且人声 ≥200ms → `voice.ended{reason:"vad"}`；
    - 一直无有效人声到 3s → `voice.ended{reason:"no-speech"}`，`voice_stop` 直接回 `code:"unrecognized"`（不调引擎）；
    - 连续人声到 10s（从松手起算）→ `voice.ended{reason:"timeout"}`，仍取走识别。
  - 前端等待期间保持 `voiceActive` 与 duck，OSD「正在聆听… / 说完自动结束」；`voice.ended` 由既有 `onVoiceEnded` 无参 `stop` 取结果；
    自动收尾中再按语音键先 `asr_voice_cancel` 再开新一轮；Esc/菜单/返回取消照旧；`voice.ended` 抢在 tap stop 回包前到达也不会卡死。
  - **落地补充（0.6.66，P0-4 钩子自愈）**：钩子线程加 100ms `SetTimer` housekeeping（同线程消息循环派发）：
    - 纯函数 `heal_step(&mut HookState, PhysKeys, foreground, now) → Vec<HealAction>` 判定；**被吞掉的键不更新异步键态**，
      所以 `GetAsyncKeyState(VK_H/VK_LWIN)` 只在**非前台**（事件已放行）时可信：物理已抬而 `voice_held` 未复位 → 立即复位并补发
      `Voice up`（`{mode,heldMs,healed:true}`，与正常 up 同路径消费）；`win_up_swallow` / `win_down` 静默清除；
    - 前台（采样不可信）走时长兜底：`voice_held` 30s 强制复位补发、`win_up_swallow`/`win_down` 2s 清、`pending_tap` 2s 补发点按、
      `win_replayed`/`combo_key`（已注入系统的按下，采样看不出丢抬起）10s 补发对应抬起；
    - 宽限窗口 `win_tap_grace_ms()`：默认 140ms，环境变量 `FLUXHUB_WIN_TAP_GRACE_MS` 可配、钳制 [140, 250]；启动日志打印生效值；
    - 钩子首次安装失败不再退出线程：housekeeping 每 2s 重试（失败日志 30s 节流）；装好后**空闲时**每 60s 换新钩子（系统静默摘钩自愈），异常/恢复写日志，正常重注册静默。

### 4.4 会话看门狗与收尾（V1）

- `VoiceSession` 增字段：`id: u64`（会话 token，单调递增）、`mode`、`ended: bool`、`pcm: Vec<u8>`（改内存缓冲，见 4.9）、`last_voice_at`、`rms` 帧统计。
- `voice_start` 成功后起一个轻量监视线程（200ms 轮询，仅比对 `id` 与 `started.elapsed()`）：
  - hold 超 `MAX_HOLD_MS=20s` / tap 超 `MAX_TAP_MS=10s` / AutoEnd 尾静音到点 → 停采集、置 `ended=true`、`emit_live_state_for(app, "voice.ended", {id, reason})`（白名单 `LIVE_TOPICS` 增 `voice.ended`）。
  - `ended` 后会话保留 8s 供前端 `asr_voice_stop` 取走并识别；到期仍无人取 → 杀进程、清缓冲、释放单例并记日志 `voice_reaped`。
- `voice_stop` / `voice_cancel` 以 `id` 幂等：会话已 `ended` 也能 stop；已释放则返回 `{code:"no-session"}` 而非内部错误串。
- 前端在 `remote.ts` 订阅 `voice.ended`：若在聆听态则改调 `asr_voice_stop` 拿结果或清 OSD 归 Idle，保证 I3、I8。
- 进程退出保持现有 `shutdown()`；前端卸载（`PlayerView`/App 销毁）补一次 `asr_voice_cancel`。

### 4.5 取消与抢占优先级（V2）

| 聆听/识别中发生 | 处理 | 说明 |
|---|---|---|
| 菜单键（ContextMenu/Apps）或键盘 Esc | 取消，不识别 | BLE/2.4G 都能上报菜单键；2.4G 与键盘也有 Esc |
| 返回键（仅 2.4G BrowserBack） | 取消 | BLE 无上报，不能作为唯一取消手势 |
| 换台 / 关闭播放 / 停播 | 作废在途结果（`Stale`） | 依赖 gen 推进，见 Q7 |
| 识别中再按语音键 | 允许开启新一轮，旧回包按 `round` 丢弃 | 不再静默无视，OSD 立刻切「聆听」 |
| 应用失焦 | 不取消，继续录 | 用户可能正对着遥控器说话 |
| 新频道键/媒体键 | 不取消 | 语音内容可能本身就是「下一频道」 |

实现要点：拦截放在按键入口最前面（`onKeyDown` 与 `remote:key` 订阅处，先于 `sendKey`/页面处理），`voiceActive` 为真且键属于取消集 → `asr_voice_cancel` + OSD；回调一律带 `round`，`round !== currentRound` 直接丢弃，避免旧识别结果覆盖新一轮聆听 OSD。

### 4.6 命令契约变更

| 命令 / 事件 | 类型 | 变更 | 返回 / 载荷 |
|---|---|---|---|
| `asr_voice_start {}` | 变更 | 增 `mode` 可选、返回会话信息 | `{ok, id, engine, device, readyMs}` |
| `asr_voice_stop { language?, mode?, id? }` | 变更 | 兼容无参；`mode:"tap"` 进入 AutoEnd；支持 `ended` 会话取结果 | 原结构 + `round`、`code`（见 4.7） |
| `asr_voice_cancel { id? }` | **新增** | 停采集、清缓冲、释放单例、不识别 | `{ok:true, cancelled:true}` |
| `asr_voice_level {}` | **新增（P1）** | 读会话 RMS/峰值/已录时长 | `{rms, peak, ms, speaking}` |
| `voice.ended` | **新增事件** | 看门狗/VAD/取消结束时推送（白名单 `LIVE_TOPICS`） | `{id, reason:"timeout"|"vad"|"cancelled"}` |

命令注册在 `windows-shell/src/main.rs`（现 :262-263 附近）；白名单出口沿用 `engine::emit_live_state_for`。

### 4.7 反馈分层与错误映射（V6）

| 阶段 | 目标 | 呈现 |
|---|---|---|
| 按下 → OSD | ≤50ms（本地立即渲染，不等壳） | sticky「准备中…」→ 壳 `ready` 后「正在聆听… 松开结束 / 说完自动结束」（P1 加电平条 + 计时） |
| 松手 →「正在识别…」 | 立即 | transient |
| 规则命中 | 松手→执行 P50 < 700ms | 识别文本 + `指令：动作`；执行结果沿用既有 OSD |
| 语义兜底 | 后台 | `voice.intent` 回来时若当前轮已变则丢弃 |
| 失败 | — | 结构化 `{code, args}` → 前端映射下面的人话，`message` 只进日志 |

错误码映射表（建议，评审可改文案）：

| code | OSD 主文案 | detail |
|---|---|---|
| `plugin-disabled` | 语音识别未启用 | 设置 → 插件 → 本地 ASR 开启 |
| `no-engine` | 没有可用的识别引擎 | 设置 → 识别引擎 检查 |
| `no-ffmpeg` | 缺少 FFmpeg 录音组件 | 安装或修复 FFmpeg |
| `mic-unavailable` | 麦克风不可用 | 检查系统麦克风权限或是否被占用 |
| `device-fallback` | 已切回默认麦克风 | 原设备不可用 |
| `too-short` | 说话时间太短 | 按住说完再松开（tap 模式：说完稍停） |
| `unrecognized` | 未识别到语音 | 请靠近麦克风再说一次 |
| `stale` | 换台，语音结果已丢弃 | — |
| `cancelled` | 已取消 | — |
| `busy` | 正在处理上一个语音 | 稍候再按 |

### 4.8 播放期 ducking（V5）

- 触发：`Voice down` 且播放器处于播放态（含直播/点播/外置窗不处理，只做内置播放页）。
- 动作：记下当前音量 → 压到 `25%`（`VOICE_DUCK_FACTOR=0.25`，可配 0.1–0.5，设 0 视为暂停）→ 结束/取消/超时/启动失败一律恢复；恢复走 `try/finally` 语义，前端 `round` 切换与卸载都兜一次。
- 不写用户设置、不弹音量 OSD；duck 期间用户手动调音量则取消 duck 并按用户值生效（避免和用户抢）。
- 说明：mpv 只有单音量通道，duck 是临时改 `volume` 再还原；若评审要求「不改变用户可见音量值」，则 4.9 的 P1 需换 mpv 软增益/独立 audio filter，列为 Q4。

### 4.9 采集管线与延迟预算（V7）

- 采集改 `FFmpeg stdout 管道 → 内存 Vec<u8>`，壳内起读线程按 20ms 帧算 RMS，同时得到三样东西：电平条数据、VAD 判定、`voice_stop` 不再读盘。WAV 头仍在 stop 时现补，交给识别引擎的临时 wav 用完即删（保留识别引擎对文件路径的现有接口）。
- FFmpeg 参数加 `-audio_buffer_size 50` 降低 dshow 首包延迟；实测首包到达时间后决定是否把 OSD 做成两段式「准备中 → 正在聆听」并配开始提示音（避免用户开口第一字被丢）。
- 设备选择：配置项 `voice.device`（插件配置或 kv）；启动时在 dshow 设备列表里优先匹配 2.4G 接收器的 `USBAudio2.0`，否则系统默认麦克风；配置设备打开失败自动回退默认并带 `device-fallback` 提示。
- 延迟预算（目标）：钩子→前端事件 ≤20ms；FFmpeg spawn + dshow 打开 200–500ms（用「准备中」遮住）；松手→结果：规则命中 P50 <700ms、P95 <1.2s；语义兜底另走后台不阻塞 OSD。

### 4.10 路由与识别准确率（V8）

- 规则表扩展（全部在 `normalize_voice`，确定性、零推理）：
  - 「频道 N / 第 N 台 / N 台」→ `x.fluxhub.player.channel` + `arg: N`（中文数字归一：十二→12，十五→15，两→2；范围 1–999 交前端按实际频道数校验，越界回显「超出范围」）；该动作**只允许规则产出，不进语义兜底白名单**（模型无法可靠给 arg）。
  - 「上一频道 / 下一频道」→ `x.fluxhub.player.ch_prev` / `ch_next`，前端落到 `channelSwitch.stepChannel(±1)`；现有 `上一页/下一页` 保持翻页语义不变。
  - 「字幕 / 关闭字幕」「双语 / 关闭双语」「翻译 / 停止翻译」「静音 / 取消静音」接现有动作。
- 语序与容错：去空白/标点已有；补同音常见误识（频道/平道、字幕/字母）只做白名单内等价，不扩大自由匹配。
- 热词/命令词偏置（P1 实验项）：把口令词表喂给识别引擎——SAPI 用命令词表约束、FunASR 看其热词参数、whisper 用 `--prompt`；以「30 条命令词集准确率」做前后对比，达不到提升就撤，不硬留。
- 规则命中是否按 ASR 置信度拦截：**建议暂不拦**。候选 D 的 confidence 是规则先验估计、非 logprob 校准，用它拦规则命中会误杀「频道三」这类短词；等有校准置信度再评估（Q6）。
- 语义兜底的前端消费保持现状（白名单 + 代次 + `MIN_CONFIDENCE=0.75`），只补 `round` 丢弃逻辑。

### 4.11 可观测性（V9 的观测面）

日志统一带字段（沿用 `fluxhub::elog!`）：`[asr] voice start id= engine= device= readyMs=`、`voice stop id= durMs= captureMs= recogMs= routeMs= winner= textLen= intent= accepted=`、`voice cancel id= reason=`、`voice reaped id=`；**不打音频、默认不打识别原文**（隐私模式关闭打文本，普通模式截断 40 字沿用现状）。为验收提供逐轮延迟与命中率。

---

## 5. 优化项清单

### P0（可靠性闭环，建议进 0.6.63）

> 落地状态：P0-1 / P0-2 已在 0.6.63 落地；P0-5 / P0-6 已在 0.6.64 落地；P0-3 / P0-7 已在 0.6.65 落地；**P0-4 已在 0.6.66 落地**（钩子自愈：`heal_step` + 100ms housekeeping 定时器 + `GetAsyncKeyState` 非前台复位 + 失败重试/空闲周期重注册 + `FLUXHUB_WIN_TAP_GRACE_MS` 可配 140–250；注意被吞键不更新异步键态，采样只在非前台可信、前台走 30s 兜底。详见 `docs/change-note-2026-12-21-0.6.63.md` / `-0.6.64.md` / `-0.6.65.md` / `-0.6.66.md`）。**P0 全部落地**。

| 编号 | 项 | 落点 | 验收 |
|---|---|---|---|
| P0-1 | 会话看门狗 + `voice.ended` + 8s 宽限回收（V1） | `asr.rs`、`main.rs`、`remote.ts`、`engine.rs` 白名单 | 模拟不发 `stop`，20s 自动收尾、单例释放、下次按下可用；单测覆盖 |
| P0-2 | 取消：`asr_voice_cancel` + 菜单/Esc 拦截 + `round` 丢弃旧回包（V2） | `asr.rs`、`main.rs`、`remote.ts` | 聆听中按菜单立即停录，无 OSD 残留；识别中再按不出错、旧结果不覆盖新聆听 |
| P0-3 | hold/tap 双模 + RMS VAD 自动收尾（V3） | `remote_keys.rs`、`remote.rs`、`asr.rs`、`remote.ts` | tap 短按后说一句自动结束并识别；hold 行为与现状一致 |
| P0-4 | 钩子自愈：宽限/`GetAsyncKeyState` 复位/重注册（V4） | `remote_keys.rs` | 注入丢 `H up` 后 200ms 内复位并补发 up，Win 键仍正常；BLE 真机不弹系统语音输入 |
| P0-5 | 聆听期 ducking（V5） | `remote.ts`（复用播放器音量命令） | 播放中聆听音量压至 25%，结果/取消/超时/失败全部恢复原值 |
| P0-6 | 错误结构化 `code` + 前端映射（V6） | `asr.rs`、`remote.ts` | 五种失败场景 OSD 文案与 detail 与映射表一致，日志保留原始 message |
| P0-7 | 真机抓包定手势参数（V3 前提） | 仅测试脚本；结论回写 `docs/g23pro-calibration.md` | 记录按住 2s 的 H 序列（有无自动重复）、down→up 延迟、首包到达耗时 |

### P1（体验与准确率）

| 编号 | 项 | 落点 | 验收 |
|---|---|---|---|
| P1-1 | 电平条/已录时长 + 两段式「准备中→聆听」+ `asr_voice_level`（V6/V7） | `asr.rs`、`remote.ts`、`RemoteOsd` | 按下 ≤50ms 出「准备中」，ready 后出电平；首字不被吞 |
| P1-2 | 采集改内存管道、去 pcm 临时文件、`-audio_buffer_size 50`（V7） | `asr.rs` | 无 pcm 残留文件；`readyMs`、`captureMs` 有日志 |
| P1-3 | 命令词扩展：频道 N / 上下频道 / 字幕 / 双语 / 翻译 / 静音（V8） | `s7_ai_chain.rs`、`remote.ts`、`ai_voice.rs` 白名单 | 规则单测全过；「下一频道」真正切台；`channel` 不进语义白名单 |
| P1-4 | 热词/命令词偏置实验（V8） | `asr.rs` 引擎参数 | 30 条命令词集准确率有提升则保留，否则撤 |
| P1-5 | 设备选择：优先 2.4G 麦克风、记忆、热插拔回退（V7） | `asr.rs`、`main.rs` | 2.4G 下自动选接收器麦；拔掉后回退默认并提示 |
| P1-6 | 提示音：开始/成功/取消（可关） | `remote.ts` + 壳或 WebAudio | 设置项可关；静音场景无突兀 |
| P1-7 | 可观测字段与设置页语音键状态卡 | `asr.rs`、设置页 | 日志含逐轮延迟；状态卡显示引擎/设备/最近延迟 |

### P2（进阶）

| 编号 | 项 | 说明 |
|---|---|---|
| P2-1 | 降噪 / AEC | dshow 音频滤镜或 WASAPI 采集；远场与音箱场景 |
| P2-2 | 多语种命令（中/英） | 与识别语言 `language` 联动 |
| P2-3 | 自定义热词与别名 | 用户自定义口令 → 动作映射，走独立配置域并热刷新 |
| P2-4 | 隐私模式 | 日志不打识别文本；OSD 结果停留时长可调 |
| P2-5 | 首次使用引导 | 首次按下 OSD 引导「按住说话 / 说完稍停」 |

---

## 6. 验收方案

### 6.1 机检（不依赖真机）

- `windows-shell` 单测（新增）：看门狗到点自动收尾并释放单例；`ended` 会话可被 `stop` 取走、过期被回收；`cancel` 后无残留且 `stop` 返回 `no-session`；tap 模式尾静音截止与 10s 上限；`voice_stop`/`cancel` 幂等；错误码五种来源各一条。
- `s3_remote_gate` 契约：钩子 `mode`/`heldMs` 字段存在；`voice.ended` 在 `LIVE_TOPICS`；前端无自建手势阈值表（沿用现有「不许硬编码键表」的检查思路）。
- 前端 store 机检（`.workbuddy/tmp/osd-check/` 既有 harness）：`round` 丢弃旧回包；`voice.ended` 触发收尾；取消后 `voiceActive=false` 且 OSD 清；ducking 在原值/压降/恢复三态间闭环；OSD 机检 42/0、静态 28/0 不回归。
- `npm run check`、`probe:win` 102/0、`probe:playlist` ALL PASS 不回归。
- 内核 gate：`cargo test --no-default-features` 各 gate 0 failed（`normalize_voice` 新词条单测在 `s7_ai_chain` / 内核测试内）。

### 6.2 真机矩阵（已装 exe，Explorer 启动）

| # | 场景 | 期望 |
|---|---|---|
| 1 | 短按（tap，<150ms）后说一句并停顿 | AutoEnd 收尾、识别、执行；OSD 无残留 |
| 2 | 按住说话 2s 松开（hold） | 与现状一致，多出计时/电平 |
| 3 | 按住 >20s | 看门狗自动收尾并识别（或按 Q2 结论取消），OSD 更新 |
| 4 | 注入不发 `Voice up` | 超时自动收尾；再按可用；无「已在录音中」 |
| 5 | 聆听中按菜单键 / Esc | 立即取消，OSD「已取消」1.2s 后清 |
| 6 | 识别中立刻再按语音键 | 新一轮正常；旧回包不覆盖新聆听 OSD |
| 7 | 播放中按住说「下一频道」 | 聆听期音量压低、结束后恢复；切台成功 |
| 8 | 识别/语义在途时遥控切台 | 旧结果丢弃，OSD「换台，语音结果已丢弃」（依赖 Q7） |
| 9 | 插件未启用 / 无引擎 / 无 FFmpeg / 麦被占 | OSD 映射文案正确、detail 可操作 |
| 10 | 2.4G 接收器插入 | 自动选接收器麦；拔掉后回退默认并提示 |
| 11 | 无声 3s / 极短 0.1s | 分别「未识别到语音」/「说话时间太短」，可重试 |
| 12 | 外置播放窗口 + 语音键 | 行为不崩溃、不误改外置窗状态（ducking 不作用于外置窗） |

### 6.3 指标

按下→OSD ≤50ms（P1 两段式后：至「准备中」）；松手→执行（规则命中）P50 <700ms、P95 <1.2s；30 条命令词集准确率（现状基线先测一次）；录音会话泄漏 = 0；OSD 残留 = 0；日志中每次语音都有 `id` 贯穿 start/stop/cancel/ended。

---

## 7. 不做清单

- **不做唤醒词**：物理键已是最低误触发方案，常开麦的隐私与功耗不值。
- **不回落系统 Win+H 语音输入**：语音键归 FluxHub 接管；FluxHub 不可用时放行成普通 Win 点按（现状），不改系统设置。
- **不做开放听写/语音翻译**：定位是遥控指令，不是听写机；越界内容只回显不执行。
- **不把语音语义结果落成不可撤回的动作**：白名单 + 代次 +（Q7 落实后）换台作废三件套不改。
- **不把录音持久化**：内存缓冲或临时文件用完即删，不做历史录音。
- **不为语音键单独加设置页大改版**：P1-7 只做状态卡，复用现有设置布局。

---

## 8. 风险、前提与待评审拍板项

### 风险

1. **最大前提是真机手势未知**（V3/P0-7）：若按住确实不发 H 自动重复，tap/AutoEnd 就从兜底变成主路径，P0-3 的 VAD 调参直接决定可用性——建议 P0-7 抓包排第一。
2. **VAD 阈值随环境噪声漂移**：用相对底噪 + 绝对下限双条件；阈值放常量、首版不做设置项。
3. **看门狗与前端 `stop` 竞争**：以会话 `id` + `ended` 标志保证幂等，单测专门覆盖「同时到达」。
4. **ducking 与用户音量操作打架**：duck 期间用户手动调音量则以用户为准并退出 duck（4.8）。
5. **mpv 单音量通道**：duck 是临时改值再还原，必须保证 `finally` 语义；若要求绝对不碰用户音量值，改走 P1 独立增益（Q4）。

### 待评审拍板（给推荐项，同意即按此开工）

| 编号 | 问题 | 推荐 |
|---|---|---|
| Q1 | 手势模式默认策略 | `auto`（按时长自动判 hold/tap），设置可强制 hold 或 tap |
| Q2 | hold 超 20s 看门狗到点后 | 自动收尾并尝试识别（用户可能只是话长），不直接丢弃 |
| Q3 | 取消手势 | 菜单键 + Esc（BLE 都能用）；返回键仅 2.4G 附带支持 |
| Q4 | ducking 方式 | 压至 25% 并恢复原值（不暂停）；幅度可配，0 视为暂停 |
| Q5 | 「频道 N」动作协议 | `actionId + arg`（`x.fluxhub.player.channel` + `arg:N`），不进语义白名单 |
| Q6 | 规则命中是否按 ASR 置信度拦截 | 暂不拦；等有校准置信度（logprob/多采样）再评估 |
| Q7 | 换台代次（V9） | 在切台入口（`channelSwitch` 经 `player_cmd load` 或前端调 `live_gen_bump`）推进 gen；若评审确认现网已推进则关闭 V9 |
| Q8 | 错误文案归属 | 壳给 `code`，前端映射人话；壳不再拼可读中文进返回体 |
| Q9 | 本轮范围 | P0-1～P0-7 进 0.6.63；P1 排 0.6.64 起；P2 按需 |

---

## 9. 落地顺序

1. P0-7 真机抓包（半天，定 hold/tap 与首包耗时）→ 回写 `docs/g23pro-calibration.md`。
2. P0-1 看门狗 → P0-2 取消 → P0-3 双模 → P0-4 钩子自愈 → P0-6 错误码 → P0-5 ducking（按依赖排，前四项都在 `asr.rs`/`remote_keys.rs`/`remote.ts` 三处，尽量同一批改完）。
3. 机检 + 真机矩阵 12 项过一遍 → 按既有发版流程走 `release.ps1 -Bump patch`，变更说明单写 `docs/change-note-2026-12-21-0.6.63.md`。
4. 评审若对 Q7 拍板「现网已推进 gen」，则在本次一并关闭 V9 并在验收矩阵第 8 项留证据；否则把切台入口 bump gen 纳入 P0 范围。
