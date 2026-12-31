# FluxHub · 桌宠设计（Windows · 脱离主程序常驻桌面）

> 状态：设计稿 v0.3（2026-12-25）；**P1 MVP 自 0.6.88 起落地**（独立 exe `fluxhub-pet.exe`、随安装包分发、宿主 `pet_ipc` 拉起 + 管道控制 + 播报/任务/失败事件）；后续 v0.2–v0.12 已补齐桌宠语音、显隐、全屏避让、生命周期、配饰/皮肤/漫步、按住说话与离线语料点播（R48）及让麦/停读（R49–R51），当前版本 0.6.136；真机语音听感与按键仍属人工复核项。
> v0.2（0.6.90）：**桌宠语音落地**——解除「未点击不发声」，桌宠用 WebView2 本地系统语音（Web Speech）念自己的短提示；主壳 SAPI 已在念的 `announce.speak.start` 不重复念（避免双声）；右键菜单可静音；`release.ps1` [1c/5] 先构建桌宠页（`npm run build:pet`）。详见 §5「桌宠语音」。
> v0.3（0.6.90）：**形象重设计 + 声情并茂**——「小流」（v0.7 起改名「果果」）改为分层体积渲染（径向渐变身体/肚皮/四肢/眼球/灯泡 + 高光/反光/腮红/描边），表情更丰富（笑眼、张嘴吐舌、星星眼、> < 委屈 + 汗滴、波浪嘴、睡 z、思考上视、播报口型带舌、嘴边声波）；语音按事件给语速/音高与情绪短尾。详见 §5 与 `docs/change-note-2026-12-25-0.6.90.md`。
> v0.4（0.6.91）：**一键显隐落地**——托盘菜单「显示桌宠」勾选项 + 托盘左键双击 + 右键「隐藏桌宠」+ 设置页「桌宠」卡开关，四入口同一实现 `apply_visible`；隐藏只收窗口、进程与托盘图标保留、期间事件丢弃不表演；状态记 `pet.json` 的 `visible`（默认 true），重启按上次状态显示或静默待托盘。详见 §4「显隐与记忆」与 §5。
> v0.5（0.6.96 同版本第 11 次重建）：**全屏避让落地**——`SHQueryUserNotificationState` 命中 `QUNS_BUSY` / `QUNS_RUNNING_D3D_FULL_SCREEN` / `QUNS_PRESENTATION_MODE`，或前台窗口占满整个显示器（未最大化、非桌面/任务栏、非本进程）时自动隐藏桌宠，退出后恢复原位置；约 1.2s 轮询，独立于用户偏好 `visible`（不写 `pet.json`、不动托盘勾选），避让期间 IPC 事件照旧丢弃不补播；单测 `fullscreen_avoid_only_for_busy_d3d_presentation`，真机全屏窗口实测 `autoHide=true/false` 与桌宠窗口 `IsWindowVisible` 翻转，证据 `verify-0.6.96/wide/`。
> v0.6（0.6.96 follow，用户 2026-12-25 定案）：**生命周期随主程序**——桌宠随 FluxHub 启动而拉起、随 FluxHub 关闭而关闭（`RunEvent::Exit` 发 `pet.quit` + Job `KILL_ON_JOB_CLOSE` 强杀兜底 + 桌宠看门狗查宿主互斥量）；「开机自启」改指向主程序 exe；设置页与右键菜单文案同步。详见 §4「生命周期（v0.6）」、§9 与 `docs/change-note-2026-12-25-0.6.96.md` §五。
> v0.7（0.6.96 同版本重建，2026-12-26；含后续 §十五 同次收尾）：**P2 完善 + 启动/退出声音回应**——`listening`/`thinking` 由宿主 `voice_session_update` 接线，`busy` 态由宿主约 900ms 巡检三引擎 → `task.progress`（头顶进度环）；气泡队列（1 当前 + 1 排队位、critical 抢占并把被顶掉的 transient 压回排队位、同 `eventKey` 2s 合并、`pet.bubble` 开关）；主窗口前台抑制补 `sync_state` 主动同步；大小三档 96 / 128 / 160（`pet.json size`，托盘 / 右键 / 设置页三入口）；多显示器恢复（显示器设备名 + 归一化坐标，断开回主屏右下角）；设置页「桌宠」补大小 / 气泡 / 语音 / 穿透 / 归位 / 随软件（固定开启）；`npm run probe:pet` 契约探针；**启动问候 / 退出告别**（宿主隐藏主窗后留 3.0s 告别窗口再 `pet.quit`；告别语「果果拜拜啦～」）。**桌宠改名「果果」**（原「小流」）；**全局快捷键 Ctrl+Alt+H** 切换显隐（`RegisterHotKey`，右键「隐藏桌宠」项带快捷键提示）；气泡到期自动收起（`bubbleSeq` 令牌，原 `bubble === b` 在 `$state` 代理下永不成立）与拖拽落点改为松手后采样（原 `start_dragging` 立即返回记到起点）。详见 `docs/change-note-2026-12-25-0.6.96.md` §十五。
> v0.8（0.6.96 同版本第 14 次重建，2026-12-26）：**P3 前两项落地**——**皮肤换色**（`pet.json skin`：经典 / 蜜桃 / 葡萄 / 海蓝，四套 CSS 变量色板，只换配色不改形象；右键轮换 + 设置页分段 + `sys.skin`）与**桌面漫步**（`pet.json walk` 默认关；壳线程沿当前显示器工作区底边约 50px/s 水平挪窗、到边折返、暂停于拖动 / 锁定位置 / 隐藏 / 全屏避让；落点写回 `pet.json`；`sys.walk` 驱动页面转身镜像 + 摇摆步态；托盘勾选 / 右键 / 设置页 / `Ctrl+Alt+W` 四入口同一实现 `apply_walk`）；`probe:pet` 20 条（+2）。详见 §4 / §5 / §8 与 `docs/change-note-2026-12-25-0.6.96.md` §十八。
> v0.9（0.6.96 同版本第 15 次重建，2026-12-26）：**P3 第二批配饰落地**——`pet.json accessory` = 无 / 蝴蝶结 / 小皇冠 / 围巾 / 小披风，默认无；固定配色 SVG 小件（渐变 + 裁剪）叠在身体图层之上，不改配色与表情、四套皮肤通用；右键菜单「配饰」行轮换 + 设置页「桌宠配饰」五段分段同源 `apply_accessory` 写盘并广播 `sys.accessory`；`probe:pet` 21 条。详见 §5「配饰」与 `docs/change-note-2026-12-25-0.6.96.md` §十九。
> v0.10（0.6.96 同版本第 16 次重建，2026-12-26）：**形象打磨 + 语音音色两档**——手由圆球改为「小手套」（手臂胶囊 + 圆手掌 + 小拇指 + 指缝弧 + 高光，画在身体之上、配饰之下；待机轻摆 / 走路摆臂 / 开心举手），小脚加脚背高光、天线加灯座；`pet.json voiceTone` = `soft` 柔和（新默认：低基频、慢语速、略收音量，去笑声短尾）/ `child` 儿童（v0.7 童声保留），设置页「桌宠音色」分段 → `pet.config` → `sys.voiceTone`；`probe:pet` **23 条**。详见 §5「桌宠语音」「形象打磨」与 `docs/change-note-2026-12-25-0.6.96.md` §二十。
> v0.11（0.6.96 同版本第 17 次重建，2026-12-26）：**P3 收官「按住果果说话」**——按住桌宠本体 ≥600ms（不拖动）起录 → 复用宿主 ASR 录音 / 识别链路（与遥控器「按住说话」同一会话、同一看门狗；`asr_voice_stop { route:false }` 只取识别文本，不当遥控指令执行、不触发语义兜底）→ 本机回环模型 Qwen3-4B 以「果果」人设作答（≤40 字口语，原话只发 `127.0.0.1`，云开关关着也能用）→ `talk.reply` 回推 → 桌宠气泡 + 本机语音念出（`talk.reply` / `talk.error` 两档语气随 `voiceTone`）；起录失败走 `talk.error`；`seq` 丢弃旧轮回包；`probe:pet` **24 条**。详见 §5「和果果说话（v0.11）」与 `docs/change-note-2026-12-25-0.6.96.md` §二十一。
> 上游：`design/windows/README.md`（Tauri 2 + WebView2 壳）、`docs/p1-producer-verify-2026-12-25.md`（P1 播报生产者与 `announcement:visual`）。
> 一句话：**「果果」是随 FluxHub 生命周期运行的桌面精灵（主程序启动即拉起、退出即关闭；v0.7 起由「小流」改名）**，负责把播报、语音状态、任务与故障提示变成看得见的桌面反馈，并作为主界面的快捷入口。

## 1. 定位与边界

| 做 | 不做 |
| --- | --- |
| 主程序之外的第二个「显示面」：P0 视觉提示（免打扰也不丢）、播报/语音/任务/故障的状态表情与气泡 | 不做养成（喂食、亲密度、金币）、不做内购皮肤商城 |
| 桌面常驻入口：单击唤起主窗口，右键菜单做显隐/穿透/大小/自启/退出 | 不替代主窗口做播放控制面板，不放播放器控件 |
| 随主程序生命周期（v0.6）：独立 exe，由 FluxHub 启动时拉起、退出时关闭；允许单独先退；开机自启指向主程序（默认关） | 不脱离软件常驻、不弹窗、不抢焦点、不进任务栏与 Alt-Tab |

**「随软件」的判定（v0.6，用户 2026-12-25 定案）**：主程序启动时桌宠在同一桌面就位；主程序退出（正常关闭、被强杀或崩溃）后桌宠必须在数秒内退出、不残留进程；桌宠单独退出不影响主程序，下次启动主程序再拉起。主窗口最小化/隐藏时桌宠照常显示。

## 2. 进程形态选型

| 方案 | 满足脱离 | 成本 | 结论 |
| --- | --- | --- | --- |
| A 同进程第二窗口（`WebviewWindow`） | 否：主进程退出即消失 | 最低 | 不符合语义，弃 |
| **B 独立 Tauri 2 + WebView2 进程 `fluxhub-pet.exe`** | 是 | 复用 Svelte/SVG/CSS 动画与现有透明窗/DPI 经验；常驻约 50–70 MB（共享 WebView2 运行时） | **推荐，首版** |
| C 原生 Win32 分层窗 + Direct2D/GDI+ | 是 | 内存 <15 MB，但动画、气泡排版、主题与多语言全靠手写，与前端技术栈割裂 | 低配模式备选，不进首版 |

独立壳放 `pet-shell/`（新 workspace 成员，独立 `Cargo.toml` 与 `tauri.conf.json`），只做三件事：建透明置顶窗、连命名管道收事件、调 Win32 做命中/全屏避让。**不链接** mpv、ASR、下载、播报调度器，任何主程序崩溃不影响桌宠。

前端沿用同一个 Svelte 工程，新增第二入口（`src/pet.html` + `src/pet-main.ts`），由 `pet-shell` 加载自己的 `frontendDist`（`dist-pet/`，`vite.pet.config.ts` 单文件打包，避免与主 bundle 的多入口冲突）。

## 3. 进程间通信（IPC）

- 通道：Windows 命名管道 `\\.\pipe\fluxhub-pet-<用户SID>`，流式 JSON Lines，管道 ACL 仅当前用户。
- 方向：
  - 主程序 → 桌宠：`event`（状态/提示，单向、可丢弃，不要求确认）；
  - 桌宠 → 主程序：`request`（`show_main` / `hide_main` / `toggle_main` / `open_settings` / `sync_state`），以及 v0.11 对话的 `talk_start {seq}` / `talk_stop {seq}`（按住果果说话：起录 / 停录；宿主回推 `talk.reply` / `talk.error`）。
- 主程序侧发送**永不阻塞业务线程**：`pet_ipc::notify()` 只入内存队列，后台线程连接并写；桌宠未运行（`ERROR_FILE_NOT_FOUND`）直接丢弃并 1 s 退避重连。
- 约束：单条 ≤ 4 KB，超长截断；**不传 ASR 识别原文、不传文件路径、不落盘**；状态类事件 50 ms 合并；协议版本字段 `v:1`，未知 `type/name` 忽略不报错。

事件白名单（与 `announce_producer.rs` / `remote.ts` 的既有口径一致）：

| name | data（示例） | 桌宠行为 |
| --- | --- | --- |
| `announce.visual` | `{text, scene, priority, eventKey, requestId}` | critical 气泡 ≥4 s + `error` 表情；来自 `announcement:visual`（P0 `visualRequired`）；不发声（仅视觉落点） |
| `announce.speak.start` | `{text, scene, priority, ms?}` | `speaking` 表情 + transient 气泡；**不重复念**（主壳 SAPI 正在朗读同一段）：先 `cancel()` 自己正在念的短提示再让位口型 |
| `announce.speak.end` | `{}` | 结束口型，回 `idle` |
| `voice.state` | `{state: 'listening' \| 'thinking' \| 'idle'}` | `listening` / `thinking` 表情，不出气泡；宿主由 `voice_session_update`（recording / processing / idle）映射 |
| `voice.result` | `{ok, actionId?}` | `ok` → `happy` 0.8 s；`!ok` → `error` 1.5 s（不复述原文，不发声） |
| `task.done` | `{text, count}` | `happy` + transient 气泡 + **念出文案**（默认「下载完成」/「N 个任务已完成」） |
| `task.progress` | `{running, percent?, count?}` | `busy`（下载中天线灯泡外进度环：percent 已知画弧、0 转圈）；`running=false` 回 `idle`；宿主约 900ms 巡检三引擎 `*_list` 节流推送 |
| `player.state` | `{state: 'playing' \| 'paused' \| 'error'}` | `playing` 时 idle 更安静；`error` 不单独弹泡（走 `playback.failed`） |
| `playback.failed` / `live.error` | `{text}` | `error` 表情 + transient 气泡 + **念出文案**（P1，文案同播报默认文案） |
| `intent.due` | `{text, id?, dueAt?}` | `happy` + transient 气泡（「时间轴」）+ **念出文案**（安排已到期；主窗口前台也照常念） |
| `app.visibility` | `{visible: bool}` | 主窗口前台可见时按配置抑制 transient 气泡（critical 不禁）；不影响发声；桌宠启动 / 唤回时发 `sync_state` 主动拉取 |
| `app.exit` | `{graceMs}` | 宿主退出前告别窗口：页面念 `APP_BYE_TEXT`（`app.exit` 语气）；隐藏 / 全屏避让中不发声；随后宿主发 `pet.quit` |
| `sys.size` / `sys.bubble` / `sys.voice` / `sys.voiceTone` / `sys.passThrough` | `{size,width}` / `{enabled}` / `{enabled}` / `{tone}` / `{state}` | 壳广播当前设置（托盘 / 右键菜单 / 设置页 / 快捷键多入口同源），页面即时更新 |
| `sys.skin` / `sys.accessory` / `sys.walk` | `{skin}` / `{accessory}` / `{enabled,walking,dir}` | 壳广播皮肤换色 / 配饰 / 桌面漫步（v0.8–v0.9），页面即时换色、戴配饰或切步态 |
| `talk.reply` | `{seq, ok, code, text}` | 对话结果（v0.11）：气泡（不受主窗前台抑制）+ 念出（`talk.reply` / `talk.error` 语气）+ `happy` / `error` 表情；`seq` 与当前轮不一致丢弃 |
| `talk.error` | `{seq, code, text}` | 起录失败（v0.11：语音识别未启用 / 被占用 / 无麦克风等）：`error` 表情 + 气泡 + 念出兜底口语；`seq` 不符丢弃 |
| `talk.recite` | `{seq, kind, label, title, author, dynasty, lines}` | 离线语料直出（R48：唐诗 / 宋词 / 儿歌 / 故事）：标题气泡（念完才收）+ 逐句念完整篇；`seq` 不符丢弃 |
| `pet.wake` | `{}` | 第二实例唤起已有实例到最前 |

## 4. 窗口与系统行为（Win32）

- 窗体：`transparent: true`、`decorations: false`、`shadow: false`、`alwaysOnTop: true`、`skipTaskbar: true`、`focus: false`（加 `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`，点击不抢焦点、不打断全屏播放）。
- DPI：启动即 `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)`（同主壳）；尺寸按逻辑像素（小 96 / 中 128 / 大 160，v0.7 落地：`pet.json size` = `small/medium/large` 默认 `large`；窗口恒 300×340，页面按 `--pet-scale` 0.6/0.8/1.0 以底边中点为锚缩放，气泡与菜单跟随 `--pet-h` 让位；托盘三项勾选 / 右键轮换 / 设置页分段三入口同源 `apply_size`），跨屏时读窗口所在屏 `scale_factor` 自动放大；SVG 矢量部件无需换图。
- 鼠标命中：
  - 前端经 `pet_set_hit(rects)` 上报可交互矩形（身体包围盒、气泡、菜单）；
  - 壳的 `WM_NCHITTEST` 对不在矩形内的透明像素返回 `HTTRANSPARENT`，鼠标落到下层桌面/窗口；
  - 「锁定位置」模式改调 `set_ignore_cursor_events(true)` 整窗穿透，仅托盘/右键菜单可解锁。
- 拖拽与吸附：按住身体移动超过 4 px 进入 `dragging`，调 `startDragging()`；松手后离屏幕边缘 < 40 px 贴边吸附；位置写入 `%LOCALAPPDATA%\fluxhub\pet.json`（v0.7：存 `monitor` 显示器设备名 + `fx/fy` 屏内归一化坐标，同时保留 `x/y` 兼容旧版；启动按设备名找回原屏并夹在屏内，该屏已断开 → 回主显示器右下角默认位，旧配置无 `monitor` 字段才沿用绝对坐标 + 虚拟屏相交校验；设置页「归位」发 `pet.reset_position` 清记忆回默认位）。
- 默认站位：主显示器工作区右下角，任务栏上方 16 px，避开系统托盘区；不覆盖任务栏。
- **桌面漫步（v0.8 / P3，默认关）**：`pet.json` 的 `walk`（默认 `false`）。开启后 `fluxhub-pet-walk` 线程每 40 ms 把窗口水平挪 2 px（≈50 px/s，y 不动），范围限当前显示器工作区（`MonitorFromWindow` + `GetMonitorInfoW.rcWork`，不压任务栏、不跨屏），到边沿由纯函数 `walk_step` 夹住并折返、经 `sys.walk` 广播新方向；按住左键拖动 / 锁定位置（穿透）/ 桌宠隐藏 / 全屏避让时自动暂停并在停下时写回落点（与拖拽落点同格式：`x/y` + `monitor/fx/fy`，行走中每 5 s 也落盘一次）；入口：右键菜单「桌面漫步」、托盘勾选「桌面漫步」、设置页开关、全局快捷键 `Ctrl+Alt+W`（`HOTKEY_WALK`），四入口同一实现 `apply_walk(app, enabled, source)`（写 `pet.json` → 同步托盘勾选 → 广播 `sys.walk{enabled,walking,dir}`）；页面 `walking` 时走 `waddle` 摇摆步态，`dir=-1` 时 `.rig` 以身体中线镜像转身（`prefers-reduced-motion` 下不动画）；关闭时线程只做 160 ms 一次的廉价检查，不占 CPU。
- 全屏避让：`SHQueryUserNotificationState` 为 `QUNS_BUSY` / `QUNS_RUNNING_D3D_FULL_SCREEN` / `QUNS_PRESENTATION_MODE` 时隐藏（Boss key），状态退出后恢复原位置。
- 单实例：`CreateMutexW("Local\\FluxHubPet")`，已有实例时发 `pet.wake` 退出。
- 生命周期（v0.6，0.6.96 follow：**随软件启动、随软件关闭而关闭**）：
  - 启动：宿主 `setup` 末尾 `pet_ipc::spawn_pet()` 拉起桌宠（`CREATE_NO_WINDOW`）；桌宠不在线时主窗口 OSD 照旧工作，**功能不依赖桌宠**；
  - 关闭（三层）：① 宿主 `RunEvent::Exit` 同步写 `pet.quit` → 桌宠 `app.exit(0)` 并记 `quit from host`（`boot.log` 记 `[pet] quit notified (host exit)`）；② `spawn_pet` 把桌宠 Assign 进 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 的 Job（`boot.log` 记 `[pet] job assigned pid=… kill-on-host-exit`），宿主被强杀/崩溃时内核随之终止桌宠；③ 桌宠看门狗每 0.7s `OpenMutexW("Local\\FluxHubHost")`（宿主单实例互斥量，宿主存活期间一直持有），连续 4 次查不到即自退并记 `host gone, exit`——覆盖桌宠被单独启动、旧版残留、Job 绑定失败；
  - 桌宠单独退出（右键/托盘「退出桌宠」）仍允许，主程序不受影响；下次宿主启动重新拉起；
  - 开机自启：HKCU `Run\FluxHub` 指向**主程序 `fluxhub.exe`**（开机起 FluxHub，桌宠随宿主拉起）；默认**不写**，仅当用户显式勾选「随软件开机自启」才写；写入时顺手清旧版 `Run\FluxHubPet` 值；卸载清理该项。
- **显隐与记忆（v0.4）**：
  - 唯一实现 `apply_visible(app, visible, source)`：切窗口显隐 → 同步托盘菜单勾选 → 写 `%LOCALAPPDATA%\fluxhub\pet.json` 的 `visible` → 向页面发 `sys.visibility`（隐藏时立即 `cancel()` 正在念的短句、收气泡、回 `idle`）。
  - 入口：① 托盘菜单首项「显示桌宠」勾选项（`toggle_pet`，隐藏后托盘图标仍在，随时一键唤回）；② 托盘图标左键双击；③ 桌宠右键菜单「隐藏桌宠」（`pet_set_visible`，命令需在 `permissions/pet.toml` 授权）；④ 主程序设置页「桌宠」卡开关（`host_command pet_visibility_get/set`：读写 `pet.json`，经 `send_now("pet.visibility")` 同步；桌宠离线且要显示时 `spawn_pet()`）。
  - 隐藏期间：桌宠进程与托盘保留，壳在 `ipc.rs` 直接丢弃事件（不弹泡、不发声，记 `event skipped (hidden)`）；不做全屏避让的替代。
  - 设置页「桌宠」余项（v0.7）：`pet_settings_get/set` + `pet_position_reset`（宿主 `pet_ipc::settings/set_settings/reset_position`）读写 `pet.json`，除 `visible` 外的 `size / bubble / voice / passThrough` 经 `pet.config` 管道热同步（离线只落盘下次生效）；`followApp` 按 v0.6 定案固定开启，设置页只读展示；显示当前显示器记忆（`monitor`）与「归位」按钮。
  - 记住上次状态：启动 `setup_window` 按 `pet.json visible` 决定是否 `show()`（`tauri.conf.json` 窗口默认 `visible:false`，隐藏启动不闪窗）；缺失/坏值按显示。
- **窗口整洁（v0.5，0.6.96）**：`release` 以 `windows_subsystem = "windows"` 编译（此前是控制台子系统，启动即多带一个 `ConsoleWindowClass` 黑框）；宿主 `spawn_pet` 加 `CREATE_NO_WINDOW`（debug 也不闪框）。`apply_exstyle` 设 `WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE` 并清 `WS_EX_APPWINDOW`，`SetWindowPos(FRAMECHANGED)` 让任务栏重判；tao 在 `show/hide` 时会按自身窗口标志整份重写 `GWL_EXSTYLE`（此前在 `show()` 之前贴样式会被抹掉，实测 `ex=0x40118` 带 APPWINDOW），故改为 `show()` 之后贴，且 `apply_visible` 每次 `show` 后重贴（实测 `ex=0x8000198`）。桌宠只保留那一个 300×340 透明贴图窗，不进任务栏、不进 Alt+Tab、被点不抢焦点。
- 打包：`release.ps1` 产出 `pet-shell/target/release/fluxhub-pet.exe`，并入 `windows-shell` 安装资源；`user-install.ps1` 复制到 `%LOCALAPPDATA%/Programs/FluxHub/`（与主 exe 同目录）；卸载结束进程并清自启项、`pet.json` 保留用户设置（与现有设置策略一致）。

## 5. 形象与状态机

**「果果」**（v0.7 起改名，原名「小流」）：由信号波纹凝成的小水滴精灵。圆润水滴身体 + 头顶短天线（暖黄发光小球 + 两侧信号弧）+ 亮面大眼 + 小手套（v0.10，原小圆手）+ 小脚 + 脚下软影。全部是 SVG 分层部件（渐变定义 / 影子 / 脚 / 天线 / 身体 / 肚皮柔光 / 高光 / 反光 / 腮红 / 小手套 / 配饰 / 五官 / 声波 / 气泡），不用序列帧。

**立体感来源（v0.3）**：`viewBox 0 0 160 176`，每层都有体积与材质——身体 `radialGradient`（左上 `#b6fff6` → `#5fe0d2` → `#2aa9a3` → 右下 `#0f5f73`）+ 深青描边；左上白色高光弧（`spec`）与右下暖色反光弧（`rim`）；肚皮柔光椭圆（`bellyGrad`）；双颊腮红（`blushGrad` 渐隐）；眼球渐变 + 双高光点；天线灯泡渐变 + 光晕（`haloGrad`）；四肢/脚各有径向渐变，软影 `shadowGrad` 渐隐。品牌色青蓝为主体、暖黄只用于天线点缀；气泡底色随系统亮暗（浅底深字 / 深底浅字）。

**形象打磨（v0.10）**：
- 手：两个圆球（`r=11`）改为「小手套」——手臂胶囊（`hand-arm`，无描边、径向渐变融进身体侧前方）+ 圆手掌（`hand-palm`，`--skin-line` 1.2 细描边）+ 上侧小拇指（`hand-thumb`）+ 两指缝弧（`hand-crease`）+ 斜向高光（`arm-shine`）；单侧由 `{#snippet handSide(cls)}` 绘制、右手 `<g transform="translate(160 0) scale(-1 1)">` 镜像复用；图层在身体高光/腮红之后、配饰之前（披风/围巾仍盖在手臂之上，露出手掌外缘）。
- 脚：椭圆略放大并加脚背高光（`foot-shine`）；天线：灯下加底座椭圆（`antenna-base`，腿渐变 + 细描边）。
- 动效：待机 `handBob`（3.4s 轻摆，左右差半拍）、走路 `.pet.walking .hand` 走 `handSwing`（0.44s 交替摆臂）、开心 `.state-happy .hand` 走 `handCheer` 举手；`prefers-reduced-motion` 下手臂/脚/天线底座动效全部关闭。

| 状态 | 眼睛/嘴 | 动作 | 触发 | 退出 |
| --- | --- | --- | --- | --- |
| `idle` | 亮面大眼（双高光）/ 微笑 | 3.2 s 呼吸、4.8 s 眨眼、天线轻摆与信号弧呼吸 | 默认 | 其他状态触发 |
| `listening` | 更大的亮晶晶眼（星点高光）/ 期待笑 | 身体前倾，天线信号弧加亮 | `voice.state=listening` | `thinking` / `idle` |
| `thinking` | 小圆眼向右上看 / 小圆嘴 | 天线旋转 | `voice.state=thinking` | 结果事件 |
| `speaking` | 眯眼弯弯 / 开合口型带小舌头 | 随音节口型开合；气泡显示文案；天线摆动 | `announce.speak.start` | `announce.speak.end` 或估时到期 |
| `happy` | `^ ^` 笑眼 / 张嘴大笑吐舌 | 跳一下 + 两侧闪星 + 腮红 | `voice.result=ok`、`task.done`、`intent.due` | 0.9–1.1 s 回 `idle` |
| `error` | `> <` 眼 / 波浪委屈嘴 | 抖动 + 右额汗滴下坠 + 天线耷拉（-26°） | `playback.failed`、`live.error`、`announce.visual`、`voice.result=!ok` | 1.4–4.2 s 或气泡收起 |
| `sleeping` | 闭眼弧 / 小圆嘴 | 缩成团、极慢呼吸、三个 `z` 飘起 | idle 连续 3 min，或系统免打扰时段且无事件 | 任意事件/点击 |
| `dragging` | 保持当前表情 | 身体摇摆、手脚悬空摆动 | 按住身体移动 > 4 px | 松手回 `idle` 并吸附 |
| 任意 + 念提示 | 保持当前表情 / 嘴边白色声波弧 | `talking` 时三圈声波依次扩散（`ring`） | 桌宠自身语音 `onstart`→`onend/onerror` | 说完或被打断 |

**气泡规则**：
- 位置：头顶上方 8 px，靠屏幕右/上边缘时自动翻到下方或左侧；最大宽 260 px、最多 2 行，超出省略。
- 时长：`transient` 2.2 s 自动收；`critical` ≥4 s 且带感叹图标与描边、提供手动关闭；`speaking` 气泡随播报结束收起。
- 并发（v0.7 落地）：同一时刻最多 1 个当前气泡 + 1 个排队位（`queuedBubble`）；`critical` 可抢占并压回被顶掉的 transient；排队的 transient 可被更新的 transient 替换、不顶掉排队的 `critical`；transient 2.2s、critical 4.2s，到期 / 手动 × / 播报结束 `finishBubble()` 自动接上排队位。
- 去重（v0.7 落地）：主窗口可见且在前台时，transient 气泡不出（只做表情），`critical` 仍出（作为 P0 视觉提示的第二落点）；同 `eventKey`（`announce.visual` / `intent.due` 带；缺省用文案）2s 内合并——在显示的更新文案不重弹、排队的更新排队位、其余丢弃；设置页 / 右键菜单 / `pet.json` 的 `bubble=false` 关掉气泡只留表情（所有气泡含 critical 都不出）。
- 前台同步（v0.7）：宿主在主窗 `Focused` 变化推 `app.visibility`；桌宠启动与 `sys.visibility` 唤回时发 `pet_request sync_state`，宿主 `pet_ipc` 回 `app.visibility` + 当前 `task.progress` 快照（隐藏期间被丢弃的边沿由此对齐）。

**桌宠语音（v0.2）**：
- 引擎：桌宠页内 WebView2 `window.speechSynthesis`（本机系统音色，离线、不经网络、不依赖主壳 `com.acme.tts` 与 SAPI 进程），只念短句，不参与主壳播报调度、不改音量/ducking。
- 念什么：桌宠自己弹的短提示 —— `intent.due`（安排已到期）、`task.done`（下载完成 / N 个任务已完成）、`playback.failed`、`live.error`，文案即气泡文案（去空白、上限 160 字）。
- 不念什么：`announce.speak.start`（主壳 SAPI 已在朗读同一段文本，桌宠只做口型与气泡，避免双声，并先 `cancel()` 自己正在念的短句让位）、`announce.visual`（按设计是仅视觉的 P0 落点）、`voice.state` / `voice.result` / `app.visibility` 等无文案或纯状态事件。
- 语种与音色：按文案是否含 CJK 选 `zh-CN` / `en-US`；中文优先本地音色（Huihui / Xiaoxiao / Yaoyao / Kangkang 等）；`getVoices()` 首次为空时随 `voiceschanged` 预热；无可用语音或引擎不可用时静默降级（表情/气泡照旧，不报错）。
- 声情并茂（v0.3）：按事件选语气预设，正文与情绪短尾分两句排队（短尾语速略慢、音高略高，像换了口气）；v0.10 起预设按音色分两档 `VOICE_TONES[voiceTone][tag]`（未知事件回 `VOICE_FALLBACK[voiceTone]`）——
  - **柔和（`soft`，默认，v0.10）**：放低基频、放慢语速、略收音量（0.88–0.9），短尾去笑声更耐听——
    - `intent.due`：语速 0.98 / 音高 1.16，短尾「到时间啦，一起去看看吧～」；
    - `task.done`：语速 1.04 / 音高 1.22，短尾「辛苦啦，真棒呀～」；
    - `playback.failed`：语速 0.94 / 音高 1.08 / 音量 0.88，短尾「别着急，再试一次就好啦～」；
    - `live.error`：语速 0.94 / 音高 1.08 / 音量 0.88，短尾「线路有点不稳，稍后再试试吧～」；
    - `app.launch`：语速 0.98 / 音高 1.18 / 音量 0.9，短尾「今天也请多关照呀～」——页面就绪且 `pet_init.shown`（实际可见）且 `voice` 开时，650ms 后 `happy` 念「果果来啦，嘿嘿，FluxHub 启动好啦～」；
    - `app.exit`：语速 1.16 / 音高 1.12 / 音量 0.9，正文「果果拜拜啦～」（无短尾，6 字短句，适配 3.0s 告别窗口）。
  - **儿童（`child`，v0.7 童声保留）**：整体抬基频 1.28–1.62、音量拉满 1，短尾带笑声（嘿嘿 / 嘻嘻 / 哈哈哈）——`intent.due` 1.06 / 1.55「嘿嘿，到时间啦，快去看看吧～」；`task.done` 1.14 / 1.62「哇，真棒呀，哈哈哈～」；`playback.failed` 0.98 / 1.28「呜呜…别着急，再试一次吧，嘿嘿～」；`live.error` 0.98 / 1.28「唔…线路好像有点不稳，稍后再试试吧，嘻嘻～」；`app.launch` 1.06 / 1.58「嘻嘻，今天也请多关照呀～」；`app.exit` 1.2 / 1.45（无短尾，真机约 1.9s 念完）。
  - 音色切换（v0.10）：`pet.json voiceTone`（`soft` 默认 / `child`，未知回落 `soft`）；设置页「桌宠音色」两段分段 → `pet_settings_set {voiceTone}` → `pet.config` → 壳 `apply_voice_tone(app, raw, "host")` 写盘 + 广播 `sys.voiceTone{tone}` → 页面 `voiceTone` 下一句起生效；`pet_set_voice_tone` 命令为页面直调预留（来源记 `page`）；`pet.log` 记 `voiceTone=<soft|child> source=host`、`page voice tone applied <tone>`，`voice start` 日志末尾带 `tone=<soft|child>`。
- 启动 / 退出声音回应（v0.7）：启动由页面 `onMount` 在 `pet_init` 返回 `shown` 后触发（隐藏 / 全屏避让不问候，`voice=false` 不响）；退出由主程序 `request_exit` 先隐藏主窗 → `pet_ipc::farewell()` 同步写 `app.exit` 并等待 `FAREWELL_MS = 3000` → `app.exit(0)` → `RunEvent::Exit` 发 `pet.quit`；桌宠离线 / 用户隐藏（`pet.json visible=false`）/ 静音（`voice=false`）时不等；全屏避让中 `ipc.rs` 记 `farewell skipped (hidden)` 不发声。暴力结束 / 崩溃无告别（Job 直接终止）。
  - 念的时候 `talking=true` 驱动嘴边三圈声波与小跳，`onend/onerror` 或被打断时立即收；连续提示会 `cancel()` 上一句让新句优先（`speakSeq` 令牌避免旧句回调误清新句状态）。
- 静音：右键菜单「关闭语音提示 / 开启语音提示」写 `%LOCALAPPDATA%\fluxhub\pet.json` 的 `voice`（默认 `true`）；关闭时立即 `cancel()`。
- 与主窗口前台抑制的关系：`app.visibility` 只抑制 transient 气泡，不抑制发声（提醒该被听见）。
- 日志：`pet.log` 记 `page voice start|tail|end|error tag=… chars=… rate=… pitch=…`（v0.10 起 `start` 末尾带 `tone=<soft|child>`；`pet_log` 命令桥），可据此核对实际语速/音高/音色。

**交互**：
- 单击身体 = 切换主窗口显隐（主窗口隐藏则唤起并前置，可见则隐藏）；双击 = 固定唤起并聚焦；按住移动 = 拖拽；点气泡上的 `×` = 收起。
- 右键菜单：显示主界面、隐藏桌宠（项右标 `Ctrl+Alt+H`）、锁定位置（穿透）、语音提示开关、气泡提示开关、大小三档、开机自启、退出桌宠（隐藏后经托盘 / 设置页开关 / 全局快捷键唤回）。
- 全局快捷键（`pet-shell` 用 `RegisterHotKey` + 独立消息线程 `fluxhub-pet-hotkey`，不依赖前台、不进前台键盘钩子；单项注册冲突只记 `hotkey register failed <key> err=…` 不阻断其余项）：
  - `Ctrl+Alt+H` 隐藏 / 显示桌宠（`apply_visible(source="hotkey")`，与托盘 / 右键 / 设置页同一实现）；
  - `Ctrl+Alt+M` 显示主界面（`forward_to_main("show_main")`）；
  - `Ctrl+Alt+L` 锁定位置（点击穿透开关，写 `pet.json passThrough` + `sys.passThrough`）；
  - `Ctrl+Alt+V` 语音提示开关、`Ctrl+Alt+B` 气泡提示开关（写配置 + `sys.voice/sys.bubble`）；
  - `Ctrl+Alt+S` 大小三档循环（小 → 中 → 大，`apply_size(source="hotkey")`）。
  - 右键菜单对应项右侧以 `kbd.menu-key` 标出快捷键（开机自启 / 退出桌宠不设快捷键）。
- 系统托盘：桌宠用自己的小托盘图标（首项「显示桌宠」勾选 = 当前显隐；左键双击一键切换；解除位置锁定、开机自启、退出桌宠）；不依赖主程序托盘是否存在。

**皮肤换色（v0.8 / P3）**：
- `pet.json skin` = `classic`（默认，经典青绿）/ `peach`（蜜桃）/ `grape`（葡萄）/ `ocean`（海蓝），未知值回落 `classic`；**只换配色、不改形象**（不做养成数值 / 配件商城）。
- 色板：四套配色以 `.stage[data-skin="…"]` 上的 `--skin-0..3`（身体四段径向渐变）、`--skin-l0/l1`（手）、`--skin-f0/f1`（脚）、`--skin-line`（手/脚/身体描边）、`--skin-rim`（边缘反光）给出；SVG 渐变停靠点改用类名 `.g0..g3 / .l0 .l1 / .f0 .f1` 由 CSS 取 `stop-color`，其余（眼睛、腮红、灯泡、阴影、嘴）不随皮肤改。
- 入口：右键菜单「皮肤：经典/蜜桃/葡萄/海蓝（点击切换）」轮换（`pet_set_skin`）、设置页「桌宠皮肤」分段（`pet_settings_set {skin}` → `pet.config`）；两处都经 `apply_skin` 写 `pet.json` 并广播 `sys.skin{skin}`；启动由 `pet_init.config.skin` 恢复。

**配饰（v0.9 / P3 第二批）**：
- `pet.json accessory` = `none`（默认，无）/ `bow` 蝴蝶结 / `crown` 小皇冠 / `scarf` 围巾 / `cape` 小披风，未知回落 `none`；**只戴装饰、不改配色与表情**，四套皮肤通用；不遮眼睛、嘴、天线灯泡与状态图标（z 字 / 汗滴 / 声波）。
- 页面：固定配色 SVG 小件（不随皮肤变）——`bowGrad` / `crownGrad` / `capeGrad` 渐变与 `scarfClip` / `scarfTailClip` 裁剪；蝴蝶结系在左肩上方（`translate(47 38) rotate(-16)`）、小皇冠歪戴头侧（`translate(48 44) rotate(-20)`，三颗宝石 `twinkle`）、围巾绕颈一圈 + 右侧垂尾带流苏与珊瑚条纹、小披风搭在双肩沿两侧垂下带金边与扣钉（`{#snippet capeSide()}` 单侧 + 镜像复用）。动效：`accSway` / `tailSway` / `capeWave` 常规轻摆，`.pet.walking` 下加快（`capeFlutter` 回风飘动）；减动效下全关。
- 入口：右键菜单「配饰：<当前>（点击切换）」按 无→蝴蝶结→小皇冠→围巾→小披风 轮换（`pet_set_accessory`，来源记 `menu`）；设置页「桌宠配饰」五段分段 → `pet_settings_set {accessory}` → `pet.config`（来源记 `host`）；两处都经 `apply_accessory` 写盘并广播 `sys.accessory{accessory}`；`pet.log` 记 `accessory=<id> source=menu|host` 与 `page accessory applied <id>`；启动由 `pet_init.config.accessory` 恢复。
- 右键菜单随之多一行（共 11 行）：收紧行距（`.menu` padding 5px / gap 1px、按钮 line-height 1.25 / padding 5px 8px），11 行仍在 300×340 舞台内、不出框。

**音色（v0.10）**：`pet.json voiceTone` = `soft`（默认，柔和）/ `child`（儿童童声）；只改同一句提示的基频、语速、音量与短尾用词，不改音源与显示文案；预设参数、入口与日志见 §5「桌宠语音」。

**和果果说话（v0.11 / P3 收官）**：**按住桌宠本体 ≥600ms 且未拖动**即开始聆听（`listening` 表情 + 气泡「我在听，慢慢说～」），**松手**结束（`thinking` + 「让我想想…」）；短按（<600ms 松手）= 原单击切主窗、移动 >5px = 原拖拽，两者不变；聆听中最多 15s 自动收尾（防 `pointerup` 丢失），窗口隐藏 / 全屏避让 / `pointercancel` 时结束本轮。
- 链路：桌宠页 `pet_talk_start {seq}` / `pet_talk_stop {seq}` → pet-shell 管道 `talk_start` / `talk_stop` → 宿主 `pet_talk.rs`：`asr::voice_start` 起录（与遥控器按住说话同一会话与看门狗）→ 子线程 `asr::voice_stop { route:false }` 只取识别文本 → `ai_voice::local_cfg()` 的本机回环模型（Qwen3-4B，D8 命名空间 `pet`）按 `SYSTEM` 人设作答 → `talk.reply`。
- 人设：`你是「果果」…1 到 2 句、总共不超过 40 个字…不知道就坦白说不知道`；输出净化 `sanitize_reply`（取首行、去 markdown / 引号 / 「果果：」前缀、≤72 字按标点截断）；识别原文不落盘（日志只记 `chars` / `heardChars` / `ms`）。
- 气泡：对话回复**不受主窗前台抑制**（用户主动跟果果说话，主窗开着也要答；`showBubble(..., force=true)`），气泡总开关 `bubble` 仍生效。
- 失败兜底（页面气泡 + 念出，不悬挂）：起录失败 `talk.error`（`busy` →「等一下呀，果果还在听上一句呢～」；未启用 / 无引擎 / 无 FFmpeg / 无麦克风 →「我的耳朵还没准备好…」）；没听清 / 太短 → `talk.reply {ok:false, code:'too-short'|'unrecognized', text:'我没听清呀，靠近一点再说一次好吗？'}`；本机模型不可用 →「我的小脑袋还没接上本机模型…」；推理失败 / 超时 →「哎呀，我刚刚想得太久没想出来…」。
- 日志：宿主 `[pet] talk start seq=… asrId=… epoch=…` / `[pet] talk reply seq=… ok=… code=… chars=… heardChars=… ms=…` / `[pet] talk start failed seq=… code=…`；桌宠 `pet.log` 记 `talk start seq=` / `talk stop seq=` / `talk reply seq=… ok=… chars=` / `talk error seq=… code=`，念出时 `voice start tag=talk.reply|talk.error`。
- 与遥控器语音键互斥：同一 ASR 会话；按住果果时按遥控语音键按既有 busy 流程提示，反之亦然。

**背唐诗宋词 / 唱儿歌 / 讲故事（R48）**：全离线语料（`windows-shell/assets/corpus/*.json`，唐诗 100 / 宋词 80 / 儿歌 60 / 故事 60，编译期 `include_str!`）随宿主发布，零出网。
- 命中：识别文本里出现标题（「背静夜思」「讲龟兔赛跑」）直接讲那一篇；R49 起支持主 / 副标题别名（「水调歌头」「赤壁怀古」）与作者优先（「苏轼的念奴娇」「蝶恋花」同名多篇按作者定位）；否则按「唐诗 / 古诗 / 诗」「宋词 / 词」「儿歌 / 童谣 / 歌」「故事 / 寓言 / 童话」判类别，并支持作者（「李白的诗」）、体裁（「五绝」「七绝」「童话」「寓言」「摇篮曲」）收窄；「再来一首 / 换一个 / 下一首」沿用上一次的类别 / 作者 / 体裁；同类里轮转取下一篇；都不沾边交回普通对话（模型）路径。
- 链路：按住果果说话（`pet_talk.rs::deliver_recite`）与喊「果果」唤醒（`pet_wake.rs`）两条入口命中后都直出 `talk.recite {seq, kind, label, title, author, dynasty, lines}`，不占模型推理、不改人设多轮记忆；日志只记类别 / 字数 / 段数，不落识别原文与语料正文。
- 桌宠页：`PetApp.svelte` 展示标题气泡（sticky，念完 / 点击 / 停念才收）并按行逐句走离线神经 TTS（`talk.recite` 语气，单段 ≤160 字，超长按标点切），失败回落系统 Web Speech；故事整篇（最长 ~431 字）不会被单次合成上限截断。
- 唤醒常听在朗读期间暂停开麦（按字数估算等待，`recite_wait_ms`；R50 起按住果果说话或遥控语音起录时 `stand_down` 会清掉旧静默窗口并打断等待，按住说话起录的朗读同样进入静默窗口），避免把自己的朗读当成唤醒词；播放让位 / 隐藏 / 静音时照常收声收泡。
- R50 朗读交互：按住果果说话会立刻停掉正在朗读的语料并收气泡；气泡逐句跟读（显示当前句，副行带 `n/N` 进度），念完 / 点击 / 停念收尾；新回答 / 唤醒应答到来时同样先停旧朗读。
- R51 全链路让麦与停读：`recite_wait_ms` 统一按「1.2s 首包余量 + 240ms/字」估时（夹 2.6s–120s），按住说话的 `talk.reply` / 兜底、唤醒应答（「诶，我在呀」/ 追问）与唤醒回复都进入同一静默窗口并等待相应字数，长回答不会说到一半被自己的麦克风听到；新一篇 `talk.recite` 到达先停旧朗读并接管当前普通气泡；点击朗读中的气泡即停止朗读并收泡（普通气泡仍是点击关闭）。

## 6. 与主程序的接线点

| 主程序侧位置 | 触发 | 发给桌宠 |
| --- | --- | --- |
| `announce.rs` `enqueue`（`visualRequired=true` 处，已有 `announcement:visual`） | 仅免打扰下的 P0 丢弃也被放行 | `announce.visual` |
| `announce.rs` Action Executor：Speak 前 / 结束后 | 每次入队播报 | `announce.speak.start` / `announce.speak.end` |
| `remote_keys.rs` / `asr_stream.rs` 的 `asr.state` | 按住说话、语义解析 | `voice.state` |
| `announce_producer.rs`：`voice_result`、`task_done`、`playback_failed`、`live_error` | 各生产者产出时 | `voice.result` / `task.done` / `playback.failed` / `live.error` |
| `download.rs` / `fluxdown.rs` / `gallery_dl.rs` 进度与状态变更 | 有活动任务时每 ≥1 s 一次；全部结束时一次 | `task.progress` |
| `player.rs` `player:state` 出口（节流 1 s） | 播放/暂停切换 | `player.state` |
| 主窗口 `onFocusChanged` / 显隐 | 切换 | `app.visibility` |

所有接线都是「有则发、失败忽略」，**不改变既有播报/OSD 行为**；桌宠不在线时行为与 0.6.82 完全一致。

## 7. 性能与资源预算

| 项 | 目标 |
| --- | --- |
| 空闲 CPU | 单核 < 1%（呼吸/眨眼用 CSS `transform`/`opacity` 合成层，无 rAF 常驻循环） |
| `sleeping` / 穿透模式 | 停止定时器，CPU ≈ 0 |
| 常驻内存 | ≤ 70 MB（WebView2 进程，与主程序共享运行时） |
| 安装体积 | `fluxhub-pet.exe` ≤ 2 MB + 桌宠页 ≤ 150 KB（SVG 内联，无外部图片/字体） |
| 首帧可见 | 自启动到窗口出现 ≤ 1.5 s |
| 静默 | 默认不弹窗、不抢焦点、不进任务栏；未勾选不写自启；生命周期随主程序（v0.6）；**发声**：只用本机系统语音念自己的短提示（见 §5「桌宠语音」），默认开、右键菜单可关 |

## 8. 分期

- **P0 设计冻结**：本文档 + 形象部件规格 + IPC 协议常量（Rust/TS 双份，探针锁定）。
- **P1 MVP**：`pet-shell` 独立 exe、透明置顶无任务栏窗口、命中/拖拽/吸附/位置记忆、9 态里先落 `idle/thinking/speaking/happy/error/sleeping/dragging`、右键菜单（显示主界面/穿透/自启/退出）、IPC 收 `announce.visual`/`announce.speak.*`/`voice.state`/`voice.result`/`task.done`/`playback.failed`/`live.error`、安装包合并。
- **P2 完善（v0.7 已全部落地，2026-12-26）**：`listening`/`busy`、气泡队列与去重、主窗口前台抑制、大小三档、多显示器恢复、设置页「桌宠」分区（`size/position/passThrough/bubble/followApp`）、`probe:pet` 契约探针（`npm run probe:pet`，18 条）；真机验收证据见 `docs/change-note-2026-12-25-0.6.96.md` §十五。**更早落地**：托盘、一键显隐 + 上次状态记忆（v0.4 / 0.6.91）、全屏避让（v0.5 / 0.6.96）。
- **P3 可选（v0.8–v0.11 已全部落地，2026-12-26）**：皮肤换色（四套配色，`pet.json skin`）、桌面漫步（默认关，`pet.json walk` + `Ctrl+Alt+W`）、配饰（`pet.json accessory`：蝴蝶结 / 小皇冠 / 围巾 / 小披风，默认无）；形象打磨（小手套 / 脚背高光 / 天线底座 / 手部动效）与语音音色两档（`voiceTone` 柔和默认 / 儿童）；**按住果果说话**（v0.11：复用宿主 ASR 链路 + 本机回环模型作答，`talk.reply` / `talk.error`）；`probe:pet` **24 条**。不做养成数值。

## 9. 风险与验收

风险：WebView2 透明窗口在 Win11 出现白边/阴影残留（需 `shadow:false` + 分层窗口实测）；跨屏 DPI 变化瞬闪；全屏避让漏判（UWP/独占全屏）；主程序与桌宠版本错配（协议 `v` 字段兼容，旧版忽略新事件）。

验收清单（P1）：
1. （v0.6 起）主程序启动时桌宠随之出现在桌面右下角；主程序正常退出或被强杀后桌宠随之退出不残留；主程序未运行时单独启动桌宠会在约 3 s 内自退；
2. 默认安装：任务栏无图标、Alt-Tab 无条目、不抢焦点、未写 HKCU `Run`；
3. 透明区域点击穿透到桌面/下层窗口；身体可拖拽、贴近边缘吸附、重启后位置恢复；
4. `announcement:visual`（P0 免打扰）→ 桌宠 `error` + critical 气泡 ≥4 s，主窗口可见时也保留；
5. 播报开始/结束驱动 `speaking` 口型与气泡，结束回 `idle`；
6. 任务合并完成 → `happy` + 「N 个任务已完成」；播放失败/直播错误 → `error` + 对应文案；
7. 主窗口前台可见时 transient 气泡被抑制、critical 不被抑制；
8. 桌宠退出后主程序播报/OSD 不受影响（`pet_ipc` 发送无阻塞、日志无报错风暴）；
9. `sleeping` 静止时 CPU ≈ 0，空闲 CPU < 1%；
10. 「锁定位置」后整窗鼠标穿透；全屏播放/演示时自动隐藏、退出后恢复；
11. 卸载后无 `fluxhub-pet.exe` 进程、无自启项残留；
12. 单实例：重复启动 `fluxhub-pet.exe` 只唤起已有实例。
13. （v0.7）软件启动：桌宠可见且未静音时念启动问候（`pet.log` `page voice start tag=app.launch`），隐藏 / 全屏避让 / 静音不响；软件退出：主窗先隐藏，桌宠念告别（`tag=app.exit`，`pet.log` 须有 `voice end tag=app.exit` 完整念完）后随宿主退出（`boot.log` `[pet] farewell grace ms=3000`）。
14. （v0.7）语音键聆听 / 识别：桌宠呈 `listening` / `thinking` 表情；下载任务在跑：`busy` + 头顶进度环，全部结束回 `idle`。
15. （v0.7）气泡：1 当前 + 1 排队；critical 抢占并把 transient 压回；同 `eventKey` 2s 合并；主窗前台 transient 不出、critical 仍出；`bubble=false` 全不出。
16. （v0.7）大小三档 / 多屏：96 / 128 / 160 三档即时切换；副屏拖放重启回原屏，断屏回主屏右下角，「归位」清记忆。
17. （v0.7）全局快捷键：任意软件前台按 `Ctrl+Alt+H` 隐藏 / 显示桌宠（`pet.log` `visible=false|true source=hotkey`，窗口显隐与托盘勾选同步）；`Ctrl+Alt+M/L/V/B/S` 分别显示主界面 / 切换穿透 / 语音 / 气泡 / 大小（`pet.log` 对应 `hotkey show_main`、`passThrough=… source=hotkey`、`voice=… source=hotkey`、`bubble=… source=hotkey`、`size=… source=hotkey`）；右键菜单各项右侧显示对应快捷键提示。
18. （v0.8）皮肤：设置页 / 右键切皮肤，`pet.log` 记 `skin=<id> source=host|menu`、`pet.json skin` 落盘、重启保持；四套配色只换颜色，形象位置与表情不变。
19. （v0.8）漫步：默认关；设置页 / 托盘 / 右键 / `Ctrl+Alt+W` 开启后 `pet.log` 记 `walk=true source=…`，桌宠沿工作区底边约 50 px/s 水平移动（y 不变），到边折返并转身；拖动 / 锁定位置 / 隐藏 / 全屏避让时停下并写回落点；关闭后不再移动、重启仍关。
20. （v0.9）配饰：设置页「桌宠配饰」五段分段点选 / 右键菜单「配饰」行轮换，`pet.log` 记 `accessory=<id> source=host|menu` 与 `page accessory applied <id>`、`pet.json accessory` 落盘、重启保持；四件配饰与四皮肤都合身、不遮眼睛嘴与灯泡（证据 `docs/ui-audit-0.6.41/verify-0.6.96/pet-p4/`）。
21. （v0.10）形象与音色：默认外观为小手套（手臂 + 手掌 + 小拇指 + 指缝弧 + 高光）+ 脚背高光 + 天线底座，待机轻摆 / 走路摆臂 / 开心举手（减动效全关）；设置页「桌宠音色」切柔和 / 儿童，`pet.log` 记 `voiceTone=<soft|child> source=host`、`page voice tone applied <tone>`、下一次 `voice start` 带 `tone=<soft|child>`，`pet.json voiceTone` 重启保持。
22. （v0.11）按住果果说话：按住桌宠本体 ≥600ms 未拖动 → `listening` + 气泡「我在听，慢慢说～」，`pet.log` 记 `talk start seq=`、宿主 `[pet] talk start seq=… asrId=…`；松手 → `thinking`、`talk stop seq=`，宿主 `[pet] talk reply seq=… ok=… code=…` 且 `pet.log` 出现 `talk reply seq=… ok=… chars=…`；有回答时气泡显示回复并 `voice start tag=talk.reply … tone=…` 念出；没听清 / 模型不可用时给口语兜底（`ok=0`）；静音时只弹泡不念。按住 <600ms 仍是单击切主窗、拖动 >5px 仍是拖拽。
23. （R48）背唐诗 / 念宋词 / 唱儿歌 / 讲故事：按住果果说「背首唐诗」「讲龟兔赛跑」，或喊「果果，讲个故事」→ 宿主 `[pet] talk recite seq=… kind=… chars=… lines=…` / `[wake] recite kind=…`，桌宠气泡显示《标题》并出现 `voice start tag=talk.recite` 逐句念完整篇（故事不截断）；普通闲聊（「今天天气怎么样」）仍走模型回答。
