# 播放页与控制条：插件化装配

> 结论先说：**播放页和控制条现在都由 `core.mpv` 的 manifest 装配**，
> 宿主不再硬编码「播放页就是 PlayerView」「控制条就是这几个按钮」。
> 但「插件自带 UI 代码」做不到，也不该假装做到——边界见 §3。

## 1. 起点：机制是活的，消费端是死的

排查前的真实状态（不是猜测，是逐文件读出来的）：

| 层 | 状态 |
|---|---|
| 内核 `kernel/slots.rs` | 完整：白名单 19 个槽、仲裁 `(pin, priority, plugin_id, key)`、`when` 按断点/输入模式/平台求值、`control_action` 取前 5 其余进浮层 |
| 内核 `Manifest.contributes` | 完整：`slots` / `views` / `actions` / `themes` / `semantic_tokens` 全有 |
| 插件 manifest | **已在用**：`core.mpv` 声明 `play_engine` + `control_action`，`core.list-single` 声明 `view` |
| 前端 | **一次都没读过**：没有 `src/lib/types/slots.ts`（而 `slots.rs` 注释要求它存在）、没有渲染器、没有消费代码 |
| 宿主桥 | **没有命令**：`SHARED_COMMANDS` 里没有任何插槽解析入口 |

所以这件事不是「从零发明插件化」，而是**把已经在空转的机制接通**。

## 2. 打通的四层

### 2.1 宿主桥：`slots_resolve`

`host_api::slots_resolve` 把 `SlotRegistry::resolve` / `overflow` 的结果原样交给前端：

```json
{ "slot": "control_action", "ctx": { "platform": "linux", "breakpoint": "md", "holeRect": [x,y,w,h] } }
→ { "slot": "...", "items": [ { "slot","key","plugin_id","component","payload","priority","pinned" } ], "overflow": [] }
```

两条硬规则：
- `slot` 不在 `SLOT_WHITELIST` 里**直接报错**，不返回空数组。空数组会让前端静默渲染成空控制条，排查时要从「为什么没按钮」倒推回「名字打错一个字母」。
- 新函数 `slots::is_known_slot()` 是白名单的唯一校验点，前端 `isKnownSlot()` 与之同名同义。

### 2.2 前端类型与解析

- `src/lib/types/slots.ts`：`SLOT_WHITELIST` 与内核逐字、同序（注释里写明「新增 Slot 先改内核，再改这里」）。
- `src/lib/stores/slotStore.ts`：`resolveSlot(slot, ctx)` + 3 秒缓存 + `invalidateSlots()`；`slotStore()` 给响应式视图，失败带原文。

### 2.3 组件注册表

`src/lib/slotRegistry.ts` 把 `component` 字符串映射到已编入 bundle 的 Svelte 组件：

```ts
'core.player.view' → PlayerView
```

`SlotHost.svelte` 只做「查表 → 挂载」，查不到就渲染显式占位（把 `component` 和 `plugin_id` 都打出来）。

### 2.4 播放页与控制条

- `core.mpv` 的 manifest 里，`view` 与 `control_action` 改成**逐条完整对象**（原因见 §4.1）。
- 宿主 `player:opened` 事件带 `component` / `plugin`，由 `host_api::view_contribution("player")` 从插槽取，**不在壳里硬编码**。
- `App.svelte` 用 `<SlotHost>` 渲染播放页，不再 `import PlayerView`。
- `PlayerView.svelte` 的控制条按钮由 `control_action` 渲染，按 `payload.action` 映射到本地 `player_cmd`。
- 播放上下文（标题/地址/关播回调）走 `playerContext` store，不由 props 传——否则插槽拉起组件时没有 props 可用。

## 3. 边界（必须和结论一起读）

**「插件贡献 UI」的准确含义是「装配」，不是「代码」**：

- builtin 插件的代码编在宿主二进制里，它只能给一个 `component` **字符串 id**；
- Svelte 组件在编译期就进了 bundle，运行时塞不进新组件；
- 所以插件能决定的是：**挂不挂、挂哪个、排第几、什么上下文挂**（改 manifest 即可，不用改前端）；
- 组件实现本身必须在 `slotRegistry.ts` 里有映射。查不到时**明确报错**，不静默留白。

真要让插件自带一份从没见过的 UI，需要「插件包内含 JS 产物 + 前端插件加载器」，那是另一套工程，本轮没做。

**控制条的分工也要说清**：插件贡献的是**动作按钮**（`control_action`），进度条 / 时间 / 音量 / 音轨选择是播放页的基础设施。这样第三方加一个「投屏」按钮，不会把基础控件挤掉。

## 4. 实测踩到的四个真 bug

### 4.1 简写声明只注册出 1 条空贡献

`"slots": ["control_action"]` 展开后是 `key = slot 名`、`payload = None`，于是控制条只渲染出**一个**圆点（图标 fallback `•`），`payload.action` 取不到。

改成逐条完整对象，并用 `priority` 定顺序：

| key | priority | 结果顺序 |
|---|---|---|
| `media_play_pause` | 50 | 1 |
| `seek_backward` | 40 | 2 |
| `seek_forward` | 30 | 3 |
| `media_prev` | 20 | 4 |
| `media_next` | 10 | 5 |

正好 5 条，不触发「更多」浮层。

### 4.2 emoji 图标全是豆腐块

`⏸ ⏪ ⏩ ⏮ ⏭` 在这台机器的 WebKitGTK 上缺字形，5 个按钮显示成 5 个方块。改用内联 SVG（`ActionIcon.svelte`），只依赖 `currentColor`，任何主题任何机器一致。

### 4.3 进度条「占着位置但看不见」

两个独立原因叠在一起：

1. 轨道颜色用了 `--divider`，A 主题下是 `#1A212C`，和底色 `#0B0F15` 几乎同色；
2. 换成 `--text-3` 后，**窄的音量条能画出来，宽的进度条整条不绘制**——原生 `range` 在 WebKitGTK 上的行为，查不出更多原因。

最终不用原生 `range`，自绘 `.seek-track / .seek-fill / .seek-thumb` 三个 div，拖动用 pointer 事件（松手才发 seek，避免把引擎命令队列打满），并支持 ←/→ 键（Shift 步长 30s）。

### 4.4 grid 4 行 vs 3 个子元素错位

`.player` 原本 `grid-template-rows: 52px auto 1fr 68px`（中间一行留给 banner），但 banner 是 `{#if}` 渲染的——**不报错时子元素只有 3 个**，grid 顺次分配，控制条落进 `1fr` 行，直接跑到窗口正中间、压在视频上。

改成固定 3 行（`52px 1fr 68px`），banner 改绝对定位浮层：提示是有没有都行的东西，不该改变布局。

## 5. 实测证据（Xvfb :96，release 构建，软渲软解）

| 项 | 结果 |
|---|---|
| 播放页归属 | 页头显示 `内置 · core.mpv`，由 `view` 插槽的 `component` 决定 |
| 控制条按钮 | 5 个，全部来自 `control_action`，图标为 SVG |
| 播放/暂停 | 点一次：图标 双竖条 → 三角，时间 `00:08 → 00:09` |
| 拖动进度 | 拖到中点：时间 `00:30`，填充 50% |
| 快退 10s | `00:30 → 00:20`，滑块退到 33% |
| 音量 | 滑块从最右移到约 35% |
| 全屏（旧，Xvfb 无 WM） | `player_cmd` 返回成功、日志 `全屏 开`；窗口尺寸**不变**，因为 Xvfb 无窗口管理器，`_NET_WM_STATE_FULLSCREEN` 没有执行者 |
| 全屏（2026-12-10 复查，KWin） | **窗口尺寸真变**：1280×800 → **1920×1080**，`xprop _NET_WM_STATE` 从 `FOCUSED` → `FULLSCREEN, FOCUSED`；再按 F 可逆回 1280×800。走的是应用自身路径（`PlayerView.onKey` 按 F → `player_cmd fullscreen` → `fh_window_fullscreen` → `gtk_window_fullscreen`），非外部 wmctrl 注入 |
| 首帧 | 1220ms，`non_black=0.7969`，`misalign=0.00px` |
| 测试 | 库 317 passed / 0 failed；全量 30 个目标全绿 |

截图：`docs/player-slot/`（01 播放页全貌、02/03 暂停前后、04 拖到 30s、05 快退到 20s、06 音量、07 全屏、08 播放列表导入）。

## 5A. 全屏尺寸复查（KWin，2026-12-10）

**为什么之前"尺寸不变"**：旧验证跑在 Xvfb 上，没有窗口管理器。`gtk_window_fullscreen` 只是向 WM 发 `_NET_WM_STATE_FULLSCREEN` 的 EWMH client message，没有 WM 就没执行者，窗口自然不变。这不是应用 bug。

**这次怎么验的**：`:0` 真实桌面被 `ukui-screensaver-dialog` 锁屏，输入全被拦，无法点导航。于是搭隔离桌面复现真实 WM 行为：`Xvfb :95`（1920×1080）+ 系统自带 `ukui-kwin_x11`（强制 `XDG_SESSION_TYPE=x11 QT_QPA_PLATFORM=xcb`，否则它检测到 wayland 会自退），跑 `target/release/fluxhub_ui`（`FLUXHUB_ALLOW_SOFTWARE_GL=1`，无 /dev/dri）。

**实测数据（走应用自身路径，按 F 触发）**：

| 阶段 | 尺寸 | `_NET_WM_STATE` | 画面亮度均值 |
|---|---|---|---|
| 全屏前（播放中 00:04） | 1280×800 | `FOCUSED` | 0.332（出画） |
| 按 F 全屏后 | **1920×1080** | `FULLSCREEN, FOCUSED` | 0.347 / 0.347 / 0.350（三帧不同=在动） |
| 再按 F 退出 | 1280×800 | `FOCUSED` | — |

宿主日志时序（`/tmp/fs-desktop.out`）佐证视频区矩形随全屏正确重排：
```
[player] 全屏 开
[player] 视频区 → 1564x940+178,62     ← 全屏时视频区由 1067x660 放大
[player] 全屏 关
[player] 视频区 → 1067x660+107,62
```

**踩过的坑（避免下次误判）**：中途一度看到"全屏后黑屏"，差点当真 bug。查日志才发现是 9 秒测试片播到 `[player] 播放到结尾`（EOF），全屏刚好发生在播完之后——黑的是播完的画面，不是全屏导致。**判据教训：验证"全屏是否正常"必须在视频播放途中触发，并在 EOF 前取样；空白测试片只有 ~9s。**

## 6. 未验 / 已知不一致

- ~~全屏视觉效果不可验~~ → **已验**，见 §5A（KWin 实测尺寸真变、可逆、播放中出画）。
- **多音轨/多字幕真机切换未验**：测试素材只有 1 条音轨、无字幕。下拉已从原生 `<select>` 升级为自绘完整 listbox（`TrackSelect.svelte`，见 §7），`npm run check` 构建层通过，但真实多音轨/字幕切换路径仍需在带素材的真机上走查一次。
- **`skeleton_panel` 不一致**：内核 `SINGLE_OCCUPY` 包含它，但 `SLOT_WHITELIST` 里没有——它是个「能被仲裁、无法被合法声明」的槽。属内核既有问题，本轮没动，前端类型用 `string` 而不是 `SlotName` 避免把错误固化。
- **`contributes.views` 字段不被消费**：内核 `register_manifest` 只处理 `slots`，`views: [{id, slot}]` 声明了也没人读。目前视图贡献走 `slots` 的完整对象形式，两者并存但只有前者生效。
