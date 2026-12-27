# 语音朗读插件（com.acme.tts）链路验证与修复 · 2026-12-19

环境：FluxHub 0.6.51（windows-tauri，用户级安装），修复后同版本重建（PID 53164）。
插件状态：market 卡片「语音朗读 · 已装 v0.6.0」；`fluxhub.db` 无 `com.acme.tts` 配置项、无停用记录 → 启用；
TTS 走系统 SAPI（`System.Speech.Synthesis`），无需网络与模型。

## 1. 发现的断点

| # | 现象 | 根因 | 修复 |
|---|---|---|---|
| 1 | 音色下拉只有「系统默认」，`tts_voices` 返回空列表 | `tts_voices` 脚本靠标准输出回传，`-EncodedCommand` 下脚本正常执行但 stdout 恒为空（实测：写临时文件可读回） | 脚本 `Set-Content` 写临时文件，Rust 读回（剥 UTF-8 BOM）解析；`sapi_renders_wave_smoke` 改看 wav 文件；新增 `voices_lists_installed_sapi_voices` |
| 2 | 「朗读本章」只念章节标题（`chars=8`） | 朗读文本只取 `kind === 'paragraph'` 的块，而默认 `epub-rich` 渲染器把纯文本行产出为 `rich` 块 → 为空回退到 `chapterTitle` | 按 `blockText()` 汇总所有有文字的块（跳过图片块与标题重复的 heading），`chars=82` |

## 2. 单测（windows-shell）

- `cargo test --bin fluxhub --offline tts:: -- --nocapture` → **8 passed**；
  `voices_lists_installed_sapi_voices` 输出 `SAPI 音色（3）：["Microsoft Huihui Desktop", "Microsoft Zira Desktop", "Microsoft David Desktop"]`；
  `sapi_renders_wave_smoke` 不再跳过（真实渲染 RIFF WAV > 2000 B）。
- 全量 `cargo test --bin fluxhub --offline` → **70 passed / 0 failed / 2 ignored**
  （首次运行有一次 `translate_remote_real_winhttp_openai_compatible_roundtrip` 偶发失败：本地 mock 只读一次 TCP chunk，
  请求头/体分片时 body 未到；重跑通过，与本改动无关）。

## 3. 真机验证（0.6.51 重建后，Explorer 启动 PID 53164）

| # | 操作 | 结果 | 证据 |
|---|---|---|---|
| 1 | 阅读器 → 朗读卡「音色」下拉 | 列出 4 项：系统默认 / Microsoft Huihui Desktop / Microsoft Zira Desktop / Microsoft David Desktop | `docs/ui-audit-0.6.41/verify-0.6.51/tts-1-voices.png` |
| 2 | 「朗读本章」 | 按钮变「停止朗读」，状态行「正在朗读 · 系统语音 SAPI · 82 字 · 语速 1×」；`boot.log` `[tts] speak chars=82 rate=1.00 sapiRate=0 voice=default`；FluxHub 子进程出现 `powershell.exe` | `tts-2-speaking.png` |
| 3 | 等朗读结束 | 状态回「朗读结束」，按钮回「朗读本章」；子进程退出、`%TEMP%\fluxhub-tts-*` 无残留 | `tts-3-done.png` |
| 4 | 再次朗读 → 点「停止朗读」 | 状态变「朗读结束」；`boot.log` `[tts] stop`；无残留进程/临时文件 | `tts-4-stopped.png` |
| 5 | 音色选「Microsoft Huihui Desktop」→ 朗读 | `[tts] speak chars=82 rate=1.00 sapiRate=0 voice=Microsoft Huihui Desktop` | 日志（`boot.log`） |

## 4. 结论

- `com.acme.tts` 链路已打通：启用 → 朗读卡取文本 → `read_chapter` 指令 → `tts_speak` 系统 SAPI 真发声 → 状态轮询 → 自动结束/停止。
- 修复后本机 3 个 SAPI 音色可选、朗读内容为整章正文（82 字）而非仅标题。
- 听感（扬声器是否出声）由用户现场确认；系统侧证据：SAPI 渲染 wav 通过、朗读期间子进程告活、结束后回收。
