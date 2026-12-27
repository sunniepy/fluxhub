# FluxHub 0.6.52 变更说明：播放页实时双语字幕（注入 mpv · 在线逐批翻译）

日期：2026-12-19 ｜ 版本：0.6.52（相对 0.6.51 升 patch）

## 背景

此前「双语字幕」是独立演示页（`SubtitleDemo.svelte`）：导入 SRT → 离线词典/在线翻译 → 在页面里画双语，属于静态演示，无法跟随真实播放、全屏、缩放、截屏。本版把双语字幕做成**播放页真实能力**：从当前视频取字幕轨 → 预翻译 → 生成「原文 + 译文」双语 ASS → 注入 mpv，由 libass 原生渲染叠加在画面上，天然跟随全屏/缩放/截屏。

设计遵循三条硬约束：① 译文只来自真实翻译链路（本地词典先出稿，`com.acme.translate` 在线配置逐批精修），网络不通时如实降级保留原文，绝不伪造；② 耗时操作（取字幕/解析/翻译/抽内嵌轨）全在 PLAYER 锁外，不阻塞关闭/切集；③ 生命周期无残留——停播/切集/手动换轨/关页都停 worker 并移除注入轨。

## 改动

### 1. 新增壳模块 `windows-shell/src/bilingual.rs`（实时双语字幕核心，840 行）

- 状态事件 `player:bilingual`，`status()` 统一返回 `{on, phase, total, translated, source, from, to, message}`；`phase` 五态 `off/working/done/degraded`（+ 前端自定义错误态）。
- 取源两条路：**外挂字幕轨**（同名自动加载或 `sub-add`，`external-filename` 直接读磁盘文本，UTF-8 优先、非 UTF-8 按系统 ANSI 代码页兜底）；**内嵌文本字幕轨**（本机 FFmpeg `-map 0:s:N -f srt` 抽取，图形字幕 PGS/VobSub 抽不出如实报错，不伪造）。内嵌仅支持本地视频，网络流/直播提示改用外挂字幕。
- 语言判定 `pick_lang`：优先轨道 tag（zh/en），再按文本内容（CJK 密集判中文），决定 `from→to` 方向。
- 时间轴来自内核 `subtitle_query`（`parse_auto` + 本地词典），先出「原文 + 本地词典命中译文」初始稿。
- 在线精修 worker：首批 4 句（`CHUNK_FIRST`，让正在看的句最快拿到译文）、其后每批 12 句（`CHUNK`），按播放位置 `pick_chunk` 优先译当前与即将出现的句（已译的跳过、译完回头补）；批量走 `translate_batch_remote`，条数不符/格式不符 → 逐句 `translate_remote` 兜底，网络确实不通才 `phase=degraded` 保留原文并回传原因。每译完一批原子改写 ASS 并 `sub-reload`（mpv 识别注入轨一律走路径，不靠标题——`sub-reload` 后 mpv 会把标题换成文件名）。
- `ass_escape` 中和 ASS 覆盖标签（`{\b1}`）与换行，防止字幕文本注入渲染指令；译文等于原文不重复叠行。
- 生命周期：记录开启前选中的字幕轨 id `prev_sid`，关闭时 `sub-remove` 注入轨 + 按 `restore` 恢复原选择 + 删临时 ASS；`shutdown_for_session`（停播/切集）只停 worker 不碰正在退出的 IPC；`stop_for_manual_track`（手动换轨）点的就是双语轨本身则保持，否则退出双语模式；`gen` 代次 + `stop` 原子标志防止旧 worker 回填新会话。
- 7 个单测：ASS 时间格式、转义中和、双语行/原文行渲染、按位置取批、语言判定、BOM 解码、宿主 `cues` 形状解析。

### 2. 壳接线 `player.rs` / `engine.rs` / `main.rs`

- `main.rs` 注册 `mod bilingual;`。
- `player.rs`：`player_cmd` 新增 `action == "bilingual"` 分支——在取 PLAYER 锁之前转 `bilingual::toggle`（耗时操作锁外）；新增 `bilingual_ctx()` 供未持锁路径取内嵌会话的 `ipc/snapshot/url`；手动换字幕轨（`track` + `kind=sub`）先调 `stop_for_manual_track` 再设 sid；停播/切集（读线程 mpv 非预期退出、close）调 `shutdown_for_session`/`disable`。

### 3. 前端 `src/lib/components/PlayerView.svelte`

- 桌面控制条 + 手机去重各一枚「双语字幕」按钮：`aria-pressed`、三态标题（未开/已译 x/y/降级原因）、错误态 `.err`；点击 `bridge.sendCommand('player_cmd', {action:'bilingual', value:!on})`。
- 订阅 `player:bilingual` 事件驱动 `bilingual` 状态（页面不猜进度），`bilingualLabel` 映射 `off→双语字幕`、`working→双语 x/y`、`done→双语 已译`、`degraded→双语 降级`；`bilingualTitle` 带来源/语言方向/译文进度/消息。
- banner 增双语提示：`bilingualErr`（操作失败）、`phase=degraded`（保留原文）走既有 banner 单槽。
- 播放关闭/切集/订阅结束重置 `bilingual={on:false}`；错误提示 4s 自动清。

### 4. 市场分类标签 `src/lib/stores/marketModel.ts`

- 侧栏分类 `translate_provider` 标签由「翻译」明确为「双语翻译」，与双语字幕能力口径一致（门禁分类 key 不变）。

## 验证

- 前端 `npm run check` 通过；`probe:win` **102 passed / 0 failed**；`probe:playlist`、`probe:sync` ALL PASS。
- `windows-shell` GNU 工具链 `cargo test --bin fluxhub --offline`：**77 passed / 0 failed / 2 ignored**（0.6.51 为 69；新增双语 7 单测 + 既有 1 条 live 翻译 `#[ignore]`）。本轮复跑结果为 `test result: ok. 77 passed; 0 failed; 2 ignored`。
- 内核 `--no-default-features` 各 gate 全过（沿用 0.6.51 基线：`market_gate`/`host_contract_gate`/`s1_core_gate`/`theme_gate` 等）。
- 发布：`release.ps1 -Bump patch -SkipInstall` 产出 `FluxHub_0.6.52_x64_en-US.msi`（94.79 MiB，SHA-256 `3A3834C0852B3863BCBB26D829EF16F513E1A58DEC9CD094B7F5F693C8C4D5EC`）；`user-install.ps1` 用户级覆盖 0.6.51 → 0.6.52 全项 PASS（exe SHA-256 `CD0E618CACCD846DEC8B7149B8E5233EC5C3A886923AC6184F68C388D64D7E50`）。
- 真机双语字幕端到端验证（本地 llama.cpp 在线翻译 + 自建测试视频/字幕，截图归档 `docs/ui-audit-0.6.41/verify-0.6.52/`，详见 `docs/verify-bilingual-2026-12-19.md`）：
  - 外挂字幕：`movie.srt`（8 句英文）→ 开启后画面出现「原文 + 中文译文」双语行，按钮 `双语 2/6`→`双语 已译`，关闭后恢复原字幕轨；
  - 内嵌字幕：`movie.mkv`（内嵌同文字幕轨）→ FFmpeg 抽取成功，双语注入与译文进度正常；
  - 生命周期：关闭按钮、手动换轨、停播/结束均停 worker、移除注入轨、无 ASS 残留。

## 待完善 / 已知边界

- 内嵌字幕仅本地视频；网络流/直播需用外挂字幕文件（设计如此，非缺陷）。
- 图形字幕（PGS/VobSub）无法抽文本，如实报错；未做 OCR 兜底。
- 在线翻译未就绪（未启用 `com.acme.translate` 或未配接口）时开启双语会返回明确错误提示，不静默降级。
- 本轮真机用本地 llama.cpp（Qwen3-4B）验证，未跑公网翻译 API；降级态（网络不通）由代码路径与单测覆盖，未构造真机断网场景。
- 归档中 `g1/g2` 两张截图被 WorkBuddy 抢前台截成对话界面，属无效证据，不影响验证结论（b/c/d/e/f 组已闭环）。
