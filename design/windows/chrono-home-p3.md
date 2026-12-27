# FluxHub · 时间轴主页 P3 设计评审稿（真实化收尾与提醒闭环）

> **状态：v0.2 评审通过 · D1–D11 全部定案 · 仅设计，未改任何源码、未升版、未打包、未安装。**
> 日期：2026-12-25　｜　上游：`design/windows/chrono-home.md` v0.2 §5.2 / §5.5 / §10 / §11（D1–D6 已定）、`docs/change-note-2026-12-25-chrono-home-p2.md`
> 前置：**P2 已实施但尚未升版真机验收**（装机 0.6.86，P2 验收须先升 0.6.87 按 `docs/p2-verify-shotlist-2026-12-25.md` 取证）；D7–D11 已由用户于 2026-12-25 09:05 按推荐项直接拍板，P3a/b/c 契约据此冻结，实施以 P2 验收通过为起点。

---

## 0. 本轮扫描结论（2026-12-25 08:59）

| 项 | 实测 |
| --- | --- |
| 工作区 | `E:/AI` 与 `FluxHub`；源码 / 文档最后改动 08:09（P2 收尾），08:55 新增画布 `扫描目录，继续设计.miora`（23 张界面截图引用，覆盖 0.6.72–P2） |
| 装机 | `release-report.json` / `user-install-report.json` 均 0.6.86（07:55 安装，8 checks PASS，MSI `6D0CDAAA…`、exe `D0C44327…`）；P2 的 `homeFeed.ts` / `ChronoRail.svelte` / `probe:win` 176/0 已在源码，**未进 0.6.86** |
| 进程与日志 | FluxHub PID 50908 运行中，`boot.log` 有 `setup ready`，无 ERROR/panic；无 mpv / ffmpeg 残留 |
| 只读数据库核查 | `%LOCALAPPDATA%\FluxHub\fluxhub.db`：`epg` 5591 行、`book_progress` 0 行、`history` 0 行、`kv` 2 行；表 `offline_media` / `translation_cache` 存在 |
| 设计基线 | `chrono-home.md` v0.2 §10 把 P3 列为「须单独评审命令与事件契约」；P2 变更说明与 P2 截图清单均把 P3 列为下一步 |

**结论**：无未归档的构建产物或异常；当前唯一可继续的设计工作是 **P3 契约评审**。

---

## 1. 画布视觉复核（23 张截图的口径核对）

画布串起 0.6.72–P2 的关键界面状态：`072–075` 抽屉遮挡 / 自动暂停、`077` 音量 OSD、`078` 语音播报设置与试听卡片、`before/after-1440 / after-themeC / after-intents` 时间轴改版、`p1a` 主页壳层、`p1b` 空态 / 详情条 / 筛选、`p2-preview` 真实数据降级标记。

- **一致性成立**：页头「部分内容为演示数据」、轨标签「演示」、详情条「演示数据」三处降级标记（D1）在 P2 预览中同屏一致；P1b 空态保留 `.rail` 不卸载；抽屉自动暂停后的页头 pill 与 Esc 逐层关闭口径一致；主题 A/C 与 1440 / 1120 / 760 断点未见色彩令牌或 `clamp()` 回归。
- **两条非阻断观察**（已属既有高度账，不改规格）：① 900 物理高下状态条 / 图例需滚动才可见（§4.2 高度预算，P1b 已实测）；② `078-voice-card.png` 处于设置页滚动中段，语音播报卡片与阅读卡片相邻，无视觉冲突。

**本轮不改视觉规格、不新增 `clamp()`、不动 theme.css 锁定项**，聚焦 P3 数据与事件契约。

---

## 2. P3 范围、依赖与总原则

按 §10 拆五项评审对象，彼此独立、可分期：

| 编号 | 对象 | 现阶段结论 |
| --- | --- | --- |
| R1 | 阅读轨真实数据源 | 底座已在，缺「跨书最近阅读」只读查询 → 3.1 |
| R2 | 音频轨真实数据源 | 只有瞬时运行态、无时间轴会话 → 3.2 |
| R3 | 宿主 `home_feed` 聚合命令 | **建议不新增**，改用各域最小只读命令 → 3.3 |
| R4 | 意图到期 OSD / 桌宠提醒 | **不能直用 P0 `announcement:visual`**，需独立轻量通道 → 3.4 |
| R5 | 语音直接检索时间轴 | 本地规则白名单动作，云关不受影响 → 3.5 |

**继承的硬约束（§3 / D1–D6）**：几何契约冻结与 `chrono_gate` 全过；`cardList` 为唯一候选集合；`activate()` 三态不伪造成功；全组件单时钟（只一个 `setTimeout`，禁 `setInterval`）；不改 `RailCard` / `IntentRow` 结构、不改 localStorage key、不新增第二个时钟；默认 `voice.announcements.enabled=false` 不变；CSS 禁 `clamp()`。

---

## 3. 逐项契约设计

### 3.1 R1 · 阅读轨真实数据源

**真实底座盘点（本轮新发现，修正 D6 的「无现成接口」口径）**：
- `src-tauri/src/kernel/storage.rs:54` 已有 `book_progress(book_id, chapter_id, offset, updated_at)` 独立域表，暴露 `book_progress_load / latest / all / count`，与 `history` / `epg` 隔离（单测 `s8_book_progress_tests` 锁定）；
- `src-tauri/src/shell/host_api.rs:116-117,2950-3050` 已有共享命令 `book_open` / `book_chapter`，`ReaderDemo.svelte` 正经使用它们并回显 `progress`；
- 缺口：**没有跨书枚举任意 `book_id` 最近进度的命令**（`book_progress_latest` 需要已知 `bookId`），也没有 `book_id → 书名` 的通用查询；本机 `book_progress` 现为 0 行。

**建议契约（最小只读命令）**：
```
book_progress_recent { limit?: number }        // 默认 8，钳制 1..20，只读、不写库
→ { ok:true, result:{ table:"book_progress",
      items:[{ bookId, chapterId, offset, updatedAt, title?, chapterTitle? }] } }
```
- `title` 优先取 `book_open` 已知书卡（内置 `local-shanju` / `comic-xinghai`），未知时回填 `bookId`，**不猜书名**；
- 前端 `homeFeed.ts` 新增 `readingCards(items)`：`RailCard` 标题 `最近阅读 · <title or bookId>`、`start_ts = updatedAt`、`end_ts = updatedAt + FOCUS_STEP_MS`（15min 保守窗口，与 vod 同口径）、`progress = 0`、不画伪造进度条；来源标签 `阅读进度 · <chapterTitle or chapterId>`；
- 动作：`activate()` 对阅读卡走**视图跳转**（打开阅读器并定位该书该章），**不得发 `play_open`、不得报「已打开播放」**；需在 `ChronoRail.svelte` 内部把 `activate()` 拆为 `kind: 'play' | 'navigate'`，三态表对 `navigate` 定义为「导航完成即成功、失败明确回报」，仍不新增宿主命令；
- 空结果（0 行）继续回落逐轨演示 + 「演示」角标（D1 不变）。

### 3.2 R2 · 音频轨真实数据源

**盘点**：
- `tts_queue_status` 只有瞬时运行态（`phase / queueLen / speaking / accepted / spoken / …`），无 `start_ms / end_ms`；
- `history(item_id, kind, progress, visited_at)` 无标题与时长，不能单独成卡；
- `offline_media(title, local_path, created_at, meta)` 有标题与落盘时间，但无播放会话起止；
- `player` 播放态不落盘，`lastPlayed` 是会话级 localStorage 且只存最近一条。

**两个候选方案（D8 已定 A；实施前维持 D6 演示兜底）**：

| 方案 | 数据源 | 契约 | 优点 / 代价 |
| --- | --- | --- | --- |
| **A（定案）· 播放会话落盘** | 宿主 `kv` 新命名空间 `audio_session`（复用 `ns_*` 事务与 `ai_usage` 同构） | 在 `play_open` / `player:eof` / `player:error` / `player_cmd stop` 边沿写 `{title, url?, startedAt, endedAt?, kind}`，新增只读 `audio_session_recent { limit? }` | 有真实起止时间轴，能正确画「已播 / 正在播」，与 vod 轨语义一致；需宿主写路径与代次对齐 |
| **B · 声音翻译 / 朗读事件流** | 只把 `tts_queue` / `announce` 的发声区间作为音频轨事件 | 不落盘，前端订阅既有 `tts.state` / `announcement:visual` 推 15min 保守窗口卡 | 零宿主改动；但只是「当前在念什么」，不是可安排的时间轴，长期仍演示 |

**两方案共同约束**：卡片的 `sources` 只在有可起播 URL 时生成；只读命令必须进 `SHARED_COMMANDS` 与 `dispatch_shared` 并补 `probe:win` 断言；不写 `localStorage` 新 key。

### 3.3 R3 · 宿主 `home_feed` 聚合命令（条件性，建议不做）

**为什么建议不做**：P2 的 `homeFeed.ts` 已是纯 `derived`（不发命令、不订阅事件、不设定时器），刷新沿用 store 加载与 `nextWakeMs` 单时钟；新增聚合命令反而带来三壳同步（`SHARED_COMMANDS` + `dispatch_shared` + 三个宿主）、快照与唤醒 edges 时序对齐、以及「聚合结果何时失效」的新一致性负担，收益不明确。

**定案口径（D9）**：P3 仍采用「前端只读适配层 + 各域最小只读查询命令（R1 的 `book_progress_recent`、R2 的 `audio_session_recent`）」，**不新增 `home_feed` 总命令、不新增数据事件 topic**。

**未来若重启评估 `home_feed`，须先冻结的契约（本轮不排期）**：
```
home_feed { windowMs?: number, tracks?: Track[] }   // 只读、不写库、不启动播放、不设定时器
→ { generatedAt, windowMs, byTrack, sources, demoFallback, wakeExcludes, degraded }
```
- 与前端 `homeFeed.ts` 的 `HomeFeed` 字段逐项同构，`RailCard` 不增字段；
- 必须同步更新 `SHARED_COMMANDS` / `dispatch_shared` / `probe:win` 命令与字段断言；
- 调用仍由组件单时钟边缘触发，不得引入轮询。

### 3.4 R4 · 意图到期 OSD / 桌宠提醒（D4 闭环）

**现状冲突（本轮核心发现）**：
- `announce.rs::policy_gate` 仅 `Priority::P0` 返回 `visual_required=true`；`visual_event_payload` 只在该标志下派发 `announcement:visual`；
- 前端 `consumeAnnouncementVisual` 把 `quietHours !== false` 一律渲染为 `critical` 级 +「免打扰时段 · 仅视觉提示」；桌宠 `design/windows/desktop-pet.md` 的 `announce.visual` 映射为 critical 气泡 ≥4s + `error` 表情；
- 意图到期是**用户自设安排**，不是「严重故障」。直接塞进 P0 会误报严重故障、污染 0.6.83 已验收的 P0 视觉链路；改 `policy_gate` 又会影响默认 `enabled=false` 的播报门禁。

**定案设计（D10 · 独立轻量视觉通道）**：
- **主窗口**：P2 已有单 `setTimeout` 唤醒边缘，在 `intentPhase` 从 `todo/soon` 跨到 `due` 时，对会话内未 `handled` 的行发一次 `chrono:intent_due` 事件（或组件内直接调 `remote.ts::showOsdLevel`），载荷：
  ```
  { id, time_ms, action, count, at }
  ```
  渲染 `showOsdLevel('安排已到期：<action>', '<时刻> · 仅标记，不自动播', 'transient', 'intent:' + id + ':' + time_ms)`；同一 `id + time_ms` 会话内只提醒一次（复用 `handled` 标记，不写回 `intents`）；**不新增定时器、不自动播、不自动删**（D4）。
- **桌宠**：`desktop-pet.md` §3 白名单增 `intent.due { text, eventKey }` → transient 气泡 + `happy` 表情（**非 error / 非 critical**）；遵循 `app.visibility` 抑制规则（主窗口可见时不弹泡），免打扰时段仍只视觉不发声；桌宠不在线时主窗口 OSD 照旧工作。
- **边界**：仅覆盖「应用打开且主页组件挂载」期间的到期；主程序未启动时的到期提醒需宿主持久意图读取与独立唤醒，列为 P3b 可选项，本轮不做。
- **与默认播报的关系**：零改动 `voice.announcements.enabled=false`；不发 `announcement_enqueue`，不占播报去重/限流槽。

### 3.5 R5 · 语音直接检索时间轴

**现状**：`remote.ts::apply()` 是白名单动作表，未知动作明确回报「尚未落地」并执行失败；`ai_voice` 语义兜底受 `ai_guard` 云端总开关（默认 false）与日账 100 次/日约束；主页已有 `query` 与 `/` 聚焦。

**定案设计（D11 · 本地规则）**：
- 新增前端白名单动作 `x.fluxhub.chrono.search`，由语音文本抽取关键词（去停用词，保留标题 / 频道 / 来源词），经既有 bridge/事件通道设置主页 `query` 并聚焦搜索框；匹配口径完全复用 §5.3（标题 / 频道 / 来源、去空格小写）；
- **不新增宿主命令、不新增事件 topic、不自动起播、不删改意图**；命中 N 条出 OSD「时间轴命中 N 条：<关键词>」，0 条明确「没有匹配」；
- 云端 AI 关闭时**不降级到 AI**，`ai_voice` 白名单如不识别该 action 则按本地规则直接落地，避免无谓 `ai_guard` 拒绝对话；云开时亦优先本地规则，零出网、零记账；
- 与 `ownsKey()` / `/` 键位不冲突：来自语音的事件不改 DOM 焦点归属，只在主页视图内写 `query`。

---

## 4. 评审决策（D7–D11，2026-12-25 09:05 用户按推荐项全部拍板）

| 决策 | 议题 | 定案 | 落地口径 / 否决理由 |
| --- | --- | --- | --- |
| **D7** | 阅读轨卡片 `activate()` 的成功判定 | **拆 `play / navigate` 两类，导航完成即成功，不发 `play_open`** | 三态表对 `navigate` 定义为「导航完成即成功、失败明确回报」；若坚持统一 `player:opened`，阅读卡将永远失败，不可取 |
| **D8** | 音频轨数据源方案 | **A · 播放会话落盘**（`kv` 新命名空间 `audio_session` + `audio_session_recent`） | 有真实起止时间轴、与 vod 轨同口径；否决 B「声音翻译事件流」（零宿主改动但无真实时间轴、长期仍演示） |
| **D9** | 是否新增宿主 `home_feed` 聚合命令 | **不新增**，沿用前端适配层 + 各域最小只读命令 | 三壳同步与聚合一致性成本高于收益；3.3 的 `home_feed` 签名仅作未来备选，不排期 |
| **D10** | 意图到期提醒通道 | **独立轻量 `chrono:intent_due` + 桌宠 `intent.due`（transient / happy）** | 复用 `announcement:visual`（P0）会误报严重故障并污染 0.6.83 P0 视觉链路；改 `policy_gate` 影响默认播报基线 |
| **D11** | 语音检索时间轴实现 | **纯本地规则白名单动作 `x.fluxhub.chrono.search`**，云关亦可用、零出网 | 接 `ai_voice` 语义兜底则受云开关与日账约束，默认不可用；不自动起播 |

---

## 5. 分期与门禁

| 期 | 范围 | 前置 |
| --- | --- | --- |
| **P2 验收（先做）** | 升版 0.6.87、用户级覆盖安装、按 `docs/p2-verify-shotlist-2026-12-25.md` 取 20 张 + 2 证据 | 本稿评审结论不改变 P2 代码 |
| **P3a** | R1 阅读轨 + R4 意图到期视觉（含 `book_progress_recent`、三态 `navigate` 拆分、桌宠白名单） | P2 验收通过；D7 / D10 已定 |
| **P3b** | R2 音频轨（宿主会话落盘与 `audio_session_recent`） | P3a；D8 已定（选 A） |
| **P3c** | R5 语音检索时间轴（本地规则） | P3a；D11 已定 |

**每期门禁**：`npm run check` 通过；`probe:win` 不回退并新增对应静态断言；`chrono_gate --no-default-features` GNU 单线程全过；`probe:playlist` ALL PASS；`RailCard` / `IntentRow` / localStorage key / 几何常量零改动；`id = setTimeout(` 仍为 1 处、`setInterval` 0 处；新增宿主命令必须同步 `SHARED_COMMANDS` + `dispatch_shared` + 三壳与探针；不改 `voice.announcements.enabled=false` 默认行为。

---

## 6. 风险与回退

1. **P2 与 P3 耦合**：`activate()` 拆 `play/navigate` 会触及 P2 刚落的三态逻辑，必须在 P2 真机验收通过后再动，避免验收口径漂移。
2. **`book_progress` 空表**：本机 0 行，P3a 真机若无阅读记录仍只能验演示兜底；需先经阅读器打开一本书产生进度再验真实卡。
3. **意图到期只在主页挂载期触发**：主程序未启动期间到期不提醒，须在 UI 文案与验收中如实说明，不宣称「全时提醒」。
4. **桌宠壳现状**：`pet-shell/` 尚未接入任何通知白名单实现，P3a 的桌宠气泡需先确认桌宠壳是否同期恢复编译与联调；否则先落主窗口 OSD，桌宠项单列。

---

## 7. 变更记录

| 日期 | 版本 | 内容 |
| --- | --- | --- |
| 2026-12-25 | v0.1 | 首版 P3 评审稿：扫描结论、画布视觉复核、R1–R5 契约设计、D7–D11 待决项、分期与门禁。仅设计，未改源码、未升版、未安装。 |
| 2026-12-25 | v0.2 | 用户按推荐项直接拍板 D7–D11：D7 `play/navigate` 拆分、D8 音频会话落盘、D9 不新增 `home_feed`、D10 独立 `chrono:intent_due` + `intent.due`、D11 本地白名单语音检索；§4 改为「评审决策」，§5 前置同步。仍仅设计，未改源码。 |
| 2026-12-25 | v0.3 | P3a/b/c 全部落地并发版 **0.6.89**（用户级安装、Explorer 启动核对通过）：R1 阅读进度落库 + `book_progress_recent` + `play/navigate` 拆分；R4 独立 `chrono_intent_due` + 桌宠 `intent.due` / `app.visibility`；R2 kv `audio_session` 全会话边沿落盘 + `audio_session_recent`；R5 本地规则 `x.fluxhub.chrono.search`。`probe:win` 187/0、`chrono_gate` 11/11、windows-shell 334/11；真机交互验收待做。说明 `docs/change-note-2026-12-25-0.6.89.md`。 |
| 2026-12-25 | v0.3 | 真机交互验收（安装版 0.6.89，Explorer + CDP）**29 / 29 PASS**：重点阅读卡跳转 9 条全过（两本书按目标定位 / 无 `play_open` / 回显落库 / 一次性）；R4 OSD + 桌宠 `intent.due`（前台抑制、失焦气泡）、R2 会话落盘、R5 可达部分同轮取证。报告 `docs/p3-verify-2026-12-25.md`，证据 `docs/ui-audit-0.6.41/verify-0.6.89/`。 |
| 2026-12-25 | v0.4 | R5 语音检索全链补验（安装版 0.6.90）：Tauri 事件注入（`remote:key` Voice hold/tap + Escape 取消、`voice.intent`）+ `FLUXHUB_FFMPEG` 虚拟麦克风代理只替换拾音，真实 FFmpeg 采集 → TapVad → FunASR SenseVoice → `normalize_voice` → OSD → query/过滤全部生产路径，**20 / 20 PASS**（含零命中、tap+VAD、取消重试、空关键词防御）；无起播、不改 DOM 焦点。报告 `docs/r5-voice-inject-verify-2026-12-25.md`，证据 `verify-0.6.90/r5-*`。 |
