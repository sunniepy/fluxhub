# FluxHub 0.6.89 变更说明 · Chrono Home P3a/b/c（D7–D11）

- 日期：2026-12-25
- 版本：0.6.88 → **0.6.89**（patch）
- 设计蓝本：`design/windows/chrono-home-p3.md` v0.2（D7–D11 已定案）
- 安装：用户级覆盖安装 `%LOCALAPPDATA%\Programs\FluxHub`（未碰 `fluxhub.db` / WebView2）
- 产物：
  - MSI `FluxHub_0.6.89_x64_en-US.msi` 101.73 MiB，SHA-256 `76B67DB9CDAB0DA70FFFE62BBE0C8DBB280DC7AF5F390C62549A2E05788560DA`
  - 已安装 exe SHA-256 `09E66B0801ED1545CEF6DB633EC6C9BD0369940528C34CC89A9B6F83B9993AEB`
  - 桌宠 `fluxhub-pet.exe` 24.22 MiB（随 MSI 同目录安装）

## 一、P3a · R1 阅读轨真实化 + R4 意图到期轻提醒（D7 / D10）

### R1 阅读进度
- `src-tauri/src/kernel/storage.rs`：新增只读 `Storage::book_progress_recent(limit)` —— 每本书取 `updated_at` 最大章（并列按 `chapter_id` 最大），按 `updated_at DESC, book_id ASC` 截断；不改 history/epg/kv；新增单测覆盖每书取最新章、倒序、limit 截断与只读。
- `src-tauri/src/shell/host_api.rs`：
  - 共享命令 `book_progress_recent { limit? }`（默认 8、钳 1..20）→ `{ table:"book_progress", items:[{bookId,chapterId,offset,updatedAt,title,chapterTitle}] }`；书名/章名只查已知书源元数据，未知返回 `null` 不猜。
  - `book_chapter` 带 `offset` 时经 `with_db` 真正落 `book_progress`（成功 `persisted:true`；落库失败退回内存域回显 `persisted:false`，阅读不中断）；`time` 缺省取宿主 `now_ms()`。
- 前端：新增 `readingStore.ts`（`loadBookProgressRecent`）、`readerTarget.ts`（一次性定位请求）；`homeFeed.ts` 增加 `HomeNav` 与 `readingCards()`：标题「最近阅读 · 书名」、来源标签「阅读进度 · 章名」、时间轴落在 `updatedAt`。
- `ChronoRail.svelte`：`activate()` 拆 `play | navigate`（D7）；阅读卡走 `navigateTo()` 写 `requestReader` → `onNavigate('reader')`，**不发 `play_open`**、不报「已打开播放」；挂载时同时拉 EPG / 阅读进度 / 播放会话。
- `ReaderDemo.svelte`：消费 `takeReaderTarget()` → `openTarget()` 以真实 `bookId` 打开书并按 `chapterId + offset` 定位；`book_chapter` 改用当前书的真实 `book_id`（不再硬编码演示书）。
- `App.svelte`：`goFromRail` 保持把主页快捷入口收敛回 `ViewId`；ReaderDemo 视图挂载即定位。

### R4 意图到期视觉提醒
- 共享命令 `chrono_intent_due { id, time_ms, action?, count?, at? }`：校验 id 非空、`time_ms > 0`；无副作用、不入播报队列、不写库、不自动播/删。
- `ChronoRail.svelte`：单时钟唤醒驱动，只在 `intentPhase` 由非 `due` 跨入 `due` 且未 `handled` 时提醒一次（会话内 `duePhase` 去重，不动 `intents`）：
  - 主窗口 OSD：`showOsdLevel('安排已到期：<action>', '<时刻> · 仅标记，不自动播', 'transient', 'intent:<id>:<time_ms>')`；
  - 调 `chrono_intent_due` 转发桌宠第二落点。
- Windows 壳 `main.rs`：`chrono_intent_due` 成功后 `pet_ipc::notify("intent.due", { text:"安排已到期：…", eventKey:"intent:<id>:<time_ms>" })`；窗口焦点变化 `on_window_event` 与启动时推 `app.visibility { visible }`。
- 桌宠 `PetApp.svelte`：`intent.due` → `happy` 表情 + transient 气泡（非 error / 非 critical）；`app.visibility` 维护 `mainVisible`，主窗口前台可见时抑制 transient 气泡（critical 不禁），新增 `showTransient()` 统一出口。
- 默认播报 `voice.announcements.enabled=false` 零改动；不接 P0 `announcement:visual`。

## 二、P3b · R2 音频轨真实化（D8 方案 A）

- 共享命令 `audio_session_recent { limit? }`（默认 10、钳 1..50）→ `{ ns:"audio_session", items:[…] }`，只读。
- 落盘在宿主 kv 命名空间 `audio_session`（单键 `recent` 存 JSON 数组，经 `ns_consume` 事务读改写，上限 50 条丢最旧），不新建表、不改 schema：
  - `host_api::audio_session_begin`（新会话入列，未结束旧会话按新开始时刻补 `endedAt`；同 id 不重复）；
  - `host_api::audio_session_end`（只收匹配 id 且未结束者，幂等）；
  - `host_api::audio_session_close_stale`（启动把上次进程遗留的「未结束」按 `startedAt` 收口）。
- Windows 壳新增 `audio_session.rs`（`kind_of` / `begin` / `end`，含单测）并在 `player.rs` 接线：
  - 内嵌起播在发布成功后 `begin`，`Player.session` / `External.session` 各自持有会话 id（旧实例迟到 eof 不会写错新会话）；
  - `player:eof` / `player:error` / mpv 非预期退出 / `player_cmd stop` / 外置结束 / 新起播顶掉旧进程 / `close_player_resources` 各边沿 `end`；
  - `main.rs` setup 调 `audio_session_close_stale()`。
- 前端新增 `audioSessionStore.ts`；`homeFeed.ts` 增加 `audioCards()`（`收听 · 标题`、`播放记录 · 直播/音频/点播`，未结束标「· 进行中」并按 `now` 画到视口边缘；有 URL 才可起播）；`ChronoRail` 监听 `player:opened/eof/closed/error` 刷新列表。

## 三、P3c · R5 语音检索时间轴（D11）

- `src-tauri/src/plugins/s7_ai_chain.rs::normalize_voice`：在复合词表之前新增本地规则——含检索触发词（检索/查找/搜索/搜一下/找一下/时间轴里找…）且去掉触发词与虚词后仍有关键词时返回 `x.fluxhub.chrono.search`；只说「搜索」「语音搜索」无关键词仍保持原 `VoiceTrigger` 语义（新单测覆盖）。
- `src/lib/stores/remote.ts`：新增 `chronoSearchKeyword()` 关键词抽取（与 Rust 同口径）；`apply()` 新增 `case 'x.fluxhub.chrono.search'`，写请求 store 并返回已处理；`finishVoice` / `consumeVoiceIntent` 把识别原文传给 `apply`。不新增宿主命令、不新增事件 topic、不自动起播、不改意图。
- 新增 `chronoSearch.ts` 请求 store；`ChronoRail.svelte` 消费请求 → 写主页 `query` + 清 `pinnedCardId` → 用同一 `cardList` 计命中数 → OSD「时间轴命中 N 条：关键词」/「没有匹配」；不抢 DOM 焦点（不调 `focusSearch`）。
- `App.svelte`：按 `seq` 只处理新请求，切回时间轴视图一次（用户随后手动离开不被拉回）。

## 四、约束（D9）与门禁

- 不新增 `home_feed` 聚合命令 / 不新增数据事件 topic；`RailCard` 几何/常量、`IntentRow`、localStorage key 零改动。
- 单时钟：`ChronoRail.svelte` 仍只有 1 处 `id = setTimeout(`、0 处 `setInterval`。
- 门禁结果：
  - `npm run check`（tsc + vite build）通过；`npm run build:pet` 通过
  - `npm run probe:win` **187 passed / 0 failed**（新增 4 条 P3 断言 + 同步 3 条旧断言）
  - `npm run probe:playlist` **ALL PASS**
  - 内核 GNU `--no-default-features` 单线程：`chrono_gate` 11/11、`host_contract_gate` 23/23、`s7_gate` 15/15、`s8_gate` 12/12、`selftest_gate` 4/4；新增单测（`p3_book_progress_recent_*`、`p3_chrono_intent_due_*`、`p3_audio_session_*`、`recent_returns_latest_*`、`voice_chrono_search_rule_*`）全过
  - `windows-shell` GNU 单线程 **334 passed / 11 ignored**
  - 附：`host_contract_gate::boot_settings_are_injected_by_the_shell_and_read_by_the_store` 原断言匹配单行 `fh_show_staged(view, window`，而 `webview.rs` 调用早已是多行排版；本次改为定位最后一次 `fh_show_staged(` 调用点并校验晚于声明（口径不变，仅修过期字符串）。
- 装机与启动核对：Explorer 启动 `fluxhub.exe` PID 11660、`fluxhub-pet.exe` PID 14408；`boot.log` 显示 `[pet] spawned pid=14408`。

## 五、真机交互验收（2026-12-25 11:00–11:07，安装版 0.6.89）

**29 / 29 PASS**（Explorer 启动链 + CDP；脚本 `E://AI//.workbuddy//tmp//speaker-verify//p3_verify.py`，证据 `docs/ui-audit-0.6.41/verify-0.6.89/`，报告 `docs/p3-verify-2026-12-25.md`）：

- **重点：阅读卡跳转（B 组）**——阅读轨真实卡（`最近阅读 · 书名` / `阅读进度 · 章名`）→ 点击详情条 → 真实 Enter → 阅读器按 `bookId + chapterId + offset` 定位（《山居笔记》第二章 · 炉边 · 偏移 20 / 56 字 · epub-rich；《星海拾遗》第二话 · 灯塔 · 偏移 0 · plain 漫画）；全程无 `play_open`（boot 段无 `sessionSwitch` / `内置视频面已建立`）、`audio_session_recent` 空；定位回显落库（`updated_at` 刷新、`offset` 保持、每书 1 条）；`takeReaderTarget` 一次性（导航直接进阅读器仍开默认真书第一章）。
- **A 阅读进度**：`book_chapter` 带 offset → `persisted:true`、`book_progress` 2 行、`book_progress_recent` 排序与书名/章名正确；冷启阅读轨副标题 `最近阅读`、无「演示」角标。
- **C 意图到期**：真实时钟跨过 `time_ms` → OSD `安排已到期：…` / `HH:MM · 仅标记，不自动播`（transient）、行「已到期」`handled=false`、不自动播；`pet.log` `event name=intent.due`；主窗口前台时桌宠只 `happy` 表情无气泡（`app.visibility` 抑制），最小化后弹 transient 气泡；恢复队列后挂载不回放旧到期。
- **D 音频会话**：起播 6s wav → `endedAt:null`（进行中）；eof 补齐 `endedAt`（`startedAt+5854ms`）；`player_cmd stop` 1.3s 收口；主页音频轨 `播放记录`、`收听 · P3 音频测试`、`播放记录 · 音频`；schema 仍 11 表、kv 仅 `audio_session/recent`。
- **E 语音检索**：R5 全链需真实语音会话（语音键暂停项）未端到端模拟；以主页 query 过滤同一 `cardList` 路径实测（`显示 1 / 382 张` → `显示 0 / 382 张` → 清空恢复）＋ 规则单测 / 契约探针覆盖。
- **F 回归**：`←/→` 键位、boot ERROR 0、1280 宽无横向溢出；收尾已清 `book_progress` 4 行与 kv `audio_session`、删临时 wav、清诊断 env、正常重启（PID 14492 / pet 19924），留证 `p3-after-restart-home.png`。

**观察项（未改设计定案，报告 §4）**：阅读/音频卡按 D7 15 分钟保守窗口在默认视口仅 31.75 px 宽、`bodyW≤16` 不渲染文字（仅 `title` / 详情条可读）；近邻时间卡片重叠；`▶ 继续观看` 徽章按时间相位通用；R5 全链待语音会话。

## 六、剩余说明

- 意图到期只在主程序运行且主页组件挂载期间提醒（主程序未启动期间不提醒）。
- `book_progress` 本机记录少时阅读轨仍逐轨回落演示数据（D1），属既定兜底。
- 既有偶发红（`ai_summary` 并发等）与 P1 语音键事项不变。
