# FluxHub · Windows 播放面交互设计与优化

> 范围：Windows 壳内置播放面（`windows-shell/src/player.rs`、`windows-shell/src/main.rs`、
> `src/lib/components/PlayerView.svelte`）。窗口 / 渲染 / 打包总览见同目录 `README.md`；
> 本文件专讲「视频区上的输入如何进入引擎、引擎状态如何回到页面」以及 2026-12-15 续轮的
> 健壮性优化与后续路线。

## 1. 约束

| 约束 | 后果 |
| --- | --- |
| 视频画面是 mpv `--wid` 嵌进主窗口客户区的 `STATIC` 子窗口，天然压在 WebView2 之上 | 视频区上的鼠标消息**到不了 DOM**，不接管就是「点了没反应」 |
| `STATIC` 窗口类没有 `CS_DBLCLKS` | 双击表现为两次 `WM_LBUTTONUP`，不能用 `WM_LBUTTONDBLCLK` 判定 |
| mpv 以 `--no-input-default-bindings --no-input-cursor` 启动 | 鼠标消息对 mpv 无用，壳可以整段截走 |
| 契约要求与 Linux 壳 `src-tauri/src/shell/passthrough.rs` 同一套语义 | 单击 = 播放/暂停（双击窗 300ms、位置容差 12px）；双击 = 全屏；滚轮 = 音量 ±5%/格（20ms 合并窗口） |

## 2. 事件流（线程模型）

```
视频子窗口 hwnd（由 VideoHost 宿主线程创建）
   │  WM_LBUTTONUP / WM_MOUSEWHEEL / 其它鼠标消息
   ▼
VideoHost 泵线程（每 15ms 一轮，每约 200ms 抬一次 z-order）
   │  win::pump_once(hwnd, &mut out)：
   │    · 指向本 hwnd 的鼠标消息不 DispatchMessage
   │    · 左键抬起 → RawPointer::Click{x,y}
   │    · 滚轮     → RawPointer::Wheel{delta}
   │    · 其余鼠标消息吞掉；非鼠标消息照常派发
   │  mpsc::channel
   ▼
指针判定 worker（spawn_pointer_worker）
   │  PointerGate：双击窗 / 滚轮合并
   │  动作 → player::command(app, args)   ← 与页面控制条同一条命令通路
   ▼
mpv JSON IPC（命名管道，PeekNamedPipe 轮询） → 10Hz player:state → 页面
```

为什么把判定放到**独立 worker**：

1. 单击要等 300ms 双击窗才能兑现，不能在泵线程里 `sleep`——泵线程还要负责抬 z-order 与抽消息；
2. 动作要调用 `player::command`（会锁 `PLAYER`），在 `recv_timeout` 等待期间不能持锁；
3. 通道断开（`VideoHost::close()` 后发送端被丢弃）worker 自然退出，不需要额外的停止信号。

## 3. 输入语义

| 输入 | 判定 | 下发命令 | 回读/副作用 |
| --- | --- | --- | --- |
| 左键单击 | 抬起后挂起；300ms 内无第二击 → 单击 | `player_cmd { action: "toggle" }` | `player:state.paused` 翻转 |
| 左键双击 | 第二击距第一击 ≤300ms 且距离 ≤12px（丢弃挂起的单击） | `player_cmd { action: "fullscreen", value: !当前 }` | 窗口全屏/还原；`player:fullscreen { value }` 事件同步页面 |
| 滚轮一格 | `WheelMerger` 20ms 窗口合并，每跨 ±120 → ±5% | `player_cmd { action: "volume", value: 当前±5 (0..130) }` | `player:state.volume` |
| 两次单击间隔 >300ms / 位置差 >12px | 上一击先兑现为单击，新一击另行挂起 | 同单击 | 两次 `toggle` |
| 鼠标移动（R60） | 泵线程每轮把积压的 `WM_MOUSEMOVE` 合并成 1 条 `RawPointer::Move`，worker 按 80ms 节流 | 不发命令，`emit("player:pointer", {})` | `PlayerView.wakeChrome()` 唤回顶栏/控制条并重置 3 秒空闲计时（悬停视频区期间仍会自动淡出） |

- 双击判定用 `fluxhub::shell::passthrough` 的 `DOUBLE_CLICK_WINDOW_MS` / `CLICK_SLOP_PX`
  常量，滚轮合并直接复用 `WheelMerger`，与 Linux 壳不出现两套阈值；
- 全屏的「当前值」取 `player::info().fullscreen`，不信任页面本地变量。

## 4. 本轮优化与修复

| # | 问题 | 修法 | 证据 |
| --- | --- | --- | --- |
| 1 | 视频区单击/双击/滚轮无响应 | 泵线程截获鼠标消息 → `PointerGate` worker → `player_cmd` | `FLUXHUB_AUTOPTR=1` 冒烟全过（§5） |
| 2 | `WheelMerger` 对孤立滚轮**隔格吞步**：两格间隔 >20ms 时，窗口过期分支把新 `delta` 塞进 `acc` 却只返回旧 `carry` 的结果，真实鼠标（格子间隔通常几十 ms）每两格才出一格 | 窗口过期先清空旧轮再以当前格开新轮；出步后 `acc %= 120` 保留不足一步的余数 | 新增单测 `isolated_notches_each_emit_even_when_spaced_apart`、`wheel_keeps_sub_step_remainder`，内核 294/294 |
| 3 | 跨屏 DPI 后视频区错位：`player.scale` 只在起播时取一次 | `player_area` 每次现读窗口 `scale_factor()`，变化时更新 `player.scale` 并记日志 | 代码路径 + 既有 120 DPI 验收仍为 1400×950 |
| 4 | 播到结尾后页面一直转「载入中…」占位圈（截图可见），页头 chip 也仍写「载入中」 | `PlayerView` 增加 `ended` 状态：`player:eof` → 占位层「播放结束」、chip「已结束」；`player:first_frame` 复位 | `docs/windows-player-ended-2026-12-15.png` |
| 5 | 宿主侧双击全屏后页面本地 `fullscreen` 变量过期，下一次点按钮/按 F 会把 value 取反成旧值 | 壳在每次全屏状态真正变化时发 `player:fullscreen { value }`；页面收到后同步 `fullscreen` | `player:fullscreen` 事件路径 |

## 5. 验收

**纯逻辑单测**

- `windows-shell`：8/8（新增 `PointerGate` 5 条：单击延迟兑现、双击只全屏、远距两击、超窗两击、滚轮 ±5%）；
- 内核 `shell::passthrough`：12/12（新增 2 条滚轮测试），内核全量 294/294。

**真机冒烟（`FLUXHUB_AUTOPLAY=1 FLUXHUB_AUTOPTR=1`）**

自动化用 `PostMessageW` 向视频子窗口投递 `WM_LBUTTONDOWN/UP` 与 `WM_MOUSEWHEEL`，
走的是与真实鼠标相同的线程消息队列与泵截获路径，每步回读 `player_state`：

| 步骤 | 投递 | 回读 |
| --- | --- | --- |
| 基线 | — | `paused=false vol=100 fs=false pos=1600` |
| 滚轮上 | `WM_MOUSEWHEEL +120` | `vol=105` |
| 滚轮下 | `WM_MOUSEWHEEL -120` | `vol=100` |
| 单击 1（等 700ms） | 左键按下+抬起 | `paused=true pos=2960`（冻结） |
| 单击 2（等 700ms） | 左键按下+抬起 | `paused=false pos=3320` |
| 双击 | 两次抬起间隔 ~110ms、位置差 ~3px | `fs=true`，窗口矩形 `1418x997 → 1920x1080+0,0`，视频区随全屏重排 |
| 双击（退全屏） | 同上 | `fs=false`，窗口矩形恢复 `1418x997+96,83` |
| 收尾单击 | 左键按下+抬起 | `paused=true`；8s 样片随后 EOF，页面显示「播放结束」 |

关窗后 mpv 残留 0。截图：`docs/windows-player-pointer-fullscreen-2026-12-15.png`（视频区双击进全屏）、
`docs/windows-player-ended-2026-12-15.png`（播完占位与 chip）。

**回归**

- `windows-shell/verify.ps1`：17 pass / 0 fail / 1 unsupported / 0 skipped（含 MSI 重打）；
- `FLUXHUB_AUTOSEQ=1` 控制条全序列回读不变（暂停/seek/seek_rel/volume/mute/track/fullscreen/恢复）；
- `npm run probe:win` 20/20、`npm run probe:sync` ALL PASS、`npm run check` 通过。

## 6. 边界与后续路线

- **真实鼠标 vs 注入消息**：自动化投递的是窗口消息（验证壳内判定与命令链路）；实际鼠标的
  点击必然投给光标下的子窗口；滚轮在 Win10+ 默认「悬停时滚动非活动窗口」开启时也投给光标下的
  子窗口，关闭该设置时可能投给焦点窗口（WebView），这属于系统设置边界，未在本轮处理。
- **已实现（2026-12-28）**：原生右键菜单（`nativeMenu('player')` → Win32 `TrackPopupMenuEx`：
  播放/暂停、全屏/退出全屏、音轨、字幕；视频子窗 `WM_RBUTTONUP` 与 `PlayerView` `oncontextmenu`
  两条入口，菜单选择复用 `player_cmd`）；`setSubtitle(index)` → `player_cmd track(sub)`（`set_subtitle`
  别名进同一套校验，`0` = 字幕关）；`set_hit_regions` 用窗口 region 应用从内容区矩形求出的捕获区
  （`applied:true,input_capture:"window-region"`；Win32 窗口 region 会同时裁可见区，只适合透明/裁切区域）。
- **未做**：Linux WebKit / Qt6 的 `nativeMenu` 仍明确回未实现（Qt6 无播放器，`setSubtitle` 也明确拒绝）；
  像素回读（`non_black_ratio` 仍为 `null`）、NSIS 安装包（需 GitHub 下载 NSIS 压缩包，网络受限）、
  内置示例媒体未随包。
- **候选优化进展（R60–R62，0.6.139）**：
  - 已实现（R60）：视频区 hover 唤醒与淡出——泵线程把 `WM_MOUSEMOVE` 合并成 `RawPointer::Move`（每轮 1 条）+ worker 80ms 节流 → `player:pointer` → 页面 `wakeChrome()`；视频区上移动鼠标也能唤回控制条，静止 3 秒后按既有逻辑淡出；点击/双击/滚轮/右键不变。
  - 已实现（R61）：跨屏 DPI 变化主动重报——主窗 `tauri::WindowEvent::ScaleFactorChanged`（tao 在 `WM_DPICHANGED` 派发）→ 宿主 emit `player:dpi{scale}` → 页面 `requestAnimationFrame(() => reportArea(true))` 强制重报，不再依赖页面 ResizeObserver / window.resize 兜底。
  - 已实现（R62）：按协议选 mpv 缓存参数——`push_mpv_network_options(cmd, source)` 分三档：HTTP(S) 维持 15s 预读 / 128MiB / 15s 超时；RTSP/RTMP/UDP/RTP/SRT 降为 5s / 32MiB / 10s 超时；本地文件与未知协议不加剧参数（mpv 默认）。内嵌 idle 启动按 `url.or(Some(source_url))`、外置按解析后的 `play_url` 分档。
  - 仍不做：长按 2×、滑动切台等手势仅属移动端设计，Windows 桌面不引入。
