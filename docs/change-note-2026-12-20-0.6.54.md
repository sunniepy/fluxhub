# FluxHub 0.6.54 变更说明（2026-12-20）

> 类型：审计补齐（patch）｜基于 0.6.53 的 ASR→MT 落地做遗漏核查与小幅改进；无接口破坏。
> 仍遵循：只动 `windows-shell` 与文档，不改前端契约。

## 改动

| 文件 | 改动 |
|------|------|
| `windows-shell/src/asr.rs` | ① **C2 降级兜底**：`recognize_file_track` 在 `--srt` 不可用/无有效段时，新增尝试 `run_sensevoice_raw(..., ["--keep-tags"])` + `split_funasr_tags`，仍能保留检测语种与单段真时长（不再直接落到 `requested_lang`）。② **`asr_translate_file` 的 `to` 自动反向**：未传 `to` 时，源语种为 `zh*` → 默认 `en`，否则默认 `zh`（原先固定 `zh`，中文音频会因同语种直通而无译文）。③ **译文缓存键加入 endpoint**：`sha256(norm(text)‖from‖to‖provider‖model‖endpoint)`，切换后端/本地端口不会误命中旧译文。④ 单测：夹具新增 `--keep-tags` 直读语种断言、`to` 自动反向断言、endpoint 隔离断言。 |
| `docs/bilingual-scenario-design-2026-12-19.md` | 同步状态头（0.6.54 部分落地）、§6 F1 已修标注、§6 缓存键风险消解、§7.8/§9.2 键公式、§11/§12；修正一处错字。 |

## 审计结论（遗漏与后续建议）

已核查 `asr.rs` / `translate_online.rs` / `bilingual.rs` / 插件 manifest / 内核 `s7_asr` / 设计文档，无功能破坏性错误；以下为仍未覆盖的项（按优先级）：

1. **C4 流式切窗未做**：`listen` 仍固定 `slice_s` 2–4s；内核 `clamp_slice` 与 manifest `slice_s` 上限 4s 与设计「单段最长 6s、批窗口 30–60s」冲突，落地 C4 时需同时放宽常量与 schema。
2. **`live_bilingual.rs` 直播双轨、`backend_router.rs` 双通道调度、声音翻译（TTS 定稿才合成 + ducking）** 未编码；双通道仅原型验证（在线为 mock）。
3. **在线免费模型真实 Key 未实测**（硅基流动 Hunyuan-MT-7B 需实名 Key）。
4. **manifest 缺 `engine` / `hotwords` 字段**（无法强制锁定引擎、无热词/易错词表）。
5. **译文缓存仅进程内 HashMap**（满 4096 清空，无落盘/LRU）；转写缓存（音频 hash）未做。
6. **`asr_translate_file` 无前端入口**（仅宿主命令）；`streaming` 重译的 `temperature=0` 尚未接入（当前批量/单句沿 0.2）。
7. **次要**：SRT 不可用且 `--keep-tags` 不可用时仍会退回 `requested_lang`；`wav_duration_ms` 对整文件读入内存（仅兜底路径用）；SRT 文本块多行用空格拼接。

## 验证

- `cargo test --bin fluxhub --offline`：**87 passed / 0 failed / 4 ignored**（夹具测试真实执行：文本、SRT 610→5530ms、lang=zh、`--keep-tags` 语种、`to` 自动反向）。
- 构建 `FluxHub_0.6.54_x64_en-US.msi` 并用户级安装（见构建日志）。
