# FluxHub 实时字幕翻译（ASR→MT）设计评审意见

评审日期：2026-12-20 ｜ 版本基线：0.6.54 ｜ 评审范围：直播实时翻译的落地前接口可行性与 C4 流式切窗策略（电影场景已决定暂缓，不在本次评审范围）
依据：`docs/bilingual-scenario-design-2026-12-19.md`（§5 / §6 / §7.17 / §9）、`docs/change-note-2026-12-20-0.6.54.md`

## 一、评审结论

**同意继续按批次推进，但须先补「批 1.5 传输层前置改造」，并将 C4 改为壳层路线 A。** 本轮核查发现两项设计规则在现有代码里无法表达（P0-1 / P0-2），若不先处理，批 2 调度器与批 4 流式切窗会按错误假设编码。其余为策略/参数级优化与既有待办，可按批次吸收，不阻塞本次评审通过。

基线状态：0.6.53 已落地 C1/C2/C3/C5/C6 与 F1；0.6.54 审计补齐 SRT 兜底语种、`to` 自动反向、缓存键加 endpoint；单测 **87 passed / 0 failed / 4 ignored**，前端 `npm run check`、`probe:win 102/0` 通过。第八轮仅做原型验证与文档优化，未改源码、未发版。

## 二、评审发现

### P0-1（阻塞批 2）传输层超时与错误分类缺失 —— F8

`windows-shell/src/net_transport.rs:396` 的 `post_json` 把 WinHTTP 超时硬编码为 `(resolve 6000, connect 8000, send 8000, receive 20000)` ms（`:236` `WinHttpSetTimeouts`）；`translate_online.rs:214/246` 无任何超时入参，且错误只有 `Result<String, String>`。后果：§9.2 的「直播在线超时 1.2–1.5s」「仅超时重试」「连接层失败立即熔断」、F3 的「6s 超时 + 重试一次」**均无法实现**——慢后端最坏阻塞 20s（F3 实测 22.5s 停顿只会被 20s 截断而非 6s），字符串错误也无法按类型熔断。

**建议**：新增 `post_json_timed(..., timeouts)` 变体（保留原 `post_json` 默认值不动，避免影响现有爬取/下载链路）+ 结构化 `TranslateError { Connect, Timeout, Http{status}, Parse }`，由 `TranslateBackend::translate(req, deadline)` 传入；`/health` 探活放后台异步，不进请求路径。作为「批 1.5」插入批 2 之前。

### P0-2（阻塞批 4）切片 2–4s 契约在 5 处被钉死 —— F9

`src-tauri/src/seam/asr.rs:16-22`（`SLICE_MIN_S/MAX_S`、`clamp_slice`、单测 `clamp_slice(99)==SLICE_MAX_S`）、`s7_asr.rs:116`（`InvalidSlice`，文案 "slice must be 2..=4 seconds"）、`plugins/acme.asr/flux.plugin.json` 的 `slice_s` min2/max4、`windows-shell/src/asr.rs:94` 与 `:782`。后果：§7.8 参数「最长段 6000ms、批窗口 30–60s」与 C4 滚动切窗不能靠放宽 `slice_s` 实现。

**建议（路线 A，采纳）**：C4 在壳层新增 `asr_stream` 宿主命令，直接复用 0.6.53 的 `--srt --keep-tags` 批窗口，内核 seam / manifest / 单测零改动。路线 B（新增 `AsrCommand::StartStream{window_ms}` + `AsrReply::StreamChunk`、放宽常量与 schema、改内核单测）回归面大，仅在需要插件层暴露流式能力时再评估。

### P1-1 C4 开窗口策略优化：mask-k + 尾部确认窗

把 §10.3 的 mask-k 与批 `--srt` 粗文本结合：粗文本丢掉尾部 k 词后前缀 **5/5** 逐词一致（k=3 留 12 词、k=5 留 10 词、k=7 留 8 词；k=0 仅 3/5）。重放第六轮真实假设（段尾窗 6.5 / 7.0 / 7.176s 的 LCP 实测均 15/15）后：

| 策略 | 每句 ASR 窗数 | 5 句合计 | 草稿 | 终版 15/15 |
|---|---|---|---|---|
| 第六轮全扫 | 12 | 60 | 3/句，首版 3.5s | 5/5 |
| **尾部确认（起点 ≥6.5s）** | **3** | **15** + 1 次批 `--srt` | 1/句 | 5/5 |
| 尾部确认（起点 ≥7.0s） | 2 | 10 + 1 | 1/句 | 5/5 |

**建议**：采用「批窗口 `--srt` 粗筛 → mask-k=3~5 的冻结前缀先上屏 → 仅在段尾开 2–3 个前缀窗做 LocalAgreement-2 + 静音确认 → 末窗强制定稿」，末窗取帧精确 `VAD end_ms + ~456ms`（F2 尾裁 440ms + 确认窗）。ASR 调用降 **75%**（60→15），终版滞后不变（+0.79~+0.84s）。粗文本尾词永不直接送译。

### P1-2 VAD 切点的使用边界

全文件 `--srt --keep-tags` 一次 1.838s 出 5 段，相邻间隙全部 **2260ms**（≥400ms 静音确认），`ms*16000/1000` 全为整数帧（天然满足 F6）。但：SRT 粗文本仅 **3/5** 逐词一致（段 2/4 尾词 `gold`→`code`，F2 尾裁 ~440ms）；按 VAD 段帧精确切片独立识别最好 4/5（右 pad 400ms，0/200/700ms 均 3/5，非单调）；**左 padding 100ms 即 0–1/5**，F6「切点毫秒级敏感」在 VAD 段上复现。

**建议**：VAD 切点只用于**时间轴与粗筛，不做文本定稿**（与 F2 的 O1 约束一致）；段起点严格用 `start_ms` 换算的样本索引，禁止左 padding；切窗一律帧精确，禁止秒浮点×采样率截断。

### P2 既有待办（不阻塞，按批次吸收）

流式重译 `temperature=0`（F5）、`asr_translate_file` 前端入口、译文缓存落盘/LRU 与转写缓存（O5 音频 hash）、manifest 补 `engine`/`hotwords`、在线免费模型实名 Key 后实测质量与真实 RTT、声音翻译（定稿才 TTS + ducking）、`live_bilingual.rs` 直播双轨。

## 三、落地顺序调整建议（对照 §5）

| 批次 | 内容 | 前置 |
|---|---|---|
| 0 | `model` 切 Hy-MT3（改配置，零代码） | — |
| 1 | `live_bilingual.rs` 双轨原型 | 0 |
| **1.5（新增）** | `post_json_timed` + `TranslateError`，含超时/错误分类单测 | 无（可与批 1 并行） |
| 2 | `backend_router.rs` 双通道调度（缓存/场景路由/熔断/代次） | **1.5** |
| 3 | 共用层增强（部分成功、多语种、prompt、术语表） | 2 |
| 4 | C4 `asr_stream`：按路线 A + P1-1/P1-2 策略 | 2（复用批 1.5 的 deadline 语义） |
| 5 | 声音翻译 | 4 |

每批沿用项目约定：GNU 工具链 `cargo test --bin fluxhub --offline` 全过、前端 `npm run check`、真机双路径闭环、升版本（patch +1）、重建 MSI、用户级安装、写 change-note。

## 四、验收口径（可机检）

1. 批 1.5：mock 后端注入 3000ms 慢响应，直播 scene 在 1.2–1.5s 内切通道；连接被拒判为 `Connect` 并立即熔断，不重试；HTTP 429 连续 3 次熔断、冷却后半开恢复。
2. 批 2：14 个调度用例（第七轮 T1–T13 口径）全部 PASS，含换 model 不串译文、换台 gen+1 在途丢弃且不写缓存。
3. 批 4：long.wav 5 句连续流，每句 ≤3 个 ASR 窗，终版 15/15 逐词一致、滞后 ≤1s、无积压、假句号全拦；帧精确切窗 5/5 正确。
4. 译文缓存键 `sha256(norm(text)‖from‖to‖provider‖model‖endpoint)`；同句二次零推理，换 model/endpoint 不误命中。

## 五、风险与前提

- 第七轮在线通道为 mock，只验调度不验质量与真实 RTT；在线免费模型需用户申请实名 Key 后才能实测。
- 第八轮 P1-1 是**离线重放已保存的真实假设序列**（尾部窗 LCP 实测 15/15），不是重新识别；落地时仍需在真机流式路径复验。
- F3 的 llama-server 偶发长停顿不可复现，需靠 1.5 的超时 + 单次重试兜底；F7「本机连接被拒绝约 2.0s 才失败」决定了连接层失败必须立即熔断、不能走 3 次计数。
- 原型数据见 `.workbuddy/tmp/asr-e2e/`（`round7_vad.py`、`round7b_mask.py`），不入库；结论已同步设计文档 §7.17、§6（F8/F9）、§5、§9.3、§11、§12。
