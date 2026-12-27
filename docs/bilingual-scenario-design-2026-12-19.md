# 英语字幕实时译中：直播电视与电影的场景化设计与优化

日期：2026-12-19（2026-12-20 续）｜ 对应版本：0.6.61（已发版）｜ 状态：**设计稿 + 按批次落地中（ASR 侧、批 1.5、批 2 于 0.6.53/0.6.55/0.6.56 发版；批 2.5、OSD-1～8、批 1、C4 `asr_stream`、批 5 `tts_queue`、批 3-pre、候选 A `ai_epg`、候选 E `ai_summary` 与 `ai_derived` 底座已于 0.6.57 合并发版；0.6.58 落地 D4 译文缓存落盘 + 在线模型配置入口/热刷新，见 `docs/change-note-2026-12-20-0.6.58.md`；0.6.59 落地候选 C 语音意图语义兜底，见 `docs/change-note-2026-12-20-0.6.59.md`；0.6.60 收口 F10 残余（deadline watchdog 跨线程 `WinHttpCloseHandle` 取消在途请求 + `cache_store` 代次竞态修复），见 `docs/change-note-2026-12-20-0.6.60.md`；0.6.61 落地候选 D 多 ASR 候选并发仲裁（并发 `race` + 内核 `arbitrate` 唯一胜者 + 确定性 confidence + 快通 + 换台全丢弃），见 `docs/change-note-2026-12-20-0.6.61.md`；§5 批次表主线与 §13.5 的 3-pre/A/C/D/E 已落地；OSD 展示层优化见 `docs/design-osd-2026-12-20.md`（含 §9 交互/只读三族全面优化、§10 第二轮 D17–D19 字号自适应/sticky 注册表/等级视觉、§11 第三轮 D20 悬停提示/悬停暂停、§12 第四轮 D21 被抢占 transient 保留 + 120%/150% 真机目视、§13 第五轮 D22 sticky 常驻底图（长时 sticky 不再吞 transient）；全栈清理轮批次 1+2（死代码/未引用导出 + clippy 机械修复，无行为变更，见 `docs/change-note-2026-12-21-cleanup-r1.md`）、批次 3 去重（壳 `util.rs`/`input_common.rs` + 前端 `format.ts`，25 文件 +183/−231，见 `docs/change-note-2026-12-21-cleanup-r2.md`）、批次 4（A1）外部下载公共任务层（壳新增 `external_task.rs`，`fluxdown.rs` 739→579、`gallery_dl.rs` 492→335，净 −8 行，见 `docs/change-note-2026-12-21-cleanup-r3.md`）、批次 5 残留收口（内核 `now_ms` 三份收至 `kernel::now_ms`、壳 `asr.rs`/`tts.rs` 两份 `powershell()` 构造器收到 `util.rs`，7 文件 +91/−95 净 −4 行，见 `docs/change-note-2026-12-21-cleanup-r4.md`）、批次 6 直链下载并入公共任务层（`download.rs` 1029→929，与 `gallery_dl`/`fluxdown` 共用 `Task`/`Hub`/`State`/`task_json`/`task_id`/`remove_in`/`spawn_worker`，`external_task.rs` 309→388，4 文件 +246/−265 净 −19 行，见 `docs/change-note-2026-12-21-cleanup-r5.md`））；HLS 音频采集源详细设计见 `docs/design-hls-audio-source-2026-12-20.md`（§7.19，未编码））**

**目录**

| 节 | 内容 | 一句话 |
|----|------|--------|
| 0–1 | 本文定位 / 场景判断 | 直播 ≠ 电影，两套状态机 |
| 2 | 本地模型实测约束 | Hy-MT3 全面替代 Qwen3-4B |
| 3 | 电影 / VOD 设计 | **暂缓**（保留备查） |
| 4 | 直播电视设计 | 双轨渐进（原文轨恒真 + 译文轨异步） |
| 5 | 落地顺序 | 批 0–5 + 批 1.5 / 2.5，电影项划掉 |
| 6 | 风险与取舍 | F1–F17 实测风险 + 4 条取舍 |
| 7 | **语音识别翻译（ASR → 翻译）** | 本机实测 + 7 项优化 + 缺口 G1–G5 + 改造 C1–C6 + 插件化归属 + 事件协议 + 八轮原型实测（F1–F10、A4–A7 / A9–A11、overlap 精测并修正 O4 默认、merge/polish、LocalAgreement-2、LSA→MT 闭环时间线、5 句连续流与静音确认句末、本地+在线 mock 双通道调度、VAD 切点 + mask-k 开窗口优化、第九轮落地状态复核与架构性约束 F11–F15 / D1–D6） |
| 8 | 免费在线翻译模型 | 首选硅基流动 `tencent/Hunyuan-MT-7B` |
| 9 | 在线 + 本地双通道 | 统一调度层，互为兜底 |
| 10 | 参照成熟软件的最优设计 | 离线五段流水线 / 流式策略 / 排版机检 / 声音翻译 |
| 11 | 本稿状态 | 已实测 / 未验证 / 未编码 |
| 12 | 修订记录 | 本文档的变更流水 |
| 13 | **AI 能力扩展设计** | 复用已落地推理底座的 6 类候选 + 配额/命名空间隔离（F16/F17、D7/D8）+ 不做清单 |
| 14 | OSD 展示层（独立文档） | `docs/design-osd-2026-12-20.md`：分级/限高/接 D2 白名单出口（O1–O8、D9/D10、第十轮原型）+ §9 播放中交互/只读三族（I1–I9、D11–D16、第十一轮原型） |

## 0. 本文定位

`docs/bilingual-design-2026-12-19.md` 是**缺陷清单**视角（审视现有实现的 P0/P1/P2）；
本文是**场景架构**视角，回答"直播电视"与"电影"两类源该分别怎么设计、怎么优化。两文互补，不重复。
所有结论基于逐行读码 + 本机实测，代码位置以 `文件:行号` 标注。

## 1. 核心判断：这是两类不同的问题

| 维度 | 直播电视 | 电影 / VOD |
|------|----------|-----------|
| 字幕源 | CEA-608/708 闭字幕、WebVTT/SRT 流、或 ASR 实时转写 | 完整 SRT/ASS 外挂、或内嵌文本轨（FFmpeg 抽） |
| 时间性 | 无限流、单向、错过即逝 | 有限文件、可预读全文、可回放 |
| 延迟约束 | 秒级，译文滞后 >3s 即失去意义 | 不敏感，可离线预译 |
| 上下文 | 仅最近数句 | 全文 + 角色术语表 |
| 设计目标 | **低延迟优先**，质量可适当让步 | **质量优先**，延迟可让步 |
| Completion | 无完成态，持续运行直到换台/停播 | 有明确 done 态 |

结论：电影那套（全量预译 + 位置优先）不能直接套到直播；直播需要独立的双轨设计。
两者可共享翻译调度层和缓存层，但**不共用一个状态机**。

## 2. 本地模型实测约束（决定哪些优化可行）

本机 `D:\llama.cpp`（b13501）现有两个候选模型，2026-12-19 均已实测：

### 2.1 旧模型 Qwen3-4B-Instruct-2507 Q5_K_M（2.69 GB）

通用指令模型，非翻译专训。`llama-server -c 8192 -ngl 99 -fa on -ctk q8_0 -ctv q8_0 -np 1 --jinja --temp 0.2`。

| 指标 | 实测值 | 影响 |
|------|--------|------|
| 冷启动（首次请求） | ~70s | 首屏必须解耦 |
| 热态单批（3 句） | 1.0s | 直播译文滞后下限约 1s |
| 显存占用 | 6 GB 卡吃掉约 4.2 GB | 与 ASR 共存紧张（仅剩 1.9 GB） |
| 译文质量 | 3/3 正确、术语自然 | 4B 级质量够用，但非专训 |

### 2.2 新模型 Hy-MT3-1.8B-StreamRevise Q4_K_M（1.06 GiB）★ 推荐

**本机已下载并实测**（`D:\llama.cpp\models\Hy-MT3-1.8B-StreamRevise-Q4_K_M.gguf`，1,133,080,672 字节）。
腾讯混元翻译专训 + 直播字幕流式微调（ASR 假设 evolving 场景），Apache-2.0。
启动命令：`llama-server -m <gguf> -c 2048 --port 8080 -ngl 99 --no-webui`。
如实测脚本 `.workbuddy/tmp/bench_hymt3.py`（贪心解码 temp=0/top_k=1）：

| 指标 | 实测值 | 对比 Qwen3-4B | 影响 |
|------|--------|--------------|------|
| 冷启动到服务就绪 | **2.6s** | 70s → 2.6s（27×） | 首屏几乎无感，预热成本极低 |
| 首句（含 CUDA graph 编译） | 17.9s | — | 仅首次推理，之后复用 graph |
| 热态整句翻译 | **0.11–0.15s** | 1.0s → 0.12s（8×） | 直播译文滞后可压到 <1s |
| 流式链 partial/final | **0.07–0.09s/句** | — | 逐句 ASR 更新场景达标 |
| 显存占用 | **1800 MiB** | 4.2 GB → 1.8 GB | 与 SenseVoice ASR（254 MB）共存宽松 |
| 翻译质量 | 5/5 正确、术语自然 | 相当 | 翻译专训，英文→中文准确 |
| FluxHub 现有批量格式 | **兼容，零改动接入** | — | `/v1/chat/completions` JSON 数组体直接可用 |

**关键发现**：该模型虽有专用流式 prompt（`【背景信息】/【待翻译文本】` + `状态` 字段 + prefix 保持），
但用 FluxHub 现有的 system=translation engine / user=JSON 数组格式也返回了正确结果
（`["今晚雨轻轻落在窗上。","她离开前最后回头看了一眼。","我们将在旧桥上再次相见。"]`）。
即**现有代码不改一行即可切换**，若要发挥 prefix 保持/不猜后文/ASR 修正能力，再单独接流式 prompt（见 9.3）。

### 2.3 结论：本地后端改用 Hy-MT3

原 2.x 节"本地 4B 不适合直播"的结论**已被新模型推翻**。Hy-MT3 冷启 2.6s、0.1s/句、1.8GB，
已经满足"原文零延迟 + 译文滞后 <1s"的直播要求（此前是 1–3s）。
Qwen3-4B 降级为本地备用（长文本/通用任务），直播与字幕翻译主用 Hy-MT3。
模型切换只需改插件配置 `model` 字段，见 9.4。

## 3. 电影 / VOD 设计

### 3.1 管线

```
字幕源 ──→ 内核解析 ──→ 在线精修 ──→ 注入 mpv ──→ 事件回前端
外挂 srt      subtitle_query  批量 12/首批 4     双语 ASS       player:bilingual
内嵌 ffmpeg   + 本地词典      逐句兜底/降级      sub-reload     PlayerView 三态按钮
```

四阶段：取源 → 内核解析 → 在线翻译 → 注入 mpv；后台 worker 按播放位置优先翻译，
每批原子改写 ASS 并 `sub-reload`，由 libass 原生渲染叠加。此架构方向正确，保留。

### 3.2 状态机

| 状态 | 含义 | 进入条件 | 退出路径 |
|------|------|----------|----------|
| `off` | 未开启 | 初始 / disable / 停播 / 手动换轨 | `enable` → `working` |
| `working` | 逐批翻译中 | enable 成功 | 全部译完 → `done`；断网/写失败 → `degraded` |
| `done` | 全部已译 | 无未翻译句 | disable / 停播 / 换轨 → `off` |
| `degraded` | 降级保留原文 | 在线翻译失败 | disable / 停播 / 换轨 → `off` |

命令契约：前端→壳 `player_cmd{action:'bilingual', value:boolean}`；
壳→前端 `player:bilingual{event,phase,total,translated,source,from,to,message}`。
`enable` 失败不把整页打成出错态，只在按钮旁 banner 提示 6 秒（`PlayerView.svelte:504-527`）。

### 3.3 优化项（按收益排序，细节见 bilingual-design 文档）

| 优先级 | 项 | 位置 | 收益 | 验证 |
|--------|----|------|------|------|
| P0 | 首屏解耦：`subtitle_query` 加 `online:false`，enable 只做本地解析 | `bilingual.rs:406-411`、`translate_online.rs:294-354` | 冷启点按钮到 working 从 70s → <1s；当前句译文早于片头句 | 冷启动 + 位置顺序真机 |
| P0 | enable 竞态门禁：`AtomicBool` 入口 + RAII 复位 | `bilingual.rs:342-345` vs `:432-447` | 消除连点孤儿 worker | 连点 10 次，gen 连续无重复 |
| P0 | 译文磁盘缓存：`sha256(原文+provider+model+from/to)` | 新增 cache 子模块 | 重看零成本、冷启不再重复付 70s | 二开命中、换 model 失效 |
| P1 | 批量部分成功、多语种方向、prompt 上下文、sub-reload 节流 | 见 bilingual-design P1-4~7 | 降延迟、提质量 | mock + 真机 A/B |

## 4. 直播电视设计（新设计，不是调参）

### 4.1 双轨渐进管线（核心）

```
原文轨：字幕事件到达 → 立即注入原文 ASS → 立即上屏（观感零延迟）
译文轨：滑动缓冲(最近N句) → 攒批/超时双触发 → 增量翻译(带上下文+术语) → 译文覆盖(sub-reload)
```

两轨独立：原文轨恒真，译文轨再慢也不拖累观感。这是直播与电影最本质的架构差异。

### 4.2 关键机制

1. **原文轨恒真**：字幕事件一到就注入原文 ASS，毫秒级上屏。
2. **攒批 + 超时双触发**：攒够 3–5 句**或**超过 800ms 即发一批。超时触发是关键——否则冷门时段用户一直看不到译文。
3. **当前句绝对优先**：缓冲按播放位置排序，正在显示的句强制排首批首位，哪怕刚到（复用电影 `pick_chunk` 的 gen/stop 机制）。
4. **滑动上下文**：只带最近 2–3 句 + 频道级术语表（人名、台标词），不传全文，控制 token 与延迟。
5. **换台即代次+1**：旧批次返回一律丢弃，避免串台；与现有 `gen`/`stop` 原子机制同构，可直接复用。
6. **生成式字幕兜底**：无字幕轨的直播走 ASR（Whisper/本机 SAPI 听写）产出原文事件，再进同一双轨——原文轨即 ASR 输出，延迟取决于 ASR 而非翻译。

### 4.3 与电影共用 / 隔离

- **共用**：翻译调度层（`translate_online` 的批量请求 + 部分成功解析）、译文缓存层、术语表、降级策略。
- **隔离**：状态机（直播无 done 态）、触发策略（攒批超时 vs 位置优先）、注入频率（直播每批即 reload）。
- 建议新建 `windows-shell/src/live_bilingual.rs`，不要与 `bilingual.rs` 混在一个状态机里。

### 4.4 验证方式

- 真机：构造带闭字幕/外挂 SRT 的 HLS 直播源，测原文上屏延迟（应 <500ms）、译文滞后（目标 1–3s）、换台无串台、停播无 ASS 残留。
- mock：超时触发（发 1 句后等 800ms 应发出）、当前句优先、旧代次结果丢弃。
- 本地模型冷启场景：预热 vs 未预热的最大滞后对比。

## 5. 落地顺序（2026-12-19 调整：电影场景暂缓，聚焦直播）

| 批次 | 内容 | 改动文件 | 回归重点 |
|------|------|----------|----------|
| 0 | 本地后端切换到 Hy-MT3（改插件配置 model 字段，零代码） | `fluxhub.db` 配置 | 冷启、延迟、质量、显存（已实测，见 2.2） |
| 1 | **已落地（0.6.56 基线，未发版）** 直播双轨 `live_bilingual.rs`（本地 Hy-MT3 主轨、D6 唯一编排者） | 新增模块 + `live_state.rs` 契约扩展 + `main.rs` 命令派发 + 前端入口 | 原文恒真、攒批/超时双触发、当前句优先、换台隔离、白名单状态 |
| 2 | **已落地 0.6.56** 双通道调度层 `backend_router.rs`（缓存 + 场景路由 + 互为兜底 + 代次） | 新增模块 + `main.rs` 命令派发 | mock 失败切换、缓存命中、不串译文 |
| 2.5 | **已落地（0.6.56 基线，未发版）** 架构缝收口：单一代次源 + 内部事件通道 / topic-gen 契约 + `Busy` 错误变体 + 缓存单主（D1–D4） | `live_state.rs`（新）、`backend_router.rs`, `net_transport.rs`, `engine.rs`, `asr.rs`, `main.rs`, 前端 `tauri.ts`/`types.ts` | 换台 0 陈旧写、段事件不 emit、在途上限不重试、缓存 1 池 |
| 3-pre | **已落地（0.6.56 基线，未发版）** D7 分桶配额（mt=8 / ai_aux=2、Busy 带 task）+ D8 task 命名空间（`cache_key_task` / `cacheByTask`）+ 候选 B `ai_status` + §9.4 翻译后端设置与 `translation_route` 前端入口 | `net_transport.rs`, `backend_router.rs`, `live_bilingual.rs`, `main.rs`, `settingsStore.ts`, `SettingsView.svelte`, `PlayerView.svelte`, `asr_stream.rs`（并发 seam） | 辅助任务不挤占译文、mt 缓存键逐字兼容、设置可选后端、AI 状态一处可读 |
| 3 | 共用层增强（部分成功、多语种、prompt、术语表） | `translate_online.rs`, 前端 | mock + 真机 A/B |
| 4 | **已落地（0.6.56 基线，未发版）** 语音识别翻译接入：`asr_stream` 路线 A + mask-k（批调用 SenseVoice + `--srt` 时间戳 + `--keep-tags` 定方向 + 段尾 LSA-2 确认窗 + 降级链，见 7.2 ASR-O1…O7、7.6 C4、7.17 C） | `asr_stream.rs`（新）、`asr.rs` 复用接口、`main.rs` 命令派发 + 前端入口 | 每句 ASR ≤3 窗、mask-k 前缀先上屏、粗文本尾词不定稿、VAD 静音确认、帧精确切点、段事件只进内部通道 |
| 5 | **已落地（0.6.56 基线，未发版）** 声音翻译：`tts_queue` 定稿队列 + ducking 四态（只接 final 段译文、cap=3 丢最旧、异常/换台/`tts_stop` 一律 restore、`temperature=0`） | `tts_queue.rs`（新）、`live_bilingual.rs` VoiceSink、`main.rs`、`translate_online.rs`、前端入口 | 定稿才合成、换台清队列、原音量必恢复、端到端 2–3.5s |
| — | ~~电影 P0 三项（首屏解耦 + 竞态门禁 + 译文缓存）~~ **暂缓，本期不做** | `bilingual.rs`, `translate_online.rs` | 待直播场景稳定后再排期 |

> 用户 2026-12-19 决定：电影场景先取消，集中资源做直播电视实时翻译。
> 2026-12-20：**批 4 的 ASR 侧已落地 C1/C2/C3/C5/C6 + F1（0.6.53）**；**批 2 双通道调度已落地（0.6.56）**；批 1、批 2.5、C4、批 5 均已在 0.6.56 基线编码待发版，**§5 批次表主线全部编码完毕**。
> 第 3 节的电影设计分析保留在文档中，不删除——后续恢复时可直接接续，无需重新调研。
> 2026-12-20 07:20：**批 1.5 已编码并发版（0.6.55）**——`post_json_timed` / `post_json_deadline` / `TranslateError` / `scene_timeouts` 与 5 个单测，另补 `asr_translate_file` 前端入口；落地中发现 F10（WinHTTP 同步 receive 超时不生效，见 §6）。C4 路线 A 与 mask-k 策略仍待编码。
> 2026-12-20 07:30（7.18 第九轮核查）：**0.6.56 之后剩余批次的风险从传输层转到壳内编排缝**——新增 F11–F15（代次三源、事件无背压、在途上限误归类、两份缓存、TTS 无恢复态）与 D1–D6，落地顺序插入「批 2.5 架构缝收口」；仅原型与文档，未改代码、未发版。
> 2026-12-20 14:20：**批 3-pre 已编码（D7/D8 + 候选 B，0.6.56 基线，未发版）**——`net_transport` 两桶配额（mt=8 / ai_aux=2，`Busy` 带 `task=`）、`backend_router` 的 `cache_key_task` 与 `cacheByTask`（`mt` 键逐字兼容）、`ai_status` 汇聚视图；§9.4 的 `app.settings.translation.backend` 与设置页「翻译与 AI」卡片（后端单选 / `translation_route` 试译 / 状态 / 清缓存 / 复位熔断）补齐「后端可切而 UI 无法选」。6 个新增常规单测，全量 **167 passed / 0 failed / 8 ignored**、真机 **8/8 PASS**（详见 `docs/change-note-2026-12-20-batch-3pre.md`）。
> 2026-12-20 14:05：**批 5 已编码（D5，0.6.56 基线，未发版）**——`tts_queue.rs` 定稿队列 + ducking 显式四态（`idle → duck(记原音量) → speaking → restore`），只接 `live_bilingual` 回填后的 final 定稿译文、cap=3 丢最旧、异常/换台/`tts_stop`/worker 退出一律 `restore()` 且带 guard 不覆盖用户音量；`temperature=0` 与「定稿才 TTS」一并落地。12 个常规单测 + 1 个真机 ignored 自检，另加 `live_bilingual` 侧 2 个 VoiceSink 门禁单测，全量 **161 passed / 0 failed / 8 ignored**、真机 **8/8 PASS**（详见 `docs/change-note-2026-12-20-batch-5.md`）。
> 2026-12-20 13:35：**批 4 / C4 已编码（0.6.56 基线，未发版）**——`asr_stream.rs` 路线 A（批 SRT 粗筛 → mask-k 冻结前缀 → 段尾 LSA-2 确认窗 → 末窗强制定稿），内核 seam / manifest 零改动；`asr.rs` 补帧精确窗口与 `stream_srt`/`stream_prefix` 复用接口；`main.rs` 3 条命令 + 换台/Exit 收尾，前端「语音识别流」入口。16 个常规单测 + 1 个真机 ignored 自检，全量 **147 passed / 0 failed / 7 ignored**、真机 **7/7 PASS**（详见 `docs/change-note-2026-12-20-c4.md`）。
> 2026-12-20 13:00：**批 1 已编码（D6，0.6.56 基线，未发版）**——`live_bilingual.rs` 双轨唯一编排者（原文轨恒真 + 攒批 4 句 / 800ms 译文轨 + 当前句优先 + 换台单 gen 丢弃），接 `SegmentBus` / `backend_router` / `player::bilingual_ctx` IPC / `emit_live_state` 白名单；补 F11 残留的 `sub-reload` 前 gen 校验、C4 段事件注入命令与前端「直播双轨」入口；10 个常规单测 + 1 个真机 ignored 自检，全量 **131 passed / 0 failed / 6 ignored**（详见 `docs/change-note-2026-12-20-batch-1.md`）。
> 2026-12-20 12:05：**批 2.5 已编码（D1–D4，未发版）**——新增 `live_state.rs`（唯一 `LIVE_GEN` + `SegmentBus` + topic 白名单）、`backend_router` 注入式 gen 源与 `cache_lookup`/`cache_store`、`HttpError::Busy` 与 `inflight` 观测、`engine::emit` 带 gen 且拒绝内部 topic、前端按非递减 gen 丢弃；`asr::TR_CACHE` 淘汰，缓存单主。12 个新增单测，全量 **121 passed / 0 failed / 5 ignored**，5 个真机 ignored 全过，前端检查与探针全过（详见 `docs/change-note-2026-12-20-batch-2.5.md`）。
> 2026-12-20 07:35：**批 2 已编码并发版（0.6.56）**——`backend_router.rs`（`TranslateBackend` 抽象、共享 LRU 缓存池、场景路由、仅超时重试、连接层立即熔断、429/5xx 三连熔断 + 冷却半开、代次隔离、force 不回退、空项保留、双失败 degraded）、后台 5s `/health` 探活、4 条宿主命令、17 个常规单测 + 1 个真机 ignored 自检（详见 `docs/change-note-2026-12-20-0.6.56.md`）；原型 T1–T13 的规则在 Rust 侧逐条复现。C4 路线 A 与 mask-k 策略仍待编码。
> 2026-12-20 07:00（7.17 核查）：**批 2 之前需插入「批 1.5 传输层前置改造」**——`net_transport.rs` 的超时硬编码与字符串错误使 §9.2 的场景超时/熔断规则无法表达（F8）；**批 4 的 C4 走「路线 A」**（壳层 `asr_stream` 复用 `--srt` 批窗口，不动内核 `slice_s` 2–4s 契约，F9），且开窗口策略改为「批 SRT 粗筛 → mask-k 前缀 → 段尾 2–3 个 LSA 确认窗」（7.17 C，每句 ASR 调用 12→3）。

每批按项目约定：GNU 工具链 `cargo test --bin fluxhub --offline` 全过、前端 `npm run check`、
真机双路径闭环、升版本（patch +1）、重建 MSI、用户级安装、写 change-note。

## 6. 风险与取舍

- **本地模型延迟是硬约束**：直播零延迟同传需换更小的模型或云端，本文方案按"原文零延迟 + 译文滞后 1–3s"设计；若产品取舍不同，4.2 的触发参数需重调。
- **`subtitle_query` 语义变更**：加 `online:false` 标志而非删除在线段，保证独立演示页行为不变。
- **缓存键已含 endpoint（0.6.54 起）**：原风险"本地 llama 换模型却沿用同名会误命中"已消——译文键改为 `sha256(norm(text)‖from‖to‖provider‖model‖endpoint)`，切后端/换端口不会沿用旧译文；换模型仍建议改 `model` 名以便日志区分。
- **F1 · 批量 n=1 格式退化**（7.10 实测）：Hy-MT3 收到长度 1 的 JSON 数组时不回 JSON 数组，只回裸译文 → `parse_batch_reply` 判空 → `bilingual.rs:690` 走单句兜底。功能不破但白丢一次批量请求；修法：`texts.len()==1` 直走 `translate_remote`。→ **0.6.53 已修**：新增 `translate_batch_auto`（单句直走单句接口），`bilingual.rs` 与 `asr.rs` 均已切换。
- **F2 · 批调用句尾丢词**（7.11 / 7.12 实测）：长音频批模式的 VAD 段尾比单文件早 **~440–470ms**（7.12 隔离确认：同内容 5.91s 切片单独识别=code、7.18s 完整=gold；`--vad-maxseg 15000` 与加大静音间隙均无效），句尾词被裁半误识，重复 5 段里 2/5 把 `gold` 识成 `code`。约束：O1 批调用只做回填/粗筛、不直接上屏；O4 改为「静音点切分为主，overlap 300–400ms 仅兜底」（7.14 精测推翻"400ms 默认"，见 F4）。
- **F3 · llama-server 偶发长停顿**（7.11 实测）：n=1 批量请求一次耗时 22.5s（日志 `prompt eval 22315ms / 3 tokens`，slot 前缀缓存复用路径），重放不可复现；MT 请求需 6s 超时 + 重试兜底。
- **F4 · 切在词中会产出幻觉词**（7.14 精测）：固定切点把单词切开后，SenseVoice 对不完整尾/首音会"脑补"出完整词（段尾 `called for help.` / `for the bomb.` / `them with children.`、段首 `oAnd` / `Ened` / `Himm`），补尾静音让 VAD 不再裁掉半词从而暴露该问题；overlap 0–600ms 七档逐词一致均 ≤2/5，词数随 overlap 膨胀（500ms 17.6、600ms 18.0）。约束：**切点必须落 VAD 静音点/句边界**；固定窗兜底时用 LocalAgreement-2 只取一致前缀（尾词幻觉被 LCP 挡掉），而不是增大 overlap。
- **F5 · 流式草稿漂移与误触发**（7.14 实测）：① 同一句连译 5 次，temperature 0.2 出 3 种译文（首领/酋长、叫来/召见、递给他/给了他），temperature 0 出 1 种 → 流式重译须设 **temperature 0**；② 窗口尾假句号（t=4.0 假设停在 `boy.`）触发了一次"句末标点"整句送译，纯属浪费 → 句末触发须叠加「VAD 检测到 ≥400ms 静音」或「下一窗仍以该标点结尾」确认；③ 半句翻译歧义大（5 词 `called for` → 「呼吁」），草稿必须整行可替换（stream revise），不能增量拼接（碎片拼接得「…叫男孩来并给他献上50块黄金」，术语/单位与整段不一致）。
- **F6 · 切点毫秒级敏感**（7.15 实测）：同一份音频（与 en.wav 逐字节一致），切窗起点仅偏 **+12ms（192 帧）** 就整句识别成 `…50 pieces of code.`（+10ms/+15ms 仍是 gold，非单调；句 1、句 4 均复现）；尾补 700/1000ms 静音、尾切 20ms 均不改变。→ 切片必须用**整数帧/样本索引**（`(ms*sr+500)/1000` 或 VAD 样本偏移），禁止秒浮点×采样率截断；这也是 F2「批调用 code」的另一可能来源（尾裁 + 切点偏移叠加）。
- **F7 · 本机连接被拒绝约 2.0s 才失败**（7.16 实测）：127.0.0.1 无监听端口，`socket.create_connection` 连测 4 次 2037–2059ms、urllib 2043–2082ms 才抛 `ConnectionRefused`（有监听 1ms；HTTP 500 仅 2ms）。→ "失败才回退"每句要先付 ~2s：若按 F3 不分错误类型地重试一次会翻倍到 ~4.1s（T7 初版 4337ms，改为仅超时重试后 2308ms）。落地要求：**重试只对超时**、连接层失败立即熔断、后台异步探活（见 §7.16、§9.2）。
- **F8 · 传输层无法表达场景超时/错误分类**（7.17 核查）：`net_transport.rs:396` 的 `post_json` 把 WinHTTP 超时硬编码为 `(resolve 6000, connect 8000, send 8000, receive 20000)` ms（`:236` `WinHttpSetTimeouts`），`translate_online.rs:214/246` 无任何超时入参，且错误只有 `Result<String, String>`。→ §9.2 的「直播在线超时 1.2–1.5s」「仅超时重试」「连接层失败立即熔断」、F3 的「6s 超时+重试一次」在现有传输层**都无法实现**：慢后端最坏阻塞 20s（F3 的 22.5s 停顿只会被 20s 截断，而非 6s），字符串错误也无法按类型熔断。落地批 2 前需新增 `post_json_timed(..., timeouts)` 变体（保留原 `post_json` 默认值不动）+ 结构化 `TranslateError { Connect, Timeout, Http{status}, Parse }`，由 `TranslateBackend::translate(req, deadline)` 传入；后台 `/health` 探活不走请求路径。
- **F9 · 切片契约在 5 处被钉死 2–4s**（7.17 核查）：`src-tauri/src/seam/asr.rs:16-22`（`SLICE_MIN_S/MAX_S`、`clamp_slice`、单测 `clamp_slice(99)==SLICE_MAX_S`）、`s7_asr.rs:116-117`（`InvalidSlice`，提示 "slice must be 2..=4 seconds"）、`plugins/acme.asr/flux.plugin.json` 的 `slice_s` min2/max4、`windows-shell/src/asr.rs:94` 与 `:782`（`clamp(2,4)` / `-t`）。→ §7.8 的「最长段 6000ms、批窗口 30–60s」与 C4 滚动切窗**不能靠改 `slice_s` 实现**。路线 A（推荐）：壳层新增 `asr_stream` 宿主命令，直接复用 0.6.53 的 `--srt --keep-tags` 批窗口，内核/manifest/单测零改动；路线 B：新增 `AsrCommand::StartStream{window_ms}` + `AsrReply::StreamChunk` 并放宽常量/schema/单测，回归面大，仅在需插件层暴露流式能力时再选。
- **F10 · WinHTTP 同步 receive 超时拦不住 `WinHttpReceiveResponse`**（0.6.55 落地实测）：`WinHttpSetTimeouts`（session 与 request handle 均试）与 `WINHTTP_OPTION_RECEIVE_TIMEOUT`（`WinHttpSetOption` 返回成功）在 2.5s 慢后端 + receive=1000ms 下仍等满 **2527ms** 才返回。→ 场景超时必须由**应用层 deadline watchdog** 保证：`post_json_deadline` 用工作线程执行请求、主线程 `recv_timeout(receive_ms)`，超时返回 `Timeout`；再用 loopback bind 判「端口无监听」把 F7 的连接被拒归为 `Connect`（立即熔断），不误判成可重试超时；在途上限 8 防线程堆积。（残余 **0.6.60 已收口**：`CancelToken` 在 watchdog 超时后由主线程跨线程 `WinHttpCloseHandle` 请求句柄，实测阻塞中的同步 Send/Receive（错误码 12017）与 `WinHttpReadData`（6）≤1ms 被打断、工作线程立即退出并归还 `ai_aux`/`mt` 配额；300 轮随机取消压测 0 崩溃/0 卡死。）
- **F11 · 代次三源不同步**（7.18 核查）：`bilingual.rs` 的 `GEN`/`stop`、`backend_router.rs` 的 `Inner.gen`、未来 `live_bilingual.gen` 各自 bump，换台只有一处感知；router 的 `cache_insert_if_gen` 与 worker 的 `sub-reload` 各判各的。换台在途 2 句原型：2 次旧译文写缓存、2 次旧 reload、2 个旧 MT 事件；单源后 0 陈旧 / 2 次 discarded。→ **D1 已落地（批 2.5）** 单一 `LIVE_GEN`。
- **F12 · 宿主事件单频道无背压**（7.18 核查）：`engine::emit` / `main.rs` `NATIVE_EVENT` 同步序列化 `{topic,payload}` 到 WebView2，无 topic 白名单、无代次、无背压。39.88s 连续流原型 234 次 emit（5.87/s），内部通道后 5 次（−97.86%）。→ **D2 已落地（批 2.5）** 段事件走 `mpsc::sync_channel(64)`，状态才 emit 且带 gen。
- **F13 · 在途上限错误被当成 Timeout**（7.18 核查）：`post_json_deadline` 的 `DEADLINE_INFLIGHT>=8` 返回 `HttpError::Timeout`，`fail_kind` 据此触发 movie 重试并计 `failures`；F10 的超时工作线程在 watchdog 返回后仍占名额。8 路饱和 + 10 句原型：movie 20 次尝试 / 10 次无效重试、live 10 次误计熔断；归 Busy 后 10 次 / 0 重试 / 0 误计。→ **D3 已落地（批 2.5）** 新增 `HttpError::Busy`。
- **F14 · 两份译文缓存互不感知**（7.18 核查）：`asr.rs::TR_CACHE`（HashMap 无 LRU/落盘）与 `backend_router.rs::Inner.cache`（LRU 2048）命中不同池、键公式已分叉。20 句（15 不同）原型：30 次推理 / 2 池 / 30 条驻留；统一后 15 次 / 1 池 / 15 条。→ **D4 已落地（批 2.5）** 缓存单主。
- **F15 · 声音翻译缺队列与 ducking 恢复态**（7.18 核查）：`tts.rs` 的 `Runtime` 无「只接 final / 单句队列 / 原音量→降→播→升」状态，异常或换台无强制恢复；`player` 音量可改但快照 10Hz 才回读。→ D5 `tts_queue.rs` 显式四态 + 兜底 `restore()`。
- **F16 · AI 任务共享同一在途上限**（13.2 核查）：`net_transport.rs:540` 的 `DEADLINE_INFLIGHT` / `DEADLINE_MAX_INFLIGHT=8` 是**全局** `AtomicUsize`，`post_json_deadline` 不带任务标签，D3 的 `Busy` 也不带归属。任何新增 AI 请求（EPG 整理、语义意图、摘要）都会与 `translation_route` 抢这 8 路 → 直播译文被辅助任务挤成 `Busy`（直接换通道 / degraded），且 `translation_status.inflight` 无法归因是哪类任务占满。→ **D7 分桶配额**（`mt` 8 / `ai_aux` 2，`Busy` 带 task，`status` 各桶可读）。
- **F17 · 缓存命名空间污染**（13.2 核查）：`backend_router::cache_key(text, from, to, backend, cfg)` 只按 backend 名区分，D4 刚把 LRU 2048 收口成译文单主池；AI 派生结果（频道归一化、摘要、意图）若塞进同一池会冲掉热译文，另起池又重现 F14 双池分叉。→ **D8 统一键加 `task` 前缀**（`sha256(task‖...)`，落盘/LRU 仍只一处，`status` 按 task 分区计数）。
- **直播 ASR 链路成本**：无字幕源的 ASR 已由本机 FunASR（SenseVoice）覆盖（见第 7 节实测），剩余工程量为 `asr_stream` 采集/分段/双轨挂接，属独立工作量，本文标接口与优化项。

## 7. 无字幕场景：语音识别翻译（ASR → 翻译）最优设计

没有字幕轨时，翻译无从谈起——必须先用 ASR 把声音转成文字。完整链路：

```
音频采集 ──→ VAD 分段 ──→ ASR 转写(SenseVoice) ──→ 英文文本 + 语种 + 时间戳
                                                    │
                                    ┌───────────────┴────────────────┐
                              原文轨（立即可用）              译文轨（异步，Hy-MT3）
                              原文 ASS 注入 mpv              译文回填 → 双语 ASS
```

关键判断：**ASR 输出同时是原文轨的内容源和译文轨的输入**，两条轨共享一次转写，不重复识别。

### 7.1 本机实测（2026-12-19，`D:\FunASR`）

工具链已就位（`D:\FunASR\bin\llama-funasr-sensevoice.exe` + `models\sensevoice-small-q8.gguf` 254MB + `fsmn-vad.gguf` 1.7MB），**纯 CPU、无 Python 运行时**，且 0.6.51 起 `asr.rs` 已接入（SenseVoice → Fun-ASR-Nano → SAPI 三级降级）。

样例 `sample-zh.wav`（5.55s / 16k 单声道）实测：

| 指标 | 实测值 | 说明 |
|------|--------|------|
| 计算耗时 | **0.30s** | stderr `done 0.30s`，RTF≈0.054（约 **18× 实时**） |
| 单次调用总耗时（热态） | **0.68–0.83s** | 含模型加载（页缓存命中时 ~0.4s） |
| 单次调用总耗时（冷态首次） | 2.58s | 首次读盘 + 分配图 |
| 输出 | `欢迎大家来体验达摩院推出的语音识别模型。` | 标点齐全 |
| `--srt` | `00:00:00,610 --> 00:00:05,530` | **VAD 对齐的逐句时间戳** |
| `--keep-tags` | `<\|zh\|><\|NEUTRAL\|><\|Speech\|><\|withitn\|>…` | 语种 / 情绪 / 事件 / ITN 标记 |
| 后端 | CPU（便携包）；CUDA 包仅 sm_86 / sm_120 | RTX 2060 是 sm_75，**不匹配**，继续 CPU 即可（已 18× 实时） |
| 显存 | 0（CPU） | 不占 6GB 显存，与 Hy-MT3（1.8GB）互不挤占 |

结论：**ASR 这一环本机已可用且富余**，瓶颈不在识别，而在"每次调用都要重新加载模型"和"段尾静音窗"。

### 7.2 优化项（按收益排序）

| 编号 | 优化 | 做法 | 收益 |
|------|------|------|------|
| **ASR-O1** | 批调用代替逐句起进程 | 一次把 30–60s 音频喂给 CLI（内部 VAD 再切段，`--srt` 出逐段），而非每句起一个进程 | 逐句调用时加载 0.4–0.5s 会占掉 >50% 耗时；批调用把加载摊薄到每段 <0.05s |
| **ASR-O2** | 用 `--srt` 的时间戳直出字幕条 | VAD 分段自带起止时间，直接生成 SRT/ASS 条目 | 省掉自己估时间轴；原文轨可在转写完成的瞬间上屏 |
| **ASR-O3** | 用 `--keep-tags` 语种标签自动定 from | `<\|zh\|>/<\|en\|>/<\|ja\|>` 直接判源语言，传给 MT 方向 | 解决 P1「语言方向只判 zh/en、日语被当英语」；`<\|withitn\|>` 表明已做数字/单位 ITN，译文不必再做 |
| **ASR-O4** | 切点落静音点，overlap 只做兜底 | **主路径：切点取 VAD 静音点/句边界，不需要 overlap**；流式用 LocalAgreement-2 只取一致前缀（7.13 验证）。仅当段已被固定切点切开且无法重切时，才用 **300–400ms overlap + 词级 merge + polish 兜底**（7.13：4/5 逐词一致）。⚠ 7.14 精测修正：固定切点下 0–600ms overlap 全部不稳（≤2/5 逐词一致）——切在词中时 SenseVoice 会"脑补"幻觉词（help/bomb/court/children），overlap 越大错词越多，**overlap 不能替代静音切点** | 消除"半个词"造成的错译；不增加段长 |
| **ASR-O5** | 两级缓存 | 转写缓存（音频/文件 hash → 文本+时间戳）+ 译文缓存（文本 hash → 译文） | 重看同一片零成本；同一台词（片头/广告）重复出现直接命中 |
| **ASR-O6** | 降级不阻塞原文轨 | SenseVoice 失败 → Nano 托底 → SAPI；全失败保留原文；ASR 与 MT 完全解耦 | MT 挂了原文轨照常；ASR 挂了只是没有字幕，不拖垮播放 |
| **ASR-O7** | 热词/易错词表 | SenseVoice 无 hotword 参数，改在文本层做「易错词表」后置修正，再与 MT 术语表联动 | 人名/台标/专有名词识别与译法一致 |

**不建议做的**：给 SenseVoice 自建常驻服务（进程池/Unix socket）。预热后加载开销已被批调用摊薄到可忽略，常驻进程只增加生命周期与崩溃恢复的复杂度——等真出现 <1s 级端到端需求再上。

### 7.3 延迟预算（用实测数字重算）

| 环节 | 耗时 | 依据 |
|------|------|------|
| 采集 | <0.1s | mpv 音频流 / FFmpeg 管道 |
| VAD 段尾静音窗 | **0.5–0.8s** | 最大头；调小易切句（火山同传取 800ms） |
| ASR 计算 | **0.30s / 5.5s 音频** | 实测 RTF≈0.054 |
| 模型加载（摊薄后） | <0.05s/段 | 批调用（ASR-O1） |
| MT（Hy-MT3，流式） | 0.11–0.15s/句 | 实测 |
| 渲染 | <0.1s | ASS 重载 |

端到端 ≈ **1.2–1.8s**（原文轨更快：采集 + VAD 窗 + ASR ≈ **0.9–1.3s** 即可上屏）。
比旧估算（3–4s，基于 whisper 0.5–1s/句 + Qwen3-4B 1s/批）乐观一档——**这是换到 SenseVoice + Hy-MT3 之后的真实数字**，旧结论作废。

### 7.4 架构增量

新增 `asr_stream` 模块（采集 → VAD → 批调用 SenseVoice → 出 `{seq,startMs,endMs,text,lang}` 段事件），
直接喂 `live_bilingual.rs` 双轨：**原文轨 = ASR 段事件即到即出**，**译文轨 = 段文本进 MT 队列**（按播放位置优先、gen 代次隔离）。
与 7.2 的 O1–O7 一一对应：批调用/时间戳/语种/缓存/降级/热词都在这个模块内闭环。

### 7.5 与现有 `asr.rs` 的差距（逐条对代码，2026-12-19 核对）

现网 `windows-shell/src/asr.rs` 已能识别（三级降级、语音键、文件识别都在），但离"语音识别翻译"还差 5 个具体缺口：

| # | 现状（文件:行） | 缺口 | 对应优化 |
|---|----------------|------|----------|
| G1 | `run_sensevoice` `asr.rs:589` 只传 `-m/--vad/-a` | 没传 `--srt`、`--keep-tags`，拿不到时间轴与语种 | O2 / O3 |
| G2 | `clean_funasr_text` `asr.rs:570` 无条件剥掉所有 `<\|...\|>` | 语种标签被丢弃，无法自动判 from（只能靠配置 `language` 猜） | O3 |
| G3 | `recognize_file` `asr.rs:832` 的 `segments` 是**硬编码** `startMs:0,endMs:1000` 单条 | 假时间轴，无法对齐真实语音 | O2 |
| G4 | `listen` `asr.rs:849` 用 `capture_dshow(cfg.slice_s)` 抓固定 2–4s 切片 | 固定时长切片会切在句中；且每片起一次进程（每次 ~0.4s 加载） | O1 / O4 |
| G5 | `recognize_file` 返回后没有人调翻译 | ASR 与 MT 未串联：翻译入口是 `translate_batch_remote` `translate_online.rs:240`（bilingual 在 `bilingual.rs:667/698` 用它） | 串联 |

**已有的半边**（可直接复用，不算缺口）：
- `pick_engine` `asr.rs:362` 的降级顺序已是 SenseVoice → Nano → Whisper → SAPI，`probe` 的 `fallback` 已指向 Nano → O6 只差"失败时不让原文轨断"的调用方约定；
- `voice_start/voice_stop` `asr.rs:958/992` 的「裸 PCM + 补 44 字节 WAV 头」模式，正好可复用来做**流式切片**（按住时长不定也能读）；
- `route_json` `asr.rs:682` 的「识别文本归一化成动作」保留不变，翻译链路走另一条出口，不与之抢语义。

### 7.6 最小改造清单（每项都不改前端契约）

| 改造 | 做法 | 估计改动 |
|------|------|----------|
| C1 `--srt` 多段 | 新增 `run_sensevoice_srt()`：加 `--srt`，解析 stdout 的标准 SRT 为 `Vec<{seq,startMs,endMs,text}>`；`run_sensevoice` 原样保留给语音键用 | +45 行 |
| C2 语种标签提取 | 新增 `split_funasr_tags(raw) -> (Option<String>, String)`：取首个 `<\|xx\|>` 作 lang，其余标签仍清掉；`clean_funasr_text` 复用它 | +20 行 |
| C3 真时间轴 | `recognize_file` 的 `segments` 改调 C1；无 VAD 时仍退回单段（`endMs` 取音频实际时长而非 1000） | 改 6 行 |
| C4 滚动切窗 | `listen`/新流式路径改为「连续 PCM 累积 + 静音点切片（主路径，无需 overlap）；固定窗仅在无静音可切时兜底，此时首尾 300–400ms 重叠 + 词级 merge/polish」，替代固定 `slice_s`；仍用 `voice` 的裸 PCM 写法 | +120 行 |
| C5 ASR→MT 串联 | 新增 `asr_translate_file { path, to? }`：C1 出段 → 文本按 12 句分批喂 `translate_batch_remote`（首批 4 句）→ 回 `{segments:[{startMs,endMs,text,translated}]}`；缓存按文本 hash（O5） | +60 行 |
| C6 夹具单测 | 用 `D:\FunASR\sample-zh.wav` 做固定夹具：断言识别文本 == `欢迎大家来体验达摩院推出的语音识别模型。`、SRT 为 1 段 610→5530ms、lang 标签为 `zh`（需在源码里带一份 5.5s 小 wav，或测试时按环境变量跳过） | +30 行 |

> 说明：C1–C4 是纯 `asr.rs` 内聚改动；C5 才碰到 `translate_online`；C6 是把 7.1 的实测固化成回归。**本轮只出方案不改代码**（用户 2026-12-19 明确"不做"）。→ **2026-12-20 0.6.53 已落地 C1/C2/C3/C5/C6 + F1**；**C4 于 13:35 按路线 A 落地为独立 `asr_stream.rs`**（壳层批窗口 + mask-k + 段尾 LSA-2，内核零改动，见 `docs/change-note-2026-12-20-c4.md`）。

### 7.7 插件化归属（2026-12-19 核对：是，且在既有框架内，不新开旁路）

| 层 | 位置 | 职责 |
|----|------|------|
| 能力缝（内核） | `src-tauri/src/seam/asr.rs`：`AsrProvider` 契约（brand/probe/start_capture/stop_capture/recognize/set_language）、`AsrTransport` 执行器、`AsrSegment{seq,start_ms,end_ms,text,language,final_result}`、`AsrCommand{Probe,StartCapture,StopCapture,Recognize}` | 内核只认缝，不做 IO |
| 插件声明 | `plugins/acme.asr/flux.plugin.json`：`id=com.acme.asr`、`category=asr_provider`、`seams/slots=[asr_provider]`、`runtime=builtin`、`trust_level=signed`、`permissions=[device]`、`config_schema` 10 项（binary/model/language/slice_s + funasr_bin/model/vad + nano_bin/enc/llm） | 配置/权限/生命周期 |
| 插件实现（内核侧） | `src-tauri/src/plugins/s7_asr.rs` `LocalAsr`（manifest 用 `include_str!` 引入） | 状态机、seq、降级语义、slice clamp |
| 壳层执行（注入 transport） | `windows-shell/src/asr.rs`：唯一做 IO 的地方（起进程 / FFmpeg dshow 采集）；宿主命令 `asr_probe` `asr_listen` `asr_recognize_file` `asr_voice_start` `asr_voice_stop`（`main.rs:129-134`） | 真实识别 |

**对 7.6 改造的插件化判定**：
- **C1–C3 不动边界**：`AsrSegment` 早就带 `start_ms/end_ms/language/final_result`（`seam/asr.rs:86-93`），只是壳层 `recognize_file` 填了 `0/1000` 假值。把 SRT 真实段与语种标签填回去 = 实现补全，不是接口变更，manifest 也不用动。
- **C4 动边界但走既有机制**：滚动切窗要改 `AsrCommand::StartCapture{slice_s}` 的语义（现 `clamp_slice` 把 `slice_s` 夹在 2–4s）与 manifest `slice_s` 的 schema（minimum 2 / maximum 4），属于"改常量 + 改 schema 描述"，仍在内核既有机制里。
- **C5 不新建插件类别**：ASR→MT 的编排放壳层/宿主（与 `bilingual.rs` 直调 `translate_online` 同款先例），`com.acme.asr` 与 `com.acme.translate` 各自仍是 provider，编排者不抢 provider 的角色。
- **插件化缺口（建议补进 manifest）**：`config_schema` 没有 `engine`（无法强制锁定 sensevoice/nano/sapi，只能靠自动降级）与 `hotwords`（O7 热词/易错词表）字段；两者需加进 schema 并在 `LocalAsr`/`AsrCfg` 读入——这是唯一需要动插件声明的地方。

### 7.8 端到端事件协议（`asr_stream` → 双轨，照着写就行）

**段事件**（`asr_stream` → `live_bilingual` 的**内部通道**，JSON Lines，一行一个；7.18 / F12：不 emit 到 `NATIVE_EVENT`，只有状态/错误事件才走宿主事件且 envelope 带 `gen` 与 topic 白名单）：

```json
{"type":"asr.segment","seq":12,"startMs":43210,"endMs":47890,"text":"The rain falls softly on the window.","lang":"en","final":false,"src":"live"}
{"type":"asr.segment","seq":12,"startMs":43210,"endMs":47890,"text":"The rain falls softly on the window tonight.","lang":"en","final":true,"src":"live"}
{"type":"asr.done","reason":"eof"}        // 或 "stopped" / "error"
{"type":"asr.error","code":"E_ASR_FAIL","detail":"sensevoice exit 1: ..."}
```

| 字段 | 约定 |
|------|------|
| `seq` | 单调递增；`final:true` 与同 `seq` 的 `partial` 构成覆盖关系（复用 `AsrSegment` 语义） |
| `startMs/endMs` | 相对采集起点的毫秒；`--srt` 时间轴直接落这里，不再有 `0/1000` 假值 |
| `lang` | 由 `<\|xx\|>` 标签归一化为 `zh/en/ja/ko/yue`…；无标签时回退配置 `language` |
| `final` | ASR 段完成即 `true`（VAD 切段后不会回改）；流式场景由 LocalAgreement-2 决定（见 10.3） |
| `src` | `live` / `file` / `mic`，给双轨区分"直播/本地/语音键" |

**译文事件**（MT 回来后回填，字段与段事件同 `seq` 对齐）：

```json
{"type":"mt.segment","seq":12,"translated":"今晚雨轻轻落在窗上。","from":"en","to":"zh","backend":"local","cached":false}
```

**缓存键（写死，不许各写各的）**：

| 缓存 | 键 | 值 | 淘汰 |
|------|----|----|------|
| 转写 | `sha256(音频流指纹) ‖ model_id`；文件场景 `sha256(文件内容 ‖ mtime)` | `[{seq,startMs,endMs,text,lang}]` | 7 天 / LRU 200MB |
| 译文 | `sha256(norm(text) ‖ from ‖ to ‖ provider ‖ model ‖ endpoint)`；`norm` = trim + 空白折叠 + 全半角统一 | 译文字符串 | 30 天 / LRU 50k 条 |

> 两个键都把 `model` 纳入 —— 换 Hy-MT3→Hunyuan-MT-7B 不会误命中（补上 6 节"缓存键未含 endpoint"那条的隐患）。

**降级动作表**（错误码 → 行为，保证"任何一步挂了都不拖垮播放"）：

| 错误码 | 含义 | 行为 |
|--------|------|------|
| `E_ASR_UNAVAILABLE` | 无可用引擎（probe 全灭） | 不出字幕，提示一次；播放继续 |
| `E_ASR_FAIL` | SenseVoice 失败 | 自动 nano 托底（`probe.fallback`）；再失败 → 保留原文轨/静默 |
| `E_ASR_TIMEOUT` | 单段 > 8s | 丢该段，worker 续跑，不阻塞后续段 |
| `E_MT_FAIL` | 翻译失败/超时（6s/批） | 原文轨照常显示；该批保留原文，稍后单句重试 1 次 |
| `E_MT_EMPTY` | 批量返回空/长度不符 | 部分成功回填（见 10.2），其余保留原文 |

**参数默认值（集中一张表，避免散落在代码里）**：

| 参数 | 默认 | 允许范围 | 依据 |
|------|------|----------|------|
| 采样 | 16 kHz / 单声道 / s16le | 固定 | SenseVoice 输入要求 |
| 分片粒度 | 200 ms | 100–500 | 对齐 10.3 流式节拍 |
| VAD 段尾静音窗 | 800 ms | 500–1200 | 火山同传取值；7.3 最大延迟项 |
| 单段最长 | 6000 ms | 3000–8000 | 超过强切（现有 `slice_s` 2–4s 是固定切片，改它） |
| 段边界重叠 | 0（静音切点）；兜底 300–400 ms | 0 / 300–500 | 切点取 VAD 静音点时不需要重叠；固定窗兜底才用 300–400ms + merge/polish（7.14 精测：固定切点下任何 overlap 都不能消除"切在词中"的幻觉词，overlap 不是可靠性来源） |
| 最短有效段 | 300 ms | 200–500 | 丢弃咳嗽/杂音 |
| 单进程批窗口 | 30–60 s 音频 | 10–120 | 摊薄 0.4s 模型加载（O1） |
| MT 批大小 | 首批 4 句，之后 12 句 | 固定 | 与现有 `bilingual.rs` 参数一致 |
| MT 单批超时 | 6 s | 3–15 | 本地 Hy-MT3 实测 0.12s/句，留余量 |

### 7.9 验收用例矩阵（每条优化都能验）

| 用例 | 输入 | 期望 | 覆盖 |
|------|------|------|------|
| A1 识别正确 | `D:\FunASR\sample-zh.wav` | 文本 == `欢迎大家来体验达摩院推出的语音识别模型。` | 基线 |
| A2 真时间轴 | 同上 + `--srt` | 1 段，`startMs=610`、`endMs=5530`（非 0/1000） | O2 / C3 / G3 |
| A3 语种检测 | 同上 + `--keep-tags` | `lang="zh"`，且文本里不含 `<\|...\|>` | O3 / C2 / G1-G2 |
| A4 批调用摊薄 | 5×7.18s 拼接 39.9s | 均摊加载/段 ≤0.06s 且总耗时较单调用×5 省 ≥1.0s（原定 −1.5s 偏严：理论上限 = 4×单次加载 ≈ 1.1s） | O1 |
| A5 切词 | 句子跨 VAD 边界 | **静音切点下**文本完整、无重复短语（主路径）；固定切点兜底时 300–400ms 重叠 + merge/polish 后无丢词（7.13：4/5 逐词一致；7.14 修正：固定切点+overlap 整体不稳，≤2/5 逐词一致，须避免切在词中） | O4 |
| A6 缓存命中 | 同音频重跑 | 第 2 次无进程启动（`cached=true`），耗时 <50ms | O5 |
| A7 降级 | 把 `funasr_bin` 指到不存在路径 | `probe` 报 nano/whisper/sapi 兜底或 `E_ASR_UNAVAILABLE`，**不伪造文本** | O6 |
| A8 串联 | 中文夹具跑 C5 | 返回 `segments` 均带 `translated`，条数一致 | C5 |
| A9 草稿上屏 | 7.18s 英文样例流式闭环 | 首版译文 ≤ 音频定稿点 + 1.0s 上屏（7.14：3.5s 定稿 → 4.25s），整句译完 ≤ 音频尾 + 1.0s（7.14：7.18s → 7.71s） | 流式/双轨 |
| A10 重译稳定 | 同一前缀连译 5 次 | temperature=0 时 5/5 相同（7.14：0.2 时仅 3 种，1 种×3 / 另 2 种×1）；7.15 跨句复验：4 同文句 temp 0 译文逐字一致 | MT 参数 |
| A11 连续流 | 5 句 × 7.176s + 1s 静音（long.wav） | 假句号全部拦截（7.15：10/10）、每句终版滞后 ≤1.0s（+0.79~+0.84s）、终版上屏早于下一句起点（无积压）、帧精确切窗后 5/5 gold | 流式/双轨 |

> A1–A3 可直接进 `asr.rs` 的 `#[cfg(test)]`（需夹具文件，走环境变量跳过）；A4–A8 为脚本级验证。
> 2026-12-19 23:30：7.10 原型已用**英文样例**等价验证 A1–A3（文本/时间轴/语种）与 A8 的串联。
> 2026-12-19 23:40：7.11 第二轮原型已执行 A4 / A6 / A7（A4 阈值修订后 PASS、A6 PASS、A7 PASS）。
> 2026-12-19 23:50：7.12 第三轮：F2 根因隔离确认（长音频批 VAD 尾裁 ~440ms），A5 overlap 实测（0ms 丢词、**400ms 推荐**；200ms 失分经 7.13 复算为尾裁噪声）。中文夹具落单测、流式定稿仍未验证。
> 2026-12-19 23:55：7.13 第四轮：A5 统一 15 词口径复算（400ms 4/5 满分）；merge+polish 实测（4/5 逐词一致）；LocalAgreement-2 定稿模拟（稳定前缀单调 15/15，首窗≥2.0s）。
> 2026-12-19 23:59：7.14 第五轮：**修正 A5 / O4 结论**——尾静音固定段尾精测（0–600ms 七档）显示固定切点下 overlap 整体不稳（≤2/5 逐词一致），根因是「切在词中 → 段尾/段首幻觉词」，overlap 改判为兜底而非默认；LSA→MT 端到端闭环：首版译文 4.25s 上屏、终版 7.71s（音频尾 +0.53s），A9/A10 新增。
> 2026-12-20 00:05：7.15 第六轮：5 句连续流（long.wav）跑通——静音确认句末拦住 10/10 假句号，每句终版滞后 +0.79~+0.84s、无积压，temp 0 下同文句译文逐字一致；**新发现 F6 切点毫秒级敏感**（头偏 12ms 即 gold→code，必须帧精确切窗）。
> 2026-12-20 00:10：7.16 第七轮：双通道调度原型（本地 Hy-MT3 + 在线 mock）14/14 PASS——路由/缓存键隔离/换 model 不串译/500 回退/429 熔断与冷却/超时切通道/换台在途丢弃/空项保留；**新发现 F7 连接被拒约 2.0s 才失败**（重试只对超时、连接层失败立即熔断）。

### 7.10 英文端到端最小原型实测（2026-12-19 23:30，已跑通）

原型脚本：`.workbuddy/tmp/asr-e2e/e2e_asr_mt.py`（单进程串联：SenseVoice `--srt --keep-tags` → 解析段/语种 → 起 `llama-server`（Hy-MT3）→ 用 FluxHub 同款批量请求体翻译 → 关服务）。
素材：SenseVoice 官方仓库 `example/en.mp3` → FFmpeg 转 16k 单声道 `en.wav`（7.18s）。

| 环节 | 实测 | 说明 |
|------|------|------|
| ASR wall | **0.63s** | compute 0.33s，加载占 47% |
| 识别文本 | `The tribal chieftain called for the boy and presented him with 50 pieces of gold.` | 与官方样例期望逐字一致 |
| 时间轴 | **800 → 7160 ms** | 真 VAD 时间轴（不是 `0/1000`） |
| 语种 | `lang="en"`，正文干净 | 标签 `<\|en\|><\|NEUTRAL\|><\|Speech\|><\|withitn\|>` 已按 C2 方式剥离 |
| MT 冷 | 0.34s | prompt 69 tok / completion 15 tok |
| MT 热 | **0.117–0.135s** | 3 次 |
| 端到端（热态单段） | **0.74s** | 与 7.3 的 1.2–1.8s 预算同向（单段无静音窗，更快） |
| 译文 | `部落首领召见男孩，并赠予他50枚金币。` | 准确 |
| 显存 | 1790 MiB（空载 427–448） | 与预算一致 |

**发现 F1（批量 n=1 时格式退化）**：`batch_probe.py` 实测 Hy-MT3 在**批量只有 1 句**时不返回 JSON 数组，直接给裸译文（n=2/4 均正常返回 `["…","…"]`，耗时 0.27s / 0.41s）。

- 影响：`bilingual.rs:667` 批量解析失败会走 `:698` 单句兜底 → **功能不破**，但每条单句批（片尾尾批、只有一句的字幕）会白丢一次批量请求（+0.3s 并打一行 `batch miss` 日志）。
- 建议：`texts.len()==1` 时直接走 `translate_remote` 单句路径（在 `bilingual.rs:667` 前加分支），或让 `parse_batch_reply` 在 `expect_len==1` 时接受裸文本。
- 另：同一句在 n=1/2/4 下译文用词略有差异（酋长/首领），属正常随机性（temperature 0.2 未动）。

**结论**：ASR→MT 英文端到端最小链路已通，全程本机无外网依赖，单段热态 0.74s、显存 1.79GB。

### 7.11 第二轮原型：O1 批调用 / O5 两级缓存 / O6 降级实测（2026-12-19 23:40）

原型脚本：`.workbuddy/tmp/asr-e2e/e2e_round2.py`（主测）+ `e2e_round2b.py`（两个补充实验）。
素材：`long.wav` = 5 × `en.wav` + 段间 1.0s 静音（39.9s）；`long_gap15.wav` = 段间 1.5s 静音（41.9s）。

**A4 / O1 · 长音频批调用（一次喂 39.9s，内部 VAD 切段）**

| 项 | 5× 单段调用 | 1× 批调用（39.9s） |
|----|-------------|--------------------|
| wall | 0.60–0.61s/次，合计 **3.02s** | **1.76s** |
| compute | 0.32–0.34s/次 | 1.51s |
| 模型加载 | ~0.28s/次（合计 ~1.39s） | 一次 ~0.25s，均摊 **0.050s/段** |
| 段数 | 5 | **5**（VAD 切段正确） |

- 批调用省 1.26s（42%），均摊加载 0.278s → 0.050s，O1 目标达成。
- A4 原定阈值「省 ≥1.5s」偏严：理论上限 = 4 × 单次加载 ≈ 1.1s，已修订为「均摊 ≤0.06s 且省 ≥1.0s」→ **PASS**。
- **F2 · 批调用的质量代价（新发现）**：批调用 5 段里 **2/5 把句尾 `gold` 识成 `code`**（3/5 正确、错误段交替出现），单段调用 3/3 正确。服务/日志口径：批调用 VAD 段尾固定比单调用早 **~460–470ms**（seg1 6720ms vs 单调用 7160ms），句尾词被切掉一截。把静音间隙从 1.0s 加到 1.5s **无改善**（仍 3/5、尾切 460–470ms）。→ **O1 必须与 O4（段边界 300–500ms padding/overlap）同时落地**，不能只开批调用；直播干流优先单段或加 overlap，长静音回填可批调用。

**A6 / O5 · 两级缓存（磁盘 JSON，键规则按 §7.8）**

| 缓存 | 键 | 二次命中 |
|------|----|----------|
| 转写 | `sha256(audio_sha256 ‖ model_id)` | **8.23ms**（5 段，命中 5/5） |
| 译文 | `sha256(norm(text) ‖ from ‖ to ‖ provider ‖ model)` | **17.19ms**（5 条，命中 5/5） |

- 均 <50ms 且不启动任何进程 → **PASS**；换 `model` 后键立即不同（隔离成立，修掉 §6「缓存键未含 model」隐患）。
- 译文键不含 endpoint 的取舍见 §6（约定换模型必须改 model 名）。

**多段批量 MT（n=5）与 F1 复核**

- 批量 5 段热态 **0.62s**（0.124s/段），单句 prompt 0.175s/句 → 批量约省 29%/句；5 段译文 5/5 正确（`酋长/首领` 用词随机差异照旧）。
- **F1 再次确认**：n=1 走批量体仍返回裸译文、无 JSON 数组 → 必须加 `texts.len()==1` 直走单句的分支（单句 prompt 实测 0.10–0.18s）。

**F3 · 偶发长停顿（新发现，llama-server 侧）**

第一轮 `n=1` 批量请求曾耗时 **22.476s**；服务日志：`prompt eval time = 22315.81 ms / 3 tokens`（`f_sim_best=0.957, f_keep=0.296`，slot 前缀缓存复用路径）。第二轮按「n=5 → n=1×3」重放**不可复现**（0.104–0.142s）。判断为 llama-server slot 前缀缓存复用的罕见病理停顿，非模型推理慢。→ 正式实现给 MT 请求设 **6s 超时 + 重试一次**；可选给 llama-server 加 `--cache-reuse 0` 验证是否消除。

**A7 / O6 · 降级链**

| 场景 | 实测 | 行为 |
|------|------|------|
| ASR 二进制缺失（指向不存在路径） | **0.54ms** 内 `FileNotFoundError` | 不伪造文本，上层转 `E_ASR_UNAVAILABLE` 或降级 nano/whisper/sapi |
| MT 服务停掉（terminate 后请求） | 2.0s 内 `URLError / WinError 10061` | 5 段原文仍在（ASR 与 MT 解耦，原文轨不塌） |

→ **PASS**，两条降级均无假文本，符合 §7.8 错误码约定。

**第二轮结论**：O1 / O5 / O6 原型级验证完成（A4 修订后 PASS、A6 PASS、A7 PASS），新增两条约束：**O1 必须配 O4，否则句尾丢词（F2）**（7.14 改判：O4 取「静音切点/批尾补尾确认」，overlap 非必需）；**MT 请求需超时重试兜底 slot 缓存偶发停顿（F3）**。**仍未验证**：流式定稿（LocalAgreement）、中文夹具单测、双通道调度/直播双轨/声音翻译编码。

### 7.12 第三轮：F2 根因隔离 + A5 overlap 实测（2026-12-19 23:50）

**F2 根因：长音频批模式 VAD 尾裁（已隔离确认，非 maxseg、非静音间隙）**

| 输入 | VAD 段（相对该切片） | 识别句尾 |
|------|---------------------|----------|
| `clip2_full.wav`（7.18s，long.wav 第 2 段原样抠出） | 800 → 7160 ms（6.36s） | `gold` ✅ |
| `clip2_vadtrim.wav`（5.91s，按批调用 VAD 边界 8980→14890 抠出） | 0 → 5890 ms | `code` ❌ |
| `clip1_full.wav` / `en.wav`（单文件） | 800 → 7160 ms | `gold` ✅ |
| `long.wav` 批调用 seg2 | 8980 → 14890 ms（段长 5.91s，相对段尾比单文件早 **~440ms**） | `code` ❌ |

- 结论：同一内容单文件 VAD 给 6.36s、长音频批模式给 5.92s，**批模式把段尾砍掉约 440–470ms**，句尾词被截半 → 偶然误识为形近词（gold→code）；抠掉尾巴后单独识别同样出 `code`，因果闭合。
- 已排除：`--vad-maxseg 15000` 无效（5 段边界与 `gold/code` 结果完全不变）；静音间隙 1.0s→1.5s 无效（见 7.11）。注：最后一段（seg5）只裁 40ms，原因未深究。
- **对 O1 的约束**：批调用输出**不能直接当最终原文上屏**。批调用只用于长静音回填/粗筛；最终段需按原音频补尾（`end + 400ms` 再确认，或自切片走 O4）。

**A5 / O4 overlap 实测（en.wav 在 5 个时间点强制切两半，单文件 VAD 识别，统计 15 个参考词的恢复数）**

| 切点 (s) | 0ms 重叠 | 200ms 重叠 | 400ms 重叠 |
|----------|----------|------------|------------|
| 2.6 | 14/15（丢 `called`） | 14/15（尾词 `co`） | **15/15** |
| 3.2 | 14/15（丢 `boy`） | 14/15（尾词 `co`） | **15/15** |
| 3.8 | 15/15 | 14/15（尾词 `co`） | 14/15（尾词 `co`） |
| 4.4 | 14/15（`presented`→`present`） | 14/15（尾词 `co`） | **15/15** |
| 5.0 | 15/15 | 14/15（尾词 `co`） | **15/15** |

- **0ms：2/5 满分，3/5 在边界丢词（`called` / `boy` / `present`）；200ms：0/5 满分，但 5 处失分全是句尾 `co`（尾裁噪声）；400ms：4/5 满分 15/15，唯一失分同为 `co`。**
- > 口径复算（见 7.13）：**边界丢词只在 0ms 出现**；「200ms 不够」在 15 词口径下证据不成立（其失分属 F2 同源尾裁，非边界）。O4 仍取 **400ms** 为保守默认（0ms 明确丢词、400ms 4/5 满分），overlap 阈值精测需用固定段尾的干净实验。
- > 另：参考句共 **15 词**（`The tribal chieftain called for the boy and presented him with 50 pieces of gold.`），上稿表格误标为 14，已按 15 词用 `SequenceMatcher` 匹配块统一复算。
- 典型例子：cut=3.2s，无重叠时 A 断成 `…called for the.`、B 从 `And presented…` 开始 → 丢 `boy`；加 400ms 后拼接恢复 15/15。
- 落地建议：**O4 默认 400ms（范围 300–500ms）**；overlap 必须配**词级合并去重 + polish**（见 7.13，不能简单拼接）；切点最好落在 VAD 静音点，固定切点仅在兜底时使用。
  - ⚠ **7.14 精测修正**：本条"默认 400ms"已被推翻——该结论是在**无 pad + VAD 尾裁**设置下得出（尾裁把不完整尾词直接裁掉，掩盖了幻觉）；补尾静音隔离变量后，固定切点 0–600ms 七档全部不稳（≤2/5 逐词一致）。**O4 改为：静音点切分为主，overlap 仅兜底**。

**第三轮结论**：F2 根因坐实（批模式 VAD 尾裁 ~440ms），O4 取 **400ms**（0ms 明确丢词、400ms 4/5 满分；200ms 失分经 7.13 复算为尾裁噪声、非边界丢词）；O1 使用边界收紧为"回填/粗筛，不直接上屏"。**仍未验证**：merge 去重实现效果、流式定稿（LocalAgreement）、中文夹具单测、双通道调度/直播双轨/声音翻译编码。

### 7.13 第四轮：merge 去重 + polish 规整 + LocalAgreement-2 定稿模拟（2026-12-19 23:55）

**A. 词级 merge + polish 实测（5 切点 × 3 重叠，同 7.12 的切法）**

合并规则（`round3_merge_lsa.py`）：
1. **词级对齐去重**：把 A 尾 k 词与 B 首 k 词归一化（小写、去标点）后比较，k 从 4 往下找最长相等；无完全相等时用 `difflib ratio ≥ 0.75` 的 fuzzy 兜底（容 1 个形近词）。命中后 B 去掉重复的 k 个首词再拼到 A 后。
2. **polish（标点/大小写规整）**：非末词的尾标点（`.!?`）去掉；句中被截断后残留的大写首词还原小写。

| 重叠 | 词级命中(平均/15) | 满分 5 次 | polish 后与参考完全一致 |
|------|------------------|----------|--------------------------|
| 0ms | 14.4 | 2/5 | 2/5 |
| 200ms | 14.0 | 0/5 | 0/5 |
| 400ms | **14.8** | **4/5** | **4/5** |

- merge+polish 的必要性：本轮 5 个 400ms case 中 A 尾多以 `…called for.` 收尾、B 以 `the boy…` 开头，**直接拼接虽无重复词但会留下残句号（`called for. the boy`）**；merge 的作用是当 A 尾落在完整词内时对齐去重（防重复短语），polish 去残句号 / 还原小写后文本与参考**逐词一致（4/5）**。
- 唯一 14/15（cut=3.8、400ms）：B 段尾词被 VAD 裁成 `co`（F2 同源），**不是 merge 或 overlap 的缺陷**；200ms 的 5/5 失分同样是 `co`。
- 本轮**未能**测出 200ms 与 400ms 在边界完整性上的差别（两者都保住边界）；重叠阈值精测需固定 B 段尾（不让尾裁干扰）单独做（→ 已于 7.14 完成，结论推翻"400ms 默认"，见下）。
- 落地：merge+polish 是约 40 行纯文本函数（输入 A/B 文本、输出 merged），**可脱离 ASR 单测**（给定两串文本断言合并结果），无需夹具音频。

**B. LocalAgreement-2 流式定稿模拟（en.wav，前缀窗口 1.5s 起、步长 0.5s、共 12 窗）**

模型：窗口 `[0, t_i]` 逐次识别得假设 h_i；比较相邻假设的**词级最长公共前缀** LCP(h_{i-1}, h_i)，把已一致的前缀词"定稿冻结"。

| 窗口 t(s) | 假设（截断） | LCP(prev,cur) | 稳定前缀词数 |
|-----------|--------------|---------------|--------------|
| 1.5 | `Theyre.` | — | 0 |
| 2.0 | `The tribal.` | 0 | 0 |
| 2.5 | `The tribal chiefton.` | 2 | 2 |
| 3.0 | `…chieftain called for.` | 2 | 2 |
| 3.5 | `…the boy.` | 5 | 5 |
| 4.0 | （同 3.5） | 7 | 7 |
| 4.5 | `…and presented.` | 7 | 7 |
| 5.0 | `…him with.` | 9 | 9 |
| 5.5 | `…50.` | 11 | 11 |
| 6.0 | `…pieces of.` | 12 | 12 |
| 6.5 | `…gold.` | 14 | 14 |
| 7.0 | 全句 | 15 | **15/15** |

- **稳定前缀单调 0→15，全程无回退**；最终定稿文本与离线全量识别逐词一致（15/15）。
- **抗抖动生效**：t=2.5 的错拼 `chiefton` 在 t=3.0 被纠正为 `chieftain`，因 LCP 仅 2 词，`chiefton` 从未进入定稿；若直接显示逐窗假设，用户会看到 `Theyre.` → `The tribal.` → `chiefton` 两次改写（都集中在 t≤3.0 的前 3 窗）。
- **定稿提前量**：首词（The tribal）在 t=2.5s 定稿；全句 15 词在 t=7.0s 定稿（音频 7.18s，提前 0.18s）。按 0.5s 窗步长量化，**词级定稿延迟约 0.4–1.0s**（匀速词尾估算），符合"下一窗口确认后定稿"的机制。
- **最小窗口约束**：t=1.5s 窗口过短，识别退化为 `Theyre.`（垃圾假设）→ **流式首窗 ≥ 2.0s**，不足则不出假设、不上屏。
- 成本：本轮 `--vad` 逐窗调 CLI 约 0.6s/窗（12 窗≈8s），仅证明算法与效果；直播落地需常驻流式/批量窗口（O1）承载，不能逐窗起进程。

**第四轮结论**：O4 的落地闭环补齐——**400ms overlap + 词级 merge + polish → 4/5 与参考完全一致**（失分属 F2 尾裁）；LocalAgreement-2 模拟验证**稳定前缀单调无回退、逐窗抖动被挡住、全句 15/15 定稿**，首窗最小 2.0s。**仍未验证**：中文夹具单测、双通道调度、直播双轨编码、声音翻译、在线免费模型真 Key。
> ⚠ 7.14 精测修正：「400ms 4/5」只在无 pad 设置下成立，固定切点+任何 overlap 整体不稳；overlap 改为兜底参数。LocalAgreement-2 结论不受影响，且 7.14 已把它接上 MT 跑通端到端。

### 7.14 第五轮：overlap 精测（修正 O4 结论）+ LSA→MT 端到端闭环（2026-12-19 23:59）

**A. overlap 阈值精测（固定段尾 = 尾补 700ms 静音，隔离 F2 尾裁变量）**

设计：`round4_overlap.py` 把 en.wav 在 5 个切点 c ∈ {2.6, 3.2, 3.8, 4.4, 5.0}s 切两段 A=[0, c+ovl]、B=[c-ovl, dur]，每段**尾部补 700ms 静音**再识别（让 VAD 去裁静音，而不是裁掉半截词尾），ovl ∈ {0,100,…,600}ms。对照组：整段+700ms 静音识别结果与参考 15 词**逐词一致**，说明补静音本身无害。

| 重叠 | 逐词一致(EXACT) | 覆盖 15/15 | 含重复词(>15 词) | 平均词数 |
|------|-----------------|------------|-------------------|----------|
| 0ms | 2/5 | 4/5 | 2/5 | 15.6 |
| 100ms | 2/5 | 4/5 | 2/5 | 15.4 |
| 200ms | **0/5** | 0/5 | 2/5 | 15.8 |
| 300ms | 2/5 | 2/5 | 0/5 | 15.0 |
| 400ms | 1/5 | 2/5 | 1/5 | 15.8 |
| 500ms | **0/5** | 0/5 | 3/5 | 17.6 |
| 600ms | 1/5 | 4/5 | 3/5 | 18.0 |

（口径：`覆盖 15/15` 是 SequenceMatcher 匹配块计数，重复词也计分；`逐词一致` 才是严格标准，以它为准。）

- **核心现象 1 — 段尾幻觉**：A 段尾部落在词中间时，SenseVoice 不再"截断"，而是**脑补一个完整词**：`called for help.`（原 called for the）、`for the bomb.`（for the boy）、`called for the court.`、`him with children.`（him with 50）、`with 50 people.`、`him with faith.`。7.12/7.13 没看到是因为无 pad 时 VAD 尾裁把半词直接裁掉了。
- **核心现象 2 — 段首幻觉**：B 段从词中间起播，头部出现 `oAnd presented…`、`Ened him with 50`、`Enentter him with 50`、`Resented him with 50`、`Himm with 50 pieces`、`Tin called for the`。
- **核心现象 3 — overlap 越大越糟**：两端"半词"同时进入识别，文本 merge 对不齐的错词就残留；词数随 overlap 膨胀（500ms 17.6、600ms 18.0，出现 `…called for the and called for the boy…` 这类重复）。0ms 的 4/5 覆盖只是切点恰好落在词边界，不是 overlap 的功劳。
- **结论（推翻第三/四轮的"400ms 默认"）**：固定切点下，**没有任何 overlap 值能可靠修复"切在词中"**——它只是把"丢词"换成了"错词/重复"。可靠性来源是切点位置，不是重叠量：
  1. **主路径：切在 VAD 静音点/句边界**（真实直播有 800ms 静音窗可切；O1 批调用自带 VAD 段边界），此时不需要 overlap；
  2. **固定窗（流式全量前缀）**：用 LocalAgreement-2 只取相邻假设一致前缀，尾词幻觉被 LCP 挡掉（7.13 已验证 `chiefton` 被挡）；
  3. **仅兜底**：段已被切开且无法重切时，才用 300–400ms overlap + 词级 merge + polish（7.13 的 4/5 是"切点运气好"的上限，不可当默认）。
  - 参数表已同步：`段边界重叠` 默认改 **0（静音切点）**，兜底 300–400ms。

**B. 端到端闭环：LocalAgreement-2 定稿 → 触发送译 → 译文上屏（Hy-MT3，FluxHub 现有 OpenAI 批量格式）**

设计（`round4_e2e.py`）：en.wav 前缀窗口 2.0s 起、0.5s 步长、共 11 窗；每窗实跑 ASR 并计时；LSA 冻结稳定前缀（`agreed = max(agreed, LCP(prev,cur))`）；触发规则 =「稳定词比上次送译多 ≥4 词」或「稳定前缀以 `. ! ?` 结尾」；每次把**整个稳定前缀**作为单元素 JSON 数组送 `/v1/chat/completions`（system 与 `translate_online.rs` 的 `openai_batch_body` 相同，temperature 0.2）。上屏时刻 = 窗口音频位置 + ASR 实测耗时 + MT 实测耗时（乐观估算，不计排队）。

| 版本 | 触发 | 音频定稿点 | 稳定词数 | ASR | MT | 上屏时刻 | 译文 |
|------|------|-----------|----------|-----|-----|----------|------|
| v1 | +5 词 | 3.5s | 5 | 0.44s | 0.31s | **4.25s** | 部落酋长呼吁 |
| v2 | 句末标点（误） | 4.0s | 7 | 0.43s | 0.10s | 4.53s | 部落酋长叫那个男孩。 |
| v3 | +4 词 | 5.5s | 11 | 0.48s | 0.12s | 6.11s | 部落酋长叫来男孩，递给他 |
| v4 | +4 词 | 7.0s | 15 | 0.58s | 0.13s | **7.71s** | 部落首领叫来男孩，递给他50枚金币。 |

- **时间**：首版草稿译文在音频 3.5s 处定稿、**4.25s 上屏**（滞后 0.75s）；整句终版 7.0s 定稿、**7.71s 上屏**（音频尾 7.18s 之后仅 +0.53s）。11 窗 ASR 实测 0.42–0.58s/窗（含每窗 ~0.3s 进程启动），与 0.5s 步长基本持平，逐窗起进程几乎顶满 → 落地仍必须常驻/批窗口（O1）。若叠声音翻译，终版 TTS 再 +0.3–0.5s，整句回放结束约 8.2–8.7s，与 7.3 的 1.2–1.8s 预算不矛盾（7.3 的 1.2–1.8s 是"VAD 800ms 静音确认 + 稳态推理"口径，流式草图靠 LSA 提前拿分）。
- **译文漂移**：4 版里 3 次改写（酋长→首领、呼吁→叫→叫来、递给他→…50枚金币）。5 词的 `called for` 译成「呼吁」是半句歧义，属草稿噪声；v4 与首轮整句直译「部落首领召见男孩，并赠予他50枚金币。」用词不同但均正确。→ 草稿行必须标"草稿"且**整行可替换**（stream revise），不能把增量片段拼成终稿：B2 实测碎片拼接得「部落酋长叫男孩来并给他献上50块黄金」（语法通顺但酋长/首领、黄金/金币、献上/递给全不统一），整段重译才得「部落首领叫来男孩，递给他50枚金币。」
- **句末标点误触发（v2）**：t=4.0 的窗口假设在 `boy.` 收尾（窗口尾假句号，句子实际未完），白做一次请求并产生一次改写。修正：**句末标点触发必须叠加"窗口尾检测到 ≥400ms 静音"或"下一窗仍以该标点收尾"**；中间只按词数阈值（+4/+5 词）刷草稿。
- **F1 复现 5/5**：本轮 5 次单句请求（n=1 数组）全部返回裸译文、全部走 `raw` 兜底 → 流式实现必须 `texts.len()==1` 直走单句（已在 F1 记）。
- **温度稳定性（A10）**：同一整句连译 5 次——temperature 0.2 得 3 种不同译文（首领/酋长、叫来/召见、递给他/给了他；分布 1/3/1），temperature 0 得 1 种×5 次。流式会对同一前缀反复重译，**MT temperature 应设 0**（现 `openai_batch_body` 为 0.2，落地时改为 0 或配置项）。

**第五轮结论**：① O4 改判——**静音切点切分为主，overlap 仅兜底**（固定切点 0–600ms 全部不稳，根因 F4 幻觉词，不是重叠不够）；② LSA→MT 端到端跑通：**首版草稿 4.25s 上屏、整句终版 7.71s 上屏**（A9 达标），草稿需整行替换；③ 句末触发要加静音确认（F5），MT 重译设 temperature 0（A10）；④ F1 在单句路径 5/5 复现，落地必修。**仍未验证**：中文夹具单测、多句连续流（long.wav 全链路）、双通道调度、直播双轨编码、声音翻译、在线免费模型真 Key。

### 7.15 第六轮：5 句连续流 + 静音确认句末 + F6 切点毫秒敏感（2026-12-20 00:05）

**A. 多句连续流（long.wav：5 句 × 7.176s + 句间 1.0s 静音，总 39.88s）**

设置（`round5_multiseg.py`）：
- **帧精确切窗**：每句块 130816 帧（114816 语音 + 16000 静音 = 8.176s），窗口 `[块起点, 块起点 + t]` 用整数帧；每句 12 窗：2.0s 起 0.5s 步长到 7.0，再加 7.176s 尾窗。
- **触发（F5 修正版）**：草稿 = 稳定词比上次送译多 ≥4；句末 = 稳定前缀以 `. ! ?` 结尾 **且**（窗口尾静音 ≥400ms **或** 已到句尾）；带标点但尾静音不足的记为「假句号拦截」。
- **MT 单句直走**（`openai_body` 格式，即 F1 的 `texts.len()==1` 修法），temperature 0；上屏时刻 = 块起点 + 窗口时刻 + ASR 实测 + MT 实测（乐观，不计排队）。

| 句 | 窗 | 草稿版 | 拦截假句号 | 终版定稿(rel) | 上屏(rel) | 滞后(相对语音尾 7.16s) | 终版译文 |
|----|----|--------|-----------|---------------|-----------|------------------------|----------|
| 1 | 12 | 3 | 2 | 7.176s | 7.95s | +0.79s | 部落首领召见男孩，并赠予他50枚金币。 |
| 2 | 12 | 3 | 2 | 7.176s | 7.96s | +0.80s | 同 |
| 3 | 12 | 3 | 2 | 7.176s | 7.96s | +0.80s | 同 |
| 4 | 12 | 3 | 2 | 7.176s | 7.95s | +0.79s | 同 |
| 5 | 12 | 3 | 2 | 7.176s | 8.00s | +0.84s | 同 |

- **静音确认生效**：10/10 假句号被拦——每句 2 次：t=4.0 的 `…for the boy.`（尾静音 0–21ms）与 t=7.0 的 `…of gold.`（尾静音 9–25ms），均因「有标点但尾静音 <400ms」不判句末，到 7.176s 尾窗走「到达句尾」分支才定稿。第五轮 v2 的误触发（4.0s 白送译一次）不再出现。
- **代价**：终版定稿由第五轮 7.0s 顺延到 7.176s（+0.18s），上屏 7.95 vs 7.71s；换来不再在假句号处输出错误终版。可选加速：`t≥7.0 且 15/15 词带标点 + 下一窗仍同`（两窗确认）可提前放行，约省 0.18s；落地时由真 VAD 的 800ms 静音窗给出句末确认。
- **无积压**：5 句终版上屏 7.95–8.00s 全部早于下一句块起点（8.176s）→ 1.0s 句间静音吸收了 ASR 0.35–0.63s/窗（均值 ~0.50s）的抖动，管线跟得上；若句间静音 <0.8s 或单窗 >0.6s 才开始堆积。
- **译文稳定**：5 句同文，temp 0 下终版译文 **1 种 × 5**（逐字一致）→ A10 跨句复验。草稿链与第五轮一致：5 词「部落酋长呼吁」（4.06s）→ 9 词「部落首领呼唤男孩，并呈现」（5.64s）→ 14 词「部落首领叫来男孩，递给他50块」（7.21s）→ 终版（7.95s）。
- 请求 20 次（4/句：3 草稿 + 1 终版）；词间停顿尾静音 0–147ms、句末尾窗 185–201ms（en.wav 尾部只自带 20ms 静音，所以「400ms 确认」在 en.wav 上只拦截句中）；真实直播的句末由 VAD 800ms 静音窗给出，规则等价。

**B. F6 · 切点毫秒级敏感（本轮先踩坑后定位）**

- 初版脚本用 `PERIOD=8.18s`（浮点秒）切长流 → 第 4 句起点偏 **12ms**（192 帧）：整句被识别成 `…50 pieces of code.`，译文「50段代码」，5 句译文 1 异 4 同，一度误判为「长流也发生 F2 尾裁」。
- 帧精确归因（`round5b_code.py`）：long.wav 5 份与 en.wav **逐字节一致**（各 114816 帧；周期 130816 帧 = 8.176s，不是 8.18s）。帧精确切 → 5/5 `gold`；**仅头偏 +192 帧（12ms）→ `code`**（句 1、句 4 均复现）；+160 帧（10ms）/+240 帧（15ms）→ `gold`（非单调）；尾切 -20ms → `gold`；尾补 700/1000ms 静音 → 仍 `code`（排除尾裁）。
- 结论：SenseVoice 对切点落在起始音素附近的声学扰动极敏感。**落地要求：所有切片用整数帧/样本索引**（`(ms*sr+500)/1000` 或 VAD 样本偏移），禁止秒浮点×采样率截断（8.18 vs 8.176 的 12ms 就足以翻转 gold/code）。同时给 F2 的「批调用 code」补了另一可能来源：尾裁 440ms + 切点偏移叠加，7.12 的 5.91s 切片隔离未必是单一因素。
- 修正后重跑：5/5 `gold`，5 句终版译文 1 种 × 5。

**第六轮结论**：① 5 句连续流跑通：每句 12 窗 / 3 草稿 + 1 终版 / 终版滞后 +0.79~+0.84s / 无积压，直播双轨的端到端时序成立；② 静音确认句末 10/10 拦截假句号，代价 +0.18s；③ temp 0 跨句译文一致（A10 复验）；④ 切窗必须帧精确（F6）。**仍未验证**：中文夹具单测、双通道调度、直播双轨编码（`live_bilingual.rs`）、声音翻译、在线免费模型真 Key。

### 7.16 第七轮：双通道调度原型（本地 Hy-MT3 + 在线 mock，2026-12-20 00:10）

**A. 原型与设置**

- 本地通道：真实 Hy-MT3（`127.0.0.1:8080`，单句 `openai_body` 格式、temperature 0、6s 超时）。
- 在线通道：`mock_online.py`（`127.0.0.1:8090`，OpenAI 兼容 `/v1/chat/completions`），ok 模式延迟 250ms 返回 `〔在线〕`+原文（用于区分来源），可注入 `fail500 / rate429 / slow / hang / empty / badjson`；**只验证调度（路由/超时/熔断/兜底/缓存/代次），不验证真实模型质量**（真实在线 Key 仍未申请）。
- 路由器（`round6_dual.py`，对齐 §9.2）：缓存优先（key = `sha256(原文‖en→zh‖backend 名‖model)`，两通道共用同一个缓存池）→ 场景路由（live: local→online；movie: online→local）→ 失败切另一通道 → 双失败 `degraded` 保留原文；本地超时重试 1 次（F3），**仅超时才重试**；连续 3 次失败熔断，冷却后半开（测试把冷却缩到 0.6s）；代次 `gen != current_gen` 的在途响应丢弃且不写缓存；force 模式只走指定通道。

**B. 实测矩阵（T1–T13，14/14 PASS；`.workbuddy/tmp/asr-e2e/round6_dual.json`）**

| # | 用例 | 注入/条件 | 结果 | 耗时 |
|---|------|-----------|------|------|
| T1 | 直播 → 本地（真实 Hy-MT3） | live，auto | `local-hymt3`，译文「大家早上好。」 | **68ms** |
| T2 | 同句二次请求 | live，auto | 缓存命中，0 推理 | **0ms** |
| T3 | 电影 → 在线（mock） | movie，auto | `online-mock`，`〔在线〕Good evening, everyone.` | 260ms |
| T4a/b | 换 `model` 名（共享缓存池） | 本地/在线各推一次 | 均不命中、重新推理（不串译文）；在线 mock 调用数 +1 | 59ms / 254ms |
| T5 | 在线 500 → 回落本地 | movie，`fail500` | `local-hymt3`「感谢观看。」（在线 2ms 快速失败 + 本地 69ms） | 71ms |
| T6 | 在线 429 连续失败 → 熔断 | movie，`rate429`×4 | 前 3 次：online 失败→local，第 3 次后熔断；第 4 次 `breaker_open` 直接 local（mock 调用数停 3）；冷却 0.6s 后恢复 online（calls=4） | 153ms / 条 |
| T7 | 本地不可达 → 直播回落在线 | 本地 endpoint 指向无监听端口 | `online-mock`；连接拒绝 2056ms + 在线 252ms（**不重试**） | **2308ms** |
| T8 | 双通道不可达 → 降级 | 两个 endpoint 均无监听 | `degraded`，保留原文（连接拒绝 2041ms + 在线超时 1501ms） | 3542ms |
| T9 | 在线超时 → 切本地 | movie，`slow` 3000ms，在线超时 1.0s | 1 次尝试即切 `local-hymt3`「这条线来自在线频道，慢慢。」 | **1120ms**（1006+114） |
| T10 | 本地超时 → 重试 1 次 → 降级 | 本地 `slow` 2500ms，超时 0.8s | `local-hymt3` 超时 ×2（816+810ms）→ 另一通道超时 → `degraded` | 2440ms |
| T11 | 换台代次隔离 | movie 在线 900ms 在途，t=250ms 时 gen 1→2 | 返回 `discarded`、不写缓存；之后 gen=2 重发重新调用（mock calls 1→2） | 903ms |
| T12 | 批量空项保留 | `["Hello world.", "", "   ", "Good night."]` live | 空串/空白 `kept_empty` 不调后端；有效项→本地「你好，世界。」「晚安。」；缓存 +2 | 2 次调用 |
| T13 | `force=online` 但 500 | live + force | 不回退，直接 `degraded` | 2ms |

**C. F7 · 本机"连接被拒绝"要 ~2.0s 才失败（本轮新发现）**

- 裸测：`127.0.0.1:8099`（无监听）`socket.create_connection` 连续 4 次 **2037–2059ms**，`urllib` 2 次 2082 / 2043ms 才抛 `ConnectionRefused`；有监听端口 1ms；HTTP 500 返回仅 2ms。即失败类型里只有「连不上」是秒级代价，且**每次连接都要重付**（不是首次特例）。
- 影响：「失败才回退」不是零成本——本地 llama-server 没起时，每句先等 ~2s 才切在线；若按 F3 不分错误地重试一次会翻倍到 ~4.1s（T7 初版实测 4337ms；改为仅超时重试后 2308ms）。「连续 3 次失败再熔断」意味着前 3 句各损 ~2s；双失败要 ~3.5–5.6s。
- 落地要求（§9.2 规则 3 修订）：
  1. **重试只针对超时**（`TimeoutError`）；连接拒绝、HTTP 4xx/5xx 立即换通道（T7：4337 → 2308ms）；
  2. **连接层失败立即打开熔断**（不等 3 次），冷却 10–30s；HTTP 429/5xx 失败仍计数到 3 次再熔断（429 若带 `Retry-After`，冷却不小于该值）；
  3. **后台异步探活**（独立任务每 5s `GET /health`，只更新健康状态，不放在请求路径上同步探测——否则探活自己也要 ~2s）；
  4. 直播主本地：本地不可达时第 1 句付一次 ~2s 后走在线，冷却期内后续句直接在线（250ms 级）；
  5. 超时预算分场景：直播兜底走在线时超时 1.2–1.5s（T9：1.0s 超时 + 本地 114ms = 总 1.12s）；电影在线预译非阻塞可放宽到 6–10s；本地 F3 超时 6s，**直播路径首次超时即切在线、电影/离线才重试一次**。

**D. 其他实测结论**

- **缓存键隔离有效**：key 含 backend 名 + model 名，换 model 后本地/在线均重新推理（T4）；两通道共用同一缓存池但不会误命中，也不会拿旧模型译文。
- **代次隔离（§9.2 规则 4）有效**：在途响应返回时 `gen` 已变一律丢弃**且不写缓存**（否则换台后同文/相似句会读到旧译文）；落地在 `backend_router` 返回前做 `gen == current_gen` 校验。
- **部分成功（§9.2 规则 5）**：空串/纯空白不送后端、原样保留、不占缓存；有效项正常翻译（T12）。
- **force 模式**：用户强制 local/online 时失败直接 `degraded`，不偷偷换通道（T13）；只有 auto 才回退。
- 在线 500/429 都是毫秒级快速失败（mock 立即返回）；真实网络下还要叠加 RTT，故直播主轨仍应以本地为主。

**第七轮结论**：① 双通道调度的全部规则在原型级跑通（14/14 PASS）：场景路由、共享缓存池 + 键隔离、换 model 不串译、失败回退、熔断/冷却/半开、超时切通道、换台代次丢弃、空项保留、force 不回退；② **F7**：本机"连接被拒绝"约 2.0s 才失败 → 重试只对超时、连接层失败立即熔断、后台异步探活、直播在线超时 1.2–1.5s；③ 本机热态：本地 68ms/句、在线 mock 250ms/句、缓存命中 0ms。**仍未验证**：真实在线 Key 的质量与延迟（本轮在线是 mock）、中文夹具单测、直播双轨编码（`live_bilingual.rs`）、声音翻译编码。

### 7.17 第八轮：落地前接口核查 + VAD 切点 / mask-k 开窗口优化（2026-12-20 07:00）

目标：找出「设计 → 可编码」之间没被原型覆盖的接口约束，并验证 C4 能否用 VAD 切点替代 7.15 的每句 12 窗全扫。仍只跑 `.workbuddy/tmp/asr-e2e/` 原型（`round7_vad.py`、`round7b_mask.py`）+ 改本文，不改 FluxHub 代码、不发版。

**A. 两条落地阻塞（F8 / F9，详见 §6）**

| 编号 | 核查位置 | 事实 | 对设计的约束 |
|---|---|---|---|
| F8 | `net_transport.rs:396` → `:236`；`translate_online.rs:214/246` | WinHTTP 超时硬编码 `(6000, 8000, 8000, 20000)` ms，无超时入参，错误仅 `Result<String,String>` | §9.2 场景超时 / 仅超时重试 / 连接层立即熔断、F3 的 6s 超时都表达不了；需 `post_json_timed` + `TranslateError` 前置改造（**批 1.5 / 0.6.55 已解除；批 2 / 0.6.56 已消费**） |
| F9 | `seam/asr.rs:16-22`、`s7_asr.rs:116`、manifest `slice_s`、`asr.rs:94/782` | 切片 2–4s 契约钉死在 5 处（含内核单测与错误文案） | C4 不能靠放宽 `slice_s` 实现；走路线 A（壳层 `asr_stream` + `--srt` 批窗口，内核零改动） |

**B. VAD 切点原型（`round7_vad.py`，long.wav 39.88s）**

全文件 `--srt --keep-tags` 一次 **1.838s** 出 5 段：`800→6720 / 8980→14890 / 17150→23070 / 25330→31250 / 33510→39860` ms；相邻间隙全部 **2260ms**（≥400ms 静音确认）；`ms*16000/1000` 全为整数帧（天然满足 F6）。

| 做法 | 逐词一致 15/15 | 说明 |
|---|---|---|
| 直接用 SRT 粗文本上屏 | 3/5 | 段 2/4 尾词 `gold`→`code`（F2 尾裁 ~440ms） |
| 按 VAD 段帧精确切片、独立识别（左0/右0ms） | 3/5 | 与粗文本同因 |
| 左0/右400ms | **4/5** | 尾 pad 非单调：0/200/700ms 均 3/5 |
| 左100ms / 任意右 pad | 0–1/5 | **F6 在 VAD 段上复现**：起点偏 100ms 整句翻 `code`，禁止左 padding |

结论：**VAD 切点只能用于时间轴与粗筛，不能用于文本定稿**（与 F2 的 O1 约束一致）；段起点必须严格用 `start_ms` 换算的样本索引，不加左 padding。每句独立识别 0.58–0.65s，5 句合计 2.9s + 批 SRT 1.84s。

**C. mask-k + 尾部确认窗：C4 的最优开窗口策略（`round7b_mask.py`，纯离线重放 7.15 的真实 `hyp`）**

把 §10.3 的 mask-k 与 B 的粗文本结合：粗文本丢掉尾部 k 词后前缀 **5/5** 逐词一致（k=3 保留 12 词、k=5 保留 10 词、k=7 保留 8 词；k=0 仅 3/5）。尾部窗 6.5 / 7.0 / 7.176s 的实际 LCP 均为 **15/15**，据此重放 LSA-2 与静音确认规则：

| 策略 | 每句 ASR 窗数 | 5 句合计 | 草稿 | 终版 15/15 |
|---|---|---|---|---|
| 7.15 全扫 | 12 | 60 | 3/句，首版 3.5s | 5/5 |
| 尾部确认（起点 ≥6.5s） | **3** | **15** + 1 次批 `--srt` | 1/句 | 5/5 |
| 尾部确认（起点 ≥7.0s） | 2 | 10 + 1 | 1/句 | 5/5 |

推荐 **批窗口 `--srt` 粗筛 → mask-k=3~5 的冻结前缀先上屏 → 仅在段尾开 2–3 个前缀窗做 LSA-2 + 静音确认 → 末窗强制定稿**：ASR 调用降 **75%**（60→15），终版滞后不变（+0.79~+0.84s），末窗取帧精确 `VAD end_ms + ~456ms`（F2 尾裁 440ms + 确认窗），粗文本尾词永不直接送译。注：C 是重放已保存的真实假设序列（尾部窗 LCP 实测 15/15），不是重新识别；落地时仍需在真机流式路径复验。

**第八轮结论**：落地顺序新增「批 1.5 传输层前置」与「C4 路线 A」；C4 的开窗口成本从 12 窗/句降到 3 窗/句且终版时延不变，为 `backend_router.rs` 的场景超时（F8）与 `asr_stream` 的批窗口（F9）给出可编码路径。**0.6.55 已落地批 1.5**（并补 F10 应用层 watchdog 与前端入口）。**仍未验证**：真机流式 C4、在线真实 Key、`live_bilingual.rs`、声音翻译。

### 7.18 第九轮：0.6.56 落地状态复核与架构性约束（2026-12-20 07:30）

**A. 原型与设置**

0.6.55（批 1.5）与 0.6.56（批 2）落地后，剩余批次（批 1 `live_bilingual.rs`、C4 `asr_stream`、批 5 声音翻译）不再是「传输层能不能表达」的问题，而是**壳内编排缝怎么收口**的问题。本轮逐行复核 0.6.56 代码，并用纯离线模拟 `.workbuddy/tmp/asr-e2e/round9_arch.py`（结果 `round9_arch.json`）量化 4 处约束；不改 FluxHub 源码、不发版。夹具沿用 7.15 的 5 句连续流（39.88s、每句 7.176s + 1s 静音）。

**B. 约束清单（F11–F15，均带代码位置与量化影响）**

| # | 代码位置 | 约束 | 量化影响 |
|---|----------|------|----------|
| F11 | `bilingual.rs:47/432`（`GEN` + `stop`）、`backend_router.rs` 的 `Inner.gen` / `RouteRequest.gen` / `bump_gen`、未来 `live_bilingual.gen` | **代次三源不同步**：换台只由其中一个 `bump`，另两处不感知；`bilingual` 的 `stop` 与 router 无联动，`cache_insert_if_gen` 与 `sub-reload` 各自判 | 换台在途 2 句 → 旧译文写缓存 **2** 次、旧 `sub-reload` **2** 次、旧 MT 事件 **2** 个；单源后 **0 陈旧 / 2 次 discarded** |
| F12 | `engine.rs:22/24`（`NATIVE_EVENT` / `emit`）、`main.rs:43/64/97`（单频道 `{topic,payload}` 同步序列化；`host_command(async)` 只保证命令在工作线程）、`player.rs:1192`（`bilingual_ctx()` 的 `Arc<Mutex<File>>` IPC） | **事件单频道、无背压 / 无代次 / 无 topic 白名单**：段事件若直接 emit 会与 `source` / `player` / `subtitle` 事件混流，`emit` 是同步序列化到 WebView2 | 39.88s 连续流：200ms 分片心跳 **199** + 段事件 **20** + MT **10** + 状态 **5** = **234** 次 emit（5.87/s）；走内部通道只 **5** 次（**−97.86%**） |
| F13 | `net_transport.rs` `post_json_deadline` 的 `DEADLINE_INFLIGHT >= 8` 分支返回 `HttpError::Timeout("在途翻译请求已达 8 路上限")`；`backend_router.rs::fail_kind` | **在途上限错误被当成真超时**：`FailKind::Timeout` 触发 movie 重试 + `failures+1`，但它既不是网络超时也不该计入熔断；F10 的超时工作线程在 watchdog 返回后仍占名额（WinHTTP 同步 receive 不可取消） | 8 路饱和 + 10 句：movie **20** 次尝试 / **20** 个假超时 / **10** 次无效重试；live **10** 次 / **10** 次误计 breaker；归为 Busy 后 **10** 次、0 重试、0 误计 |
| F14 | `asr.rs::TR_CACHE`（`OnceLock<Mutex<HashMap>>`，无 LRU/落盘）、`backend_router.rs::Inner.cache`（LRU 2048） | **两份译文缓存互不感知**：`asr_translate_file` 与 `translation_route` 命中不同池，同文两次推理、双份驻留，且键公式已分叉（router 多一个 backend 名） | 20 句（15 不同）：独立池 **30** 次推理 / **2** 池 / **30** 条驻留；统一后 **15** 次 / **1** 池 / **15** 条 |
| F15 | `tts.rs` `Runtime{child,text_file,voice,rate,chars,started_ms}` / `reap_locked` 轮询 / `speak_script` 同步 `Speak()` 在 PowerShell 子进程；`player.rs` `EngineCommand::Volume` + 10Hz 快照泵 | **声音翻译缺队列与 ducking 恢复态**：无「只接 final」「单句合成」「原音量→降→播→升」状态机，异常/换台/`tts_stop` 无强制恢复，可能永久低音量 | 设计项（见 D5），无运行原型；批 5 必须显式收口 |

**C. 优化决策（D1–D6，全部落在壳层，内核 seam / manifest 零改动）**

- **D1 · 单一代次源（修 F11）**：`live_bilingual.rs` 持有唯一 `Arc<AtomicU64> LIVE_GEN`，换台/停播 `bump`；`RouteRequest.gen` 从它取，`bilingual.rs` 的 `GEN`/`stop` 改为读同一源；ASS `sub-reload` 下发前在 worker 内做 `gen == LIVE_GEN` 校验。`backend_router::bump_gen` 降为运维复位命令，不进正式路径。
- **D2 · 内部事件通道 + 契约收窄（修 F12）**：段/MT/分片事件走 `asr_stream` → `live_bilingual` 的 `mpsc::sync_channel(64)`（草稿 `try_send` 满则丢最旧，**final 必达**），一律不 emit；ASS 注入复用 `player::bilingual_ctx()` 的 IPC 写端（与 `bilingual.rs` 同款，不新增 mpv 命令）；只有状态/错误/三态按钮 emit，envelope 增加 `gen` 字段并加 topic 白名单（`asr.state` / `mt.state` / `live.error`），前端按 gen 丢弃。实测 emit 次数 **234 → 5**。
- **D3 · `Busy` 错误变体（修 F13）**：`HttpError` 增 `Busy(String)`；`post_json_deadline` 的在途上限改回 `Busy`，`fail_kind` 归为不可重试、不计 `failures`、不开熔断，直接换通道 / degraded；`translation_status` 暴露 `inflight` 计数。**（0.6.60 已收口**：watchdog 超时即由 `CancelToken::cancel()` 跨线程关闭请求句柄，工作线程立即退出 Drop `InflightGuard` 归还配额，不再有在途残留线程。）
- **D4 · 缓存单主（修 F14）**：`asr::tr_cache` 改为 `backend_router::prod()` 的薄封装，`asr_translate_file` 的译文读写统一走 router（或 `route_batch`），淘汰 `TR_CACHE`；键统一到 `backend_router::cache_key`。落盘 / LRU 只做一处，避免两套淘汰策略分叉。
- **D5 · 声音翻译状态机（修 F15）**：批 5 新增 `tts_queue.rs`，只接 `final:true` 段、单句合成队列（复用 `reap_locked` 轮询）、ducking 显式四态（`idle → duck(记原音量) → speaking → restore`）；异常 / 换台 / `tts_stop` 一律 `restore()`；合成不在 `host_command` 同步路径上做。`temperature=0` 与「定稿才 TTS」一起落。**（2026-12-20 14:05 已按 D5 编码为 `tts_queue.rs`，见 `docs/change-note-2026-12-20-batch-5.md`）**
- **D6 · 编排归位**：`live_bilingual.rs` 作为**唯一编排者**，接 `asr_stream`（段事件）、`backend_router`（译文）、`player::bilingual_ctx`（ASS IPC）、`tts_queue`（声音）；`bilingual.rs` 保持文件/电影状态机不动。§9.4 的 `app.settings.translation_backend` 与 `translation_route` 前端入口一并补，避免后端可切而 UI 无法选。

**D. 落地顺序调整（在批 2 与批 4 之间插入「批 2.5 架构缝收口」）**

| 批 | 内容 | 前置 | 理由 |
|----|------|------|------|
| 2.5（新增） | D1 单一代次源 + D2 内部通道/事件契约 + D3 `Busy` + D4 缓存单主 | 2 | 四处都是小改动，但若不先收口，批 1 / C4 / 批 5 会各写各的 gen、各建一份缓存、各自 emit |
| 1 | `live_bilingual.rs` 双轨（接 D1/D2/D6） | 2.5 | 双轨是编排者，必须先有统一 gen 与事件通道 |
| 4 | C4 `asr_stream` 路线 A + mask-k | 2.5、1 | 段事件契约由批 2.5 钉死 |
| 5 | 声音翻译 `tts_queue` + ducking | 1、4 | 只接 final 段 |

**第九轮结论**：0.6.56 之后剩余批次的风险集中到**壳内编排缝**，不再是传输层或切片契约。新增 F11–F15 与 D1–D6，把「单 gen 源 / 内部通道 / Busy 变体 / 缓存单主 / TTS ducking 状态机」在小改动批次（2.5）里一次收口，后续三个批次只填业务。**本轮仅原型与文档优化，未改 FluxHub 代码、未发版。** 后续已逐批验证：真机流式 C4、`live_bilingual.rs`、声音翻译编码均已落地并通过全量验证（0.6.56 基线未发版）；在线真实 Key 仍未实测。

### 7.19 HLS 音频采集源详细设计（2026-12-20 21:55，独立文档）

**`docs/design-hls-audio-source-2026-12-20.md`**：把 `asr_stream` 采集源从 dshow 麦克风扩展到 FFmpeg 直拉 HLS URL。四项核心：① `HlsWindowSource` 接口（复刻 `PcmTailSource` 尾部轮询/切窗/Drop 语义，只换 FFmpeg 输入参数 + `-reconnect`/`-map 0:a:0`）；② 时间轴对齐——现有段事件是"相对采集起点"，用 `player::info().position_ms`（mpv 已 observe `time-pos`，零新增 IPC）做启动锚点 `capture_start_ms`，每 10 窗重校漂移（>250ms 平移、连续 3 次 >1s 报 `E_HLS_DRIFT`）；③ 换台生命周期——`next_window` 入口校验 `current_gen() != self.gen` 即失效、Drop kill 子进程、重启走新 gen；④ 8 条可机检验收 H1–H8（含真机 HLS 闭环 ignored 用例）。**只出设计稿，未改源码、未构建、未发版。**

## 8. 免费在线翻译模型选型（2026-12-19 核验）

### 8.1 首选：硅基流动 `tencent/Hunyuan-MT-7B`

- **永久免费**（输入输出 ¥0，只限速不限总量），国内直连，OpenAI 兼容。
- **翻译专用模型**：WMT25 在 31 个语种拿 30 个第一，33K 上下文，支持 33 种语言（含粤语等 5 种民汉语言）。
- **零代码改动接入**：现有 `translate_online.rs` 已支持 `provider=openai`，只需改插件配置 3 项：
  - `endpoint` → `https://api.siliconflow.cn/v1/chat/completions`
  - `model` → `tencent/Hunyuan-MT-7B`
  - `api_key` → 申请的 sk-xxx；`allow_private` → false
  - 现有批量翻译、部分成功解析、缓存逻辑全部复用。
- 免费模型限速固定（语言模型基础 RPM 1000 / TPM 50K），一部电影约 30–40 次请求，完全够用；需实名。

### 8.2 其他免费选项

| 模型 | 免费性质 | 适配字幕 | 注意 |
|------|----------|----------|------|
| 智谱 `glm-4.7-flash` | 永久免费、200K 上下文 | 离线批量可以 | **并发仅 1**，实时直播不够 |
| 阿里百炼 `qwen-mt-flash` | 每模型 100 万 token / 90 天 | 翻译专用、质量稳 | 必开"用完即停"，否则静默扣费 |
| 百度千帆 | 17 模型各 100 万 token / 3 月 | 交叉校验 | 需实名 |
| 腾讯云 TokenHub | 每模型 100 万 token / 1 年 | 备用 | — |
| 百度翻译 API | 个人认证 100 万字符/月 | 术语库兜底 | 非 OpenAI 格式，需自写签名 |
| DeepSeek | **无免费层** | — | 错峰价低但非免费 |

### 8.3 工程要点与风险

- 请求中**不要带时间轴**：本地剥离序号/时间码，只发"编号+文本"，译完按编号写回，防模型改坏时间轴。
- 用 JSON 严格模式强制输出；每批 15–25 句 + 滑动上下文保证术语/角色一致；术语表做固定替换。
- 硅基流动免费模型数据可能用于训练，版权字幕谨慎；免费政策 11–12 月多次调整，接入前以控制台当日价目页为准。
- 云端方案与本地 4B 形成互补：本地零延迟兜底 + 断网可用，云端免费模型做质量升级与冷启动规避。

## 9. 在线 + 本地双通道设计（2026-12-19 新增，用户要求"两者都要"）

### 9.1 设计原则

在线与本地不是二选一，而是**按场景分工 + 互为兜底**，共用一套调度层与缓存层。
核心：把"翻译后端"抽象为可替换 provider，调度器按场景/健康状态路由，业务层（双轨、ASS 注入、状态机）不感知具体后端。

| 维度 | 通道 A · 本地 Hy-MT3 | 通道 B · 在线 Hunyuan-MT-7B |
|------|---------------------|----------------------------|
| 定位 | 直播主轨、离线兜底 | 电影质量升级、本地失败兜底 |
| 延迟 | 冷启 2.6s / 0.1s/句 | 网络 RTT + 推理，通常 1–3s |
| 成本 | 零（本机 GPU） | 免费额度，限速不限量 |
| 隐私 | 完全本地 | 数据出网（可能用于训练，版权字幕谨慎） |
| 语种 | 实测支持 en/zh/ja | 33 语种（含粤语等） |
| 前置 | 需 llama-server 常驻 + 1.8GB 显存 | 需实名 Key + 网络 |

### 9.2 路由决策（统一调度层）

```
译文请求 → 缓存命中？ → 是：直接上屏（跳过推理）
                    → 否：判断场景
                          ├─ 直播 → 本地 Hy-MT3（攒批/超时触发，当前句优先）
                          └─ 电影 → 在线 Hunyuan-MT-7B（全量预译，质量优先）
         → 后端失败？ → 切另一通道 → 仍失败 → 保留原文（degraded，不伪造译文）
```

规则要点：
1. **缓存优先**：两通道共享译文缓存，命中即零成本。`sha256(norm(原文)‖from‖to‖provider‖model‖endpoint)`（0.6.54 起含 endpoint；两通道共享缓存池也不误命中）。
2. **场景路由**：直播走本地（低延迟），电影走在线（高质量）。用户可在设置页强制指定后端（auto/local/online）。
3. **互为兜底**：本地服务未启动/显存不足 → 自动切在线；在线断网/限流/无 Key → 自动切本地；双失败 → `degraded` 保留原文。兜底细节（7.16 实测）：本机"连接被拒绝"约 2.0s 才失败 → **重试只对超时、连接层失败立即熔断、后台异步探活**、直播在线超时 1.2–1.5s（见 7.16）。
4. **代次隔离**：换台/换片/停播时 gen+1，所有在途请求（无论哪个通道）返回一律丢弃，避免串台。复用现有 `gen`/`stop` 原子机制。**7.18 / F11 修正**：三者必须读**同一个** `Arc<AtomicU64> LIVE_GEN`（由 `live_bilingual.rs` 持有并 bump），否则 `cache_insert_if_gen` 与 ASS `sub-reload` 会各自放行旧代次（原型：2 次旧缓存写 + 2 次旧 reload）；`backend_router::bump_gen` 只作运维复位，不进正式路径。**批 1 落地补充**：`live_bilingual::AssSink` 在 ASS 写盘前与 `sub-reload` 下发前各调一次 `guard_gen`，补上 F11 的 worker 内显式 gen 校验；`main.rs` 的 `play_open` 换台先 `live_bilingual::stop()`（无条件 bump）。
5. **部分成功**：批量请求中有效译文回填、空句保留原文，不因一条失败整批作废（现有 P1-4）。

### 9.3 后端抽象（改动范围）

新增后端 trait（示意，Rust）：

```rust
trait TranslateBackend {
    fn name(&self) -> &str;              // "local-hymt3" / "online-hunyuan"
    fn translate(&self, req: Batch) -> Result<Vec<String>>;
    fn is_healthy(&self) -> bool;        // 本地探活 8080 / 在线探 Key+网络
}
```

- **本地后端**：复用现有 `translate_online.rs` 的 OpenAI 兼容 POST（改 endpoint 指向本机 8080、model=Hy-MT3），
  已验证零改动可用。若要发挥流式能力，另接 `/completion` + 专用 prompt（见 2.2），传 `上一版译文`/`状态`/`前文上下文`，
  启用 `cache_prompt:true` 复用 KV（README 实测命中率 60.3%）。
- **在线后端**：同样复用 `translate_online.rs`，只换配置（endpoint/model/api_key/allow_private=false），零代码改动。
- **调度器**：新增 `backend_router.rs`（或在 `translate_online.rs` 内加路由函数），负责缓存查询、场景选择、健康探测、失败切换、代次校验。
- **不改的部分**：`bilingual.rs` 取源/解析/ASS 注入、`live_bilingual.rs` 双轨、前端三态按钮、状态机——业务层完全不感知后端。
- **前置约束（7.17 / F8）→ 0.6.55 已解除**：`post_json_timed` / `post_json_deadline` / `TranslateError` / `scene_timeouts` 已落地，`TranslateBackend::translate(req, deadline)` 可直接用 `receive_ms` + 错误类型做「超时才重试、连接层立即熔断、429 计数熔断」；**0.6.56 批 2 已按此落地**：`backend_router.rs` 的 `Backend` trait + `Router::route_batch`，`/health` 后台探活由 `spawn_health_probe`（5s、仅 loopback）在 `main.rs` setup 里启动。

### 9.4 配置与切换

插件配置 `plugin_config(com.acme.translate)` 现有字段即可承载，无需加字段：

| 配置 | 本地模型 | 在线模型 |
|------|----------|----------|
| provider | openai | openai |
| endpoint | http://127.0.0.1:8080/v1/chat/completions | https://api.siliconflow.cn/v1/chat/completions |
| model | Hy-MT3-1.8B-StreamRevise | tencent/Hunyuan-MT-7B |
| api_key | local | sk-xxx |
| allow_private | true | false |

后端选择（auto/local/online）建议放应用设置 `app.settings.translation_backend`，默认 auto。
切换模型/后端即换缓存键，天然隔离，不会串译文。

### 9.5 验证方式

- 本地：2.2 节实测脚本已跑通（冷启 2.6s、热态 0.12s、5/5 正确、兼容现有格式）；流式链 partial/final 三态已验证。
- 在线：需用户申请硅基流动 Key 后实测；mock 覆盖限流/断网切换。
- 双通道：7.16 原型（本地真实 Hy-MT3 + 在线 mock）14/14 PASS——场景路由（live→本地 68ms / movie→在线 250ms）、本地失败→切在线、在线 500→切本地、在线 429 熔断→冷却半开、在线超时→切本地、双失败→原文、换台在途丢弃、空项保留、force 不回退；真机换后端不串译文（缓存键含 backend+model）。
- 缓存：同一句二次请求零推理（7.16 T2：0ms）；换 model 名后重新推理（7.16 T4）。

## 10. 参照成熟翻译软件的最优设计（2026-12-19 调研收敛）

本节把开源/商业成熟作品的已验证做法收敛成 FluxHub 的最终方案。前 9 节是"怎么分场景、怎么分通道"，
本节是"每一环具体按什么标准做"，并补齐**声音翻译（语音→译文语音）**。

### 10.1 成熟实践对照（依据）

| 来源 | 核心做法 | 采纳到 FluxHub |
|------|----------|----------------|
| VideoLingo / 卡卡字幕助手 | LLM 语义断句 + 三步翻译（直译→反思→润色）+ 术语库；单行字幕规范 | 离线（电影）走三步；直播降为单遍流式 |
| Google Live Transcribe 论文（re-translation） | 重译 + mask-k + 偏置解码；指标 NE/TL/BLEU | 流式防闪烁指标与启发式参数（10.3） |
| Google Live Captions（CHI 2023） | token 对齐 + 语义合并 + 平滑动画；已显示文本稳定优先于准确 | 渲染层只更新变化区、禁整块重绘 |
| Whisper-Streaming | LocalAgreement-2 稳定前缀；缓冲 ~30s；最后 200 词 prompt 衔接 | 定稿冻结 + 上下文衔接（10.3） |
| 微软 Revision-Controllable Decoding | 提交块 160ms；Revision Window=3 质量持平、NE≈0.11；RW=0 零闪烁 | 定稿后只允许尾部窗口修订 |
| 火山声影同传 | `definite` 草稿/定稿双态；`end_window_size` 800ms 判停；二遍非流式定稿；关键词库/热词库/易错词；播出延迟建议 | 播放参数与配置字段（10.4/10.5） |
| 讯飞同传 | `is_final` 定稿；`rpl`+`rg` 限定局部替换范围 | 只替换草稿窗口，不重排已显文本 |
| Netflix / BBC / DCMP 字幕规范 | 英 42 字符/行、简中 16–22 字/行、≤2 行、CPS 17–20、5/6s–7s、句法边界换行 | 排版自动质检硬约束（10.4） |
| 妙幕 / Subtitle Edit / GPT Subtitler | 多 ASR/翻译引擎、AI 校对面板、双语输出 | 后端可切换 + 校对/重译入口 |

### 10.2 最优离线字幕流水线（电影/文件，质量优先）

```
取源 → 语义整句（LLM 断句合并，非逐行硬翻）→ 分批翻译（±2 上下文 + 术语表，直译→润色）
     → 按 CPS 重切（保留时间轴/词级时间戳）→ 质检（条数/膨胀率/CPS/行长）→ 双语 ASS
```

| 项 | 取值 | 依据 |
|----|------|------|
| 批次大小 | 15–25 句/请求（JSON 严格模式，只发"编号+文本"不带时间轴） | VideoLingo / 妙幕 / GPT Subtitler |
| 上下文窗口 | 前后各 2–3 条，仅作参考不翻译 | 成熟字幕工具通用做法 |
| 翻译策略 | 三步：直译 → 反思（查漏译/术语/语气）→ 润色（压到行宽内）；直播不适用此步 | VideoLingo / 卡卡"翻译-反思-翻译" |
| 术语表 | 原文→译文固定替换；禁翻表（人名/品牌保持原样） | 火山关键词库 / 术语库 |
| 重试/容错 | 单批重试 2 次；仍失败保留原文；部分成功回填 | 现有 P1-4 + 成熟工具重试机制 |
| 膨胀率告警 | EN→ZH 约 1.5–2.0，>2.5 视为"在解释不是翻译" | 业界实测区间 |

### 10.3 最优流式策略（直播，延迟优先）

采用 **LocalAgreement-2（定稿冻结）+ re-translation（Hy-MT3 流式 prompt）**：

| 参数 | 推荐值 | 说明 |
|------|--------|------|
| 音频分片/发送 | 200ms/包 | 火山双向流式最优值；低延迟可 80–100ms |
| VAD 判停（端点） | 800ms 默认（500–1200 可调） | 火山 `end_window_size` 默认 800ms |
| 语义强切（不判停） | 3000ms 静音 | 火山 `vad_segment_duration` |
| 稳定判定 | LocalAgreement-2（连续 2 次一致的 LCP 定稿） | Whisper-Streaming / IWSLT2022 实测 n=2 最优；7.13 模拟稳定前缀 0→15 无回退 |
| 首窗最小长度 | ≥2.0s（不足不出假设） | 7.13 实测 1.5s 窗口退化出垃圾假设 `Theyre.` |
| 草稿刷新节流 | ≥140ms/次，ASR 更新 ≤4 次/秒 | 防肉眼闪烁 |
| 句末校正 | 每句最多 1 次，之后冻结 | 词序重排（中英）在句末一次完成 |
| mask-k | k=5（未说完屏蔽译尾 5 token），短句按比例降到 2–3 | Google 组合值 |
| 偏置 β | 0.5（0.1–0.8 可调）；要零闪烁 β=1.0 | Google IWSLT2018 |
| 翻译上下文 | 前 2–3 句 + 上一版译文 + 状态（进行中/本句结束） | Hy-MT3 原生流式 prompt |
| KV 复用 | `cache_prompt:true`（命中 ~60%） | 模型 README 实测 |
| 状态字段 | draft（草稿，可覆盖）/ final（定稿，冻结） | 火山 `definite` / 讯飞 `is_final` |
| 单调前缀 | 只接受 `新文本.startswith(已显示)`，违者丢帧 | 防网络乱序/重连回跳 |

**验收指标（Google EventLog 口径）**：NE 归一化纠删 ≤0.12（0.5 内可接受）；TL 翻译滞后（定稿时刻−源词时刻）≤4s；
最终质量损失 ≤1 BLEU。注意：**延迟要用"定稿时间"而非"首次显示时间"**，否则会鼓励频繁改字幕刷低延迟。

### 10.4 字幕排版与自动质检（硬约束，全部可机检）

| 项 | 规则 | 值 |
|----|------|-----|
| 行数 | 每条 ≤2 行 | 2 |
| 行长 | 英文/拉丁 ≤42 字符；简体中文 ≤16–22 字 | Netflix：EN 42 / 简中 16 |
| 阅读速度 | CPS ≤20（成人）/ 17（儿童） | Netflix |
| 显示时长 | 最短 5/6s（0.83s），最长 7s | Netflix |
| 换行 | 句法边界；行末不留冠词/介词/连词；不拆人名 | 成熟字幕规范 |
| 膨胀率 | EN→ZH 1.5–2.0（超 2.5 告警） | 业界实测 |

机检输出：超速条/超宽条/条数不一致 → 标记；**超限句先"压缩重写"而不是直接截断**（字幕翻译的核心技能是删对而非译全）。

### 10.5 声音翻译（语音 → 译文语音，2026-12-19 新增需求）

两路输出：**字幕路**（已有：双语 ASS 注入 mpv）+ **声音路**（新增：TTS 配音同传）。

```
音频采集 → VAD(800ms) → ASR(SenseVoice) → 稳定前缀定稿 → 翻译(Hy-MT3 流式)
        → 字幕路：双语 ASS 注入 mpv（已有能力）
        → 声音路：TTS 合成（只对定稿文本）→ ducking 原声混音播放
```

**关键设计（照成熟产品踩过的坑）**：
1. **定稿才合成语音**：语音一旦播出无法回改。partial/草稿只走字幕，绝不合 TTS——否则会重复念、反复重播（Google re-translation 的闪烁问题在音频上是灾难）。
2. **整句 TTS，不逐词合成**：按句/分句分段合成，排队播放；语速可在 1.0–1.3× 内自适应（VideoLingo 配音上限 1.08×，同传可放宽），过长则先压缩译文再合成。
3. **原声处理**：ducking 原声到 20–30%（听得到原声但不打架）或整轨替换；用户可设「原声保留比例」。
4. **生命周期**：换台/停播/关闭 → gen+1、清空 TTS 队列、停当前播放，避免旧句串台（复用现有 gen/stop 原子机制）。
5. **缓冲与背压**：TTS 队列上限 2–3 句，超限丢最旧（保证"说最近的话"）；断流/静音时队列自然清空。
6. **配置字段**：关键词库（原文:译文 固定译法）、热词库（提 ASR 识别率）、易错词（自动替换纠错）——按火山声影同传的成熟做法。

**延迟预算（实测）**：采集 <0.1s + VAD 0.5–0.8s + ASR **0.30s/5.5s 音频**（实测 RTF 0.054，见 7.1） + MT 0.11–0.15s（Hy-MT3 实测） + TTS 0.3–1s
≈ **1.5–3s**（对齐火山同传建议播出延迟 2–3s）。
比"纯字幕"多 TTS 一步（+0.3–1s），这是声音翻译的物理成本。

**本机可行性（已实测，非估算）**：FluxHub 已有全部积木——ASR `FunASR SenseVoice-small`（D:/FunASR，254MB，**实测 0.30s 计算、热态 0.68–0.83s/次**，0.6.51 已接入 `asr.rs`）+ TTS `SAPI Huihui/Zira/David`（0.6.51 已修音色/朗读）+ 翻译 `Hy-MT3`（1.8GB，实测 0.12s/句）。
显存合计 ≈ **1.8GB**（ASR 走 CPU 不占显存；6GB 卡宽松）。**全本地声音翻译可行且已具备硬件条件**；选配 edge-tts / GPT-SoVITS 可提升音色。

### 10.6 验收口径（汇总）

- 字幕合规：条数一致 + 0 条 CPS>20（成人）+ 0 条行超宽；
- 流式稳定：NE ≤0.12、TL ≤4s、定稿不回退；
- 双通道：本地/在线互为兜底、缓存命中零推理、换后端不串译文；
- 声音翻译：端到端 2–3.5s、定稿才合成、换台队列清空、ducking 生效。

## 11. 本稿状态

截至 2026-12-20（0.6.54）已开始按批次落地：C1/C2/C3/C5/C6 与 F1 已编码、测试并发布；0.6.54 审计补齐 C2 降级兜底（SRT 不可用时 `--keep-tags` 仍保留语种）、`to` 缺省按源语种自动反向、译文缓存键加入 endpoint；其余批次与原型项仍待编码。

- **范围调整**：电影场景暂缓（用户 2026-12-19 决定），本期聚焦直播电视实时翻译；电影分析保留备查。
- **双通道**（用户 2026-12-19 要求"在线和本地都要"）：见第 9 节，本地主用新实测的 Hy-MT3，在线用免费 Hunyuan-MT-7B，共用调度层与缓存，互为兜底。
- **最优设计 + 声音翻译**（2026-12-19 新增）：见第 10 节——参照 VideoLingo/Google/Whisper-Streaming/微软/火山/讯飞/Netflix 规范收敛为可执行参数；声音翻译（语音→译文语音）走"定稿才合成 TTS + ducking 混音"双路输出，本机 ASR(SenseVoice)+TTS(SAPI)+MT(Hy-MT3) 均已就位。
- **已实测**：本地 Hy-MT3 冷启 2.6s / 热态 0.12s/句 / 1.8GB 显存 / 5/5 正确 / 兼容现有格式；旧 Qwen3-4B 1.0s/批 / 70s 冷启；**ASR SenseVoice 0.30s/5.5s 音频（RTF 0.054）、热态 0.68–0.83s/次、`--srt` 有时间戳、`--keep-tags` 有语种标签（第 7.1 节，2026-12-19 实测）**。
- **语音识别翻译（第 7 节，2026-12-19 重写）**：ASR 从"未安装/选 whisper"更新为本机 FunASR SenseVoice 已就位并实测；给出 ASR-O1…O7 七项优化（批调用摊薄加载、`--srt` 时间戳、`--keep-tags` 语种定方向、段边界 padding、两级缓存、降级不阻塞原文轨、热词纠正），端到端延迟预算由 3–4s 下修为 **1.2–1.8s**（原文轨 0.9–1.3s）。
- **对现有代码的差距与改造清单（7.5 / 7.6，2026-12-19 新增）**：逐行核对 `windows-shell/src/asr.rs`，列 5 个缺口 G1–G5（无 `--srt`/`--keep-tags`、`clean_funasr_text` 剥掉语种标签、`recognize_file` 的 `segments` 时间戳硬编码 `0/1000`、`listen` 固定 2–4s 切片且每片起进程、ASR 与翻译未串联）与 6 项最小改造 C1–C6（含夹具单测：`sample-zh.wav` → 文本/SRT 610–5530ms/lang=zh），每项标了估计行数。
- **ASR→MT 英文端到端原型已跑通（7.10，2026-12-19 23:30）**：`e2e_asr_mt.py` 单进程串联（SenseVoice → 解析 → llama-server Hy-MT3 → 批量翻译），7.18s 英文样例：识别逐字正确、真时间轴 800→7160ms、语种 `en`、ASR 0.63s + MT 0.12s = **0.74s**、译文准确、显存 1790 MiB；并发现 F1（批量 n=1 时模型回裸文本，需单句直走或放宽解析）。
- **第二轮原型：O1 / O5 / O6 验证（7.11，2026-12-19 23:40）**：39.9s 批调用 1.76s vs 5×单调用 3.02s（省 42%，均摊加载 0.050s/段）→ A4 阈值修订后 PASS；两级缓存命中 **8.2ms / 17.2ms** → A6 PASS；ASR 缺二进制 0.54ms 失败、MT 停服 2s 内失败且原文保留 → A7 PASS；多段批量 MT n=5 热态 0.62s（0.124s/段）。新发现 **F2 批调用段尾被切 ~460–470ms、2/5 句尾词误识（O1 须配 O4，7.14 改判为静音切点/补尾确认，overlap 非必需）**、**F3 llama-server slot 前缀缓存偶发 22.5s 停顿（重放不复现，需超时重试）**。
- **第三轮：F2 根因 + A5 overlap 实测（7.12，2026-12-19 23:50）**：隔离实验确认 F2 = 长音频批模式 VAD 尾裁 ~440ms（5.91s 切片→code，7.18s 完整→gold；`--vad-maxseg 15000` 无效）；A5 在 5 个强制切点测得 0ms 2/5 满分、**400ms 4/5 满分 15/15**，200ms 失分经 7.13 复算为尾裁噪声 → O4 取 400ms（300–500），并要求词级合并去重；O1 约束收紧为"回填/粗筛，不直接上屏"。
- **第四轮：merge/polish + LocalAgreement-2（7.13，2026-12-19 23:55）**：词级 merge（最长尾首重叠、fuzzy 兜底）+ polish（去句中标点残留、还原小写）→ 400ms 重叠下 4/5 与参考逐词一致（唯一失分为 F2 尾裁 `co`）；LocalAgreement-2 前缀窗口模拟（1.5s 起、0.5s 步长 ×12 窗）：稳定前缀 **0→15 单调无回退**、`chiefton` 等错拼被挡在定稿外、全句 15/15 定稿；首窗需 ≥2.0s 否则出垃圾假设。
- **第五轮：overlap 精测 + LSA→MT 闭环（7.14，2026-12-19 23:59）**：固定切点+尾静音 pad 精测（0–600ms 七档）**推翻"400ms 默认"**：逐词一致 ≤2/5、词数随 overlap 膨胀（500ms 17.6、600ms 18.0），根因是切在词中触发 SenseVoice 段尾/段首幻觉词（`called for help.`、`the bomb`、`oAnd`、`Himm`）→ O4 改判「静音切点为主、overlap 300–400ms 仅兜底」；LSA→Hy-MT3 端到端闭环（11 窗）首版草稿 **4.25s** 上屏、整句终版 **7.71s** 上屏（音频尾 +0.53s）；实测句末标点误触发（假句号）、F1 单句 5/5 复现、temperature 0.2 五次三译 vs 0 五次一译（流式重译应设 0）→ F4/F5、A9/A10。
- **第六轮：5 句连续流 + 静音确认句末 + F6（7.15，2026-12-20 00:05）**：long.wav（5 句 × 7.176s + 1s 静音，帧精确切窗）跑通——每句 12 窗、3 草稿 + 1 终版（单句直走 openai_body，temp 0）、终版滞后 **+0.79~+0.84s**、终版上屏均早于下一句起点（无积压）；静音确认句末**拦截 10/10 假句号**（代价终版顺延 0.18s）；temp 0 下 5 句同文终版译文 **1 种×5**（A10 跨句复验）；**F6 切点毫秒级敏感**：切窗起点偏 12ms（192 帧）即整句 gold→code（+10/+15ms 正常，非单调；尾补静音/尾切 20ms 不改变），归因于脚本浮点周期 8.18 vs 真值 8.176 → 所有切片必须帧精确。
- **第七轮：双通道调度原型（7.16，2026-12-20 00:10）**：本地真实 Hy-MT3（68ms/句）+ 在线 mock（250ms/句）跑 T1–T13 **14/14 PASS**——场景路由、共享缓存池 + 键隔离（同句 0ms / 换 model 重推不串译）、在线 500 回落本地 71ms、429 三连熔断且冷却后恢复、在线超时 1.0s 切本地总 1.12s、本地超时仅重试 1 次后降级、换台在途 `discarded` 不写缓存、空项保留不调后端、force 不回退；**F7 连接被拒绝 ~2.0s 才失败**（4 次 socket 2037–2059ms）→ 重试只对超时（T7 4337→2308ms）、连接层失败立即熔断、后台异步探活、直播在线超时 1.2–1.5s。
- **已编码并发版（0.6.53，2026-12-20 06:40）**：落地 C1 `--srt` 真时间轴、C2 `split_funasr_tags` 语种标签、C3 `recognize_file` 真段/实际时长、C5 `asr_translate_file`（首批 4 后 12 句、译文缓存 `sha256(norm‖from‖to‖provider‖model)`、失败保留原文）、C6 夹具单测，并修 F1（`translate_batch_auto` 单句直走 `translate_remote`，bilingual 同步切换）；`windows-shell` 单测 87 passed / 4 ignored（C6 夹具真跑 PASS，真机 zh→en 216ms 85 字 PASS）；MSI `FluxHub_0.6.53_x64_en-US.msi` 已构建并用户级安装（详见 `docs/change-note-2026-12-19-0.6.53.md`）。
- **审计小版本（0.6.54）**：补 C2 兜底——`--srt` 不可用时仍尝试 `--keep-tags` 取语种；`asr_translate_file` 未传 `to` 时按源语种自动反向（zh* → en，其它 → zh）；译文缓存键加入 endpoint；单测新增 keep-tags/自动反向/endpoint 隔离断言（87 passed / 4 ignored）。
- **第八轮接口核查 + VAD/mask-k（7.17，2026-12-20 07:00）**：新增 F8（传输层超时硬编码、错误无类型 → 调度规则表达不了）、F9（切片 2–4s 契约钉死 5 处 → C4 走壳层路线 A）；VAD 切点实测 2260ms 静音间隙 / 整数帧，粗文本仅 3/5、左 padding 100ms 即 0–1/5（F6 复现）；mask-k=3~5 前缀 5/5 + 段尾 3 窗 LSA 确认使每句 ASR 12→3 窗（省 75%）且终版时刻不变。仅原型与文档，未改代码。
- **已编码并发版（0.6.55，2026-12-20 07:20）**：批 1.5 传输层前置落地——`post_json_timed` / `post_json_deadline` / `TranslateError` / `scene_timeouts`（F8 解除、F10 新发现）、5 个新增单测（92 passed / 4 ignored）、3 个真机 ignored 自检、`asr_translate_file` 前端「音频转译」入口；MSI 94.81 MiB 已用户级安装。
- **已编码并发版（0.6.56，2026-12-20 07:35）**：批 2 双通道调度——`backend_router.rs` 内 `Backend` trait / `Router<HttpBackend>` / `RouteRequest` / `RouteOutcome`；共享 LRU 缓存（默认 2048 条，键含 backend 名 + provider/model/endpoint）、场景路由（live=local→online / movie=online→local）、force 不回退、仅超时重试（movie 才重试 1 次）、连接层立即熔断（冷却 15s）、429/5xx 三连熔断（冷却 30s + 半开）、代次隔离（在途响应丢弃且不写缓存）、空项保留、双失败 degraded、后台 5s `/health` 探活；`translation_route` / `translation_status` / `translation_cache_clear` / `translation_breaker_reset` 四条宿主命令。17 个常规单测对齐原型 T1–T13（109 passed / 5 ignored），新增真机 ignored `backend_router_real_dual_channel`（真实 llama-server + 本地 mock 注入 500/429）全过。
- **第九轮：落地状态复核 + 架构性约束（7.18，2026-12-20 07:30）**：逐行复核 0.6.56 代码 + 纯离线模拟 `round9_arch.py`，新增 F11（代次三源）、F12（事件单频道无背压）、F13（在途上限误归类为 Timeout）、F14（两份译文缓存）、F15（TTS 无 ducking 恢复态）与 D1–D6 优化决策；落地顺序插入「批 2.5 架构缝收口」，把单一 gen 源、内部 `mpsc::sync_channel(64)`、`HttpError::Busy`、缓存单主、TTS 四态在小改动批次一次收口；原型量化：换台 0 陈旧写（原 6 次）、emit 234→5（−97.86%）、movie 无效重试 10→0、推理 30→15 次。**仅原型与文档，未改代码、未发版。**
- **已编码（批 2.5，0.6.56 基线，未发版）**：D1 单一 `LIVE_GEN`（`prod()` / `RouteRequest::from_args` / `bilingual` 同源）、D2 `SegmentBus`（64 容量、草稿丢最旧、final 必达）+ `engine::emit` 带 gen 与内部 topic 守卫 + 前端非递减丢弃、D3 `HttpError::Busy` 与 `translation_status.inflight`、D4 缓存单主（淘汰 `TR_CACHE`）。
- **AI 能力扩展（§13，2026-12-20 12:20 补充）**：新增 F16/F17 与 D7/D8（推理配额分桶 + 缓存 task 命名空间），候选能力 A–F 按「复用底座、不进实时路径、幻觉只写派生域」六条判据筛选；明确不做 VLM 画面理解、LLM 实时选源、RAG、云端 ASR、生成式自由文本控制。**本轮为设计补充与优化，未改源码、未发版。**
- **已发版（0.6.58，2026-12-20 19:06）**：D4 缓存单主 LRU 落盘 + §9.4/§8.1 在线模型配置——内核 `storage.rs` 新增 `TranslationCacheRow` 与 `translation_cache_put/get/recent/delete/clear/count/trim`，`host_api` 增 5 条共享命令；`backend_router` 加 `CacheDisk` seam（`attach_disk` 启动回灌+`trim`、`cache_insert_meta` 写穿透、淘汰/清空同步删盘）、`HttpBackend` 改 `RwLock<CloudCfg>` 支持热刷新、`refresh_online()`、`HostCacheDisk`、`status.persisted/onlineCfg`；`translate_online` 加 `backend_public`/`merge_backend_config`/`mask_key` 与硅基流动预设（`tencent/Hunyuan-MT-7B`）；`main.rs` 增 `translation_backend_get/set` 与配置变更后热刷新接线、`setup()` 挂载落盘；`SettingsView.svelte`「翻译与 AI」卡片新增在线配置区（预设/保存/清除/在线试译、Key 密码框不回显）。测试 windows-shell 190/0/9（+6 常规 +1 ignored `online_real_siliconflow_end_to_end`）、内核 lib 315 与全部 gate 0 failed、`npm run check` 596.74 kB、`probe:win` 102/0、`probe:playlist` ALL PASS；MSI 95 MiB 用户级安装并启动验收（`[cache] 译文缓存落盘已挂载 · 回灌 0 条 · 上限 2048`）。
- **已发版（0.6.59，2026-12-20 19:42）**：AI 候选 C 语音意图语义兜底——新增 `windows-shell/src/ai_voice.rs`（`normalize_voice` 未命中才起后台线程，`local_cfg()` 只允许本机回环端点，`task=voice` 独立缓存命名空间走 `ai_aux` 桶 6s 超时，严格 JSON + 15 项 `ALLOWED_IDS` 白名单 + `MIN_CONFIDENCE=0.75`，非枚举/低置信/超时/换台一律 `Degraded` 不产生 `Action`；`actionId/confidence/cached/source:"semantic"/gen/text` 经 `voice.intent` 下发）；`ai_derived::infer_cached_with_cfg` 拆出可显式传配置；`backend_router::Router::local_cfg()`；`LIVE_TOPICS` 增 `voice.intent`、`engine::emit_live_state_for` 二次代次校验；`asr.rs` 三入口 `route_json_with_fallback` + `semanticPending`；`main.rs` 命令 `ai_voice_request/ai_voice_status` 与 `ai_status.voiceIntent`；前端 `remote.ts` `consumeVoiceIntent` 与设置页「AI 状态」语音语义兜底行。测试 windows-shell **200/0/10**（+10 常规 +1 ignored 真机 `semantic_voice_fallback_live_local_llama` 通过：volume_down 0.98/0.95、二次 cached）、内核 lib 315 与全部 gate 0 failed、`npm run check` 597.39 kB、`probe:win` 102/0、`probe:playlist` ALL PASS；MSI 95.03 MiB 用户级安装并启动验收（PID 57848，`verify-0.6.59/` 截图）。
- **已发版（0.6.60，2026-12-20 20:29）**：F10 残余收口——`net_transport.rs` 新增 `CancelToken`（`Idle/Armed/Cancelled` 单次所有权交接）+ `RequestGuard`，`request_once_cancellable` / `post_json_timed_cancellable`，`post_json_deadline_task` 超时 `cancel()` 跨线程关请求句柄使阻塞调用立即返回、worker 退出归还配额（探针：12017 / 6，关闭 ≤1ms，worker 立即醒；300 轮压测 0 异常 max 17ms）；`backend_router::cache_store` 改写入时当前代次落库 + `cache_store_if_gen` 显式代次（`ai_derived` 改用后者），消除并行单测偶发；204/0/10（+3 F10 +1 cache 回归，连跑 3 次稳定），内核 lib 315 与全部 gate 0 failed，`npm run check` 597.39 kB，`probe:win` 102/0；MSI 95.02 MiB 用户级安装并启动验收（PID 36788，`verify-0.6.60/boot-0.6.60.png`）。
- **已发版（0.6.61，2026-12-20 21:26）**：候选 D 多 ASR 并发仲裁——新增 `windows-shell/src/asr_arbiter.rs`（`race` 并发两引擎 + 主引擎高置信 250ms 快通 + `arbitrate_outcomes` 只交内核 `arbitrate` 取唯一胜者 + 换台 `Stale` 全丢弃 + `estimate_confidence` 确定性规则估计），`asr.rs` 新增 `recognize_arbitrated` 生产入口接文件/语音/voice 三路径（开工前与收集后两次 `LIVE_GEN` 校验），`probe` 回包带 `dualEngines`/`arbitrate`，`main.rs` 加 `asr_arbitrate_status/reset` 命令 + `ai_status.asrArbitrate`，前端设置页仲裁状态行；215/0/11（首轮一次 214/1 为 `ai_summary` 代次偶发竞态，单跑 ok、重跑全绿），真机 ignored `dual_engine_real_arbitration_on_fixture` 通过（considered=2 → SenseVoice 88 胜，生产入口快通 considered=1），`npm run check` 191 modules、`probe:win` 102/0、`probe:playlist` ALL PASS；MSI 95.05 MiB（99,667,968 B，sha256 `809ff569…67eafeb`）用户级安装并启动验收（PID 58176，`verify-0.6.61/boot-0.6.61.png`，左下角 v0.6.61）；见 `docs/change-note-2026-12-20-0.6.61.md`。
- **断网降级真机验证（2026-12-20 22:20，0.6.61 已装 exe，未改源码）**：设置页「试译 / 在线试译」+ 在线 endpoint 可逆替换 + 本地 mock，真机逐态 PASS：① 双失败 `degraded · 3451ms · 降级保留原文`；② 本地挂+在线通 `【在线mock】… · online-openai · 2100ms`；③ 本地通 `晚上好。 · local-hymt3 · 276ms`；④ 强制在线+死端点 65530 → 提示「翻译请求超过 1400ms 未完成（应用层 deadline）；目标端口无监听（立即熔断）、degraded:1」；⑤ 改回在线 mock → `… · online-openai · 8ms`，同句二次 `cache · 0ms · 缓存命中`。验证后配置已还原（endpoint 8080）、8080/8090 无监听、无 llama-server 残留。未测：熔断冷却 15s 到期自动回通道（只覆盖「保存配置复位熔断 → 成功」）、真实硅基流动 Key；见 `docs/offline-degrade-verification-2026-12-20.md`。
- **未验证 / 未编码**：在线免费模型真实 Key 端到端**已于 2026-12-20 22:35 通过**（`online_real_siliconflow_end_to_end`：4/4 译文、单句 294–758ms、二次缓存命中，见上）；候选 C 置信度来源为模型自报 `confidence`（加 0.75 门槛 + 枚举白名单），未做 temperature=0 强制与多次采样一致性校验，且只在 ASR 入口链路触发；候选 D（多 ASR 候选仲裁）已于 0.6.61 编码发版（`asr_arbiter.rs`，confidence 为规则估计非 logprob；两引擎都干净时退化为「主引擎优先」快通），候选 F（源质量归因）未编码；转写缓存（O5 音频 hash）未做（译文缓存已于 0.6.58 落盘）；C4 流式切窗（`asr_stream` 路线 A + mask-k）与批 5 声音翻译 / D5 `tts_queue` 已编码发版（0.6.57）；`translation_route` 已在设置页「翻译与 AI」卡片有试译入口与后端选择，`live_gen_bump` / `live_state_status` / `live_bilingual_segment` 仍只有宿主命令；业务层（`bilingual.rs`）保持文件/电影状态机不动，不切到 `backend_router`（批 1 走独立 `live_bilingual.rs` 编排者）；`RouterTranslator` 逐句请求（攒批只控制回填/reload 频率），真批量 prompt 与滑动上下文注入留批 3。
- **电影 / VOD 解禁条件 + 前置验证清单（2026-12-20 21:50 评估结论，仍暂缓）**：三步离线翻译流水线（§10.2 直译→反思→润色）技术可行但现在不启动，按以下条件**逐条满足后才解禁**：
  1. ~~**填真实硅基流动 Key**~~ ✅ **2026-12-20 22:35 已完成**：设置页已填 Key，`online_real_siliconflow_end_to_end` 真机通过（4/4 句、294–758ms/句、二次缓存命中），在线质量档 `tencent/Hunyuan-MT-7B` 链路通。
  2. ~~**模型能力实测**~~ ❌ **2026-12-20 22:50 已实测，结论：不能稳定执行元指令**——`tencent/Hunyuan-MT-7B`（翻译专训）在三组提示（英文无示例 / few-shot / 中文无示例）下：① 自反思对 5 条正确草稿 4/5 误报、0 真问题，润色步 5/5 复述草稿且泄漏前缀；② 植入缺陷检出 2–3/5，detail 常张冠李戴、few-shot 时照抄示例，JSON 缺 `]`（严格合法 0–1/5）；③ 压行宽 JSON 可 5/5 但「每行 ≤14 字」三种提示均仅 2/5 达标（不会数字数）。→ **不按三步出详细设计**，按预案走「单遍 + 本地确定性机检（行宽/CPS/条数/漏译启发式）」，LLM 反思仅可作非阻断派生提示（须容错补 `]`、示例不带具体 detail）；若改走两步须先换通用指令模型或提示工程复测 + 约束外移本地 + JSON 容错。报告 `docs/hunyuan-mt7b-meta-instruction-test-2026-12-20.md`（5 句小样本、temp=0、仅覆盖当前免费档模型）。
  3. ~~**断句口径先定夺**~~ ✅ **2026-12-20 22:58 已实测（有条件下可行）**：LLM 语义合并**不可用**（v1 把 cue 重编号成 13/6 个实体并跨句合并；v2 强调 id 约束后 A 三跑全并成一组、B 在 temp 0 下三次结果不一致，且越过 `.?!` 边界）；**本地确定性规则**（末字符非 `.?!…` 且 gap ≤0.5s 才并入）在 A/B 两样本 2/2 命中预期。合并单元按并集区间算 CPS 全 ≤7.1（A 3.5–7.1 / B 2.7–5.7）；合并后翻译修复了逐条碎片病（`Out.` 出局→出去了、`I guess we talk.` → 我想我们得谈谈了）。批量输出出现全角逗号分隔数组 → 解析须容错。**新验收口径**：本地规则分组（覆盖全 cue、无重叠、保序、组数≤cue 数）→ LLM 只翻合并单元 → 译文回填 `[first.t0, last.t1]` → 验收「单元数≤原 cue 数 + 每单元 CPS ≤20 + 覆盖不重不漏 + 非空」，不再要求「条数一致」；行宽硬约束仍由本地切分器执行。
  4. ~~**成本/超时实测**~~ ❌ **2026-12-20 22:58 已实测（三步不可行）**：生产 `scene_timeout(Movie, online-openai)=8000ms`（旧文 6s 是设计假设，代码实为 8s）。单遍批：批 12 = 2.79–4.00s、批 15 = 4.69s（15/15 严格）、批 25 = 7.82s 且只回 24/25 条（丢条约 8s 上限）→ **批 12–15 最优，别到 25**。三步批 12 串行：草稿 2.79–4.00s + 反思 7.06–10.67s + 润色 12.21–14.61s = **22–29s/批**（反思 run2、润色两次均超 8s 超时；润色两次都 schema 失败复述输入对象，反思 run2 schema 漂移）→ 8s 超时下三步不可行。90 分钟推算（批 12 串行、单并发）：800 cues 单遍 67 请求 268s/15.8k tokens vs 三步 201 请求 1719s/125.6k tokens（6.42×/7.9×）；1500 cues 单遍 125 请求 500s/29.5k tokens vs 三步 375 请求 3207s/234.4k tokens。免费额度不是瓶颈（tokens 量级仅万级），瓶颈是时延/超时。
  5. ~~**术语域单独建**~~ ✅ **2026-12-20 22:58 已实测（可行）**：现状确无术语表（`dict.tsv` 646 行/12KB 为 `include_str!` 编译期通用离线词典，不可复用；DB 11 表无术语表、kv 仅 `app.settings`；`live_bilingual.rs:318` 仅注释）。法律域 5 词注入实测：基线命中 **6/10**（prosecutor→检察官、arraignment→开庭审理/审讯）→ 术语表加在 system prompt 后缀后单句 **10/10**、批量 **10/10**（+~38 tokens/批，输出干净）；术语抽取 1 次调用可出 5 个合法术语对但漏 2 个（只能当候选草稿）。须新建**独立派生域**（建议 `term_glossary` 表或 `kv ns=ai.glossary` + 热刷新）→ 属后续编码项，本轮未改代码。
  解禁后的改动面（中大型）：术语域 + 纯函数 CPS 重切/质检 + worker 内三步编排 + 断句，电影批次参数由 12 句改为 15–25 句（与直播延迟优先冲突，需分场景）。**本轮只评估、未写完整设计稿、未改源码、未发版。**
  **前置 ③④⑤ 实测后总判定（2026-12-20 23:00，报告 `docs/movie-unlock-preconditions-3-4-5-test-2026-12-20.md`）**：5 条前置全部有实测结论——① ✅ / ② ❌（元指令不行）/ ③ ✅ 有条件（本地规则断句 + 合并单元翻译 + 新验收口径）/ ④ ❌（三步批 12 串行 22–29s 超 8s 超时，润色步 schema 失败；单遍批 12–15 为成本时延最优点）/ ⑤ ✅ 有条件（术语表注入 6/10→10/10，+38 tokens/批；须新建独立派生域，属后续编码项）→ **电影三步在当前模型 + 8s 超时下不成立，继续暂缓**；③⑤ 的低成本层（本地规则断句、术语表注入）与模型无关，可复用。
- **HLS 音频采集源详细设计（2026-12-20 21:55，独立文档 §7.19）**：`docs/design-hls-audio-source-2026-12-20.md` 出完整设计（`HlsWindowSource` 接口 + 时间轴锚点校准 + 换台生命周期 + 8 条验收口径），结论"做"——补 ASR 直播链路最后一块拼图（无字幕 HLS 源出 ASR 字幕）；复用 `WindowSource` trait 与 `player::info().position_ms`（mpv 已 observe `time-pos`，零新增 IPC），改动集中 `asr_stream.rs` ~150–200 行。**只出设计稿，未改源码、未构建、未发版。**
- **在线通道真实 Key 端到端通过（2026-12-20 22:35，0.6.61 已装 exe，无生产代码改动）**：用户已在设置页填入硅基流动 Key（`com.acme.translate`：provider=openai、endpoint=`https://api.siliconflow.cn/v1/chat/completions`、model=`tencent/Hunyuan-MT-7B`、allow_private=false）。真机 ignored `online_real_siliconflow_end_to_end`（生产 `Router` + 真实 WinHTTP，force online、Scene::Movie、4 句）**通过**：4/4 中文译文正确（`["大家早上好！","火车在九点钟发车。","请准备好您的票。","感谢您的观看！"]`），单句 294–758ms（首句含 TLS 758ms）、4 句共 1680ms，同句二次请求 `cached=1 / backend=cache`；直连复核返回 `model=tencent/Hunyuan-MT-7B`（用量 31 tokens）。**修 ignored 测试自身一处 bug**：二次缓存断言误用 `disk_request`（`Choice::Local` → 候选只查 local 键，永远 miss），改为同 `Choice::Online` 请求后通过。全量 `windows-shell` 215/0/11（计数未变，仅测试代码改动，**未重编 MSI、未升版本、未发版**）。档位结论：在线通道 = **质量档**（`tencent/Hunyuan-MT-7B`，免费模型），电影场景首选 / 直播兜底，非流式低延迟主轨（直播主轨仍是本地 Hy-MT3）；电影解禁前置第 1 条「真实 Key 链路通」✅ 已满足，剩 4 条（元指令实测/断句口径/成本超时/术语域）。
- **电影解禁前置 ③④⑤ 实测（2026-12-20 23:00，只调 API 未改源码）**：`tencent/Hunyuan-MT-7B`（temp 0）——**③ 断句**：LLM 语义合并失败（v1 重编号/跨句合并；v2 A 全并一组、B 同 prompt 三次不一致），本地规则（非终止标点 + gap ≤0.5s）A/B 2/2 命中；合并单元翻译 + 区间并集 CPS 全 ≤7.1；批量输出出现全角逗号分隔（解析需容错）；给出新验收口径（本地分组 → 合并单元翻译 → `[first.t0,last.t1]` 回填 → 单元数≤cue 数 + CPS≤20 + 覆盖不重不漏，废弃「条数一致」）。**④ 成本/超时**：生产 movie online 超时实为 8000ms（非旧文 6s）；单遍批 12 = 2.79–4.00s、15 = 4.69s、25 = 7.82s 且 24/25 丢条；三步批 12 = 22–29s/批（反思 run2 10.7s、润色 12.2–14.6s 均超 8s，润色两次 schema 失败、反思 run2 schema 漂移）；90 分钟推算 800 cues：单遍 67 请求 268s/15.8k tokens vs 三步 201 请求 1719s/125.6k tokens（6.42×/7.9×），1500 cues：125→375 请求、500s→3207s、29.5k→234.4k tokens。**⑤ 术语域**：现状无术语表（`dict.tsv` 646 行/12KB 为编译期通用词典；DB 11 表无术语表、kv 仅 `app.settings`）；法律域 5 词注入：基线 6/10 → 单句 10/10、批量 10/10（+~38 tokens/批）；抽取 1 次得 5 词但漏 2 个（仅候选）。**总判定：电影三步在当前模型+8s 超时下不成立，继续暂缓**；报告 `docs/movie-unlock-preconditions-3-4-5-test-2026-12-20.md`，§11 解禁清单 3/4/5 条与总判定同步。未改源码、未发版。
- **在线模型元指令实测（2026-12-20 22:50，解禁前置第 2 条，只调 API 未改源码）**：`tencent/Hunyuan-MT-7B`（temperature 0，生产同款 endpoint/配置）三组实验——E1 自反思三步：直译 5/5 良好，但对正确草稿反思 4/5 误报（S4 称缺草稿逐字包含的信息）0 真问题，润色 5/5 复述草稿并泄漏前缀「最终简化的中文翻译：」，耗时 0.61–1.12s/句 → 三步 2.80–4.94s/句（3–5×）、tokens 60–83→380–494；E2 植入缺陷检出：英文无示例 3/5、few-shot 示例污染（S3–S5 照抄示例 detail）、中文提示 2/5（detail 张冠李戴），严格 JSON 合法 0–1/5（普遍缺 `]`，补后 5/5），type 恒标 omission；E3 压行宽（≤2 行且每行 ≤14 字）：JSON 4–5/5 但合规三版均仅 2/5（S2/S3/S4 稳定超限）。**判定：不能稳定执行元指令** → 不按三步出详细设计；维持单遍 + 本地确定性机检（行宽/CPS/条数/漏译启发式），LLM 反思仅非阻断派生提示（容错补 `]`、示例不带具体 detail）；两步润色需先换通用指令模型或提示工程复测 + 约束外移 + JSON 容错。报告 `docs/hunyuan-mt7b-meta-instruction-test-2026-12-20.md`，E2 缺陷化整理 `docs/hunyuan-mt7b-e2-defect-report-2026-12-20.md`（逐条判定 ✅4/◐3/⚠3/⊗4/✗1，DR-01 JSON 尾部坏 13/15、DR-02 示例照抄 4/15、DR-03 误归因 3/15、DR-05 type 全标 omission 14/14、DR-06 增译 0/3、DR-07 P3 延迟毛刺至 11.15s）；§11 解禁清单第 2 条同步。`windows-shell` 测试基线未动（不涉及代码）。

- **OSD 展示层优化（2026-12-20 12:24，独立文档）**：`docs/design-osd-2026-12-20.md` 盘点 `remote.ts` / `RemoteOsd.svelte` / `App.svelte` / `engine.rs` 后给出 O1–O8 缺口、D9 分级契约与 D10 限高、第十轮离线原型（关键提示被覆盖 3→0、状态被覆盖 6→0、超 64px 0.7s→0、独立展示条目 17→5）、`LIVE_TOPICS` 前端消费映射与状态出口映射表；**只出设计，未改源码、未发版**。

- **OSD 交互/只读全面优化（2026-12-20 12:32，独立文档 §9）**：把播放页屏幕层拆为 A 交互层 / B 常驻状态槽 / C 瞬时回显三族，核查 8 条硬约束（`--no-osc` / `player_area` / `set_hit_regions applied:false` / 窗口级 fullscreen / 焦点边界 / `control_action` 前 5 + 280px 溢出 / 移动端断点）；新增 I1–I9（C 族压住控制条按钮、z 60 高于模态 21、passthrough 不成立、双入口回显不一致等）与 D11–D16（C 移入 banner-slot 右侧且 z=19、模态静默、`feedback()` 统一回显、焦点边界、全屏/断点分档、溢出浮层互斥）；第十一轮原型量化控制条重叠 870→0px、被盖控件 9→0、模态上方 7→0、双入口 4→0；OSD-5～8 与 5 条可机检验收口径。**只出设计，未改源码、未发版**。
- **OSD 第二轮优化 D17–D19（2026-12-20 23:08，0.6.61 同版本重建，纯前端 3 文件）**：修两个真缺陷——① 持久 sticky 被 critical/sticky 抢占即永久丢失（`remote.ts` 增 sticky 注册表：按 key 登记最新优先、critical 过期自动恢复、清最新后旧的浮回、`osdStatus().stickies`）；② 写死 52px 限高在 100%/120%/150% 字号下分别溢出槽顶 7.5/15/20px、150% 裁字 6.25px（1920×150% 裁 14.69px）→ 限高/槽高/宽度改随 `--fs-k`/`--fs-ks` 伸缩（基准 OSD 53.5 / 槽 59.5，恒等「槽=OSD+6」）。另加等级视觉（左色条 sticky=accent/critical=danger + 底部倒计时细条，reduced-motion 隐藏、`{#key seqNo}` 重起、aria-atomic）。验证：`npm run check` 191 modules（index 599.50 kB）、`probe:win` 102-0、`probe:playlist` ALL PASS、store 机检 21/0（原 13 + D17 8）、静态契约 23/0、几何 7 档 PASS；`release.ps1 -Bump none -SkipInstall` → MSI 99,667,968 B sha256 `8826D002…3720` → `user-install` 覆盖安装（exe sha `6306AA95…6BDD`）、Explorer 启动 PID 36004、截图 `verify-0.6.61/boot-0.6.61-osd-r2.png`。残留：`title` 悬停受 `pointer-events:none` 限制、真机 120%/150% 目视未做；变更 `docs/change-note-2026-12-20-osd-r2.md`、设计 `docs/design-osd-2026-12-20.md` §10。
- **OSD 第三轮 D20 悬停提示 + 悬停暂停（2026-12-20 23:20，0.6.61 再同版本重建，纯前端 1 文件 `RemoteOsd.svelte`）**：修 §10.4 残留 ①——`.osd` 由 `pointer-events:none` 改为可见盒 `pointer-events:auto`（`cursor: default`、`user-select:none`，`::after` 细条仍 none；不进 Tab 序不抢焦点），截断文案的 `title` 原生提示可悬停弹出；`onmouseenter/onmouseleave` 悬停期间暂停倒计时（`timeLeft` 扣减 + `clearTimeout`、`.osd.hovered::after` 冻结细条），移出按剩余时长续跑，`sticky` 不参与。真机 `osd_hover_check.py`：`VK_VOLUME_UP` 触发 `播放器未开启 / player not running` → 悬停 `(1290,716)` 弹原生白提示（伸出窗口右缘）、自触发 2.07s 与 3.84s（超 2.2s）两帧裁剪逐像素相同（暂停成立）、移开 2.8s 后按剩余时长消失；截图 `verify-0.6.61/osd-hover-*.png`。`npm run check` 191 modules（index 599.99 kB）、`probe:win` 102-0、`probe:playlist` ALL PASS、store 21/0、静态契约 25/0（+D20 2 项）、几何 7 档 PASS；`release.ps1 -Bump none -SkipInstall` → MSI 99,667,968 B sha256 `B3F300B9…5E0D` → `user-install` 覆盖（exe sha `BEB781BE…CCA8B`）→ Explorer PID 66452；变更 `docs/change-note-2026-12-20-osd-r3.md`、设计 §11。取舍：可见盒不再穿透点击（播放页在 banner-slot 预留空区、非播放页为可见卡片瞬时拦截）；残留真机 120%/150% 目视仍未做。
- **OSD 第四轮 D21 被抢占 transient 保留 + 120%/150% 真机目视（2026-12-20 23:35，0.6.61 再同版本重建，纯前端 2 文件 `remote.ts`/`RemoteOsd.svelte`）**：队列项改冻结剩余 `{remaining, holdUntil, frozen}`，`parkCurrent()` 在 critical/sticky/模态三处抢占点把在屏 transient 按剩余时长入队，`drain()` 以 `q.remaining` 作本次 `ttlMs` 恢复（组件定时器与 `--osd-ms` 细条按剩余重跑）；抢占期间新到 transient 也冻结（同 key 去重最新优先）；陈旧上限 `RESUME_MAX_MS=6000`、最小时长 `MIN_RESUME_MS=400`；`osdHold(held)` 使悬停暂停与抢占冻结同一时间口径；`osdStatus()` 增 `parked`/`resumed`；不同 key transient 顶替仍为替换不保留。机检 store **35/0**（+D21 14 项）、静态契约 **27/0**（+2）、几何 7 档 PASS、`npm run check` 191 modules（index 600.89 kB）、`probe:win` 102-0、`probe:playlist` ALL PASS；真机 120%/150% 目视补齐（`osd-scale-{100,120,150}.png` + `-crop.png`：两行 `播放器未开启 / player not running` 三档均完整无裁切、盒体随 `--fs-k` 1.0/1.2/1.5 增高、倒计时条完整，`osd-scale-restore-100.png` 还原）；`release.ps1 -Bump none -SkipInstall` → MSI 95.06 MiB sha256 `FE6499BE…DF11D` → `user-install` 覆盖（exe sha `B0AE16A5…9E3F2`）→ Explorer PID 49208（`boot-0.6.61-d21.png`）；变更 `docs/change-note-2026-12-20-osd-r4.md`、设计 `docs/design-osd-2026-12-20.md` §12。残留：sticky >6s 抢占丢弃；D21 无真机可控抢占源，以 store 机检覆盖
- **OSD 第五轮 D22 sticky 常驻底图（2026-12-20 23:38，0.6.61 再同版本重建，纯前端 `remote.ts` + `RemoteOsd.svelte` 注释）**：sticky 只登记 `stickies` 注册表、不再抢占/阻塞 transient（`current` 为 critical/transient 时直接返回）；transient 仅遇 critical 入队，在屏为 sticky 时直接盖上显示整段 2200ms（计 `overlaid`），到期 `drain()` 自动回显最新 sticky；drain 顺序改 `critical → transient → sticky`，长时 sticky（如 `asr.state` 会话常驻 17s+）不再让遥控音量/静音/频道反馈过期丢弃；D21 冻结保留只保留 critical/模态两处 `parkCurrent()`（6s/400ms 只作用这两条路径）；同 key 合并、不同 key 替换、D20 悬停暂停、D12 模态不变。机检 store **42/0**（+D22 7 项）、静态契约 **28/0**（+1）、几何 7 档 PASS、`npm run check` 191 modules（600.94 kB）、`probe:win` 102-0、`probe:playlist` ALL PASS；`release.ps1 -Bump none -SkipInstall` → MSI 95.05 MiB sha256 `D133D919…32967` → `user-install` 覆盖（exe sha `A7431CE5…4954`）→ Explorer PID 45256（`boot-0.6.61-d22.png`、`osd-d22-smoke.png`）；变更 `docs/change-note-2026-12-20-osd-r5.md`、设计 `docs/design-osd-2026-12-20.md` §13。残留：真机无 long-lived sticky 可控事件源，以 store 机检覆盖
- **全栈清理轮 批次 1+2（2026-12-21 12:20，0.6.61 再同版本重建，39 文件 +77 / -221 行，无行为变更）**：批次 1 死代码——壳删 `backend_router::disk_attached`（零调用），21 处仅单测使用的构造/观测口加 `#[cfg_attr(not(test), allow(dead_code))]`（不删不离散），`download.rs`/`relay.rs` 有意不 truncate 的 open 加 `#[allow(clippy::suspicious_open_options)]`；前端删 11 文件里未被任何 src/探针/门禁引用的导出（`registeredComponentIds`、`panViewForFocus`/`Intent`、`fluxFieldModel` 的 `NODE_W_MAX/LINK_W/LINK_ALPHA/focusAngle/focusRadius`、`clearIntents`、`peekQueueStep`、`getPlayerMode`、`invalidateSlots`、`RESTORE_CLASSES`+`RestoreClass`、`DENSITY_NAMES`、`CONTROL_ACTION_VISIBLE`、`validateIndex`+级联孤儿 `isValidPluginId/isSha256Hex/TRUST_LEVELS/MARKET_SCHEMA`）共 -115 行；保留 `verifyPackage`/`clearLineHealth`/`__resetSettingsSync`/`osdStatus`（门禁或探针引用）。批次 2 clippy 机械修复——壳 48→11、内核库 30→13（`is_multiple_of`/`is_none_or`/`is_some_and`/`div_ceil`/`as_chunks`/`next_back`/`strip_prefix`/`contains`/`stored.err()`/三处 `Default` 改 derive/空 if 块删除），语义等价。全套检查：`npm run check` 191 modules 0 错（600.94 kB）、probe:win 102-0、probe:playlist ALL PASS、probe:sync ALL PASS、windows-shell 215/0/11 ignored、内核 lib 315/0、Windows 可运行门禁 26 套全 0 failed（s3_script/s4 quickjs 仅 unix、perf_gate 路径分隔符为既有平台差异）。`release.ps1 -Bump none -SkipInstall` → MSI 99,672,064 B sha256 `D0933D56…24B0` → `user-install` 覆盖（exe 29,708,682 B sha256 `BFF45138…3C53`）→ Explorer PID 62300（`boot-0.6.61-cleanup-r1.png`）；变更 `docs/change-note-2026-12-21-cleanup-r1.md`。残留：批次 3 去重、批次 4 fluxdown/gallery_dl 公共任务层未做
- **全栈清理轮 批次 3 去重（2026-12-21 12:45，0.6.61 再同版本重建，25 文件 +183 / -231 行，净 -48）**：壳新增 `util.rs` 收敛 `where_exe`（3 份）/ `now_ms`（7 份且 u64/i64/u128 不一，统一 u64；`backend_router` `as i64`、`tts::started_ms` 改 u64）/ `CREATE_NO_WINDOW`（6 份常量 + `player.rs` 两处、`relay.rs` 一处魔数）；新增 `input_common.rs` 收敛 `raw_mouse` ↔ `remote_keys` 逐行相同的 `own_window_is_foreground()`/`emit_key()`（`emit_key(app: Option<&AppHandle>, key, state)`，各模块 `APP` 幂等守卫仍独立）；前端新增 `format.ts`：`readBase64`（EpgGrid/PlaylistImport 同体 + MarketView `fileToBase64` 近似体）、`fmtClock`（EpgGrid/ChronoRail 的 HH:MM，组件 `as fmt` 零改模板；PlayerView/SubtitleDemo 的 mm:ss 不合并）、`fmtBytes`（两处统一采用 DownloadPanel 完备版：MarketView MB 2 位小数→1 位、新增 GB 档与非正守卫）、`stripHostPrefix(error, prefix)`（EpgGrid 与 sourceModel 各留正则与名字）。门禁随迁：`host_contract_gate` 的 `readAsDataURL` 断言改为「PlaylistImport 调 `readBase64(` + `src/lib/format.ts` 含 `readAsDataURL`」。全套检查：`npm run check` 192 modules 0 错（600.19 kB）、probe:win 102-0、probe:playlist/probe:sync ALL PASS、windows-shell 216/0/11 ignored（+1 `util` 单测）、clippy 11 条无新增、内核 lib 315/0、26 套可运行门禁全 0 failed（host_contract 23）。`release.ps1 -Bump none -SkipInstall` → MSI 99,659,776 B sha256 `4997CD57…708F` → `user-install` 覆盖（exe 29,653,394 B sha256 `A478708D…5A22`）→ Explorer PID 70624（`boot-0.6.61-cleanup-r2.png`）；变更 `docs/change-note-2026-12-21-cleanup-r2.md`。残留：批次 4 fluxdown/gallery_dl 公共任务层、内核 3 份 `now_ms`、asr/tts 两份 `powershell()` 构造器
- **全栈清理轮 批次 4 / A1 外部任务层（2026-12-21 12:58，0.6.61 再同版本重建，4 文件：修改 3 文件 +60 / -376 + 新增 `external_task.rs` 309 行，合计 1,223 行 vs 1,231，净 -8）**：壳新增 `external_task.rs` 收录 `fluxdown` ↔ `gallery_dl` 共用的任务生命周期——`Engine`（engine/pluginId/id_prefix/command 四字段）、`State`、`TaskInner`（并集含 bytes/speed/tail）、`Task::new`（路径字段统一 `save_path`）、`Hub { tasks, seq, dir }`（`next_id` 分配 `{prefix}-{:04}` + `insert`，非全局单例）、`task_json`（15 键同形）、`task_id`/`cancel`/`list`/`remove`、`kill_pid`、`spawn_worker`（线程名照抄 `fx-fx-0001`）；两模块保留各自 `MGR`/`ENGINE`、`probe`/`start` 与 worker（`run_ffmpeg`/`run_external` vs `build_command`/`push_tail`/`run_task`），`cancel`/`list`/`remove` 一行转发；错误串与 `task_json` 逐字不变，唯一可观察差异是 gallery-dl 取消多一行 `[gallery-dl] cancel id=…` 日志。`fluxdown.rs` 739→579（+25/−185）、`gallery_dl.rs` 492→335（+34/−191）、`main.rs` +`mod external_task;`；新增 2 个单测（ID 递增、cancel/remove 状态流转）。全套检查：`npm run check` 192 modules 0 错（600.19 kB）、probe:win 102-0、probe:playlist/probe:sync ALL PASS、windows-shell **218/0/11 ignored**（216+2）、clippy 11 条无新增、内核 lib 315/0、26 套可运行门禁全 0 failed；`release.ps1 -Bump none -SkipInstall` → MSI 99,651,584 B sha256 `21846A6C…91E0` → `user-install` 覆盖（exe 29,654,334 B sha256 `91E7EC9C…D9F59`）→ Explorer PID 64860（`boot-0.6.61-cleanup-r3.png`）；变更 `docs/change-note-2026-12-21-cleanup-r3.md`。注：`Hub::create` 落为 `next_id`+`insert`（fluxdown 默认文件名要用分配到的 id）；首跑全量单测 `fluxdown::tests::real_hls_download…` 偶发红一次，重跑/单跑均过、worker 未改。残留：内核 3 份 `now_ms`、asr/tts 两份 `powershell()`、`download.rs` 不并入
- **全栈清理轮 批次 5 残留收口（2026-12-21 13:11，0.6.61 再同版本重建，7 文件 +91 / -95，净 -4）**：壳 `util.rs`（40→103）新增 `utf16le`/`base64`（自 `tts.rs` 迁来，原 `pub fn`）、私有 `encoded_command`、`pub fn powershell(script) -> Command`（默认 stdout 管道）；`asr.rs` 2328→2308 删本地 `encoded_command`/`powershell`、4 处调用不变；`tts.rs` 429→386 删本地 `utf16le`/`base64`/`encoded_command`/`powershell`，3 处调用链 `.stdout(Stdio::null())` 保持原 stdout 置空语义，测试 base64 向量改引 `crate::util::base64`；新增单测 `powershell_builder_encodes_script_into_args`。内核 `kernel/mod.rs`（28→38）新增唯一 `pub fn now_ms() -> u64`；`event_bus.rs` 删本地定义改 `pub use super::now_ms`（保留 `event_bus::now_ms` 路径给 `plugins::download_direct`）；`shell/crash_hook.rs`（`#[cfg(unix)]`，Windows 不编译、本机未实编）删本地同签名实现改引 `crate::kernel::now_ms`；`shell/host_api.rs` 删本地 `fn now_ms() -> i64` 改引内核版，并在 4 处落库/备份位置显式 `as i64`（`plugin_config_set` 的 `updated_at`、备份导入 `updatedAt` 缺省、`source_config_set` 及其旁源配置 `plugin_config_save`）。全套检查：`npm run check` 192 modules 0 错、probe:win 102-0、probe:playlist/probe:sync ALL PASS、windows-shell **219/0/11 ignored**（218+1）、clippy 壳 11/内核库 13 无新增、内核 lib 315/0、26 套可运行门禁全 0 failed；`release.ps1 -Bump none -SkipInstall` → MSI 99,647,488 B sha256 `9D41FB35…6AAA` → `user-install` 覆盖（exe 29,666,942 B sha256 `65474235…30DA`）→ Explorer PID 73772（`boot-0.6.61-cleanup-r4.png`）；变更 `docs/change-note-2026-12-21-cleanup-r4.md`。清理轮收尾：批次 1+2/3/4/5 全部完成，仅 `download.rs` 不并入公共层
- **全栈清理轮 批次 6 直链下载并入公共任务层（2026-12-21 13:18，0.6.61 再同版本重建，4 文件 +246 / -265，净 -19）**：`external_task.rs` 309→388 取三引擎并集——`Engine` 增 `json_engine`（直链日志前缀 `download` 但前端路由名 `direct`，`task_json.engine` 取它；fluxdown/gallery 值不变），`State` 增 `Paused`，`Task` 增 `pause`/`worker`/`undo_deadline`/`sample` 与 `set_state`/`state`/`set_error`，`Hub` 增 `graveyard`、`find` 转 `pub`，`task_json` 现算 `undoRemainingMs`，抽出 `remove_in` 并把 `Paused` 列入拒删，新增单测 `paused_task_is_active_and_undo_deadline_is_serialized`；`download.rs` 1029→929 删本地 `State`/`Task`/`Manager`/`task_id`/`find_task`/`THREAD_SEQ`，改 `static MGR: OnceLock<Mutex<Hub>>` + `const ENGINE { engine: "download", json_engine: "direct", id_prefix: "dl", command: "download" }` + `Task::new`/`next_id`/`insert`/`spawn_worker`/`task_json`/`remove_in`，只留 WinHTTP 流、`refresh_metrics`/`to_json`、`pause`/`resume`/`cancel`（5s 撤销）/`undo`/`reap`/文件名与路径工具/`default_dir`；`fluxdown.rs`/`gallery_dl.rs` 各 +1 行 `json_engine`。可观察差异：任务 JSON 13→15 键（增 `engine:"direct"`、`pluginId:"com.acme.download-direct"`，前端本有同值缺省）、`percent` 由 f64 变 f32 序列化、线程名 `dl-1`→`dl-dl-0001`、`createdMs`/`updatedMs` 同一次取时；错误串/日志/列表形状/撤销与续传语义逐字不变。全套检查：`cargo check` 0 错、`npm run check` 192 modules、probe:win 102-0、probe:playlist/probe:sync ALL PASS、windows-shell **220/0/11 ignored**（219+1，含 `download::tests::real_download_resume_and_undo_against_local_server` 真跑通过）、clippy 11 条无新增、内核 lib 315/0、26 套门禁全 0 failed；`release.ps1 -Bump none -SkipInstall` → MSI 99,647,488 B sha256 `E601F5FD…ABAE` → `user-install` 覆盖（exe 29,635,109 B sha256 `66C84A4B…8987`）→ Explorer PID 74204（`boot-0.6.61-cleanup-r5.png`）；变更 `docs/change-note-2026-12-21-cleanup-r5.md`。清理轮收尾：批次 1+2/3/4/5/6 全部完成，无遗留拆分项

- **批 3-pre 落地（2026-12-20 14:20，0.6.56 基线未发版）**：D7 两桶配额（mt=8 / ai_aux=2、`Busy` 带 `task=`）、D8 `cache_key_task` 与 `cacheByTask` 分区计数（`mt` 键逐字兼容）、候选 B `ai_status` 汇聚视图、§9.4 `app.settings.translation.backend` 与设置页「翻译与 AI」卡片（后端单选 / 试译 / 状态 / 清缓存 / 复位熔断）、`live_bilingual` 接设置后端；顺带用 `run_stream_checked` 注入式代次校验消除两个既有单测的并发竞态。全量验证：windows-shell **167/0/8**（连续 3 次稳定）、真机 ignored **8/8**、`npm run check` 191 modules、`probe:win` 102-0、`probe:playlist` ALL PASS；**未升版本、未出包、未发版**。
- **批 5 声音翻译落地（2026-12-20 14:05，0.6.56 基线未发版）**：新增 `windows-shell/src/tts_queue.rs`（D5 定稿队列 + ducking 四态 + restore guard + `Speaker`/`VolumeControl` 双 seam），`live_bilingual.rs` 加 `VoiceSink` 与 `QueueVoice` 使唯一编排者在译文回填后提交定稿，`main.rs` 4 条命令 + `tts_stop`/Exit/换台收尾，`translate_online.rs` 两处 `temperature=0`，前端「声音翻译」入口与 `feedback('live_voice')`。全量验证：windows-shell **161/0/8**、真机 ignored **8/8**、`npm run check` 191 modules、`probe:win` 102-0、`probe:playlist` ALL PASS；**未升版本、未出包、未发版**。
- **批 1 直播双轨落地（2026-12-20 13:00，0.6.56 基线未发版）**：新增 `windows-shell/src/live_bilingual.rs`（`LiveEngine` 泛型编排者 + `RouterTranslator` / `AssSink` / `AppStateSink` 三个 seam），`live_state::SegmentEvent` 补 `seq`/`lang` 对齐 §7.8，`bilingual.rs` 的 ASS 样式/转义/IPC 改 `pub(crate)` 复用，`engine::emit_live_state` 去掉 `allow(dead_code)` 并接入，`main.rs` 加 4 条命令且 `play_open` 换台先停双轨 + bump 唯一代次，前端控制条/移动端加「直播双轨」入口并接 `feedback('live_dual')`。补 F11 残留：ASS 写盘前与 `sub-reload` 前各做一次 `gen == LIVE_GEN` 校验。全量验证：windows-shell **131/0/6**、真机 ignored **6/6**（新增 `live_bilingual_real_dual_track_with_local_llama`）、`npm run check` 191 modules、`probe:win` 102-0、`probe:playlist` ALL PASS；**未升版本、未出包、未发版**。
- **OSD 展示层落地（2026-12-20 12:41，独立文档 §6）**：按 OSD-1～3、OSD-5～8 编码——`remote.ts` 分级契约/cap=8 队列/`osdStatus`/`feedback`/三白名单 topic 消费/模态静默 observer，`RemoteOsd.svelte` 分档定时与 52px 限高/fade/ARIA/z=19，`App.svelte` `source:alert` 升 critical 且非播放页才挂最外层，`PlayerView.svelte` banner-slot 52px 承载 C 族 + 反馈统一 + `contenteditable` 让位 + 浮层互斥。OSD-4 留批 1。全量验证：191 modules 构建通过、probe:win 102-0、probe:playlist ALL PASS、windows-shell 121/0/5、s3_remote_gate 3/3、store 机检 13/13、静态契约 18/18；**未升版本、未出包、未发版**。

## 12. 修订记录

| 时间 | 改动 | 触发 |
|------|------|------|
| 首版 | 场景化设计（电影/直播、ASR、免费模型、双通道、成熟软件最优设计、声音翻译） | 多轮问答累积 |
| 23:20 | §7 重写为「语音识别翻译」：本机 FunASR 实测表、ASR-O1…O7、延迟由 3–4s 下修到 1.2–1.8s | 用户「语音识别翻译 / 继续优化」 |
| 23:23 | 新增 §7.5 缺口 G1–G5（对 `asr.rs` 行号）、§7.6 改造 C1–C6 | 用户「继续优化」 |
| 23:25 | 新增 §7.7 插件化归属（seam/manifest/实现/transport 四层判定） | 用户「是插件化设计吗」 |
| 23:27 | 新增 §7.8 事件协议与参数默认值、§7.9 验收用例矩阵、目录、本节 | 用户「继续优化」 |
| 23:30 | 新增 §7.10 英文端到端最小原型实测（0.74s/单段，F1 发现） | 用户「ASR→MT 英文端到端先搭个最小模型试」 |
| 23:40 | 新增 §7.11 第二轮原型（O1/O5/O6 实测，A4 阈值修订，F2/F3 发现）；§6 加 F2/F3；§7.9、§11、目录同步 | 用户「继续」 |
| 23:50 | 新增 §7.12 第三轮（F2 根因隔离确认、A5 overlap 实测）；O4 200ms→400ms；F2 条目细化；§11 同步 | 用户「继续优化」 |
| 23:55 | 新增 §7.13 第四轮（merge+polish 实测、LocalAgreement-2 定稿模拟）；A5 表格按 15 词口径复算修正；O4/A5/参数表/§11/目录同步 | 用户「继续优化」 |
| 23:59 | 新增 §7.14 第五轮（overlap 精测修正 O4 默认、LSA→MT 端到端闭环时间线）；F4/F5、A9/A10；O4/C4/参数表/7.12/7.13 加修正标注；§11/目录同步 | 用户「继续」 |
| 00:05 | 新增 §7.15 第六轮（5 句连续流、静音确认句末、F6 切点毫秒敏感）；A11、§6 F6、§11/目录同步 | 用户「优化」 |
| 00:10 | 新增 §7.16 第七轮（双通道调度原型 14/14 PASS、F7 连接被拒 ~2.0s）；§6 F7、§9.2/§9.5/§11/目录同步 | 用户「继续」 |
| 06:40 | **0.6.53 代码落地**：C1/C2/C3/C5/C6 + F1 编码、测试（87 passed/4 ignored）、构建 MSI 并用户级安装；§5/§7.6/§11 同步 | 用户「继续执行未完成」 |
| 06:50 | **审计小版本 0.6.54**：补 C2 降级兜底（`--keep-tags` 语种）、`to` 自动反向、缓存键加 endpoint；同步 §6 风险/§7.8 键公式/§11/修订记录 | 用户「核查有无遗漏和进一步改进」/「继续」 |
| 07:20 | **0.6.55 代码落地（批 1.5 + 前端入口）**：F8 解除、F10 新增，§5/§6/§7.17/§9.3/§11/目录同步；`docs/change-note-2026-12-20-0.6.55.md` | 用户列出的待办 +「继续」 |
| 07:30 | 新增 §7.18 第九轮（落地状态复核、F11–F15 架构性约束、D1–D6 优化决策、批 2.5）；§6 加 F11–F15、§5 加批 2.5 与注记、§9.2 规则 4 单 gen 源修正、§7.8 事件通道收窄、§11/目录同步 | 用户「继续优化设计」 |
| 07:35 | **0.6.56 代码落地（批 2 双通道调度）**：`backend_router.rs` + 4 条宿主命令 + 后台 `/health` 探活，原型 T1–T13 规则 Rust 化、17 单测 + 1 真机自检；§5/§9.3/§11/目录同步；`docs/change-note-2026-12-20-0.6.56.md` | 用户列出的待办 +「继续」 |
| 12:05 | **批 2.5 代码落地（D1–D4，0.6.56 基线未发版）**：`live_state.rs` 唯一代次源 + `SegmentBus`、router 注入 gen 源与缓存单主、`Busy` + `inflight`、`engine::emit` gen/白名单、前端按 gen 丢弃；12 新增单测（121 passed / 5 ignored）、5 真机 ignored 全过、`npm run check` / `probe:win 102/0` / `probe:playlist` 全 PASS；§5/§11/文档头同步，`docs/change-note-2026-12-20-batch-2.5.md` | 用户「先按 D1–D4 把批 2.5 落地，改完再跑一遍」 |
| 12:20 | 新增 §13 AI 能力扩展设计（底座盘点 / 六条判据 / A–F 候选 / 不做清单 / 落地顺序与验收）、§6 补 F16/F17（在途配额与缓存命名空间）、D7/D8 优化决策；目录/§11/文档头同步 | 用户「适合本软件，AI 方面还有其他设计吗。补充并优化」 |
| 12:24 | 新增独立文档 `docs/design-osd-2026-12-20.md`（OSD 分级 + 限高 + 接 D2 白名单出口；O1–O8、D9/D10、`round10_osd.py` 量化）；目录加 §14 指针、§11/文档头同步；未改源码、未发版 | 用户「osd优化」 |
| 14:20 | **批 3-pre 落地并跑全量验证（0.6.56 基线，未发版）**：D7 分桶配额 + D8 task 命名空间 + 候选 B `ai_status` + §9.4 翻译后端设置与 `translation_route` 前端入口；顺带加固 `asr_stream` 并发 seam；167/0/8（×3 稳定）+ 真机 8/8、`npm run check` 191 modules、`probe:win` 102-0；§5/§11/§13.2/§13.5/文档头同步，`docs/change-note-2026-12-20-batch-3pre.md` | 用户「继续」 |
| 14:05 | **批 5 落地并跑全量验证（0.6.56 基线，未发版）**：`tts_queue.rs`（D5 定稿队列 + ducking 四态 + restore guard）、`live_bilingual` VoiceSink 接缝、`main.rs` 4 条命令与 `tts_stop`/Exit/换台收尾、`translate_online` 两处 `temperature=0`、前端「声音翻译」入口与 `feedback('live_voice')`；161/0/8 + 真机 8/8、`npm run check` 191 modules、`probe:win` 102-0、`probe:playlist` ALL PASS；§5/§11/文档头同步，`docs/change-note-2026-12-20-batch-5.md` | 用户「继续」 |
| 13:35 | **批 4 / C4 落地并跑全量验证（0.6.56 基线，未发版）**：`asr_stream.rs` 路线 A + mask-k / LSA-2 / VAD 静音确认 / 帧精确切窗；`asr.rs` 补 `stream_srt`/`stream_prefix`/`wav_window`/`pcm_window` 复用接口；`main.rs` 3 条命令与换台/Exit 收尾、前端「语音识别流」入口；147/0/7 + 真机 7/7、`npm run check` 191 modules、`probe:win` 102-0；`docs/change-note-2026-12-20-c4.md` | 用户「继续」 |
| 13:00 | **批 1 落地并跑全量验证（0.6.56 基线，未发版）**：`live_bilingual.rs` 双轨唯一编排者 + 10 单测 + 1 真机自检；§7.8 段事件契约补 seq/lang、`bilingual.rs` ASS 复用、`emit_live_state` 启用、`play_open` 换台隔离、前端入口；F11 残留 `sub-reload` gen 校验与 OSD-4 一并完成；§5/§11/文档头/独立 OSD 文档同步，`docs/change-note-2026-12-20-batch-1.md` | 用户「下批主线仍是批 1 live_bilingual.rs」 |
| 12:41 | **OSD-1～3、5～8 落地并跑全量验证（0.6.56 基线，未发版）**：前端 4 文件；`npm run check` 191 modules、`probe:win` 102-0、`probe:playlist` ALL PASS、windows-shell 121/0/5、`s3_remote_gate` 3/3、真实 store 队列机检 13/13、CSS/契约静态机检 18/18；新增 `docs/change-note-2026-12-20-osd-1-8.md`，两份设计文档状态同步；OSD-4 留批 1 | 用户「可以，按 OSD-1～8 落地并跑全量验证」 |
| 12:32 | 独立文档扩到 281 行：新增 §9 播放中交互 OSD / 只读 OSD 全面优化（三族分层、I1–I9、D11–D16、`round11_osd_interaction.py` 量化、OSD-5～8 验收）；§6/§7/§8/文档头同步，主文档目录 §14 / §11 / §12 / 文档头同步；未改源码、未构建、未发版 | 用户「播放中的交互osd和其他只读osd，全面进一步优化」 |
| 07:00 | 新增 §7.17 第八轮（F8/F9 落地前接口核查、VAD 切点原型、mask-k + 尾部确认窗策略）；§5 加批 1.5 与 C4 路线 A、§6 F8/F9、§9.3 前置约束、§11/目录同步 | 用户「继续设计和优化」/「继续」 |
| 19:06 | **0.6.58 发布（D4 译文缓存落盘 + 在线模型配置入口/热刷新）**：内核 `translation_cache_*` 7 方法 + 5 条共享命令，`backend_router` `CacheDisk` seam / 写穿透 / 回灌 / 热刷新 / `HostCacheDisk`，`translate_online` 脱敏与合并校验 + 硅基流动预设，设置页「翻译与 AI」在线配置区；190/0/9 + 内核 lib 315 与全部 gate、`npm run check` 596.74 kB、`probe:win` 102/0；MSI 95 MiB 用户级安装并启动验收；§11/文档头/目录同步，`docs/change-note-2026-12-20-0.6.58.md` | 用户「把缓存落盘和在线模型 Key 端到端做完」 |
| 19:42 | **0.6.59 发布（候选 C 语音意图语义兜底）**：新增 `ai_voice.rs`（规则未命中才起后台线程、本机回环 `local_cfg()`、`task=voice` 走 `ai_aux` 桶、严格 JSON + 15 项 `ALLOWED_IDS` + `MIN_CONFIDENCE=0.75`、失败/换台 `Degraded` 不产生 `Action`、`voice.intent` 事件）；`ai_derived::infer_cached_with_cfg`、`backend_router::local_cfg()`、`LIVE_TOPICS` 增 `voice.intent`、`engine::emit_live_state_for`、`asr.rs` `semanticPending`、`ai_voice_request/status`、前端 `consumeVoiceIntent` 与设置页状态行；200/0/10 + 真机 ignored 通过、内核 lib 315 与全部 gate、`npm run check` 597.39 kB、`probe:win` 102/0；MSI 95.03 MiB 用户级安装并启动验收（PID 57848）；§13.3/§13.5/§11/文档头同步，`docs/change-note-2026-12-20-0.6.59.md` | 用户「先做候选 C」 |
| 20:29 | **0.6.60 发布（F10 残余收口 + cache_store 代次竞态修复）**：`net_transport.rs` `CancelToken` 状态机/`RequestGuard`/`request_once_cancellable`/`post_json_timed_cancellable`，`post_json_deadline_task` 超时跨线程 `WinHttpCloseHandle` 请求句柄立即打断阻塞调用并归还配额（300 轮压测 0 异常）；`backend_router` `cache_store` 当前代次落库 + `cache_store_if_gen`，`ai_derived` 用显式 gen；204/0/10 连跑 3 次稳定 + 内核 lib 315 与全部 gate、`npm run check` 597.39 kB、`probe:win` 102/0；MSI 95.02 MiB 用户级安装并启动验收（PID 36788）；§6/§7.18/§11/文档头同步，`docs/change-note-2026-12-20-0.6.60.md` | 用户「F10 残余也测一下」 |
| 21:26 | **0.6.61 发布（候选 D 多 ASR 并发仲裁）**：新增 `asr_arbiter.rs`（`race` 并发 + 250ms 快通 + `arbitrate_outcomes` 只交内核 `arbitrate` 唯一胜者 + 换台全丢弃 + `estimate_confidence` 确定性规则），`asr.rs` `recognize_arbitrated` 生产入口接三路径 + 双 `LIVE_GEN` 校验，`main.rs` 2 命令 + `ai_status.asrArbitrate`，前端设置页状态行；215/0/11 + 真机 ignored `dual_engine_real_arbitration_on_fixture` 通过（considered=2 → SenseVoice 88 胜 / 快通 considered=1），`probe:win` 102/0；MSI 95.05 MiB 用户级安装并启动验收（PID 58176，`verify-0.6.61/`）；§13.3/§13.5/§11/文档头同步，`docs/change-note-2026-12-20-0.6.61.md` | 用户「候选 D 多 ASR 候选仲裁」|
| 21:49 | **候选 D 真机 A/B 评测 + 分档结论补入限制说明**：AISHELL-1 S0002 40 条标注集，A 单引擎 vs B 仲裁 CER 逐字恒等 0.0584（40/40 全选 SV、0 差异），Nano 本批更准（0.0337 / 数字归一后 0.0125 vs SV 0.0309），6 条真错被先验差淹没；**§13.3 D 行限制③明确「分档 grace 在先验主导 confidence 规则下无收益，质量优先应改 confidence 规则」**，change-note 0.6.61 §4 同步；报告 `docs/arbitration-ab-report-2026-12-20.md`。只出设计与评测，未改源码、未发版 | 用户「补一组真机标注集做准确率 A/B」＋「把分档结论补进限制说明」|
| 21:50 | **电影 / VOD 解禁条件 + 前置验证清单写入 §11 未做项**：三步离线流水线仍暂缓，列 5 条解禁前置（真实硅基流动 Key → Hunyuan-MT-7B 反思/润色元指令 5 句实测 → 断句合并与「条数一致」验收口径冲突先定夺 → 3× 请求量与 6s 超时实测 → 术语表单建独立派生域），附解禁后改动面（术语域/CPS 重切/worker 三步/断句，电影 15–25 句分场景）。只评估，未写完整设计稿、未改源码、未发版 | 用户「把电影解禁条件和前置验证清单写进未做项」|
| 21:55 | **HLS 音频采集源详细设计（独立文档 + §7.19/§11）**：`docs/design-hls-audio-source-2026-12-20.md` 出完整设计——`HlsWindowSource` 接口（复用 `PcmTailSource` 尾部轮询 + `-reconnect`/`-map 0:a:0`）、时间轴锚点校准（复用 mpv 已 observe 的 `time-pos` → `player::info().position_ms`，启动锚点 + 每 10 窗重校 >250ms 平移 / 连续 3 次 >1s 报 `E_HLS_DRIFT`）、换台生命周期（`current_gen` 入口校验 + Drop kill + 新 gen 重启）、H1–H8 可机检验收（含真机 HLS 闭环 ignored）。只出设计稿，未改源码、未构建、未发版 | 用户「为 HLS 音频采集出详细设计」|
| 22:20 | **断网降级真机验证（0.6.61 已装 exe，未改源码/未发版）**：设置页「试译 / 在线试译」+ 在线 endpoint 可逆替换 + 本地 mock 8090 + llama-server Hy-MT3 @8080 → 双失败 `degraded · 3451ms · 降级保留原文` / 本地挂+在线通 `【在线mock】… · online-openai · 2100ms` / 本地通 `晚上好。 · local-hymt3 · 276ms` / 强制在线挂 65530 → 「1400ms 应用层 deadline；目标端口无监听（立即熔断）、degraded:1」/ 改回 mock `online-openai · 8ms`（同句二次 `cache · 0ms`）。验证后还原 endpoint 8080、清 8080/8090、停 llama-server；未测熔断冷却 15s 到期自动回通道；报告 `docs/offline-degrade-verification-2026-12-20.md` | 用户「直接先跑断网降级真机验证，把零成本的那项收掉」|
| 22:35 | **在线通道真实 Key 端到端通过（0.6.61 已装 exe，仅改测试代码）**：用户填好硅基流动 Key（`tencent/Hunyuan-MT-7B`），真机 ignored `online_real_siliconflow_end_to_end` 通过（4/4 句中文正确、单句 294–758ms、4 句 1680ms、同句二次 `cached=1/backend=cache`；直连复核 `model=tencent/Hunyuan-MT-7B`）；修测试自身 bug（二次缓存断言误用 `Choice::Local` 的 `disk_request` → 改同 `Choice::Online`）；全量 215/0/11 不变。档位确认：在线=质量档（电影首选/直播兜底），电影解禁前置第 1 条满足；未重编 MSI、未发版；§11/未做项同步 | 用户「帮我跑一下在线端到端，确认档位」|
| 22:52 | **在线模型元指令实测（解禁前置第 2 条）**：`tencent/Hunyuan-MT-7B` 三组实验（E1 自反思三步 / E2 植入缺陷检出 ×3 提示版本 / E3 压行宽 ×3 版本，5 句、temp 0）→ 判定**不能稳定执行元指令**（反思 4/5 误报 0 真问题、植入缺陷检出 2–3/5、few-shot 示例照抄、JSON 缺 `]` 严格合法 0–1/5；压行宽字数仅 2/5 达标；三步 3–5× 耗时无改进）→ 不按三步出详细设计，维持单遍 + 本地确定性机检；报告 `docs/hunyuan-mt7b-meta-instruction-test-2026-12-20.md`，§11 解禁清单第 2 条与 §11/§12 同步；只调 API，未改源码、未发版 | 用户「把解禁前置第 2 条那 5 句实测跑一遍」|
| 23:00 | **电影解禁前置 ③④⑤ 实测**：③ 断句——LLM 语义合并失败（重编号/跨句/同 prompt temp 0 不稳定），本地规则 2/2 命中，合并单元 CPS ≤7.1，给出新验收口径（本地分组+合并单元翻译+区间并集 CPS，废弃条数一致）；④ 成本/超时——movie online 超时实为 8s，单遍批 12–15 安全（2.8–4.7s）、批 25 丢条（24/25, 7.8s），三步批 12 串行 22–29s（反思/润色超时，润色 schema 失败），90min 800 cues 单遍 67 请求 268s/15.8k tok vs 三步 201 请求 1719s/125.6k tok；⑤ 术语域——现状无表（dict.tsv 不可复用），注入命中 6/10→10/10（+38 tok/批），抽取仅候选，须建独立派生域；总判定电影三步仍暂缓（②④ 硬否）；报告 `docs/movie-unlock-preconditions-3-4-5-test-2026-12-20.md`，§11/§12 同步；只调 API，未改源码、未发版 | 用户「③④⑤ 也按同样方法实测一遍」|
| 23:12 | **OSD 第二轮优化 D17–D19（0.6.61 同版本重建并安装）**：sticky 注册表（critical/另一 sticky 抢占不再永久丢失持久状态，过期/清除后自动恢复，`osdStatus().stickies`）；等级视觉（左色条 + 底部倒计时细条 + aria-atomic + `{#key}` 重起）；字号自适应几何（限高/槽高/宽度按 `--fs-14/--fs-11/--fs-k` 计算，修 120%/150% 溢出槽顶 15/20px 与裁字 6.25px，基准槽 59.5px 恒等 OSD+6）→ 前端 3 文件；`npm run check` 191 modules、`probe:win` 102-0、`probe:playlist` ALL PASS、store 机检 21/0、静态契约 23/0、几何 7 档 PASS；`release.ps1 -Bump none -SkipInstall` → MSI 95.05 MiB sha256 `8826D002…3720` → `user-install.ps1` 覆盖 → PID 36004、截图 `verify-0.6.61/boot-0.6.61-osd-r2.png`；变更 `docs/change-note-2026-12-20-osd-r2.md`、设计 §10、§11/§12 同步；残留 `title` 悬停限制与真机 120/150% 目视未做 | 用户「osd优化」|
| 23:20 | **OSD 第三轮 D20 悬停提示 + 悬停暂停（0.6.61 再同版本重建并安装）**：`RemoteOsd.svelte` 可见盒 `pointer-events:auto`（`cursor:default` + `user-select:none`，`::after` 保持 none，不聚焦/不进 Tab 序）→ 截断文案原生 `title` 提示可悬停；悬停暂停倒计时（`timeLeft` 扣减 + `clearTimeout` + `.osd.hovered::after` 暂停动画，移出按剩余时长续跑，sticky 不参与）；真机触发 `播放器未开启/player not running` → 弹原生提示（伸出窗口右缘）、2.07s 与 3.84s 裁剪逐像素相同、移开 2.8s 过期（截图 `verify-0.6.61/osd-hover-{1-show,2-tooltip,2b-held,3-expired}.png`）；`npm run check` 191 modules（index 599.99 kB）、`probe:win` 102-0、`probe:playlist` ALL PASS、store 21/0、静态契约 25/0、几何 7 档 PASS；`release.ps1 -Bump none -SkipInstall` → MSI 95.05 MiB sha256 `B3F300B9…5E0D` → `user-install.ps1` 覆盖（exe sha `BEB781BE…CCA8B`）→ Explorer PID 66452；变更 `docs/change-note-2026-12-20-osd-r3.md`、设计 `docs/design-osd-2026-12-20.md` §11、§11/§12 同步；取舍：可见盒不再穿透点击（播放页预留空区、非播放页可见卡片瞬时拦截）；残留真机 120%/150% 目视 | 用户「pointer-events 那个悬停提示也一起改掉」|
| 23:35 | **OSD 第四轮 D21 被抢占 transient 保留 + 120%/150% 真机目视（0.6.61 再同版本重建并安装）**：被 critical/sticky/模态抢占的 transient 冻结剩余保留（6s 陈旧上限、<400ms 不恢复、悬停暂停同口径、同 key 最新优先、`parked`/`resumed` 诊断），恢复时倒计时细条按剩余时长重跑；真机设置页「字号」100%/120%/150% 逐档截图 + 还原（`verify-0.6.61/osd-scale-*.png`，两行完整无裁切）；store 35/0、静态 27/0、几何 7 档 PASS、`npm run check` 191 modules（600.89 kB）、`probe:win` 102-0、`probe:playlist` ALL PASS；MSI 99,676,160 B sha256 `FE6499BE…DF11D` → 覆盖安装 exe sha `B0AE16A5…9E3F2` → PID 49208；变更 `docs/change-note-2026-12-20-osd-r4.md`、设计 §12 | 用户「transient 被抢占后能不能也保留」＋「真机 120%/150% 目视截图，发给我看」 |
| 23:38 | **OSD 第五轮 D22 sticky 常驻底图（0.6.61 再同版本重建并安装）**：sticky 不再抢占/阻塞 transient（仅更新注册表），transient 盖在 sticky 上显示 2.2s 到期自动回显 sticky；drain 顺序 `critical → transient → sticky`，长时 sticky 不再吞掉音量/静音/频道等瞬时反馈；D21 冻结保留只用于 critical/模态（6s 上限/400ms 下限），新增 `overlaid` 诊断；store 42/0（+7 D22）、静态 28/0、几何 7 档 PASS、`npm run check` 191 modules（600.94 kB）、`probe:win` 102-0、`probe:playlist` ALL PASS；MSI 99,672,064 B sha256 `D133D919…32967` → 覆盖安装 exe sha `A7431CE5…4954` → PID 45256；变更 `docs/change-note-2026-12-20-osd-r5.md`、设计 §13 | 用户「sticky 长时间占位被抢占这个问题也修掉」 |
| 12-21 12:20 | **全栈清理轮 批次 1+2（0.6.61 再同版本重建并安装）**：死代码/未引用导出去除（壳 `disk_attached`；前端 11 文件 16+ 导出 -115 行）+ clippy 机械修复（壳 48→11、内核库 30→13），共 39 文件 +77/-221、无行为变更；全套检查 `npm run check` 191 modules、probe:win 102-0、probe:playlist/probe:sync ALL PASS、windows-shell 215/0、内核 lib 315/0、26 套可运行门禁全 0 failed；MSI 99,672,064 B sha256 `D0933D56…24B0` → 覆盖安装 exe 29,708,682 B sha256 `BFF45138…3C53` → PID 62300（`boot-0.6.61-cleanup-r1.png`）；变更 `docs/change-note-2026-12-21-cleanup-r1.md` | 用户「全栈扫描软件，进行优化代码，冗余代码，等核查和优化」＋「做 1+2，先跑全套检查」 |
| 12-21 12:45 | **全栈清理轮 批次 3 去重（0.6.61 再同版本重建并安装）**：壳 `util.rs`（`where_exe`/`now_ms`/`CREATE_NO_WINDOW`）+ `input_common.rs`（`own_window_is_foreground`/`emit_key`）+ 前端 `format.ts`（`readBase64`/`fmtClock`/`fmtBytes`/`stripHostPrefix`），22 文件改 + 3 新文件共 25 文件 +183/-231；`host_contract_gate` 断言随迁；全套检查 192 modules、probe 三套 PASS、windows-shell 216/0、内核 lib 315/0、26 套门禁 0 failed；MSI 99,659,776 B sha256 `4997CD57…708F` → 覆盖安装 exe 29,653,394 B sha256 `A478708D…5A22` → PID 70624（`boot-0.6.61-cleanup-r2.png`）；变更 `docs/change-note-2026-12-21-cleanup-r2.md` | 用户「做 3」 |
| 12-21 12:58 | **全栈清理轮 批次 4 / A1 外部任务层（0.6.61 再同版本重建并安装）**：新增壳 `external_task.rs`（`Engine`/`State`/`TaskInner`/`Task::new`/`Hub`/`task_json`/`task_id`/`cancel`/`list`/`remove`/`kill_pid`/`spawn_worker`，2 单测），`fluxdown.rs` 739→579、`gallery_dl.rs` 492→335、`main.rs` 加 `mod`；错误串/JSON 逐字不变，gallery 取消多一行日志；全套检查 192 modules、probe 三套 PASS、windows-shell 218/0、内核 lib 315/0、26 套门禁 0 failed；MSI 99,651,584 B sha256 `21846A6C…91E0` → 覆盖安装 exe 29,654,334 B sha256 `91E7EC9C…D9F59` → PID 64860（`boot-0.6.61-cleanup-r3.png`）；变更 `docs/change-note-2026-12-21-cleanup-r3.md` | 用户「按默认做，开工」 |
| 12-21 13:11 | **全栈清理轮 批次 5 残留收口（0.6.61 再同版本重建并安装）**：壳 `util.rs` 收 `powershell()`/`utf16le`/`base64`（asr/tts 两份构造器合一，tts 3 处链 `.stdout(Stdio::null())`），内核 `kernel/mod.rs` 出唯一 `now_ms() -> u64`（`event_bus` 改 `pub use` 保留路径、`crash_hook`/`host_api` 改引、host_api 4 处 `as i64`），7 文件 +91/−95 净 −4；全套检查 192 modules、probe 三套 PASS、windows-shell 219/0、内核 lib 315/0、26 套门禁 0 failed；MSI 99,647,488 B sha256 `9D41FB35…6AAA` → 覆盖安装 exe 29,666,942 B sha256 `65474235…30DA` → PID 73772（`boot-0.6.61-cleanup-r4.png`）；变更 `docs/change-note-2026-12-21-cleanup-r4.md` | 用户「把 now_ms 和那两个构造器也加上」 |
| 12-21 13:18 | **全栈清理轮 批次 6 直链下载并入公共任务层（0.6.61 再同版本重建并安装）**：`external_task.rs` 309→388（`Engine.json_engine`、`State::Paused`、`Task` 增暂停/worker/撤销期限/采样与三个方法、`Hub.graveyard`/`find`、`task_json` 现算 `undoRemainingMs`、`remove_in` 拒 `Paused`、+1 单测）；`download.rs` 1029→929 改用共用 `Task`/`Hub`/`task_json`/`spawn_worker`，保留 WinHTTP 与暂停/5s 撤销；fluxdown/gallery 各 +1 行 `json_engine`；差异：JSON 13→15 键（engine=`direct`、pluginId）、percent f32、线程名 `dl-dl-0001`；全套检查 192 modules、probe 三套 PASS、windows-shell 220/0、内核 lib 315/0、26 套门禁 0 failed；MSI 99,647,488 B sha256 `E601F5FD…ABAE` → exe 29,635,109 B sha256 `66C84A4B…8987` → PID 74204（`boot-0.6.61-cleanup-r5.png`）；变更 `docs/change-note-2026-12-21-cleanup-r5.md` | 用户「下载.rs 也并入公共层，跟画廊_dl 保持一致」 |
| 23:10 | **E2 植入缺陷检出整理为缺陷报告**：`docs/hunyuan-mt7b-e2-defect-report-2026-12-20.md`（15 次调用=3 提示×5 句植错草稿）——严格正确检出 4/15、有效 7/15、误归因 3/15、示例照抄 4/15、显式漏报 1/15；严格 JSON 合法 2/15（13 条尾部缺 `]`/`}` 或 `}}]` 错序，模式化修复后 15/15 可解析），`type` 14/14 恒 omission，增译 0/3，P3 延迟 11.15s 超 8s 预算；根因=翻译专训无结构化约束+示例具体 detail 被照抄+无 grounding；建议=本地尾部修复/示例去具体化/不以 hasIssues 门禁/本地确定性机检主判。只写文档，未改源码、未发版 | 用户「把 E2 检出结果整理成一份缺陷报告」|

> 原型阶段（23:30–00:10）除 `.workbuddy/tmp/asr-e2e/` 实验外零代码改动；**2026-12-20 06:40 起进入落地：0.6.53 已发版（ASR 真时间轴 + 语种 + ASR→MT 串联 + F1）**。

## 13. AI 能力扩展设计：适合 FluxHub 的其它 AI 用法（2026-12-20 12:20 补充）

### 13.1 判断前提：已有一套「AI 推理底座」，但只用于翻译

先盘点**已落地**的能力（不是设想），这决定了新增 AI 设计该长什么样：

| 层 | 已具备 | 代码位置 |
|----|--------|----------|
| 内核 · 翻译链 | `TranslateProvider` 可替换链、`CONTEXT_WINDOW=3` / `window_context`、`TranslationChain` 双层缓存（内存 + `ns_get/ns_set` 持久化）、超时/不支持一律 `continue` 不阻断主播放 | `src-tauri/src/plugins/s7_ai_chain.rs:30/33/48/199/221` |
| 内核 · 语音 | `normalize_voice` 规则式意图（"无法识别不猜"）、`VoiceRouter` 降级、`arbitrate` 多 ASR 候选确定性唯一、`AsrBrand::{Local,Cloud}` 选路枚举 | `s7_ai_chain.rs:541/608/659`、`src-tauri/src/seam/asr.rs:22` |
| 内核 · 朗读联动 | `TTS_READ_TOPICS` 白名单 + `TtsController`，`s8_reader::ReadingChain` 选中文字复用翻译链、章节文本复用 TTS | `s7_ai_chain.rs:321/350`、`s8_reader.rs:11/20` |
| 壳层 · 推理传输 | `post_json_deadline`（应用层 watchdog、`HttpError::{Connect,Timeout,Busy,Http,Other}`、在途上限 8、`deadline_inflight()`）、`translate_online` 的 OpenAI-compatible `/v1/chat/completions` | `windows-shell/src/net_transport.rs:540-605`、`translate_online.rs` |
| 壳层 · 调度 | `backend_router`（双通道场景路由、LRU 2048 单主缓存、429/5xx 熔断 + 半开、代次隔离、`force`/degraded）、`live_state`（唯一 `LIVE_GEN`、`SegmentBus`、topic-gen 契约） | `windows-shell/src/backend_router.rs`、`live_state.rs` |
| 壳层 · 感知/发声 | 本地 ASR 三引擎（SenseVoice 主 / Fun-ASR-Nano 托底 / whisper-cli / SAPI）、SAPI TTS、`asr_translate_file` 真时间轴 | `windows-shell/src/asr.rs`、`tts.rs` |
| 配置与插件 | `com.acme.translate` 的 `provider/endpoint/api_key/model/allow_private`；`asr_provider` / `translate_provider` 两个可替换 seam；插件配置域持久化 | `plugins/acme.translate/flux.plugin.json`、`plugins/acme.asr/flux.plugin.json` |

**结论**：适合本软件的 AI 新能力，正确形态是「**复用底座 + 新增宿主命令 + AI 派生数据域**」，而不是引入新模型文件、新 crate、新运行时或改内核 seam。六条判据（任一不满足就否决）：

1. **不进实时播放 / 上屏路径**（播放、译文字幕、ASS 注入、朗读保持现有状态机）；
2. **不引入新 crate / 新模型文件**（本机只有 Hy-MT3 + SenseVoice + SAPI，端点已是 OpenAI 兼容）；
3. **复用 deadline / 熔断 / 缓存 / 代次**（`post_json_deadline` + `backend_router` + `LIVE_GEN`）；
4. **幻觉隔离**：AI 结果只写「派生域」，**绝不写回 EPG 源数据、播放列表、字幕文件、插件配置**；无 Key / 失败时降级为"不显示"，不阻塞主功能；
5. **控制类输出必须是枚举白名单**（沿用 `Action` 而非自由文本，保留"不猜"原则）；
6. **离线优先、可观测**（`translation_status` / `live_state_status` 口径延伸）。

### 13.2 两条新增架构约束与优化决策（F16 / F17 → D7 / D8）

在提出候选能力之前，必须先收口两处**会被任何新 AI 任务踩到**的底座问题——这是本轮对既有设计的优化：

| # | 约束 | 量化/后果 | 决策 |
|---|------|-----------|------|
| F16 | `DEADLINE_INFLIGHT` 是全局 8 路，`post_json_deadline` 无任务标签，`Busy` 无归属（D3 只区分了「不是超时」） | 辅助 AI 任务连发 8 路慢请求即可让直播译文全部 `Busy` 换通道；`translation_status.inflight` 只能看到总数，无法归因 | **D7 分桶配额**：`post_json_deadline` 增 `task` 入参（默认 `mt`），`DEADLINE_INFLIGHT` 改为按 task 的 `HashMap<String, AtomicUsize>` 或固定两桶（mt=8 / ai_aux=2）；`HttpError::Busy` 带 task 名；`deadline_inflight(task)` 与 `translation_status` 各桶可读。保持 D3 语义：Busy 不重试、不计熔断 |
| F17 | `cache_key(text, from, to, backend, cfg)` 只按 backend 名区分；D4 刚把 LRU 2048 收口成译文单主池 | AI 派生结果复用同池会冲掉热译文（直播重复句多、命中率高），另起池则重现 F14 双池与两套淘汰策略 | **D8 task 命名空间**：`cache_key` 增 `task` 前缀（`sha256(task‖norm(text)‖from‖to‖provider‖model‖endpoint‖backend)`），`mt` 为默认兼容现有键；池仍只有一处，`status` 按 task 分区计数，落盘/LRU 只演进一次 |

D7/D8 都是**小改动且不碰业务**，建议并入批 3（共用层增强）前置，可与批 1 并行，不阻塞主线批 2.5 → 批 1 → C4 → 批 5 的顺序。**（2026-12-20 14:20 已按「3-pre」编码落地并通过 §13.5 全部验收口径，见 `docs/change-note-2026-12-20-batch-3pre.md`）**

### 13.3 候选能力清单（A–F）

| 编号 | 能力 | 复用点 / 形态 | 判据核对 | 建议 |
|------|------|---------------|----------|------|
| **A** | **EPG 语义整理与看点摘要**：频道名归一化去重、节目分类、"现在看什么"、单节目一句话看点 | `epg_xmltv` 解析结果 → 批量送 `post_json_deadline`（ai_aux 桶）→ 结果按 `channel_id+program_hash` 存 `ai_epg` 派生域；新增 `ai_epg_enrich` / `ai_epg_status` 宿主命令，EPG 面板读派生域 | 低频可批、不进实时路径、不写回源、离线无 Key 只显示原始 EPG | **纳入（首选）**：直播电视最贴合的 AI 增量，成本最低、可缓存、幻觉影响面最小 |
| **B** | **AI 可观测与统一设置面板** | 把 `translation_status` / `live_state_status` / `translation_cache_clear` / `translation_breaker_reset` 收敛为一个 `ai_status` 视图（各桶 inflight、缓存分区、熔断、gen、SegmentBus 水位、topic 白名单）；前端设置项增加 provider/endpoint/model/key/场景超时/任务开关 | 横向能力，不改变播放状态机 | **纳入（与 D7/D8 同批）**：后续所有 AI 能力的验收入口 |
| **C** | **语音意图语义兜底**：规则未命中时（如"把音量调小一点"）由本地模型补 `Action` | 只接 `normalize_voice` 返回 `None` 的文本；走 `backend_router` 本地通道 + `task=voice` 缓存；**输出必须是 `Action` 枚举白名单**，超时/低置信一律回落 `VoiceDegraded`；不进 `host_command` 同步路径 | 规则优先、离线、枚举白名单、不猜 | **纳入（P2，可验证后再上）**：需先定义置信度来源与回放夹具 **（已落地 0.6.59：`ai_voice.rs`，置信度=模型自报 `confidence`+0.75 门槛+15 项枚举白名单，规则命中零推理、失败一律 `Degraded`，见 `docs/change-note-2026-12-20-0.6.59.md`；真机自检 2/2 命中 `volume_down`）** |
| **D** | **多 ASR 候选仲裁落地**：把「SenseVoice 主 → Nano 托底」串行改为并发候选 + `arbitrate` | `s7_ai_chain::arbitrate`（confidence↓/time↑/plugin_id↑ 确定性唯一）已有纯逻辑与单测；壳层并发调两个引擎，用 `LIVE_GEN` 丢弃换台结果 | 复用内核既有契约，不动 `slice_s` 2–4s | **已落地 0.6.61**：新增 `asr_arbiter.rs`（`race` 并发 + 250ms 快通 + `arbitrate_outcomes` 只交内核 `arbitrate` + 换台 `Stale` 全丢弃），confidence 用确定性规则估计（引擎先验 88/84/80 + 空内容 −60 / 循环重复 −45，解决 SenseVoice 无 confidence 缺口）；`recognize_arbitrated` 生产入口已接文件/语音/voice 三路径；8 常规单测 + 真机 ignored `dual_engine_real_arbitration_on_fixture` 通过（集齐两候选→SenseVoice 88 胜→快通；见 `docs/change-note-2026-12-20-0.6.61.md`）。限制：① confidence 是规则估计非 logprob；② 两引擎都干净时退化为「主引擎优先」快通；③ **分档 grace 在先验主导的 confidence 规则下无收益**：`DUAL_GRACE` / `FAST_ACCEPT_MIN` 按场景（直播/语音键/文件）分档不产生质量或延迟收益——宽限内等到的 Nano 干净输出 84 永远反超不了 SV 88（主引擎退化路径本就不受宽限约束），文件场景放宽到 600ms 只是多等 ~350ms 得到同一个 SenseVoice 结果；**质量优先应改 confidence 规则**（让内容特征压过 4 分先验差），而非调 grace 参数。**A/B 已补（2026-12-20，AISHELL-1 S0002 40 条）**：A 单引擎 vs B 仲裁 CER 逐字恒等 0.0584（40/40 全选 SV、0 差异），但 Nano 本批更准（0.0337 / 数字归一后 0.0125 vs SV 0.0309），6 条真错被先验差 88>84 淹没 → 实测印证上述结论，详见 `docs/arbitration-ab-report-2026-12-20.md` |
| **E** | **实时流增量摘要 / 回看索引**：每 N 句 final 段生成"这段讲了什么" | `SegmentBus` 的 final 必达事件 + `window_context(3)` + `task=summary` 缓存 + `LIVE_GEN` 隔离；只写派生域、不上屏 | 依赖批 1/C4 才有 final 事件流 | **纳入（排在批 1/C4 之后）**：不新增采集与模型 |
| **F** | **播放源离线质量归因**：把 `live_resolve` / `relay` / `probe` 的失败码与 m3u8 特征聚成"源质量报告" | 复用 `post_json_deadline`（ai_aux 桶）+ 派生域；**只在离线批处理时跑**，实时选源仍走现有规则路径 | 明确不进实时路径 | **暂缓（P3）**：价值低于 A，且报告口径需先定义 |

### 13.4 明确不做（附理由，避免设计发散）

- **画面理解 / VLM 截帧**：本机无视觉模型，需新增模型文件与截帧链路，与直播低延迟和 1.8GB 显存预算冲突（判据 1/2）。
- **LLM 实时选源 / 卡顿判别**：延迟与成本不可控，应继续走 `probe` + `relay` 的规则路径；LLM 只做离线归因（F），不做实时决策（判据 1）。
- **RAG / 知识库**：本软件没有文档库；阅读器已有 `BookProgressStore` 独立域，AI 联动是 `ReadingChain` 的选中文字翻译，无需检索（判据 2）。
- **云端 ASR**：`AsrBrand::Cloud` 只是选路枚举，本地 SenseVoice 已实测 RTF 0.054 且离线可用；上云引入隐私与密钥面（判据 6）。
- **生成式自由文本语音控制**：会破坏 `normalize_voice` 的"无法识别不猜"与 `Action` 白名单，误触发即改播放状态（判据 5）。

### 13.5 落地顺序与可机检验收

| 顺序 | 内容 | 前置 | 验收口径 |
|------|------|------|----------|
| 3-pre | **D7 分桶配额 + D8 task 命名空间 + B（ai_status）** ✅ **已落地 14:20** | 批 2.5 | 8 路 `ai_aux` 饱和时 `mt` 仍能正常出译文且 `Busy` 带 `task=ai_aux`；`status` 可读各桶 inflight 与缓存分区；`cache_key("mt",...)` 与现有键逐字一致（不破坏已落地缓存测试） |
| 3 | **A（EPG 语义整理）** | 3-pre | 派生域与 EPG 源数据物理隔离（源表零写入）；同一 `channel_id+program_hash` 二次零推理；无 Key 时 EPG 面板正常显示原始条目、无报错 |
| 3+ | **C ✅ 已落地 0.6.59 / D ✅ 已落地 0.6.61** | 3-pre、真机夹具 | C：规则命中路径零额外推理；未命中且模型返回非枚举时回落 `VoiceDegraded`、不产生任何 `Action` **（已验证：10 常规单测含规则零推理/非枚举降级/白名单严格 JSON/`voice` 命名空间/回环配置/`ai_aux` 桶与 `voice.intent` 白名单，真机 ignored `semantic_voice_fallback_live_local_llama` 通过）**；D：两引擎并发时 `arbitrate` 只出一个胜者，换台候选全丢弃 **（已验证：8 常规单测含内核序唯一胜者/并发集齐两候选/快通/换台全丢弃/复用内核 arbitrate，真机 ignored `dual_engine_real_arbitration_on_fixture` 通过：considered=2 → SenseVoice 88 唯一胜者、生产入口快通 considered=1；见 `docs/change-note-2026-12-20-0.6.61.md`）** |
| 批 1/C4 之后 | **E（增量摘要）** | 批 1、C4 | 只消费 `final:true` 段；摘要请求不占 `mt` 桶、不触发 ASS `sub-reload`；换台后旧 gen 摘要不落派生域 |
| P3 | F（源质量归因） | 3 | 不在 `host_command` 同步路径、不影响 `live_resolve` 时延 |

> 本轮（2026-12-20 12:20）为**设计补充与优化**：只新增 §13、F16/F17、D7/D8 并同步目录/§11/§12/文档头，**未改 FluxHub 源码、未构建、未发版**。所有候选均为「复用已落地底座」的形态，内核 seam / manifest 零改动。
