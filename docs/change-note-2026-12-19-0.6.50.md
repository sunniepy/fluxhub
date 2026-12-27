# FluxHub 0.6.50 变更说明：下载闭环 + 三款下载/识别插件上架 + 在线翻译真链路重放

日期：2026-12-19 ｜ 版本：0.6.50（相对 0.6.49 升 patch）

## 背景

0.6.49 把市场里四个「只有模型没有执行」的插件补成了真平台能力，但留了三项尾巴：下载完成后的
「入库 / 直接播放」按钮、`com.acme.fluxdown` / `com.acme.gallery-dl` / `com.acme.asr` 三个只有清单
未上架的目录、在线翻译缺真实网络栈重放。本轮三项一并收口；`com.acme.mdm` 按既定决定不做。

## 改动

### 1. 下载完成闭环（前端 `DownloadPanel.svelte` + 内核 `local_file.rs`）

- 每个已完成任务的「保存路径」行新增两个按钮：
  - **直接播放**：`play_open { path: savePath, title: fileName, embedded: true, relay: false }`，本地文件不走直播中继；
  - **入库**：调用所在页传入的 `onImport(savePath)`，把单文件交给播放列表（与本地目录扫描同一套 `ImportResult` 合并逻辑）。
- 内核 `local_file::single_item(path)` 给单文件构造 `SourceItem`（扩展名判定 kind/分组、书名回退、隐藏名过滤），
  与递归扫描共用 `is_supported/group_of/safe_join`；`host_api::local_scan` 在传入文件路径时走该分支（原仅支持目录）。
- gallery-dl 产出的是目录，不给单文件按钮（面板文案已注明）。

### 2. 三款插件上架（壳侧实现 + 市场包）

- `com.acme.fluxdown`（`windows-shell/src/fluxdown.rs`）：HLS/m3u8 经 FFmpeg（或外部 fluxdown）封装成 mp4 落盘。
  命令 `fluxdown_probe/start/cancel/list/remove`；实时解析 FFmpeg 进度（时长/百分比/速度），取消删残留文件。
- `com.acme.gallery-dl`（`windows-shell/src/gallery_dl.rs`）：调外部 gallery-dl 进程抓图集目录。
  命令 `gallerydl_probe/start/cancel/list/remove`；未安装时 `probe` 诚实回报，不伪造成功。
- `com.acme.asr`（`windows-shell/src/asr.rs`）：whisper-cli（需配模型）优先，未配置则回落 Windows SAPI 语音识别。
  命令 `asr_probe/listen/recognize_file`；`probe` 回报真实引擎状态；SAPI 与 whisper 两条路径各有一致性烟测。
- 清单与包：`plugins/acme.{asr,fluxdown,gallery-dl}/` 三份 manifest 重打进 `build/fxp/`；
  `market_repo::PACKAGES` 从 10 条增至 **13 条**；`plugins::load_host_plugins_with` 加载集从 12 项增至 **16 项**
  （追加 `s5_downloads::ExternalDownload::fluxdown/gallery_dl` 与 `s7_asr::LocalAsr`）。
- 前端 `DownloadPanel.svelte` 按 URL 自动选引擎：`.m3u8`/`/hls/` → FluxDown，已知图站域名 → gallery-dl，其余直链；
  三类任务统一进度/暂停/取消/撤销视图；面板标题标注各自插件 ID。

### 3. 在线翻译真实 WinHTTP 链路重放（`translate_online.rs` 集成测试）

- 新增 `translate_remote_real_winhttp_openai_compatible_roundtrip`：本地起 OpenAI 兼容 mock 服务，
  注入 `CloudCfg` 走与生产 `translate_selection` **同一条** `post_json` → WinHTTP 栈，断言：
  - `POST /v1/chat/completions`、请求带 `Authorization: Bearer <api_key>`、`Content-Type: application/json`、
    请求体带模型名与原文（密钥不进正文）；
  - 响应 `choices[0].message.content` 正确回填为译文。
- 日志实测 `[translate] online hit provider=openai chars=5 elapsedMs=28`。
- 说明：没有真实公网 Key，重放用本地 mock 验证请求构造/网络栈/响应解析三段真实代码；
  真实第三方 Key 的端到端仍待用户提供后补验。

### 4. 代码质量清理

- `fluxdown.rs` 删掉无用的 `last_update` 赋值；`asr.rs` / `translate_online.rs` / `download.rs` 清掉 5 处
  unused import / unused mut / unused variable，壳单测编译警告归零。

## 验证

- `windows-shell` GNU 工具链 `cargo test --bin fluxhub --offline`：**65 passed / 0 failed / 1 ignored**
  （0.6.49 为 56，+9：三插件真实进程/HLS 下载烟测、在线翻译真链路重放等）。
- 内核 `--no-default-features` 各 gate：`s7_gate` 15、`s8_gate` 12、`market_gate` 14、
  `host_contract_gate` 23、`s1_core_gate` 23、`theme_gate` 12 全过；`--lib plugins::` 62 passed。
- 前端与探针：`npm run check` 通过（568.04 kB / gzip 178.75 kB）；
  `probe:win` **102 passed / 0 failed**；`probe:playlist` / `probe:sync` ALL PASS。
- 发布：`release.ps1 -Bump patch -SkipInstall` 产出 `FluxHub_0.6.50_x64_en-US.msi`
  （94.68 MiB / 99,278,848 字节，SHA-256 `7535255DD7D99AD9111097A3191498FB223E4E15AEE3B19099BAAB35B79578F9`），
  7 处版本号同步（package.json / package-lock.json / Cargo.toml×3 / tauri.conf.json / marketModel.ts / Cargo.lock×2）。
- 安装：`user-install.ps1` 用户级覆盖 0.6.49 → 0.6.50 全项 PASS（exe SHA-256 `E7C05B5D88592819792F4572E611E4E690E1E3BCD29E5192EE2CC0FC8F88ED45`）；
  Explorer 启动 PID 40488，`boot.log` `[window] setup ready`、EPG 278 频道 / 15951 节目回灌；无 mpv/ffmpeg 残留。

## 未做 / 已知限制

- 在线翻译：真实公网 API Key 端到端未重放（本地 mock 已覆盖真实网络栈三段）；需用户提供 Key 后补验。
- ASR / gallery-dl 依赖外部工具（whisper-cli + 模型、gallery-dl），本机未安装；`probe` 会诚实回报未就绪，
  插件仍可安装/配置，真识别/抓取需用户自备可执行文件。
- 三个新插件未提供独立前端操作页（能力经下载面板与宿主命令暴露）；如需要独立 UI 可后续追加。
- `com.acme.mdm` 按既定决定不做。
