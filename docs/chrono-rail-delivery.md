# Chrono Rail 时间轴主界面 · 交付说明

| 项目 | 内容 |
| --- | --- |
| 交付项 | Chrono Rail 时间轴主界面（规格 §7B.1） |
| 项目 | FluxHub（Cargo workspace v0.6.0 / edition 2021 / stable 工具链） |
| 交付日期 | 2026-12-09 |
| 交付状态 | **已完成并通过验收**（代码已合入工作区，git 工作区干净） |
| 基线变化 | 全量测试 558 → **576 passed / 0 failed** |

---

## 1. 结果摘要

本次补齐了此前唯一标注「未实现」的主界面：把时间轴从规格文字落地为可运行、可测试、可真机验收的完整功能。

采用**三层结构**，而非在 Svelte 组件里直接算几何：

1. **Rust 契约内核**（`shell/chrono.rs`）——纯函数、无平台类型，是几何与焦点规则的唯一权威；
2. **集成门禁**（`tests/chrono_gate.rs`）——10 条测试锁定规格不变量，含前端源码同构扫描，防止「内核算、视图画」漂移；
3. **前端同构视图**（`chronoModel.ts` + `ChronoRail.svelte`）——与内核共用逐字一致的常量，只负责渲染。

**为什么这样设计**：`px_per_min` 下限、15min 格对齐、跨零点环绕、蓝线按 `now` 重算这类规则，写在视图层极易被主题/布局改动带歪；抽成无平台类型的纯函数后，Linux X11/WebKit 壳、Windows Tauri2 壳、Qt6 壳可链接同一份逻辑，并由门禁固定语义。这与项目既有的 `s2f::list_layout` / `surface_plan` 是同一范式。

---

## 2. 范围与验收条件

| 维度 | 验收条件 | 状态 |
| --- | --- | --- |
| 功能 | 四轨（直播/点播/阅读/音频）、真实时刻刻度、蓝线按 now 重算、卡片三态、意图队列、焦点环 | 已实现 |
| 规则 | 15min 格焦点对齐、跨轨保时刻、空轨跳过、跨零点环绕、重叠 z 序、意图插行原行 0 位移、视口 ±1h 虚拟化 | 已实现并由门禁锁定 |
| 兼容 | 不升级工具链/edition/MSRV；不新增依赖；不影响既有命令派发与其余视图 | 已满足 |
| 质量 | 全量 `cargo test --offline` 无回归；`npm run check` 通过 | 已通过 |
| 真机 | 原生 WebKit 真窗口可见、无白窗/加载卡死 | 已验证（见 §6） |

明确**不在本次范围**：S10 移动端、S11 Windows 壳、B/C 主题与双密度、Flux Field 全量（见 §8）。

---

## 3. 关键改动

### 3.1 新增文件

| 文件 | 行数 | 职责 |
| --- | --- | --- |
| `src-tauri/src/shell/chrono.rs` | ~460 | 契约内核：几何/焦点/蓝线/队列/虚拟化的纯函数 + 5 条库单测 |
| `src-tauri/tests/chrono_gate.rs` | ~230 | 10 条集成门禁，含源码级前端同构扫描 |
| `src/lib/stores/chronoModel.ts` | ~200 | 与 Rust 同构的 TypeScript 常量与纯函数 |
| `src/lib/components/ChronoRail.svelte` | ~440 | 四轨视图、刻度带、蓝线、三态卡片、意图队列、键盘导航 |

### 3.2 修改文件

| 文件 | 改动 |
| --- | --- |
| `src-tauri/src/shell/mod.rs` | 导出新模块 `pub mod chrono;` |
| `src/App.svelte` | 新增第五视图「时间轴」并设为默认视图；其余视图保留用于回归 bridge 命令链 |
| `src/main.ts` | 加载屏增加 1.5s 超时兜底（见 §7 第 4 条） |
| `README.md` | 更新搁置项状态，追加「Chrono Rail 时间轴主界面」实现说明 |
| `.workbuddy/memory/2026-12-09.md` | 追加工作记录（append-only） |

### 3.3 内核公共 API（`shell/chrono.rs`）

**常量**：`LABEL_W=90`、`QUEUE_W=278`、`TICK_H=26`、`TICK_INSET=6`、`TRACK_H=104`、`AUDIO_TRACK_H=82`、`TRACK_GAP=12`、`MIN_PX_PER_MIN=2`、`VIEW_MIN_MINUTES=240`、`NOW_LINE_W=2`、`INTENT_ROW_H=56`、`VIRTUAL_PAD_MINUTES=60`、`FOCUS_STEP_MS=900_000`、`DAY_MS`。

**类型**：`Track`（Live/Vod/Reading/Audio）、`CardPhase`（Past/Playing/Future，含 `z()` 排序）、`RailCard`、`Focus`、`Intent`。

**函数**：

| 函数 | 契约 |
| --- | --- |
| `px_per_min(track_w)` | `(track_w − 90 − 278) / 240`，下限 `2`（保证 ≥4h 可见） |
| `view_minutes(track_w)` | 当前视口可见分钟数 |
| `card_geometry(start, end, view_start, ppm)` | 卡片 `(x, width)` 绝对定位，`x` 含 90px 标签列 |
| `now_line_x(now, view_start, ppm)` / `time_at_x(...)` | 蓝线位置与其逆运算；平移视口只改位置，锚点时刻不变 |
| `focus_horizontal(cur, right, cards, now)` | 15min 格对齐；落间隙时取下一张卡起点；空轨跳过 |
| `focus_vertical(cur, down, cards, now)` | 跨轨保时刻；目标轨无覆盖卡时返回 `None` |
| `day_start_of(t, base_day_start)` | 跨零点环绕的所属日起点 |
| `pan_view_for_focus(center_x, view_w, view_start, ppm)` | 焦点触边时的视口平移 |
| `queue_height(len)` / `intent_marker_x(...)` | 意图队列高度（每插 1 条 +56）与标记位置（原行 0 位移） |
| `virtual_window(view_start, track_w)` / `visible_card_indices(...)` | 只渲染视口 ±1h |

**所有权设计**：全部函数接收 `&[RailCard]` 切片、返回拥有数据的 `Focus`/`usize` 索引，无全局状态、无内部可变性、无 `unsafe`、无新增依赖（仅 `serde`，项目既有）。

### 3.4 规格裁定（已在门禁中锁定）

规格 §7B.1 的焦点对齐公式写作 `t' = ceil((t+1)/90000)×90000`，却标注为「15min 格」。`90000ms = 90s` 与「15min」矛盾，且文中其余时间量均以 ms 计（蓝线 `(now−viewStart)/60000×ppm`）。**判定为字面漏写一个 0，取语义值 `900000ms`**（`FOCUS_STEP_MS`）。门禁用 `focus_step_uses_15min_semantics_not_literal_90000` 与库单测 `focus_step_is_15min_not_90s` 双重锁定，避免后续按字面改回。

---

## 4. 验证记录

以下均为本次**实际运行**的命令与结果，未运行或未通过的项已明确标注。

| 命令 | 结果 | 说明 |
| --- | --- | --- |
| `cargo test --offline --lib shell::chrono` | 5/5 passed | 内核库单测 |
| `cargo test --offline --test chrono_gate` | 10/10 passed | 集成门禁（含前端同构扫描） |
| `npm run check` | 通过 | TypeScript 检查 + Svelte 构建 |
| `cargo test --offline` | **576 passed / 0 failed / EXIT=0**（31 target） | 全量回归，干净环境重跑 |
| 原生 WebKit 真窗口截图 | 通过 | 见 §6 |

全量测试一度卡在 `s9_gate`（真窗口测试），原因是反复清理 Xvfb 干扰了该测试所需的 display；清理环境后 `s9_gate` 单独 23/23 通过，随后干净重跑全量取得上述基线。**非代码回归**。

---

## 5. 测试覆盖

**库单测（5）**：`geometry_and_blue_line_follow_now_not_pan`、`focus_horizontal_aligns_to_15min_and_takes_next_start_in_gap`、`overlap_takes_playing_z_and_vertical_keeps_t`、`intent_queue_and_virtual_window`、`focus_step_is_15min_not_90s`。

**集成门禁（10）**：

| # | 测试 | 锁定不变量 |
| --- | --- | --- |
| 1 | `geometry_4h_visible_and_floor` | ≥4h 可见与 `ppm` 下限 |
| 2 | `blue_line_recomputed_each_frame_and_survives_pan` | 蓝线每帧按 now 重算，平移不丢锚点 |
| 3 | `focus_four_directions_and_gap` | 四向焦点 + 落间隙取下一卡起点 |
| 4 | `empty_tracks_are_skipped_and_single_track_keeps_focus` | 空轨跳过、单轨保焦点 |
| 5 | `overlap_z_order_playing_over_future_over_past` | 重叠 z 序：正在播 > 未来 > 过去 |
| 6 | `cross_midnight_wraps_view_start_and_blue_line_stays_on_now` | 跨零点环绕且蓝线仍在 now |
| 7 | `intent_queue_insert_adds_56_and_keeps_existing_rows` | 插 1 条 +56，原行 0 位移 |
| 8 | `virtual_window_renders_only_viewport_plus_one_hour` | 虚拟化只渲染视口 ±1h |
| 9 | `focus_step_uses_15min_semantics_not_literal_90000` | §3.4 的规格裁定 |
| 10 | `frontend_mirrors_contract_constants_and_badges` | 前端常量/角标文案逐字一致，防同构漂移 |

门禁采用源码扫描（与项目既有 `s2f_gate` / `host_contract_gate` 同风格），因此前端常量改名会被立即发现。

---

## 6. 真机验收

截图：`/tmp/dg-2.png`（原生 WebKit 真窗口，1120×760 内容区）。

已确认可见要素：

- **导航与 HUD**：顶部「时间轴 / 节目单 / 双语字幕 / 阅读器 / 调试壳」（时间轴为默认选中）；「现在 20:25」「焦点 直播 20:30」；`HostBridge 已连接`。
- **四轨**：直播 LIVE / 点播 VOD / 阅读 READING / 音频 AUDIO，标签列固定。
- **刻度**：19:00–23:00，按真实时刻滚动（视口锚 `now−2h`，非固定零点）。
- **蓝线**：2px accent 竖线贯穿四轨，顶部「现在」pill；位置与 HUD 时刻一致。
- **卡片三态**：
  - 正在播（18:00–20:48）：蓝边框填充 + `▶继续观看` 角标；阅读轨角标为橙色 warning，视频/音频轨为 accent —— 跨媒介语义由**角标文字**承担，不靠颜色单独传达；
  - 未来（21:00–23:48）：虚线边框 + `可预约`；
  - 过去（视野最左边缘）：灰色。
- **焦点环**：直播「夜场直播」卡有 accent 外环。
- **意图队列**：2 条（先播体育现场 / 再续读连载），底部提示「＋说一句『先…再…』即可编排」。
- **无白窗、无加载卡死**回归。

桌面入口 `~/.local/bin/fluxhub-ui` 已原子替换（`.new + mv -f`）为新二进制，用户实际启动即为新界面。

---

## 7. 缺陷修复与固化的不变量

真机验收过程中发现并修复了 4 个真实问题，均已转化为设计约束：

1. **纯数据当对象用**：组件里误写 `c.contains(focus.t)`，但 `RailCard` 是纯数据接口，`contains` 是内核的独立函数。这导致 WebKit 运行时 `TypeError: x.contains is not a function`，页面卡在加载屏。通过临时错误横幅抓到堆栈后，改为 `contains(c, focus.t)`。**不变量**：数据结构不携带方法，规则一律走内核函数。
2. **视口锚点错误**：默认 `viewStart` 锚当天零点，导致「现在」与所有卡片都在视野外、轨道空白。改为锚 `now−2h`，刻度按真实时刻渲染。**不变量**：主界面默认展示「现在」，刻度随视口平移。
3. **演示数据边界**：卡片时长 2.4h 恰好让 `now` 落在右边界，半开区间判为 Past，「正在播」态不可见。改为 2.8h。**不变量**：演示数据须覆盖当前时刻内部，三态可直观验收。
4. **离屏环境 rAF 不触发**：Xvfb 无合成器时 `requestAnimationFrame` 不触发，加载屏永不移除；真实桌面不受影响。在 `main.ts` 增加 1.5s 超时兜底无条件移除 splash。**这是真实健壮性改进**（低端机/无合成环境同样适用），不是测试 hack。

---

## 8. 兼容性、约束与剩余风险

**已满足的兼容性**：

- 工具链 `stable`、edition 2021、workspace resolver 2、`profile.release`（lto=thin / codegen-units=1）均未改动；无 MSRV 变化。
- **无新增依赖**：内核仅用项目既有的 `serde`；前端无新 npm 包；`Cargo.lock` 未变。
- 内核无平台类型（不引用 X11 / WebKit / `shell::s2d`），三壳可链接同一份逻辑。
- 新增模块以 `pub mod chrono;` 接入，不改既有命令派发；EpgGrid / 双语字幕 / 阅读器 / 调试壳四个视图保留，可继续回归 bridge 命令链。

**未覆盖矩阵 / 剩余风险**：

- 焦点 OK 播放明确回报「演示数据未关联播放源」，**不伪造开播**；接真实播放源需在宿主侧另做集成。
- 语音编排目前是意图队列 UI 演示，**未接真实 ASR**。
- B/C 主题与双密度、Flux Field 全量仍属 S11 收口，未纳入本次交付。
- 真机验收在 Xvfb + 原生 WebKit 环境完成；未在 S11 Windows Tauri2 壳、Qt6 壳上实机截图（内核无平台类型、门禁已锁定同构，但视图层未跨平台实测）。
- 未做性能 benchmark：虚拟化按规格只渲染视口 ±1h，但**未宣称量化性能提升**（无测量数据）。

---

## 9. 交付物清单

```
src-tauri/src/shell/chrono.rs          契约内核 + 5 库单测
src-tauri/tests/chrono_gate.rs         10 条集成门禁
src/lib/stores/chronoModel.ts          前端同构常量与纯函数
src/lib/components/ChronoRail.svelte   四轨视图
src-tauri/src/shell/mod.rs             模块导出（改）
src/App.svelte                         第五视图 + 默认视图（改）
src/main.ts                            加载屏超时兜底（改）
README.md                              状态与实现说明（改）
docs/chrono-rail-delivery.md           本文档
.workbuddy/memory/2026-12-09.md        工作记录（改）
/tmp/dg-2.png                          真窗口验收截图
```

验证入口：`cd /data/usershare/sunyp/download/FluxHub && cargo test --offline`。

---

## 10. 后续改动：时钟从 1Hz 轮询改为边界驱动（2026-12-10）

**动机（先量后改）**：视口 4 小时宽、1120 视口下 `ppm = 752/240 ≈ 3.13 px/min`，
蓝线**约 19.2 秒才走 1 像素**。原来 `setInterval(…, 1000)` 每 19 次里有 18 次写的是
同一个视觉位置，却每次都让 `now` 失效 → 24 张卡 `phaseOf` 重算 + each 块 diff + 蓝线 `left` 重写。

**没有改成 rAF**：rAF 每帧推 transform 会把 60 次无意义写入变成 125 次，方向反了。
改成「到点才醒」才是这个像素密度的正解。

**改动**：

| 位置 | 变化 |
| --- | --- |
| `shell/chrono.rs` | 新增 `next_wake_ms(now, edges, ppm)` + 常量 `MIN_WAKE_MS = 250`，4 条单测锁定语义（像素步 / 边界取早 / 上下限 / 整分不重醒） |
| `chronoModel.ts` | 同构 `nextWakeMs` + `MIN_WAKE_MS` |
| `ChronoRail.svelte` | `setInterval(1000)` → `setTimeout` 自调度链；`ppm` 变化即重启（resize 后时点自动重排） |
| `tests/chrono_gate.rs` | 新增 `clock_wakes_on_boundaries_not_every_second`：组件必须用 `nextWakeMs`，且**不许出现 `setInterval`** |

**结果**：唤醒 3600 次/时 → 约 **225 次/时（16×）**，每次唤醒一定有线 / 文案 / 角标变化。
帧时间**没有可测改善**（idle p95 14→16、scroll 13→14、theme 18→18，均在 1.5× 基线内）——
收益是主线程少做无用失效，不是帧率。真机 42 秒验证：HUD 06:17→06:18、蓝线走 2px，
位置与 `nowLineX` 一致；截图已更新为 `docs/chrono-rail-screenshot.png`。

**剩余风险**：若将来加视图缩放（`ppm` 变大），像素步会自动变短并收敛到 250ms 下限，
届时应改为「按 px 分桶 + 只写 transform」，本条已记入 `docs/backlog.md`。
