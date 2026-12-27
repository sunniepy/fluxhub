# FluxHub OSD（屏幕回显）优化设计

日期：2026-12-20（23:20 续）｜ 基线：0.6.61（同版本重建）｜ 状态：**OSD-1～8 已随 0.6.57 发版（OSD-4 由批 1 `live_bilingual` 接入 `emit_live_state` 完成，见 `docs/change-note-2026-12-20-0.6.57.md`）；第二轮 D17–D19（sticky 注册表 / 等级视觉 + 倒计时细条 / 字号自适应几何）已随 0.6.61 同版本重建安装，见 `docs/change-note-2026-12-20-osd-r2.md`；第三轮 D20（悬停 title 提示可触发 + 悬停暂停倒计时）已随 0.6.61 再重建安装，见 `docs/change-note-2026-12-20-osd-r3.md` §11；第四轮 D21（被抢占 transient 冻结剩余保留 + 真机 120%/150% 目视）已随 0.6.61 再次重建安装，见 `docs/change-note-2026-12-20-osd-r4.md` §12；第五轮 D22（sticky 改常驻底图：长时 sticky 不再阻塞/丢弃 transient，纯前端 `remote.ts`）已随 0.6.61 再次同版本重建安装，见 `docs/change-note-2026-12-20-osd-r5.md` §13**

> 与主设计文档 `bilingual-scenario-design-2026-12-19.md` 的关系：本文只处理**展示层**。壳内编排、代次源、段事件通道一律沿用 D1/D2 已落地契约，不另起一套。

---

## 1. 结论摘要

OSD 目前是一条 `osd.set()` 覆盖式单槽 toast（`remote.ts:26-32` + `RemoteOsd.svelte`），所有来源共用 2.2s 定时、共用右下角一块浮层。它与同一软件里已经收敛过的 `PlayerView.playerBanner`（`PlayerView.svelte:265-284`，优先级 error > recovering > actionError）形成**两套提示策略分叉**；与批 2.5 刚铺好的 `LIVE_TOPICS` 白名单出口（`live_state.rs:46`、`engine.rs:41`）之间则**缺消费方**。

优化方向不是「做得更花」，而是三件事：**分级**（关键提示不被音量键冲掉）、**限高**（播放页只有控制条 64px 可见，必须钉死高度）、**接上 D2 出口**（`asr.state` / `mt.state` / `live.error` 有处可去）。第十轮离线原型：12s、20 事件的混合流下，关键提示被覆盖 3→0 次、状态类被覆盖 6→0 次、超出可见区 0.7s→0、独立展示条目 17→5。

落地形态为前端四处小改动（`remote.ts` / `RemoteOsd.svelte` / `App.svelte` / `installRemote` 事件分支），**不新增宿主命令、不新增 crate、不动 mpv 配置**。

---

## 2. 现状盘点与硬约束

### 2.1 通道与出口

| 位置 | 现状 |
|------|------|
| `src/lib/stores/remote.ts:16-38` | `Osd = {text, detail?, seq}`；`show()` 只做 `seq+1` + `osd.set()`；`showOsd()` 为外部复用薄封装 |
| `src/lib/components/RemoteOsd.svelte:18-29` | `$effect` 跟随 store，每条重新计时 `setTimeout(..., 2200)` 后 `visible=false`；`{#if visible}` 直接增删 DOM |
| `src/App.svelte:473,537,1041` | 启动刷新提示、`source:alert` 强提醒走 `showOsd`；`<RemoteOsd overPlayer={!!player} />` 挂最外层 |
| `src/lib/stores/remote.ts:142-235` | 遥控按键、频道号提交、语音键三个来源直接调 `show()` |
| `windows-shell/src/engine.rs:24-50` | `emit()` envelope 带 `gen`、拒绝 `INTERNAL_TOPICS`；`emit_live_state()` 限白名单出口，`#[allow(dead_code)]` 尚未被调用 |
| `src/lib/bridge/tauri.ts:32,68` | 按非递减 `gen` 丢弃旧代次事件（D1 收口） |

### 2.2 三条不可绕过的约束

1. **mpv 自身 OSD 关闭**：内核 `src-tauri/src/shell/s2d/engine.rs:251` 固定 `("osd-level", "0")`，且 `osc=no`。所有屏幕回显只能走 WebView 层；重启用 mpv `show-text` 与三主题令牌、原生子窗遮挡关系都不兼容。
2. **播放页可见面积只有 64px**：`RemoteOsd.svelte:63-66` 注释已写明——原生 mpv 子窗永远盖在 WebView 内容之上，只有底部控制条 64px 不被覆盖。`.osd.over-player` 现为 `padding: 6px 12px` + `strong`(--fs-14) + `span`(--fs-11)，**两行约 51.5px，三行约 68px 即越界**。`max-width: 320px` 与 `overflow-wrap: anywhere` 只管宽度，`detail` 换行会把高度顶出可见区。
3. **D2 白名单出口无消费方**：`LIVE_TOPICS = ["asr.state","mt.state","live.error"]` 已钉死，`emit_live_state` 已就绪，但 `App.svelte` 的 `onNativeEvent` 分支（:476-539）与 `installRemote` 的订阅（:203-225）都没有这三个 topic。批 1 `live_bilingual.rs` 作为唯一编排者接入后，状态与错误将无处显示；而 `player:bilingual` 走 `PlayerView` 的 banner / 控制条 pill（`PlayerView.svelte:190-201,618-643`），形成第三个出口。

---

## 3. 缺口清单 O1–O8

| 编号 | 缺口 | 代码位置 | 后果 |
|------|------|----------|------|
| O1 | 单槽无分级、无优先级 | `remote.ts:29-32` | 任意来源可覆盖任意来源；`source:alert` L2 强提醒会被一次音量键冲掉。历史上已踩过一次同类坑（`docs/backlog.md:386-393` 数字键被 `apply(default)` 覆盖） |
| O2 | 时长一律 2200ms | `RemoteOsd.svelte:25-28` | 「正在聆听…」这类进行中状态会自动过期；长识别文本 2.2s 读不完；错误与瞬时回显同权 |
| O3 | 无过渡动效 | `RemoteOsd.svelte:32-38` | 注释写「2.2s 淡出」实际是 DOM 硬增删；`shell.css:212` 已有 `prefers-reduced-motion` 规则但 OSD 未参与 |
| O4 | 高度不受控 | `RemoteOsd.svelte:44-68` | 长 `detail` 换行 → 68px+ → 被 mpv 子窗盖住；`--fs-ks` 字号放大后更明显 |
| O5 | 无队列、无同 key 合并、无可观测 | `remote.ts:29-32` | 连续音量键每次 `seq+1` 重计时（这部分是对的），但不同来源同文案会重复弹；被抢占的消息直接丢失且无计数。与 D2 `SegmentBus`（丢最旧、`dropped` 可观测）思路不一致 |
| O6 | `LIVE_TOPICS` 无消费映射 | `live_state.rs:46`、`engine.rs:41` | 批 1/C4 的状态与错误无展示出口；`emit_live_state` 长期停留在 `allow(dead_code)` |
| O7 | ARIA 角色固定 | `RemoteOsd.svelte:33` | `role="status" aria-live="polite"` 挂在每次新建的元素上，错误类应 `role="alert"`，且元素重建会重复播报 |
| O8 | 提示策略两处真值 | `PlayerView.svelte:265-284` vs `remote.ts:29-32` | banner 已做优先级收敛、OSD 没有；同一状态可能同时出现在 banner、控制条 pill、OSD 三处且口径不一 |

> 边界：O8 **不要求**把 banner 合并进 OSD——banner 在视频区与控制条之间、属于常驻状态槽；OSD 是瞬时回显。要求的是「同一条状态只走一个出口」的映射表（§5.6），不是合并组件。

---

## 4. 第十轮离线原型（量化）

脚本 `.workbuddy/tmp/asr-e2e/round10_osd.py`，结果 `round10_osd.json`。纯离线事件驱动模拟：12.0s、20 个事件、50ms 步长，来源混合遥控音量 / `source:alert` L2 / 语音键 / `live.error` / `asr.state` / `mt.state`。

**现状模型**：覆盖式单槽、每条 2.2s、高按 `--fs-11` 约 26 字/行估算；**优化模型**：critical（≥4s，抢占）/ sticky（显式 clear 前不过期）/ transient（2.2s，同 key 合并）+ `cap=8` 有界队列 + detail 单行 clamp。

| 指标 | 现状 | 优化 | 说明 |
|------|------|------|------|
| 关键提示被覆盖次数 | 3 | **0** | L2 提醒、两次 `live.error` 分别被音量键/语音结果冲掉 |
| 状态类被覆盖次数 | 6 | **0** | 含聆听态、连接态、降级态 |
| 关键提示可见时长 | 1100 ms | **9650 ms** | 最短驻留 4s 生效 |
| 高度超 64px 时长 | 0.70 s | **0** | 长 `detail` 两行 → 68px 被 mpv 盖住 |
| 独立展示条目 | 17 | **5** | 同 key 合并 2 次、队列入 7 条（过期丢弃 3） |
| `store.set()` 次数 | 17 | 7 | 削减同步重绘，呼应 F12 的背压思路 |

> 队列 `queuedDropped=0`（cap 8 未触顶）、`queuedExpired=3`（排队超 2.2s 的瞬时提示直接丢弃，不补弹陈旧回显）——这两项应作为可观测计数保留，而不是静默吞掉。

---

## 5. 优化设计

### 5.1 分级契约（D9）

在 `remote.ts` 扩展 `Osd`，**保持 `showOsd(text, detail?)` 兼容签名**（默认 transient）：

```ts
export type OsdLevel = 'critical' | 'sticky' | 'transient';
export type Osd = {
  text: string;
  detail?: string;
  seq: number;
  level: OsdLevel;
  key: string;          // 同 key 合并 / 显式 clear 的依据
  sticky: boolean;      // sticky 不走自动过期定时器
};
export function showOsdLevel(text: string, detail: string | undefined,
                            level: OsdLevel, key: string): void;
export function clearOsd(key: string): void;   // sticky 的显式结束
```

| level | 来源 | 抢占规则 | 时长 | 被抢占时 |
|-------|------|----------|------|----------|
| `critical` | `live.error`、`source:alert` L2 | 抢占所有（含另一 critical，同 key 更新） | ≥ 4000ms，不可被低优先级覆盖 | 低优先级入队 |
| `sticky` | `asr.state` / `mt.state` 的连接、降级、识别中 | 抢占 `transient`；不抢 `critical` | 显式 `clearOsd(key)` 前不过期 | 低优先级入队 |
| `transient` | 遥控按键、频道号、语音结果、启动提示 | 只在空槽展示；同 key 更新并重新计时 | 2200ms | 自身入队（过期即弃） |

### 5.2 单槽 + 有界队列 + 同 key 合并

只展示**一条**（播放页 64px 只够一条，不堆叠）。队列 `cap=8`，满时丢最旧并计 `dropped`；出队时丢弃 `now > expire` 的瞬时项并计 `expired`。同 key 连续 `transient`（如连按音量）不新开条目、只更新文案与重计时。所有计数进 `osdStatus()` 供诊断页/日志读取，与 D2 `SegmentBus::status()` 同风格。

### 5.3 时长与可见面积（D10）

- `RemoteOsd.svelte` 按 level 选定时器：`transient` 2200ms、`critical` 4000ms、`sticky` 不设定时器（`clearOsd` 才关）。
- `.osd.over-player` 钉死 `max-height: 52px; overflow: hidden`；`span` 单行截断（`text-overflow: ellipsis; white-space: nowrap`），完整文案放 `title`。按 `--fs-ks=1` 两行 51.5px ≤ 64px；字号缩放后由 `--fs-11`/`--fs-14` 同比变化，验收需按三档字号复核。
- 淡出用 Svelte 5 `transition:fade`（`svelte/transition`），受 `shell.css:212` 的 `prefers-reduced-motion` 全局规则约束；不做位移/缩放，避免与「切变量不切几何」的既有约定冲突。
- `role={level === 'critical' ? 'alert' : 'status'}`，`aria-live` 相应取 `assertive` / `polite`；容器保持 `pointer-events: none`、不抢焦点（**D20 改为可见盒 `pointer-events:auto` 让 `title` 提示可悬停，见 §11；仍不进入 Tab 序/不抢焦点**）。

### 5.4 接上 D2 白名单出口

`installRemote` 的 `bridge.onNativeEvent` 增加三个白名单分支（**只消费，不新增宿主命令**）：

| topic | level | key | 文案口径 | 结束方式 |
|-------|-------|-----|----------|----------|
| `live.error` | `critical` | `live.error` | 宿主给的 message 原样，不猜测原因 | 4s 后自动 |
| `asr.state` | `sticky` | `asr.state` | 「语音识别 已连接 / 已降级 / 已停止」+ 引擎名 | 收到 `stopped`/`off` 态调 `clearOsd` |
| `mt.state` | `sticky` | `mt.state` | 「翻译 已降级 / 已恢复」+ 后端名 | 收到 `active` 态调 `clearOsd` |

旧代次事件仍由 `tauri.ts:68` 的 `lastGen` 丢弃，OSD 侧**不重复做 gen 判定**（单一判定点，呼应 D1）。`emit_live_state` 的 `#[allow(dead_code)]` 留到批 1 编排者接入时去掉——本设计先把消费契约钉死，机检可用注入事件验证，不依赖真机状态源。

### 5.5 与既有契约的边界

| 契约 | 关系 |
|------|------|
| D1 `LIVE_GEN` / `tauri.ts` gen 过滤 | 复用，OSD 不自建代次 |
| D2 `LIVE_TOPICS` / `INTERNAL_TOPICS` / `SegmentBus` | OSD 只消费白名单状态；段/草稿一律不进 OSD（否则重演 F12 的 234 次 emit） |
| D7 分桶 / D8 `task` 命名空间 | 不受影响；`live.error` 的 `task` 字段仅作 detail 展示，不参与 OSD 排队 |
| `PlayerView.playerBanner` / 双语 pill | 常驻状态槽保持独立；`player:bilingual` 不转发 OSD，避免 O8 三处同显 |
| `source:alert` 双路径 | 仍为「OSD 一次 + 徽标由落盘 `notified` 派生」，OSD **不写** `notified`（`docs/design-source-crawl-frontend-backend-2026-12-17.md:80-94` 的边界不变） |

### 5.6 状态出口映射表（消除 O8）

| 状态 | 出口 | 不去的出口 |
|------|------|------------|
| 双语字幕开关/进度/降级 | 控制条 pill + `playerBanner` | OSD |
| 直播 ASR/MT 连接态、降级态 | OSD `sticky` | banner / pill |
| 直播错误（`live.error`） | OSD `critical` | banner |
| 源失效 L2 | OSD `critical` 一次 + 源管理徽标常驻 | banner |
| 遥控按键 / 语音识别结果 | OSD `transient` | banner / pill |

---

## 6. 落地顺序与可机检验收

| 顺序 | 内容 | 验收口径 |
|------|------|----------|
| OSD-1 | `remote.ts` 分级契约 + 有界队列 + `osdStatus()` | 第十轮原型 6 项断言全部成立（`criticalCovered=0`、`stateCovered=0`、`overflowSeconds=0`、`distinctSlots≤5`、`dropped`/`expired` 有计数）；`showOsd()` 旧签名兼容 |
| OSD-2 | `RemoteOsd.svelte` 时长分档 / 52px 限高 / fade / ARIA | 播放页长 `detail` 实测高度 ≤ 52px 且不被 mpv 子窗遮挡；三档 `--fs-ks` 下复核；`prefers-reduced-motion` 下无过渡 |
| OSD-3 | `App.svelte` 的 `source:alert` 升 `critical`；`installRemote` 接三白名单 topic | 注入三个 topic 的 mock 事件 → 分级与文案正确；旧 `gen` 事件仍被丢弃；`notified` 零写入 |
| OSD-4 | 批 1 编排者接入时去掉 `emit_live_state` 的 `allow(dead_code)` | 真机换台：旧 gen 状态不残留，新 gen 状态 1 条 sticky |
| OSD-5 | **D11 三族空间契约**：C 族移入 `.banner-slot` 右侧、`z-index:19`、A/B/C 分层表落地 | 第十一轮原型 4 项断言（控制条重叠 0、被盖交互控件 0、模态上方 0、双入口反馈 0）；`probe:win` 102-0 不退化 |
| OSD-6 | **D12 模态静默 + D13 双入口反馈统一** | 3 段模态窗口内 7 条 OSD 事件零条浮在遮罩上；音量/静音/轨道/双语四动作从遥控与鼠标两条入口回显一致且不重复弹 |
| OSD-7 | **D14 焦点边界 + D15 全屏/断点分档** | 新增交互元素全带 `focus-corner` 且 ≥44px；`onKey` 对 `contenteditable` 让位；全屏 `player_area` 重报后 OSD 仍落在 banner-slot 内；`--fs-ks` 三档 52px 限高复核 |
| OSD-8 | **D16 溢出浮层互斥** | 280px 更多浮层打开时 `clearOsd(transient)`；无任何交互元素依赖 `passthrough` 命中区 |

> **落地状态（2026-12-20 13:00 更新）**：OSD-1～3、OSD-5～8 已编码；**OSD-4 随批 1 完成**——`engine::emit_live_state` 去掉 `allow(dead_code)`，`live_bilingual::AppStateSink` 用白名单出口发 `asr.state` / `mt.state`，`asr.segment` 等内部 topic 仍由 `emit` 拒绝。真机换台的旧 gen 状态残留尚未用 `getBoundingClientRect()` 复核，留发版验收。改动文件仅 4 个：`src/lib/stores/remote.ts`、`src/lib/components/RemoteOsd.svelte`、`src/lib/components/PlayerView.svelte`、`src/App.svelte`；无新增宿主命令 / crate / mpv 参数。变更说明见 `docs/change-note-2026-12-20-osd-1-8.md`。

回归基线：`npm run check`、`probe:win` 102-0、`probe:playlist` ALL PASS；`s3_remote_gate` 3/3（现有断言已放宽为 `<RemoteOsd`，允许 prop，见 `docs/change-note-2026-12-15.md:516`）；`windows-shell` 单测 121 passed / 0 failed / 5 ignored 不退化。OSD-1～3 为纯前端改动，**不需要升版本即可随下一次发版带入**。

---

## 7. 不做清单（附判据）

- **不启用 mpv `osd-level` / `show-text`**：内核固定 `osd-level=0`，原生 OSD 不走三主题令牌，且与「原生子窗只留 64px」的遮挡关系冲突。
- **不做多条堆叠 / OSD 历史面板**：可见面积只够一条；OSD 是内存态 toast、不落盘，历史面板会诱导把它当真值（同 `design-source-crawl-master-2026-12-17.md:248` 的结论）。
- **不新增 `osd_show` 宿主命令**：D6 已定 `live_bilingual.rs` 为唯一编排者，宿主侧再加一条展示命令会分叉状态出口；`LIVE_TOPICS` 白名单已足够。
- **不把 banner / pill 合并进 OSD**：常驻槽与瞬时槽职责不同，只做 §5.6 映射表。
- **不改 `SegmentBus` 的 `cap=64`**：段事件与 UI 提示是不同量级，队列 `cap=8` 只服务 OSD。
- **不改 mpv 交互参数**：`--no-osc` / `--no-input-default-bindings` / `--osd-level=0` 是三主题一致性、遥控键表单一真值与 WebView 层回显的前提，交互能力只在 WebView 侧加。
- **不做控制条 auto-hide / hover 浮层**：控制条常驻是 64px 可见区的稳定来源；引入自动隐藏会让 C 族失去锚点，且与遥控「按了要看得见」相悖。
- **不做覆盖视频区的 passthrough 交互层**：视频区是原生子窗口，DOM 覆盖层不可见；`set_hit_regions`
  虽已实现（Windows 窗口 region 会同时裁可见区，Linux WebKit input shape 只裁输入），仍不提供可见 DOM
  覆盖视频的语义（I2）。
- **不合并 A / B 两族**：常驻状态槽与交互控件职责不同，只做 §9.1 分层与 §9.5 的空间/层级互斥。

---

## 8. 风险与前提

1. 第十轮为**离线模拟、非真机**：高度按 `--fs-ks=1`、中文约 26 字/行估算，真机需用实际 WebView2 渲染复核；`criticalVisibleMs` 的 9650ms 是 12s 窗口内的累计值，不代表单条驻留。
2. `sticky` 依赖**显式结束态**：批 1 编排者若只发开始态不发 `stopped`/`active`，状态会常驻。这是 OSD-4 必须验的一项。
3. `critical` 最短 4s 期间 `transient` 入队，出队时已过期即丢弃（原型 `queuedExpired=3`）——音量键回显可能「少弹一次」，这是刻意的取舍：关键提示优先，且音量真值在 `player:state` 里。
4. `source:alert` L2 升 critical 后，4s 内的遥控按键回显会延后或丢弃；徽标仍常驻，不影响持久提醒路径。
5. 12:41 已按 OSD-1～3、5～8 编码并跑完全量验证（**未升版本、未出包、未发版**）；第十轮/第十一轮量化仍为离线模拟，真机 `getBoundingClientRect()` 与三档 `--fs-ks` 渲染复核留到发版验收。已发出的两份评审意见与批次状态不受影响。
6. §9 的空间宽度按 `PlayerView.svelte` 现有 CSS 与 1280/1440/1920 三档窗口估算，属**离线几何模拟、非真机渲染**；`TrackSelect` / `bi-btn` 实际宽度受字号与文案影响，落地时以 `getBoundingClientRect()` 复核重叠判据。
7. C 族移入 `.banner-slot` 需要该槽有稳定 52px 高度，可能与 `playerBanner` 的 warn/error 条争位：设计为「banner 在左、OSD 在右」的水平分工，若窄屏（<767px）放不下则按 D15 走 OSD 优先、banner 换行，需在 OSD-7 验收。
8. `critical` 在模态期间也压到 `z=19`：强提醒可能被遮罩挡住。取舍是模态内用户注意力已在弹层上，关闭后按 D9 出队补显；若要求「强提醒必须穿透模态」，改为在 `.vsheet` 内嵌一条 status 行，而不是抬高 C 族 z-index。


---

## 9. 播放中的交互 OSD 与其他只读 OSD：全面优化

> 上一轮只处理了 C 族（瞬时回显 toast）的分级与限高。本节把**播放中可交互的屏幕层**与**其余只读层**一并纳入，给出三族分层、硬约束核查、I1–I9 缺口、第十一轮量化与 D11–D16 决策。

### 9.1 三族分层（把「交互 / 只读」拆成可执行的边界）

| 族 | 元素 | `pointer-events` | 焦点 | 层级 | 生命周期 |
|----|------|------------------|------|------|----------|
| **A 交互层** | `.controls` 控制条 64px（`PlayerView.svelte:796-877`）、`.vscrim` / `.vsheet` 模态（:927-943, 1262-1268）、`.vfab` 浮钮（:890）、`banner-slot` 的 banner（:790, 1077-1079）、`control_action` 280px 溢出浮层（`slots.rs:77,331`） | `auto` | `focus-corner` + 44/48px 命中（`shell.css:194-207`、`PlayerView.svelte:1351-1354`） | 20 / 21 | 常驻；模态显式开关 |
| **B 常驻状态槽** | `.ppills`（:745-755）、`pinfo` chips、`relayPill`（:723-730）、`playerBanner`（:265-284） | `none` | 无 | 基础文档流 | 随 `player:state` / 快照更新 |
| **C 瞬时回显** | `RemoteOsd.svelte` toast（上一轮 D9/D10） | `none`（D20 起可见盒 `auto`，见 §11） | 无 | **现状 60 → 建议 19** | critical ≥4s / sticky 显式 clear / transient 2.2s |

A 是「播放中的交互 OSD」，B+C 是「其他只读 OSD」。三者共用一块**不能被原生 mpv 子窗覆盖**的区域，因此必须按空间而非只按 z-index 分层。

### 9.2 硬约束核查（逐条带代码位置）

| 约束 | 位置 | 含义 |
|------|------|------|
| mpv 无 OSC、无默认绑定、OSD 关闭 | `windows-shell/src/player.rs:841-842`；`src-tauri/src/shell/s2d/engine.rs:249-251` | 屏幕层全部由 WebView 提供，键表单一真值在宿主 `input_key` |
| 视频区矩形上报 | `PlayerView.svelte:510-528` `installAreaSync()` → `player_area` | 原生子窗只盖 `.stage`，控制条 / banner-slot / 页头在子窗之外；ResizeObserver + 双 rAF 防中间态 |
| 命中区已实现但非覆盖层基础 | `src-tauri/src/shell/hit_regions.rs`；`windows-shell/src/hit_region_host.rs`；`webview.rs` input shape | Windows 窗口 region 同时裁可见区；Linux WebKit 只裁输入；视频区由原生子窗覆盖，**覆盖视频的 DOM passthrough 交互层仍不成立** |
| 全屏是窗口级 | `player.rs:1690-1702` `window.set_fullscreen(on)` + `player:fullscreen` | WebView 层（含所有 OSD）在全屏下仍可见，只是几何随 `player_area` 重报 |
| 焦点与遥控边界 | `remote.ts:8-10`（方向键/Enter/空格/Escape 不处理）；`PlayerView.svelte:563-585` `onKey`；`shell.css:194-207` | 一次按键只能触发一次动作；`onKey` 只对 `INPUT/SELECT/TEXTAREA` 让位 |
| 可交互元素数量有上限 | `slots.rs:77` `CONTROL_ACTION_VISIBLE=5`、`OVERFLOW_PANEL_W=280`、:312/:331 | 第 6 条起进 280px 更多浮层；与 C 族 320px 宽天然互斥 |
| 移动端交互族重排 | `PlayerView.svelte:1322-1356` | <767px 隐藏 `.vol/.mute/TrackSelect/.bi-btn`，只留主键 + 进度；`pinfo` 补另一组按钮与 `vfab` |

### 9.3 新缺口 I1–I9

| 编号 | 缺口 | 位置 | 影响 |
|------|------|------|------|
| **I1** | C 族落在控制条右侧，正压住可交互按钮 | `RemoteOsd.svelte:66` `.osd.over-player{right:14px;bottom:6px}` vs `PlayerView.svelte:848-875` | `pointer-events:none` 不吃点击，但**视觉遮挡**音频转译 / 双语 / 字幕 TrackSelect，且 `role=status` 与控件 `title` 抢同一块可读区 |
| **I2** | 命中区 passthrough 契约未应用 | `host_api.rs:1043-1047` | 不能靠「交互层盖视频区 + 透传点击」扩展交互面；交互元素只能落在 A 的可见区 |
| **I3** | 全屏后几何变化无 OSD 适配规则 | `player.rs:1694`、`PlayerView.svelte:519-528` | C 族用视口 `bottom` 绝对定位，全屏/`--fs-ks` 变化后与 A 的相对关系需重新复核 |
| **I4** | 焦点与全局键位边界不完整 | `PlayerView.svelte:566-569` `onKey` 未让位 `contenteditable`；`remote.ts:isTyping` 有 | 新增交互 OSD 若含可编辑/可聚焦元素，会与 `onKey` 的空格/方向键、`seek` 的 `onSeekKey`、TrackSelect roving tabindex 冲突 |
| **I5** | 交互结果回显双入口不一致 | `remote.ts:126-140`（`setVolume`/`setMute` 有 OSD）vs `PlayerView.svelte:500` `send()` / `onTrackSelect` / `toggleBilingual` / `runAction` 全无 | 同一动作从遥控按与从鼠标/焦点点，一个有回显一个没有；4 个动作受影响 |
| **I6** | 两族生命周期无互斥 | `.controls` 常驻、`RemoteOsd` 2.2s、`.vsheet` `aria-modal` | 没有「交互层活跃时只读层让位」的规则，模态期间 toast 会插进来 |
| **I7** | 层级倒挂 | `.osd z-index:60` vs `.vscrim:20` / `.vsheet:21`（`RemoteOsd.svelte:50`、`PlayerView.svelte:1262-1268`） | 模态打开时一条音量 OSD 浮在遮罩与弹层之上，破坏 `aria-modal` 语义并可能盖住弹层按钮 |
| **I8** | 断点下 C 族位置未分档 | `RemoteOsd.svelte:47-48` `bottom:92px`；`PlayerView.svelte:1322+` 移动端布局 | 移动端 `pinfo` / `vfab` 区与 92px 浮层争位；控制条 64px 与 44px 页头改变可见区分布 |
| **I9** | 280px 溢出浮层与 320px toast 无互斥 | `slots.rs:77,331` vs `RemoteOsd.svelte:48` | 未来直播三态按钮进 `control_action` 溢出后，与 C 族同侧同宽同时出现 |

### 9.4 第十一轮离线原型（量化）

脚本 `.workbuddy/tmp/asr-e2e/round11_osd_interaction.py`，结果 `round11_osd_interaction.json`。模型：OSD 320×52、控制条 64、banner-slot 52；窗口 1280/1440/1920（含全屏）；3 段模态窗口内共 10 条 OSD 事件中的 7 条；控制条右侧 6 个可交互控件按 CSS 估算宽度从右往左排布。

| 指标 | 现状 | 优化 | 说明 |
|------|------|------|------|
| 控制条重叠宽度（三档合计） | 870 px | **0** | 每档 290px，三档一致（右对齐布局与窗口宽度无关） |
| 被视觉覆盖的交互控件数 | 9 | **0** | 每档 3 个：音频转译 / 双语 / 字幕 TrackSelect |
| 模态期间 OSD 浮在遮罩上方 | 7 | **0** | `z 60 > 20/21` → `z 19` + 模态静默 |
| 双入口反馈不一致的动作数 | 4 | **0** | volume / mute / track / bilingual |
| OSD 可聚焦元素 | 0 | 0 | 两族都保持 `pointer-events:none`，不抢焦点（D20 起 C 可见盒为 `auto`，仍不聚焦、不进 Tab 序） |

> 关键结论：**重叠与窗口宽度无关**（右对齐），所以不能靠「大屏自然躲开」；必须做垂直分层（把 C 移出控制条 y 带）。

### 9.5 优化决策 D11–D16

**D11 三族空间契约（消 I1/I9）**：C 族从「控制条右侧」移到 **`banner-slot` 右侧**——`.banner-slot { position:relative; min-height:52px }`，`.osd.over-player { position:absolute; right:14px; bottom:6px; max-height:52px }` 相对该槽定位。垂直上 A 占 `[H-64,H]`、C 占 `[H-116,H-64]`，零重叠；水平上 banner 在左、OSD 在右分工。沿用 D10 的 52px 限高与单行 clamp，`z-index` 由 60 降到 **19**（低于遮罩 20）。`control_action` 280px 溢出浮层与 C 互斥：浮层触发时 `clearOsd(transient)`。

**D12 模态静默（消 I6/I7）**：检测 `document.querySelector('[aria-modal="true"]')`；存在时 C 族**入队但不显示**（沿用 D9 的 cap=8 队列），关闭后按 critical→sticky→transient 出队；`critical` 也不抬高 z-index，取舍见 §8 风险 8。

**D13 双入口反馈统一（消 I5）**：新增 `feedback(action, ok, detail)` 单一映射放在 `remote.ts`，`remote.ts::apply` 与 `PlayerView` 的 `send()` / `onTrackSelect` / `toggleBilingual` / `runAction` 共用；一律 `transient`、`key=action`，同 key 合并由 D9 负责。失败沿用既有出口（`bilingualErr` 6s、`playerBanner`、`actionError`），**不重复弹两条**。不新增宿主命令，不改 `player:state` 契约。

**D14 焦点与键位边界（消 I4）**：A 族新增元素必须 `focus-corner` + ≥44px（移动端 48px 主键）+ 明确的 `aria-label`；`PlayerView.onKey` 补 `isContentEditable` 让位，与 `remote.ts::isTyping` 对齐；方向键 / Enter / 空格 / Escape 仍只属于页面焦点与 `onKey`，**不回 `input_key`**；`seek` 自绘 slider（`role=slider` + `onSeekKey`）与 `TrackSelect` roving tabindex 保持现有单一判定点。

**D15 全屏与断点分档（消 I3/I8）**：C 相对 `banner-slot` 定位，不再依赖视口 `bottom`；`ResizeObserver` 重报 `player_area` 后几何自动适配；<767px 时 C 也贴 `banner-slot`（或 `pinfo` 上方），并按 `--fs-ks` 三档复核 52px 限高；`prefers-reduced-motion` 下 fade 关闭沿用 D10。

**D16 命中区与交互面边界（消 I2）**：`set_hit_regions` 已由壳实现（Windows 窗口 region、Linux WebKit input shape），但原生视频子窗覆盖 `.stage`、DOM 覆盖层不可见；交互元素**只能**落在 A 的可见区（控制条 64px / banner-slot / 模态 / 浮钮），不覆盖 `.stage`；`HitRegion.passthrough` 不作为覆盖视频区的设计依据。

### 9.6 与既有契约的关系

| 契约 | 关系 |
|------|------|
| D1 `LIVE_GEN` / `tauri.ts` gen 过滤 | C 族仍不自建代次；A 族不参与 gen |
| D2 `LIVE_TOPICS` / `SegmentBus` | 白名单状态仍只进 C 族 sticky/critical；段事件不进任何屏幕层 |
| D9/D10 分级与限高 | 完全保留，本节只改 C 的**位置、层级、模态行为** |
| `player_area` / `window.set_fullscreen` | 复用现有重报链路，不新增几何命令 |
| `control_action` 插槽 / `resolveSlot` | 复用前 5 + 280px 溢出，不新增槽位 |
| `source:alert` 双路径 | 仍为 OSD 一次 + 徽标由 `notified` 派生；升 critical 后由 D12 的队列处理 |

### 9.7 验收口径补充（OSD-5～8）

除 §6 表格四行外，追加可机检项：
1. `getBoundingClientRect()` 断言：`.osd.over-player` 与 `.controls` 的矩形**零相交**，与 `.banner-slot` 相交且高度 ≤52px；三档窗口宽度（1280/1440/1920）与全屏态各测一次。
2. 层级断言：`z-index` 顺序为 C(19) < `.vscrim`(20) < `.vsheet`(21)；模态打开期间 `osd` store 可入队但 DOM 中无 `.osd` 元素。
3. 反馈一致性：音量 / 静音 / 轨道 / 双语四动作分别从遥控 `input_key` 与控制条点击触发，`showOsdLevel` 调用次数各为 1 且 `key` 相同、无重复弹。
4. 焦点：A 族所有 `button` / `[role=slider]` 均带 `focus-corner` 或等效 `:focus-visible`，命中尺寸 ≥44px；`contenteditable` 内按空格不触发 `send('toggle')`。
5. 回归：`npm run check`、`probe:win` 102-0、`probe:playlist` ALL PASS、windows-shell 单测 121 passed / 5 ignored 不退化；无新增宿主命令、无新增 crate、无 mpv 参数改动。

> 本节（2026-12-20 12:32）为**设计全面优化**：只新增 §9、I1–I9、D11–D16、第十一轮原型与验收补充，并同步 §6/§7/§8/文档头，**未改 FluxHub 源码、未构建、未发版**。


---

## 10. 第二轮优化（2026-12-20 23:08）：D17–D19

> 触发：用户「osd优化」。只改前端 3 文件（`remote.ts` / `RemoteOsd.svelte` / `PlayerView.svelte`），不动 Rust / 宿主命令 / mpv 参数。变更说明 `docs/change-note-2026-12-20-osd-r2.md`。

### 10.1 新发现的两个真缺陷

- **F-1 持久状态被抢占即永久丢失（D17）**：`showOsdLevel` 的 critical 分支直接 `setCurrent` 顶掉当前 sticky（如语音「正在聆听…」、`asr.state` 已连接），4s 后不恢复；sticky-vs-sticky 仅 `if (!current || current.level==='transient')` 才显示，另一条直接 `return` 丢弃——`mt.state` 降级提示会被 `asr.state` 吞掉，清掉 `asr.state` 后也不回来。
- **F-2 写死 52px 限高在字号放大下裁字/溢出（D19）**：无全局 `box-sizing` 时 `max-height:52px` 只作用 content-box，且 52 槽高装不下 53.5 盒（100% 已溢出槽顶 7.5px 压进视频子窗）；120% 溢出 15px；150% 内容裁 6.25px、溢出 20px；1920×1.15 叠加 150% 裁 14.69px。上一轮 §8 风险 5「三档 `--fs-ks` 复核留到发版验收」的遗留项，落到具体缺陷。

### 10.2 决策

| 编号 | 决策 | 契约 |
|---|---|---|
| **D17** | sticky 注册表：`Map<key, draft>`，不占 `queue`/cap；同 key 覆盖排末尾（最新优先）；critical 抢占期间留在表里，过期后 `drain()` 自动恢复；sticky-vs-sticky 展示最新，清最新 key 后旧的回浮；`clearOsd('sticky')` 清空；模态期间 sticky 留表不重复入队；`osdStatus()` 增 `stickies` | `remote.ts` |
| **D18** | 等级视觉：左 3px 色条（transient `--card-border-strong` / sticky `--accent` / critical `--danger`）；底部 2px 倒计时细条（`--osd-ms` 由 `level` 决定 2200/4000ms，`{#key seqNo}` 重起，sticky 无，`prefers-reduced-motion` 隐藏）；`aria-atomic="true"` | `RemoteOsd.svelte` |
| **D19** | 几何随字号伸缩：`.osd{box-sizing:border-box; max-height:calc(16px + 1.5*var(--fs-14) + 1.5*var(--fs-11)); max-width:calc(320px * var(--fs-k))}`；`.banner-slot{min-height:calc(22px + 1.5*var(--fs-14) + 1.5*var(--fs-11))}`；`.banner{margin:0 calc(16px + 320px*var(--fs-k)) 8px 12px}`；移动端断点覆盖不变 | `RemoteOsd.svelte` / `PlayerView.svelte` |

### 10.3 几何对照（`osd_geo_check.py`，px）

| 刻度 | fs-k/ks | 两行行高 | 新 OSD 限高 | 新槽高 | 新宽/让位 | 旧裁切 | 旧溢出槽顶 |
|---|---|---|---|---|---|---|---|
| 100% @1280 | 1.00 | 37.50 | 53.50 | 59.50 | 320/336 | 0 | 7.50 |
| 100% @1920 | 1.15 | 43.12 | 59.12 | 65.12 | 368/384 | 0 | 13.12 |
| 120% @1280 | 1.20 | 45.00 | 61.00 | 67.00 | 384/400 | 0 | 15.00 |
| 120% @1920 | 1.38 | 51.75 | 67.75 | 73.75 | 442/458 | 1.75 | 20.00 |
| 150% @1280 | 1.50 | 56.25 | 72.25 | 78.25 | 480/496 | 6.25 | 20.00 |
| 150% @1920 | 1.725 | 64.69 | 80.69 | 86.69 | 552/568 | 14.69 | 20.00 |
| 100% @900 | 0.95/1.00 | 36.45 | 52.45 | 58.45 | 304/320 | 0 | 6.45 |

公式恒等：槽高 = OSD 限高 + 6（底部定位偏移）→ 零裁切、零溢出。

### 10.4 验证与残留

- 机检：store 语义 21/0（原 13 项 + D17 8 项）、静态契约 23/0、几何 7 档 PASS、`npm run check` 191 modules、`probe:win` 102-0、`probe:playlist` ALL PASS；真机启动 PID 36004 截图 `verify-0.6.61/boot-0.6.61-osd-r2.png`。
- 残留：① ~~`pointer-events:none` 下 `title` 悬停提示真机不可触发~~ → **D20 已解决（见 §11）**；② 真机 120%/150% 目视截图未做（公式 + 静态断言覆盖）；③ transient 被抢占仍不保留（沿用）。§8 风险 5 的「52px」口径由 D19 取代（基准 100% 槽高 59.5px）。

---

## 11. 第三轮（2026-12-20 23:20）：D20 悬停提示与悬停暂停

> 触发：用户「pointer-events 那个悬停提示也一起改掉」（§10.4 残留 ①）。只改 `RemoteOsd.svelte` 1 个前端文件，不动 store / Rust / 宿主命令 / 几何。变更说明 `docs/change-note-2026-12-20-osd-r3.md`。

### 11.1 问题

- `.osd { pointer-events: none }` 让截断文案的 `title` 原生提示**永远弹不出来**：`<strong title={text}>` / `<span title={detail}>` 虽在 DOM 里，但浏览器不做命中测试，悬停事件到不了 OSD。
- 即使能悬停，`transient` 只显示 2200ms，而原生提示约 0.7–1s 才弹出，读到一半 OSD 就被定时器收走。

### 11.2 决策 D20

| 项 | 决策 | 落点 |
|---|---|---|
| 命中 | `.osd { pointer-events: auto; cursor: default; user-select: none; -webkit-user-select: none }`：只让**可见的 OSD 盒**接收指针（`::after` 倒计时条仍 `pointer-events:none`）；不渲染时无 DOM，不留不可见拦截区；不进入 Tab 序、不抢焦点 | `RemoteOsd.svelte` |
| 悬停暂停 | `onmouseenter={pauseForHover}` / `onmouseleave={resumeAfterHover}`：进入时按已过时长扣减 `timeLeft` 并 `clearTimeout`，离开时按剩余时长重排 `setTimeout`（回调仍走 `osdExpired(seq)`）；`sticky` 无定时器不参与；`class:hovered` 同步 `.osd.hovered::after { animation-play-state: paused }` 冻结倒计时细条 | `RemoteOsd.svelte` |
| 新条到达 | `$effect` 重置 `hovered=false` 并重排定时器（`{#key seqNo}` 重建节点），不会卡在暂停态 | `RemoteOsd.svelte` |
| 取舍 | 可见盒不再穿透点击：播放页 OSD 位于 `banner-slot` 右侧预留空区（banner 已让位 `16+320×fs-k`），底层无可点控件；非播放页固定浮层为可见卡片，短暂/显式显示期间拦截其自身矩形（1.25 缩放下实测约 160×67 物理像素），不再「看着盖住却点到下层」 | 设计口径 |

### 11.3 真机验证（0.6.61 同版本重建，`.workbuddy/tmp/osd_hover_check.py <pid>`）

本机 WebView 缩放 1.25（CSS px × 1.25 = 截图像素）：实测 OSD 盒 client 像素 `x1214..1374 / y692..759`（`.osd` right 20 / bottom 92 → 1374/760）。用 `VK_VOLUME_UP`（无播放器）触发 `播放器未开启 / player not running` transient OSD：

| 帧 | 时刻 | 证据 |
|---|---|---|
| `osd-hover-1-show.png` | 触发后 0.35s，鼠标远离 | OSD 显示，底部倒计时条满格 |
| `osd-hover-2-tooltip.png` | 悬停 `(1290,716)` 1.5s 后（自触发 2.07s） | 原生白色 `title` 提示「播放器未开启」弹出并伸出窗口右缘；OSD 仍在 |
| `osd-hover-2b-held.png` | 自触发 3.84s（已超 2200ms） | OSD 仍在、倒计时条停在与上帧相同位置；与 2-tooltip 的裁剪区**逐像素相同**（暂停成立） |
| `osd-hover-3-expired.png` | 移开鼠标 2.8s 后 | OSD 已按剩余时长过期消失 |

- 回归：`npm run check` 191 modules 0 错（index 599.99 kB / gzip 189.86）；`probe:win` 102-0；`probe:playlist` ALL PASS；store 语义 21/0；静态契约 **25/0**（新增 D20 两项：可见盒 `pointer-events:auto` + 无 `none` 残留/不选中文本、悬停暂停与续跑 + 细条冻结）；几何 7 档 PASS。
- 发版：`release.ps1 -Bump none -SkipInstall` → MSI 99,667,968 B（95.05 MiB）sha256 `B3F300B9…5E0D` → `user-install.ps1` 覆盖 → exe sha256 `BEB781BE…CCA8B`、file version 0.6.61 → Explorer 启动 PID 66452。证据归档 `docs/ui-audit-0.6.41/verify-0.6.61/osd-hover-*.png`。

### 11.4 残留

- 真机 120%/150% 目视截图仍未做（同 §10.4 ②）→ **D21 轮已补（见 §12.3）**。
- 悬停暂停只在 `transient`/`critical` 生效；`sticky` 无倒计时，悬停仅触发 `title`。
- 非播放页固定浮层可见期间拦截其自身矩形点击（见 §11.2 取舍）；如后续仍需点击穿透，需先改为非交互式自定义提示而非原生 `title`。

---

## 12. 第四轮（2026-12-20 23:35）：D21 被抢占 transient 保留 + 120%/150% 真机目视

> 触发：用户「transient 被抢占后能不能也保留」＋「真机 120%/150% 目视截图，发给我看」。只改前端 2 文件（`remote.ts` / `RemoteOsd.svelte`），不动 Rust / 宿主命令 / 几何。变更说明 `docs/change-note-2026-12-20-osd-r4.md`。

### 12.1 问题（§10.4 残留 ③ 与 §11.4 残留 ①）

- 被 `critical` / `sticky` / 模态抢占的当前 `transient` 直接丢弃，抢占者结束后不回来；抢占期间新到的 `transient` 按墙钟 `now + 2200ms` 记过期，`critical` 占 4s 必然过期。
- 真机 120%/150% 目视截图未做（只有公式 + 几何机检）。

### 12.2 决策 D21

| 项 | 决策 | 落点 |
|---|---|---|
| 冻结保留 | 队列项 `Queued = { remaining, holdUntil, frozen }`；`parkCurrent()` 把在屏 transient 按冻结时刻剩余 `curTtl - ((heldAt ?? now) - shownAt)` 入队（不按墙钟过期）；`Osd` 增 `ttlMs`（恢复时=剩余；critical=4000；sticky=0） | `remote.ts` |
| 恢复 | `drain()` 出 transient 时以 `q.remaining` 作本次 `ttlMs`（组件定时器与 `--osd-ms` 倒计时细条按剩余时长重跑），计 `resumed`；顺序仍 `critical → sticky → transient` | `remote.ts` / `RemoteOsd.svelte` |
| 抢占点 | critical 抢占、sticky 抢占（当前为 transient 时）、模态打开三处 `parkCurrent()`；sticky 留注册表、critical 仍不 park；抢占期间新到 transient 入队冻结整段 2200ms，同 key 去重最新优先，仍受 `QUEUE_CAP=8` | `remote.ts` |
| 陈旧/过短 | `RESUME_MAX_MS=6000`：入队起 6s 未恢复则丢弃（计 `expired`）；`MIN_RESUME_MS=400`：剩余 <400ms 不恢复（避免闪一下） | `remote.ts` |
| 悬停口径 | 新增 `osdHold(held)`，组件 `pauseForHover` / `resumeAfterHover` 同步调用，store 用 `heldAt` 定格时间预算；悬停中被抢占时冻结剩余不含悬停时长 | `remote.ts` / `RemoteOsd.svelte` |
| 不做 | 被另一条不同 key transient 顶替仍是「替换丢弃」（新操作即时覆盖旧回显，避免滞后弹出旧操作）；`sticky`/`critical` 抢占语义不变 | 设计口径 |
| 诊断 | `osdStatus()` 增 `parked` / `resumed` | `remote.ts` |

### 12.3 真机 120%/150% 目视（`.workbuddy/tmp/osd_scale_shots.py`）

本机 WebView 缩放 1.25；设置页「字号」逐档切换后触发 `VK_VOLUME_UP`（无播放器 → 两行 `播放器未开启 / player not running`），同屏可见「字号」选中态与右下角 OSD：

| 截图（`docs/ui-audit-0.6.41/verify-0.6.61/`） | 档位 | 结果 |
|---|---|---|
| `osd-scale-100.png` / `-crop.png` | 标准 100% | 两行完整 + 底部倒计时条可见（基准盒高约 67 物理像素 = 53.5 CSS × 1.25） |
| `osd-scale-120.png` / `-crop.png` | 放大 120% | 两行完整无裁切、盒体随 `--fs-k` 增高到 1.2×，副行与倒计时条完整 |
| `osd-scale-150.png` / `-crop.png` | 超大 150% | 两行完整无裁切、盒体 1.5×，不溢出槽、不压底栏 |
| `osd-scale-restore-100.png` | 还原标准 100% | 字号回到标准、外观组无「已改」 |

> 150% 档按钮随字号重排，原坐标点空；改用截图像素检测蓝底选中框定位，点选已选按钮后 `Home` 键回第一档完成还原。D21 重建后另验 `osd-d21-smoke.png`（OSD 正常显示）与 `boot-0.6.61-d21.png`（PID 49208）。

### 12.4 验证与残留

- 机检：store 语义 **35/0**（原 21 + D21 14 项：critical/sticky/模态抢占冻结与按剩余恢复、6s 陈旧上限、<400ms 丢弃、抢占期间新 transient 入队与同 key 去重、按序恢复、悬停暂停冻结口径、不同 key transient 替换不保留、模态关后恢复）；静态契约 **27/0**（+2 项 D21）；几何 7 档 PASS；`npm run check` 191 modules（index 600.89 kB / gzip 190.12）；`probe:win` 102-0；`probe:playlist` ALL PASS。
- 发版：`release.ps1 -Bump none -SkipInstall` → MSI 99,676,160 B（95.06 MiB）sha256 `FE6499BE…DF11D` → `user-install.ps1` 覆盖 → exe 29,734,250 B sha256 `B0AE16A5…9E3F2`、file version 0.6.61 → Explorer 启动 PID 49208。
- 残留：`sticky` 长时间占据（>6s）时被抢占的 transient 不恢复（陈旧上限取舍）；D21 无真机可控抢占事件源，以真实 store 事件序列机检覆盖；§10.4 ② / §11.4 ① 已关闭。
- 后续：上列残留 `sticky` 长占吞 transient 已在第五轮 D22 关闭（§13）；D21 机制保留用于 critical/模态路径。

---

## 13. 第五轮（2026-12-20 23:38）：D22 sticky 改常驻底图（长时 sticky 不再吞掉 transient）

> 触发：用户「sticky 长时间占位被抢占这个问题也修掉」。只改前端 `remote.ts`（+ `RemoteOsd.svelte` 注释），不动 Rust / 宿主命令 / 几何。变更说明 `docs/change-note-2026-12-20-osd-r5.md`。

### 13.1 问题（§12.4 残留 ①）

- `sticky`（`asr.state` 已连接 / `mt.state` 降级 / `voice` 正在聆听…）可长占单槽；期间到达或排队的 `transient` 在 D21 下仍按 `RESUME_MAX_MS=6000` 被丢弃，遥控器音量/静音/频道等反馈整段会话不可见。
- `transient` 在屏时 `sticky` 到达还会抢占并把 transient 冻结入队；sticky 长期不清则同样丢。
- 根因：`sticky` 与 `transient` 共用抢占单槽模型，而持久状态应是可以被瞬时回显暂时盖住、盖完自动回显的**常驻底图**。

### 13.2 决策 D22

| 项 | 决策 | 落点 |
|---|---|---|
| sticky 底图 | `showOsdLevel(sticky)` 只更新 `stickies` 注册表；`current` 为 `critical` 或 `transient` 时直接返回（不抢屏、不 `parkCurrent`）；空槽/当前 sticky 才 `setCurrent` | `remote.ts` |
| transient 盖底图 | transient 仅遇 `current.level === 'critical'` 才入队；`current` 为 sticky 时直接 `setCurrent` 显示整段 2200ms（计 `overlaid`），sticky 留注册表，到期 `drain()` 自动回显 | `remote.ts` |
| drain 顺序 | `critical → transient（冻结项）→ sticky（注册表最新）`：sticky 放最后，排队 transient 不因 sticky 常驻被饿死/过期；sticky 清除后照旧回显 | `remote.ts` |
| 保留不变 | D21 冻结保留仅用于 `critical` / 模态两处 `parkCurrent()`（`RESUME_MAX_MS=6000`、`MIN_RESUME_MS=400` 只作用这两条路径）；D20 悬停暂停/`osdHold`、同 key transient 合并、不同 key transient 替换、sticky 最新优先与 `clearOsd`、D12 模态静默 | `remote.ts` / `RemoteOsd.svelte` |
| 诊断 | `osdStatus()` 增 `overlaid`（transient 盖在 sticky 底图上显示次数）；`parked`/`resumed` 只统计 critical/模态路径 | `remote.ts` |

### 13.3 语义对照

| 场景 | D21 | D22 |
|---|---|---|
| sticky 常驻 17s 后按音量 | 入队，6s 后丢弃 | 音量立即盖上 2.2s，到期 sticky 自动回显 |
| 音量回显中收到 sticky | sticky 抢占、音量冻结；sticky 长占则丢 | 音量走完剩余时长，随后 sticky 回显 |
| sticky 在屏 → critical → 期间按音量 | critical 过期后先 sticky，音量可能继续等/过期 | critical 过期后先恢复音量（2.2s），再回显 sticky |
| sticky 在屏 → 清该 sticky | 按队列顺序出 | 底图移除，在屏 transient 不受影响、到期即空 |

### 13.4 验证与残留

- 机检：store 语义 **42/0**（原 35 + D22 7 项；原 D21 sticky 抢占 2 项与陈旧上限 1 项改走模态路径）；静态契约 **28/0**（+1 项 D22）；几何 7 档 PASS；`npm run check` 191 modules（index 600.94 kB / gzip 190.16）；`probe:win` 102-0；`probe:playlist` ALL PASS。
- 发版：`release.ps1 -Bump none -SkipInstall` → MSI 99,672,064 B（95.05 MiB）sha256 `D133D919…32967` → `user-install.ps1` 覆盖 → exe 29,734,250 B sha256 `A7431CE5…4954`、file version 0.6.61 → Explorer 启动 PID 45256；`boot-0.6.61-d22.png`、`osd-d22-smoke.png`。
- 残留：无真机可控「long-lived sticky + transient」事件源，以真实 store 事件序列机检覆盖；D20 可见盒不穿透不变；120%/150% 真机目视沿用 D21 轮截图（样式几何未改）。
