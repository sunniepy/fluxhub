# 变更说明：批 1 直播双轨 `live_bilingual.rs`（2026-12-20 13:00）

基线：**0.6.56**（批 2.5、OSD-1～8 已编码未发版）。**未升版本、未出包、未发版**。
触发：用户「下批主线仍是批 1 live_bilingual.rs」。
设计依据：`docs/bilingual-scenario-design-2026-12-19.md` §4 双轨、§5 批次表、§7.8 事件协议、§7.18 D1/D2/D6；`docs/design-osd-2026-12-20.md` OSD-4。

## 1. 落地内容

### 1.1 新模块 `windows-shell/src/live_bilingual.rs`（D6 唯一编排者）
- **双轨**：原文轨恒真——段事件到达即 upsert cue（同 `seq` 的 partial 覆盖）→ 原子写 ASS → `sub-reload`；译文轨攒批 **4 句 / 800ms 双触发**，当前句（`start_ms` 最大）强制排首批首位，翻译回填后再 reload。再慢也不拖累观感。
- **泛型三 seam**（单测不联网 / 不起 mpv / 不起 WebView）：`Translator` / `Sink` / `StateSink`；`LiveEngine::accept` / `tick` / `flush` 返回 `Action` 供断言，`run` 用 `SegmentBus::recv_timeout(40ms)` 轮询。
- **生产实现**：`RouterTranslator`（`backend_router::prod().route_batch`，`scene=live` / `choice=auto`，degraded 原样返回原文 → 映射为 `None`，绝不伪造译文）；`AssSink`（独立 `直播双语字幕.ass`，复用 `bilingual.rs` 的 ASS 样式 / 转义 / IPC）；`AppStateSink`（只走 `engine::emit_live_state` 白名单）。
- **代次隔离**：事件 gen 与编排者 gen 不符即 `Discarded` 并清空 pending；`guard_gen` 在 ASS 写盘前与 `sub-reload` 前各校验一次 `LIVE_GEN` —— 补上用户此前指出的 **F11 残留**（worker 内显式 gen 校验）。
- **滑动上下文** `context()` 只取最近 3 句，本批仅观测，prompt / 术语表注入留批 3；`LiveStats` 暴露原文/译文注入次数、已译、degraded、discarded、sink 错误。

### 1.2 契约与接线
- `live_state.rs`：`SegmentEvent` 补 `seq` / `lang` 对齐 §7.8，保留 `draft`/`final_` 旧签名，新增 `segment(...)` 完整构造器。
- `bilingual.rs`：`ASS_HEADER` / `ass_time` / `ass_escape` / `send_ipc` 改 `pub(crate)` 供复用；**文件/电影状态机零改动**（§4.3 隔离）。
- `engine.rs`：`emit_live_state` 去掉 `allow(dead_code)` 并接入（**OSD-4 完成**）；`emit` 仍拒绝内部 topic。
- `main.rs`：新增 `live_bilingual_start` / `stop` / `status` / `segment` 四条宿主命令；`play_open` 换台先 `live_bilingual::stop()`（无条件 bump 唯一代次，让 router 在途响应失效，§4.2 第 5 条）。`stop()` 无条件 bump、有作业才 emit `asr.state stopped`（避免无意义事件，F12）。
- **前端入口**：`PlayerView.svelte` 控制条与移动端 `.pi-tracks` 各加「直播双轨」按钮 → `live_bilingual_start/stop` + 回读 `status`，失败只在按钮 title 提示；`remote.ts` 的 `FEEDBACK_TEXT` 加 `live_dual`，统一走 D13 `feedback()`。

### 1.3 C4 前置
`live_bilingual_segment` 按 §7.8 契约把段事件注入 `SegmentBus`（`seq` / `text` / `final` / `lang` / `startMs` / `endMs`）。C4 `asr_stream` 落地后直接换生产者，编排者零改动。

## 2. 验证（全绿）

| 项目 | 结果 |
|------|------|
| GNU 工具链 `cargo test --bin fluxhub --offline` | **131 passed / 0 failed / 6 ignored**（基线 121/0/5，新增 10 常规 + 1 ignored），0 编译警告 |
| 真机 ignored（临时 Hy-MT3 @8080） | **6/6 PASS**，新增 `live_bilingual_real_dual_track_with_local_llama`（真实模型 + 临时 ASS/IPC 文件：4 段 → 4 次原文注入 → 1 批复填 → `sub-reload`） |
| `npm run check` | 191 modules 构建通过，0 类型错误 |
| `probe:win` / `probe:playlist` | **102-0** / ALL PASS |
| 新增单测覆盖 | 原文轨恒真与同 seq 覆盖、攒批 4 句触发、800ms 超时触发、当前句优先、旧代次丢弃且清 pending、degraded 保留原文、上下文窗口、`guard_gen`、ASS 渲染样式、白名单拒绝内部 topic、run 停止语义 |
| 环境 | 临时 llama-server 已停，8080/8090 无监听、无残留进程；乱码/模板占位符扫描 0 命中 |

> 首轮全量出现 1 次 `translate_remote_real_winhttp_openai_compatible_roundtrip` 偶发失败（mock server 未读到请求体），单跑与复跑全量均通过，判为本地真机 mock 的并发干扰，非本次改动。

## 3. 取舍与残留

- `RouterTranslator` 逐句请求：`route_batch` 既有实现按句做缓存/熔断/部分成功，攒批控制的是**回填与 reload 频率**，不是请求合并；真批量 prompt 与滑动上下文注入留批 3。
- 原文轨 reload 频率 = 段事件频率（含 partial），走 mpv IPC 不进 WebView，不重演 F12 的 234 次 emit。
- `live_bilingual` 与 `bilingual.rs` 互斥：start 时检查 `bilingual::status().on`，两者都 select 字幕轨并 reload，不能并发。
- stop 时写空 ASS + 一次 reload（轨保留不显示任何行），不 `sub-remove`，下次 start 覆盖写。
- 真机换台的 `getBoundingClientRect()` / OSD-4 状态残留复核、真 HLS 闭字幕源的原文上屏延迟与译文滞后实测，留发版验收；本批真机自检用临时文件替身 IPC。
- 仍未做：C4 `asr_stream` 路线 A + mask-k、批 5 `tts_queue`（D5）、缓存落盘、`temperature=0`、在线真实 Key、F10 残余 `WinHttpCloseHandle`。

## 4. 下批起点

C4 `asr_stream` 路线 A（壳层批 `--srt` 粗筛 → mask-k 冻结前缀 → 段尾 LSA-2 确认窗），把 `live_bilingual_segment` 换成内部生产者；之后批 5 声音翻译（只接 `final:true` 段 + ducking 四态）。如需出包，升 **0.6.57** 走完整发版验收。
