# FluxHub 0.6.61 变更说明（2026-12-20）

> 类型：候选 D 多 ASR 候选仲裁 —— 把「SenseVoice 主 → Fun-ASR-Nano 托底」的串行链改为**并发候选 + 内核 `arbitrate` 唯一胜者**；补上 SenseVoice 不直接给置信度的确定性规则缺口、主引擎高置信快通、换台全丢弃。patch +1｜基于 0.6.60；内核 seam / manifest 零改动，无新增事件 topic。
> 设计依据：`docs/bilingual-scenario-design-2026-12-19.md` §13.3 候选 D、§13.5 验收口径、§7.5 G5、§7.8 降级动作表。

## 1. 实现总表

| 文件 | 改动 |
|------|------|
| `windows-shell/src/asr_arbiter.rs`（新增，675 行） | 候选 D 核心：`race(primary, secondary, grace)` 并发起两引擎工作线程，主引擎高置信（`FAST_ACCEPT_MIN=80`）时只等 `DUAL_GRACE=250ms`，超时按单候选快通（`fast_accepted=true`，次引擎线程自行收尾、结果丢弃），主引擎失败/低置信则阻塞等次引擎收齐两候选；`arbitrate_outcomes(outcomes, gen_ok)` 把成功候选映射为内核 `AsrCandidate{plugin_id,text,confidence,time_ms,input_mode:All}` 后**只交给内核 `fluxhub::plugins::s7_ai_chain::arbitrate`** 按 `(confidence↓, time↑, plugin_id↑)` 取唯一胜者（不自写排序），`gen_ok=false` 直接 `Verdict::Stale` 全丢弃；`estimate_confidence` 用引擎先验（SenseVoice 88 / Nano 84 / whisper 80 / other 70）+ 空内容 −60 / 循环退化重复 −45（`is_degenerate_repetition`：周期 p∈[1,12] 复现率≥80% 或 ≥5 词同词占≥50%），解决 SenseVoice 不出置信度的问题；`record`/`status`/`reset` 只读计数（total/dual/single/fastAccepted/各引擎胜场/failed/staleDiscarded/last）。8 个常规单测 + 常量。 |
| `windows-shell/src/asr.rs` | `recognize_arbitrated(cfg, pick, wav, lang, gate)` 生产入口：`still_current()` 用唯一 `LIVE_GEN` 做开工前与候选收集后两次校验，换台在途 `Stale` 全丢弃；双引擎就绪时复制 WAV 副本并发跑 SenseVoice/Nano，副本创建失败回落 `recognize_with` 串行；单引擎（仅 SenseVoice / 仅 Nano / whisper / SAPI）沿用原路径 + 代次校验。`recognize_file_track` 兜底路径、`listen`（语音键）、`voice_stop` 均改走 `recognize_arbitrated`；`probe` 回包新增 `dualEngines` / `arbitrate` 状态；回包新增 `winnerEngine`。真机 ignored 用例 `dual_engine_real_arbitration_on_fixture`（15s 宽限集齐两候选 → 内核仲裁唯一胜者 → 生产入口快通）。 |
| `windows-shell/src/main.rs` | 新增宿主命令 `asr_arbitrate_status` / `asr_arbitrate_reset`；`ai_status` 增 `asrArbitrate` 字段。 |
| `src/lib/components/SettingsView.svelte` | `AiSnapshot.asrArbitrate` 类型 + 「AI 状态」区仲裁状态行（双引擎/快通/SenseVoice 胜/Nano 胜/换台丢弃/失败/最近胜者）。 |
| `src/lib/stores/marketModel.ts` | `KERNEL_VERSION` → 0.6.61。 |
| `package.json` / `package-lock.json` / `Cargo.toml` ×3 / `windows-shell/tauri.conf.json` / `Cargo.lock` ×2 | 版本 0.6.60 → 0.6.61（`release.ps1` 7 处同步）。 |
| `docs/bilingual-scenario-design-2026-12-19.md` | 文档头、§13.3 候选 D、§13.5、§11、§12 同步为已落地。 |

## 2. 关键设计取舍

- **置信度不猜**：SenseVoice 不输出 confidence，用**确定性规则**（引擎先验 + 输出质量惩罚）而非模型自报；干净输出保持 88 > 84（主引擎优先不变），SenseVoice 退化（循环幻觉）时 43 < 84 由干净 Nano 反超。周期检测阈值保证短句/单字命令不误伤。
- **延迟保护**：主引擎干净输出走 250ms 快通，语音入口不会从 SenseVoice 的 ~0.9s 退化到等 Nano 的 ~2.3s；只有主引擎失败/低置信才阻塞等次引擎——托底语义保持。
- **换台隔离**：代次校验在候选收集完成后做最终一次，不匹配则**全部候选丢弃**（不只是丢胜者），不返回任何文本/动作。
- **复用内核总序**：`arbitrate` 的 `(confidence↓, time↑, plugin_id↑)` 三顺位在内核 `s7_ai_chain` 已有纯逻辑与单测，壳层不重写排序。`plugin_id` 字典序 `com.acme.asr.nano` < `com.acme.asr.sensevoice` 做同分兜底。

## 3. 验证

| 项目 | 结果 |
|------|------|
| 候选 D 常规单测（`cargo test --bin fluxhub --offline`） | **8 passed**：置信度先验保 legacy / 循环退化判定 / 空与失败候选显式 / 内核序唯一胜者 / 换台全丢弃 / 并发集齐两候选 / 快通不等慢引擎 / 失败或低置信等次引擎 / 复用内核 arbitrate 不自写排序 |
| 全量 windows-shell（GNU 工具链） | **215 passed / 0 failed / 11 ignored**（首轮一次 214/1 为 `ai_summary` 代次用例偶发竞态，单跑该用例 ok、重跑全量全绿，与本版改动无关） |
| 候选 D 真机 ignored（`dual_engine_real_arbitration_on_fixture`，本机 `D:\FunASR` 两引擎） | **1 passed**：宽限 15s 集齐两候选（considered=2），内核仲裁唯一胜者 `funasr-sensevoice confidence=88`、文本「欢迎大家来体验达摩院推出的语音识别模型。」；生产入口快通 `considered=1 fastAccepted=true`、同文本同置信度 |
| 前端 | `npm run check`：191 modules（随 0.6.61 构建） |
| 契约探针 | `probe:win` **102 / 0**；`probe:playlist` **ALL PASS** |
| 发布构建 | `release.ps1 -Bump patch -SkipInstall`：7 处同步 0.6.61；`FluxHub_0.6.61_x64_en-US.msi` **95.05 MiB**（99,667,968 字节，sha256 `809ff56986b56aa5f0023e02c5ffe1f2f14e34505a4cb2be89bb0cdaa67eafeb`） |
| 用户级安装 | `user-install.ps1 -Msi` 全项 PASS；已装 exe sha256 `102b619b13fd2e1b…`（== MSI payload）；exe 文件版本 0.6.61；HKCU `FluxHub 0.6.61` |
| 启动冒烟 | Explorer 启动 PID **58176**；`boot.log`：`[storage] 持久库 …\fluxhub.db · 回灌 EPG 278 频道/15951 节目`、`[cache] 译文缓存落盘已挂载 · 回灌 0 条 · 上限 2048`、`[window] setup ready`；`docs/ui-audit-0.6.41/verify-0.6.61/boot-0.6.61.png` 左下角 `v0.6.61` |

## 4. 未做 / 已知限制

- 置信度是**规则估计**（引擎先验 + 文本质量惩罚），不是声学模型 logprob；SenseVoice 本身不输出逐候选置信度，这是在不引入新模型/新 crate 前提下的确定性近似。若要更细粒度需在引擎侧拿 logprob 并重校阈值（判据 2 禁止新模型，故本版不做）。
- `race` 的快通基于单一 `FAST_ACCEPT_MIN=80`：主引擎干净即 88、次引擎干净 84，两引擎都干净时永远快通（次引擎 250ms 候选被丢弃）；这是有意的延迟取舍——仲裁在两引擎质量相当时退化为「主引擎优先」，只在主引擎退化/失败时才真正用到双候选。
- **A/B 已补（2026-12-20 21:48，离线评测不改源码）**：AISHELL-1 说话人 S0002 40 条真机标注集，对比单引擎 SenseVoice vs 双引擎仲裁 —— 两者 CER **逐字恒等 0.0584**（40/40 全选 SenseVoice、0 条差异）；但 Nano 本批实际更准（CER 0.0337，数字归一后 0.0125 vs SV 0.0309），6 条真错被先验差 88>84 全部淹没。这从实测支撑了"分档 grace 无收益"结论，真正杠杆在 confidence 规则。详见 `docs/arbitration-ab-report-2026-12-20.md`。
- 未做：`DUAL_GRACE` / `FAST_ACCEPT_MIN` 未按场景（直播/语音键/文件）分档，当前全局统一（评估结论：先验主导的 confidence 规则下分档无收益，见 A/B 报告 §5）；未做退化注入样本的 A/B（该路径已有真机断言覆盖）。
- 沿袭前版未做项：在线硅基流动真实 Key 端到端、转写缓存 O5、O7 热词、断网降级真机构造、mpv/HLS 音频采集源接入 `asr_stream`、PGS/VobSub OCR、电影场景（暂缓）。
