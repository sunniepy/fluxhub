# FluxHub 0.6.59 变更说明（2026-12-20）

> 类型：AI 候选 C —— 语音意图语义兜底（规则未命中时本地模型补 `Action`，严格枚举白名单 + 置信度门槛，失败一律回落 `VoiceDegraded`）｜patch +1｜基于 0.6.58；复用既有 `ai_aux` 桶、D4 缓存单主、D8 `task` 命名空间与 `LIVE_TOPICS` / `LIVE_GEN` 隔离，无 schema 迁移、无破坏性接口改动。
> 设计依据：`docs/bilingual-scenario-design-2026-12-19.md` §13.3 候选 C、§13.5 验收口径「C：规则命中路径零额外推理；未命中且模型返回非枚举时回落 `VoiceDegraded`、不产生任何 `Action`」、§9.3/§9.4、F16/F17、D4/D7/D8。

## 1. 改动总表

| 文件 | 改动 |
|------|------|
| `windows-shell/src/ai_voice.rs` | **新增**（候选 C 主模块）。常量：`TASK="voice"`、`TOPIC_INTENT="voice.intent"`、`ALLOWED_IDS`（15 项：`volume_up/down`、`confirm`、`back`、`menu`、`home`、`page_next/prev`、`focus_reset`、`nav_up/down/left/right`、`x.fluxhub.player.play_pause`、`x.fluxhub.player.fullscreen` —— 即 `normalize_voice` 规则可产出的全部动作，去掉 `voice_trigger`）、`MIN_CONFIDENCE=0.75`、`MAX_TEXT_CHARS=200`、`SYSTEM`（要求只输出 `{"action":"<id>","confidence":0..1}`，无法确定输出 `{"action":null,"confidence":0}`）。`parse_semantic_reply`：去 ```` ```json ```` fence、多余字段拒（`extra-field`）、缺 confidence 拒（`missing-confidence`）、非数值/越界（`bad-confidence`）、低于阈值（`low-confidence`）、非 JSON/非对象（`bad-json`）、非白名单/`voice_trigger`（`non-enum`），通过后再经内核 `Action::parse` 校验。`resolve_with(text, gen, infer)` 纯函数（可注入推理）：空文本→`Degraded("empty")`；`normalize_voice` 命中→`RuleHit(id)`（零推理）；>200 字→`Degraded("too-long")`；代次不符→`Degraded("stale-gen")`；推理 `Hit/Fresh`→解析，`Unavailable→unavailable:{r}`、`Failed→failed:{e}`。`semantic_key(text)=sha256("voice\u{1f}"+asr::norm_for_cache(text))`（全角/空白归一化，独立于 `mt`/`summary` 命名空间）。`local_cfg()` 只允许本机回环：`translate_online::load_cfg()` 为 `provider=="openai"` 且 `is_loopback_endpoint`（`localhost`/`127.0.0.1`）才采用，否则回落 `backend_router::prod().local_cfg()`（默认 `http://127.0.0.1:8080/v1/chat/completions` + `Hy-MT3-1.8B-StreamRevise`）——语音原话绝不发公网。`request(app, text)` 只入队后台线程（同代同键 `pending` 去重并计 `pendingHits`；`RuleHit` 不建线程直接返回 false），线程内 `ai_derived::infer_cached_with_cfg(&cfg, TASK, key, SYSTEM, user, AI_AUX_TIMEOUT_MS, gen)` → `resolve_with` → `commit`：仅 `Accepted` 且 `live_state::gen_matches(gen)` 仍当前才返回 payload（`{actionId, confidence, cached, source:"semantic", gen, text}`），经 `engine::emit_live_state_for(app, TOPIC_INTENT, payload, gen)` 下发；`Degraded`/旧代次只计 `degraded/stale` 与 `lastDegraded`，不产生任何 `Action`。`request_from_args`（命令 `ai_voice_request { text }`，空文本 Err；规则命中直接回 `{pending:false, ruleHit, task, status}`）。`status()`：`{task, ruleHits, pending, requests, pendingHits, accepted, degraded, stale, last, lastDegraded, allowed, minConfidence}`；`reset()`。测试 10 常规 + 1 ignored：`rule_hit_never_calls_inference`、`allowed_ids_cover_every_rule_action_and_parse`、`parse_semantic_reply_is_strict_whitelist_json`（12 个非法样本 + fence/边界 0.75）、`non_enum_reply_degrades_without_action`、`accepted_fresh_and_cached_and_failures_map_to_expected_outcomes`、`stale_generation_and_overlong_text_never_infer`、`semantic_key_is_normalized_and_namespaced`、`commit_delivers_once_and_drops_stale_or_degraded`、`local_cfg_only_ever_points_at_loopback`、`module_reuses_ai_aux_bucket_and_whitelisted_topic_only`（源码断言：走 `infer_cached_with_cfg` + `AI_AUX_TIMEOUT_MS` + `emit_live_state_for`；禁止 `post_json_deadline`/`TASK_MT`/`DOMAIN_SUMMARY`/`DOMAIN_EPG`/`ass_time`/`sub-reload`）、ignored `semantic_voice_fallback_live_local_llama`（真机本机 8080 需在跑）。 |
| `windows-shell/src/ai_derived.rs` | 把原 `infer_cached` 拆出 `pub fn infer_cached_with_cfg(&translate_online::CloudCfg, task, prompt_key, system, user, timeout_ms, gen) -> InferOutcome`（原逻辑原样：gen 校验 → `cache_key_task` → `prod().cache_lookup` → `post_json_deadline_task(..., TASK_AI_AUX)` → `parse_content` → 二次 gen 校验 → `cache_store`）；`infer_cached` 保留原语义（读 `load_cfg()`，`None`→`Unavailable("no-config")`）并委托新函数。`summary` 派生域继续复用。 |
| `windows-shell/src/backend_router.rs` | `Router` 新增 `pub fn local_cfg(&self) -> CloudCfg { self.local.cfg() }`（返回本地通道配置，供 `ai_voice::local_cfg()` 回环回落）。 |
| `windows-shell/src/live_state.rs` | `LIVE_TOPICS` 扩为 `&["asr.state", "mt.state", "live.error", "voice.intent"]`（离散语义结果走白名单出口）；`topic_contract_accepts_only_state_and_error` 增 `voice.intent` 断言。 |
| `windows-shell/src/asr_stream.rs` | 测试断言同步 `LIVE_TOPICS`（4 项）。 |
| `windows-shell/src/engine.rs` | 新增 `pub(crate) fn emit_live_state_for(app, topic, payload, gen) -> bool`：先 `live_state::gen_matches(gen)` 再 `emit_live_state`（关闭「判完代次→emit」间换台窗口）。 |
| `windows-shell/src/asr.rs` | 新增 `route_json_with_fallback(app, text) -> (Value, Option<String>, bool)`：规则命中，或未命中时 `ai_voice::request(app, text)` 只入队并回 `semanticPending`；`recognize_file` / `listen` / `voice_stop` 三入口加 `app: &AppHandle` 并改走该函数，三处回包新增 `"semanticPending"`（`voice_stop` 提前返回分支为 `false`）。 |
| `windows-shell/src/main.rs` | `mod ai_voice;`；`ai_status` 新增 `voiceIntent: ai_voice::status()`；命令：`ai_voice_request`、`ai_voice_status`，`asr_listen/asr_recognize_file/asr_voice_stop` 传入 `&app`。 |
| `src/lib/stores/remote.ts` | `VoiceReply` 加 `semanticPending?: boolean`；`handleVoice` 上屏 detail：`r.actionId ? 指令：… : r.semanticPending ? '语义解析中…' : '已识别'`；新增 `consumeVoiceIntent(payload)`：`actionId` 为空则忽略，否则 `show(text, '语义指令：' + actionId, 'voice')` 并（非 `voice_trigger`）`apply(actionId, 1)`；`onNativeEvent` 在 `live.error/asr.state/mt.state` 之前消费 `voice.intent`（代次丢弃仍只在 `tauri.ts` 的 `lastGen` 统一处理）。 |
| `src/lib/components/SettingsView.svelte` | `AiSnapshot` 加 `voiceIntent`；「AI 状态」区新增一行 `语音语义兜底：采纳 N · 降级 N · 规则命中 N · 最近 <actionId>「<text>」 · 最近降级 <reason>`。 |
| `package.json` / `package-lock.json` / `Cargo.toml` ×3 / `windows-shell/tauri.conf.json` / `src/lib/stores/marketModel.ts` / `Cargo.lock` ×2 | 版本 0.6.58 → 0.6.59（`release.ps1` 7 处同步）。 |
| `docs/bilingual-scenario-design-2026-12-19.md` | 文档头版本/状态、§13.3 C 行、§13.5、§11、§12 修订记录同步至 0.6.59。 |

> 未改 `src-tauri` 内核与 schema：`Action::parse`/`normalize_voice`/`VoiceDegraded` 契约原样复用；候选 C 纯属壳侧 `windows-shell` 编排层。

## 2. 新增/变化的宿主命令与事件速查

```
语音语义兜底：
  asr_listen / asr_recognize_file / asr_voice_stop 回包 + "semanticPending": bool（规则未命中、已入后台队列）
  ai_voice_request { text }  → { pending: bool, ruleHit: "<id>"|null, task: "voice", status: {...} }
  ai_voice_status            → { task, ruleHits, pending, requests, pendingHits, accepted, degraded, stale,
                                 last, lastDegraded, allowed[15], minConfidence: 0.75 }
  ai_status                  → 新增 voiceIntent 字段（同 ai_voice_status）
实时事件（白名单 LIVE_TOPICS 第 4 项）：
  voice.intent  payload = { actionId, confidence, cached, source: "semantic", gen, text }
                仅 Accepted + 当前代次才 emit；前端消费 → OSD「语义指令：<actionId>」并 apply
```

- 缓存：`task=voice` 独立命名空间，经 `ai_derived::infer_cached_with_cfg` 走 `TASK_AI_AUX` 桶（超时 `AI_AUX_TIMEOUT_MS=6000`）与 D4 单主 LRU（落盘见 0.6.58）；不占 `mt` 配额、不进 `mt`/`summary` 键。
- 配置：`local_cfg()` 只取本机回环端点；当前 `plugin_config(com.acme.translate)` 指向 `http://127.0.0.1:8080/v1/chat/completions` / `Qwen3-4B-Instruct-2507`（零改动直接可用）；本地模型若未启动则 `Unavailable/Failed` → 计 `degraded`，规则命中路径与其它功能不受影响。

## 3. 验证

| 项目 | 结果 |
|------|------|
| GNU 工具链 `cargo test --manifest-path windows-shell/Cargo.toml --bin fluxhub --offline` | **200 passed / 0 failed / 10 ignored**（0.6.58 为 190/0/9；+10 常规 `ai_voice::tests` +1 ignored） |
| 真机自检 `--ignored semantic_voice_fallback_live_local_llama` | **1 passed**（本机 Qwen3-4B，127.0.0.1:8080）：「把音量调小一点」→ `Accepted{volume_down, 0.98, cached:false}`、「声音太大了，小一点」→ `Accepted{volume_down, 0.95, cached:false}`；二次同句 → `Accepted{cached:true}` 且 `ai_derived::inferences()` 不增（零推理） |
| 内核 `--no-default-features --offline`（Git Bash 逐个跑） | `--lib` **315 passed / 0 failed**；`host_contract_gate` 23、`s1_core_gate` 23、`s3_remote_gate` 3、`s6_gate` 6、`s7_gate` 15、`s8_gate` 12、`s9_gate` 26、`selftest_gate` 4、`shell_gate` 3、`source_probe_dedup` 27 —— 全部 0 failed |
| 前端 | `npm run check`：tsc 0 错误，191 modules，singlefile `index.html` **597.39 kB**（gzip 189.01 kB） |
| 契约探针 | `probe:win` **102 / 0**；`probe:playlist` **ALL PASS** |
| 发布构建 | `release.ps1 -Bump patch -SkipInstall`：7 处版本同步 0.6.59；`FluxHub_0.6.59_x64_en-US.msi` **95.03 MiB**（99,643,392 字节） |
| 用户级安装 | `user-install.ps1 -Msi` 全项 PASS；已装 exe sha256 `755EB04A4D27185C95DD86E4FA91274304233CE87A14D06F84DBC1C9D0071168`（与 MSI payload 一致）；exe 文件版本 0.6.59；HKCU `FluxHub 0.6.59` |
| 启动冒烟 | Explorer 启动 PID **57848**；`boot.log`：`[storage] 持久库 …\fluxhub.db · 回灌 EPG 278 频道/15951 节目`、`[cache] 译文缓存落盘已挂载 · 回灌 0 条 · 上限 2048`、`[window] setup ready`；左下角 `v0.6.59` |
| 界面冒烟（截图 `docs/ui-audit-0.6.41/verify-0.6.59/`） | `boot-0.6.59.png`；设置页搜索「语音」→ `settings-voice-search.png`：命中 2/18 项，「AI 状态」卡片显示「语音语义兜底：采纳 0 · 降级 0 · 规则命中 0」（冷启动各计数为 0，符合预期） |

### 排查备注

- 内核 gate 在 PowerShell 直跑会因 `bash` 不在 PATH（`s9_gate`）与 `python3` 命中 WindowsApps 占位（`selftest_gate`）失败，属环境问题；Git Bash 下（`RUSTUP_TOOLCHAIN=stable-x86_64-pc-windows-gnu`，PATH 前置 `/c/msys64/mingw64/bin`）逐个顺序跑全绿。
- 真机 ignored 用例前需启动本机模型：`llama-server.exe -m models\Qwen3-4B-Instruct-2507-Q5_K_M.gguf --host 127.0.0.1 --port 8080 -c 8192 -ngl 99 -fa on -ctk q8_0 -ctv q8_0 -np 1 --jinja`；跑完即停，确认无 `llama-server.exe` 残留（本机 6GB 显存）。

## 4. 已知限制与未完成

- 置信度来源为**模型自报** `confidence`（加 0.75 门槛 + 严格枚举白名单 + 规则优先）而非词级概率：本地 Qwen3-4B 真机两句实测 0.98/0.95；未做 temperature=0 强制（沿用 `translate_online` 请求构造）与多次采样一致性校验。
- 语义兜底只在 **ASR 入口链路**（`asr_listen` / `asr_recognize_file` / `asr_voice_stop`）触发；`ai_voice_request` 仅作显式宿主入口与调试用。
- 候选 C 的 ignored 真机用例依赖本机 8080 `llama-server`，不在常规测试里常开；无模型时走 `Degraded` 路径已由 10 个常规单测覆盖。
- 沿袭 0.6.58：真实硅基流动 API Key 端到端未实测（待用户填 Key 后跑 `online_real_siliconflow_end_to_end` 或界面「在线试译」）；转写缓存 O5 未做；在线配置保存后只复位在线熔断、不主动探活；`asr_stream` 生产采集源为 FFmpeg dshow/文件窗口；电影/VOD 场景暂缓、F10 残余（WinHTTP 同步 receive 不可取消）。
- 未做：候选 D（多 ASR 候选仲裁，需 SenseVoice confidence 估计与真机复验）、候选 F（播放源离线质量归因）、双语图形字幕 PGS/VobSub OCR 兜底、断网降级真机构造、EPG 真流量重放。
