# FluxHub 实时双语字幕：设计审视与优化方案

日期：2026-12-19 ｜ 对应版本：0.6.52 ｜ 状态：**设计稿，未落地（待确认后编码）**

## 1. 范围与依据

本文审视 0.6.52 新增的播放页实时双语字幕，覆盖 `windows-shell/src/bilingual.rs`（840 行）、
`windows-shell/src/translate_online.rs`、`windows-shell/src/player.rs`（`player_cmd` 的 `bilingual` 分支）、
`src/lib/components/PlayerView.svelte`。所有结论均基于逐行读码，代码位置以 `文件:行号` 标注。
真机验证证据见 `docs/verify-bilingual-2026-12-19.md`。

## 2. 现状设计

### 2.1 数据管线

```
字幕源 ──→ 内核解析 ──→ 在线精修 ──→ 注入 mpv ──→ 事件回前端
外挂 srt      subtitle_query  批量 12/首批 4     双语 ASS       player:bilingual
内嵌 ffmpeg   + 本地词典      逐句兜底/降级      sub-reload     PlayerView 三态按钮
```

四阶段：取源 → 内核解析 → 在线翻译 → 注入 mpv；后台 worker 按播放位置优先翻译，
每批原子改写 ASS 并 `sub-reload`，由 libass 原生渲染叠加。

### 2.2 状态机

| 状态 | 含义 | 进入条件 | 退出路径 |
|------|------|----------|----------|
| `off` | 未开启 | 初始 / disable / 停播 / 手动换轨 | `enable` → `working` |
| `working` | 逐批翻译中 | enable 成功 | 全部译完 → `done`；断网/写失败 → `degraded` |
| `done` | 全部已译 | 无未翻译句 | disable / 停播 / 换轨 → `off` |
| `degraded` | 降级保留原文 | 在线翻译失败 | disable / 停播 / 换轨 → `off` |

前后端语义一致：`bilingual.rs` 的 `publish()` 发 `{on, phase, total, translated, source, from, to, message}`，
`PlayerView.svelte` 订阅 `player:bilingual` 直接渲染，不重算状态。

### 2.3 命令契约

| 方向 | 通道 | 名称 | 载荷 |
|------|------|------|------|
| 前端→壳 | `bridge.sendCommand('player_cmd')` | `action:'bilingual', value:boolean` | 开关 |
| 壳→前端 | Tauri event | `player:bilingual` | `{on, phase, total, translated, source, from, to, message}` |

`enable` 失败不把整页打成出错态，只在按钮旁 banner 提示 6 秒（`PlayerView.svelte:504-527`）。

### 2.4 做得对的地方（保留，不动）

- 生命周期：`gen` 代次 + `stop` 原子标志 + `shutdown_for_session`/`stop_for_manual_track`，避免旧 worker 回填新会话。
- 降级不伪造译文：网络不通如实 `degraded` 并保留原文（`bilingual.rs:690-719`）。
- 耗时操作在 PLAYER 锁外：`action=bilingual` 分支先于取锁（`player.rs:1660`）。
- 原子写 ASS：tmp + rename，避免 libass 读到半截文件（`bilingual.rs:247-252`）。
- 文本解码 UTF-8 → ANSI(GBK) → lossy 兜底，照顾中文外挂字幕（`bilingual.rs:131-141`）。
- ASS 注入轨识别走路径而非标题（`sub-reload` 后 mpv 会改标题，`bilingual.rs:95-101`）。

## 3. 缺陷清单

### P0-1 首屏阻塞 + 翻译顺序反了

**位置**：`bilingual.rs:406-411` 同步调 `host_api::dispatch_shared(..., "subtitle_query", ...)`；
壳层 `translate_online.rs:294-354` 拦截该命令，对未命中本地词典的前 `MAX_BATCH_CUES=80` 条
（`:27`）做**同步**在线批量翻译。

**后果**：点「双语字幕」后 `enable()` 阻塞在 HTTP 请求上——本地 llama.cpp 冷启约 70s、
热态数秒；公网 API 更久。而 worker（`:612-737`）随后才按播放位置翻译，等于先译开头 80 句、
再译当前句，与「首批 4 句让正在看的句最快出译文」的设计意图相反。

**方案**：
1. 给 `subtitle_query` 的 args 增加 `online:false`，`translate_online::subtitle_query` 见此标志
   直接返回共享层本地结果，跳过在线段。此标志仅双语 enable 使用，独立演示页行为不变。
2. `enable()` 只做本地解析 → 写原文 ASS → 发 `working` 状态 → 起 worker，全程毫秒级。
3. 在线翻译全部交给 worker：`pick_chunk`（`:258-277`）当前实现从「播放位置所在句」向后取，
   但首批 4 句里当前句未必排第一。改为把「当前正在显示的句」强制置于首批首位，其余按序。
4. 前端无需改动——`enable` 返回后立刻拿到 `working` 状态，进度由后续事件推进。

**验证**：冷启动场景下点按钮到按钮变 `working` 的耗时应 < 1s（当前为数十秒）；
当前句译文早于片头句出现。

### P0-2 enable 竞态

**位置**：`bilingual.rs:342-345` 的 `JOB.is_some()` 检查，与 `:432-447` 的 `JOB = Some(...)` 写入之间
隔着取字幕、`subtitle_query`、写 ASS 等耗时步骤，此窗口内 `JOB` 仍为 `None`。

**后果**：用户连点两次「双语字幕」→ 两个线程并发进入 `enable`，各自跑一遍同步翻译、
各自 `GEN.fetch_add`、各自起 worker；后者的 `JOB` 覆盖前者，但前一个 worker 的 `stop` 标志已无人持有，
成为孤儿线程继续写同一份 ASS 并发 `sub-reload`。

**方案**：
1. 增加 `static STARTING: AtomicBool`，`enable` 入口 `compare_exchange(false, true)`，失败直接返回当前状态。
2. 用 RAII guard 保证任何提前 `return Err` 都复位 `STARTING`（或 `drop` 时复位）。
3. 在 `JOB` 写入完成后复位 `STARTING`，与 `JOB.is_some()` 形成双重门禁。
4. 顺带复核 `toggle` 的 off 分支：disable 时若 `STARTING=true`，应等其结束或直接拒绝，避免开关抖动。

**验证**：脚本连点 10 次开关，日志中 `enable gen=N` 的 N 连续无重复，`[bilingual] disable` 数量匹配，
无孤儿 worker（进程退出时无 `sub-reload` 残留日志）。

### P0-3 译文磁盘缓存

**位置**：目前无缓存。`enable` 每次都重新解析 + 重新在线翻译全部句子。

**后果**：同一视频关了再开、重进播放页、切集回来，都要全量重译；冷启动场景重复付 70s 代价。

**方案**：
1. 缓存目录 `state_dir().join("bilingual").join("cache")`（与 ASS 缓存同级）。
2. 缓存键：`sha256(字幕原文全文 + provider + model + from + to)`，取前 16 位十六进制作文件名。
   配置变更（换模型/换方向）自然失效，无需显式版本号。
3. 缓存内容：JSON 数组，与 `cues` 同序的译文字符串（空串表示该句无译文）。
4. 写入时机：worker 每批译完追加写回（原子 tmp+rename），不等全片译完——中途退出也保留已译部分。
5. 读取时机：`enable` 本地解析出 cues 后查缓存，命中的句直接填 `translated`；
   若全部命中则 worker 立即 `done`，不发任何在线请求。
6. 容量治理：单文件上限 1 MiB（超长字幕跳过缓存），目录总量上限 32 MiB 时按 mtime 淘汰最旧。

**验证**：同一视频首次开启走在线、关闭再开命中缓存（日志出现 `cache hit N/M`、无 `[translate] online hit`）；
换 model 后缓存失效重新翻译；强制写超长字幕验证不落盘。

### P1-4 批量"全有或全无"过于严格

**位置**：`translate_online.rs:178-195` `parse_batch_reply` 要求 `out.len()==expect_len` 且无空串，
否则整批 `None` → `bilingual.rs:690-719` 逐句兜底。

**后果**：模型偶尔漏一条或返回空串，整批 12 句作废、再发 12 次单句请求，放大延迟与费用。

**方案**：改为部分成功解析——按 `[...]` 取出数组后，逐条校验：非空字符串回填对应位置，
空串/非字符串标记为 `None` 保留原文；只要数组长度与 expect 一致就返回 `Vec<Option<String>>`。
worker 侧对 `None` 的句子走单句兜底，仅单句也失败才降级。需新增 `parse_batch_reply_partial`，
保留原函数供演示页使用。

**验证**：构造 mock 返回 `["译1","","译3",...]`，断言译 1/3 回填、空句保留原文、只重试空句。

### P1-5 语言方向误判

**位置**：`bilingual.rs:160-173` `pick_lang` 只判 `zh` 与 `en`，其余语种（ja/ko/fr/de/es）一律走 `en→zh`；
而 `translate_online.rs:38-50` `lang_name` 已支持多语种。

**后果**：日/韩/法/德语字幕被当英语翻，质量差甚至错译。

**方案**：
1. 扩展 `pick_lang`：轨道 tag 命中 `lang_name` 支持的语种时返回该语种；仅 `und`/空时才按
   `cjk_heavy` 猜 zh/en（日文字幕的假名不含在 CJK 统一表意文字区间，需补 `0x3040-0x30FF`/`0x30A0-0x30FF`）。
2. 前端加手动覆盖入口：双语按钮旁的下拉（auto/zh→en/en→zh/ja→zh/…），
   args 传 `from`/`to`，`enable` 优先用手动值。需扩展 `player:bilingual` 状态携带 `fromOverride/toOverride`。

**验证**：日文轨道 `lang=ja` 应得 `ja→zh`；手动选 `zh→en` 覆盖自动判定。

### P1-6 批量请求无上下文

**位置**：`translate_online.rs:123-139` `openai_batch_body` 只发字符串数组，system prompt 无上下文。

**后果**：12 句独立翻译，术语、人称、语气不一致（如同一人名前后译法不同）。

**方案**：在 system prompt 追加「These are consecutive subtitle lines from the same video; keep
terminology, pronouns and tone consistent.」；可选地把上一批最后一句作为 context 注入（需评估 token 成本）。
低成本优先只改 prompt。

**验证**：构造含重复人名的 12 句 mock，断言译文里人名一致。

### P1-7 sub-reload 频率

**位置**：`bilingual.rs:724-733` 每批写完 ASS 都发 `sub-reload`；一部电影 200+ 句 / 12 ≈ 17 次。

**后果**：libass 每次重解析整份 ASS，有开销与潜在画面抖动。

**方案**：把「写 ASS」与「sub-reload」解耦——每批都写盘（保证缓存最新），但 `sub-reload` 节流到
最多每 500ms 一次，且仅当本批译文里有「即将播放的句子」时才触发。纯历史句（已播过）的译文
下次 reload 自然带上。需权衡"尽快看到译文"，建议先加节流开关做 A/B。

**验证**：长字幕场景下 `sub-reload` 次数下降，当前句译文延迟不明显增加。

### P2-8 图形字幕无 OCR

`bilingual.rs:303-328` 用 FFmpeg 抽文本字幕流，PGS/VobSub 抽不出如实报错。覆盖需接外部 OCR
（tesseract / PaddleOCR），成本高、依赖重，暂不纳入，列为已知边界。

### P2-9 批量回复解析边界

`translate_online.rs:181-184` 用 `find('[')`/`rfind(']')` 取数组，译文含方括号时可能截断。
改严格 JSON 解析 + 容错剥离 ```json 围栏；与 P1-4 的 partial 解析一并实现。

## 4. 落地顺序与验证清单

| 批次 | 内容 | 改动文件 | 回归重点 |
|------|------|----------|----------|
| 1 | P0-1 首屏解耦 + P0-2 竞态门禁 | `bilingual.rs`, `translate_online.rs` | 首屏耗时、连点竞态、降级链 |
| 2 | P0-3 译文缓存 | `bilingual.rs`（新增 cache 子模块） | 命中/失效/容量治理 |
| 3 | P1-4/5/6/7 | `translate_online.rs`, `bilingual.rs`, `PlayerView.svelte` | 部分成功、多语种、prompt、reload 节流 |
| 4 | P2-9 | `translate_online.rs` | 方括号/围栏 mock |

每批完成后：
- `windows-shell` GNU 工具链 `cargo test --bin fluxhub --offline` 全过；
- 前端 `npm run check`、`probe:win` 102/0；
- 真机：外挂 + 内嵌两条取源路径、开/关/换轨/停播生命周期、冷启动与缓存命中两条路径；
- 按项目约定升版本（新功能/性能改动 → patch +1）、重建 MSI、用户级安装、写 change-note。

## 5. 风险与取舍

- **P0-1 改变 `subtitle_query` 语义**：加 `online:false` 标志而非删除在线段，保证独立演示页行为不变；
  需在 `translate_online.rs` 的演示页调用点确认未传该标志。
- **缓存正确性**：键含 provider/model/from/to，但不含 endpoint——本地 llama 换模型却沿用同名时
  会误命中。文档说明「换模型请改 model 名」，或把 endpoint 也纳入键（更安全，但本地路径变更会失效）。
- **P1-7 节流与实时性冲突**：先做可开关实现，真机 A/B 后再决定是否默认开启。
- **本稿未改任何代码**，所有方案需确认后按批次落地。
