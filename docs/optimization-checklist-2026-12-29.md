# FluxHub 优化清单（2026-12-29）

> 扫描范围：前端视图与 stores（`src/`）、插件市场（`MarketView.svelte` / `marketModel.ts` / `marketSession.ts`）、桥接与设置同步、播放列表与收藏、Windows 主壳（`windows-shell/`：TTS、播报、AI、日志、下载）、桌宠壳（`pet-shell/`：IPC、离线 TTS、日志）、探针与构建脚本。
>
> 当前基线（2026-12-31，R63 后实测）：`npm run check` 通过（svelte-check 0 errors）；`probe:playlist` ALL PASS；`probe:stores` 162 项 ALL PASS；`probe:pet` 27/27；`probe:win` 317/317；`probe:sync` ALL PASS；`windows-shell/verify.ps1` 17 pass / 0 fail / 1 unsupported / 0 skipped（`OK`）；`fluxhub` 内核库 349 passed / 0 failed（Windows 上须 `--lib --no-default-features`，否则会拉 X11/libc 的 Linux 特性）；全部非 Linux 集成套件（`cargo test --manifest-path src-tauri/Cargo.toml --no-default-features --tests --offline`）全部 0 failed（`s9_gate` Linux 真跑 1 ignored）；`market_gate` 14 passed、`host_contract_gate` 24 passed；`windows-shell` 431 passed / 0 failed / 15 ignored（**须 `--test-threads=1`**：`ai_derived` 的 6 条用例共用全局计数，并行跑会互相踩）；`pet-shell` 14 passed / 0 failed；桌宠 `ipc::tests` 2/2。
>
> 最近提交：R63（0.6.140，见 §五十七）与前序 `2807a30`（验收归档）、`3fee42b`（R58–R62，0.6.139；含 `1a7b466` R36–R57）均已推送 `origin/main`；验收归档见 [`docs/acceptance-0.6.139-2026-12-31.md`](acceptance-0.6.139-2026-12-31.md)（含 0.6.140 增量）。

## 一、已完成清单

- [x] **收藏功能闭环**
  - 播放列表行内星标收藏（`aria-pressed` 状态）
  - 收藏面板搜索（标题/地址）、已收藏与匹配计数
  - 3 秒二次确认「清空收藏」
  - 面板顶部「收藏当前播放 / 已收藏当前」按钮，和遥控器 `F2` 共用逻辑与 OSD 反馈
  - 收藏备份：`fluxhub-favorites.json` 导出、导入去重合并、无效/重复/超限计数
  - 关键文件：`src/lib/stores/favoritesStore.ts`、`src/lib/components/PlayerView.svelte`
- [x] **播放列表优化**
  - 收藏筛选与分组计数/搜索/排序/队列同口径；会话快照保留 `favOnly`
  - 当前 m3u 路径 / 本地目录「重新加载」：保留筛选、排序与选中（按 URL 找回），提示新增/移除数量；失败保留旧列表可重试
  - 行内收藏查询改为 `favUrls.has(url)`，由 O(n×m) 降为 O(1)
  - 关键文件：`src/lib/components/PlaylistImport.svelte`、`src/lib/stores/playlistModel.ts`、`src/lib/stores/playlistSession.ts`
- [x] **语音播报优化**
  - SAPI 音色（`tts_voices`）、语速 0.5–2.0×、音量、静音提示、试听、状态轮询与「停止播报」
  - 试听前同步下发配置，避免 400ms 设置防抖竞态
  - 离线神经语音：VITS aishell3 `neural:soft` / `neural:child`，Rust 侧缩放 PCM 音量，`SoundPlayer` 同步播放与 `ready → go` 握手
  - 神经语音可用性回报与缺失提示；超长（>400 字）、模型缺失、合成失败自动回退 SAPI
  - 关键文件：`src/lib/components/SettingsView.svelte`、`windows-shell/src/tts.rs`、`windows-shell/src/neural_tts.rs`、`windows-shell/src/announce.rs`
- [x] **桌宠语音与稳定性**
  - 18 条短句 × 2 音色预录语音包，优先命中；动态文案走 VITS aishell3；最后回落系统 Web Speech
  - 合成缓存上限 64 个 WAV；运行时不可写时回退临时目录
  - `pet.log` 超过 512KiB 轮转为 `pet.log.1`，保留一份旧日志
  - 关键文件：`src/pet/PetApp.svelte`、`src/pet/voicePack.ts`、`pet-shell/src/tts.rs`、`pet-shell/src/ipc.rs`
- [x] **构建与安装验证**
  - `windows-shell/target/release/fluxhub.exe` 与 `pet-shell/target/release/fluxhub-pet.exe` 已覆盖安装目录
  - 桌面快捷方式启动验证通过

## 二、待办优化清单

### P1

- [x] **清理主壳 9 条 Rust 编译 warning**
  - 现象：`cargo build --release --manifest-path windows-shell/Cargo.toml` 输出 `generated 9 warnings`。
  - 动作：用 `cargo check --manifest-path windows-shell/Cargo.toml` 定位未使用函数/变量/字段，逐条删除或收口；不要用 `#[allow(dead_code)]` 掩盖仍需要的代码。
  - 验收：warning 归零；`cargo test` 与全部探针保持通过。
  - 结果（2026-12-29）：
    - `ai_guard::try_consume_with` 删除并在 `check_outbound_with` 内联 `try_consume_with_charged(...).map(|_| ())`。
    - 仅测试使用的函数加 `#[cfg(test)]`：`announce::Scheduler::evaluate`、`backend_router::aux_plan`、`net_transport::decode_text_bytes`、`pet_talk::reset_history`、`relay::relay_ffmpeg_args` / `relay_url_for`。
    - `AuxReply.attempts` / `AuxFail.attempts` 在 `ai_derived` 失败与多跳回退路径接入生产日志（`[ai_derived] aux failed/fallback ... attempts=...`），消除 dead_code 同时保留排障信息。
    - `cargo check --manifest-path windows-shell/Cargo.toml` 零 warning；`cargo test --manifest-path windows-shell/Cargo.toml -- --test-threads=1` 为 **403 passed / 0 failed / 15 ignored**（顺带修复 `fluxdown` 测试 HTTP 服务在 Windows 上继承非阻塞模式导致 404 的环境性失败）；`pet-shell` 11 passed / 0 failed；前端探针全部通过（`probe:playlist` ALL PASS、`probe:pet` 27/27、`probe:win` 270/270、`probe:sync` ALL PASS）。

- [x] **离线神经语音资源的可复现打包**
  - 现象：`tools/pet-tts/` 约 47MB 的模型与运行时在 `.gitignore` 中，新环境克隆后缺少资源会静默回退 SAPI（设置页有缺失提示，但打包前无硬校验）。
  - 动作：增加打包/启动前资源校验脚本（检查 `sherpa-onnx-offline-tts.exe`、`onnxruntime.dll`、`model.onnx`、`lexicon.txt`、`tokens.txt` 是否存在，可附大小/校验和）；在构建说明和 `windows-shell/tauri.conf.json` 资源映射旁标明获取方式。
  - 验收：缺资源时打包或预检明确失败并给出补齐路径；完整环境安装后设置页显示「离线神经可用」。
  - 结果（2026-12-29）：
    - 新增 `scripts/verify-pet-tts-assets.mjs`（`npm run verify:pet-tts-assets`）：校验 6 个文件（含最小字节阈值）、`windows-shell/tauri.conf.json` 的 `bundle.resources` 映射；支持 `--installed <dir>` 顺带校验安装目录；缺失时列出补齐方式并 exit 1。
    - `package.json` 新增 `verify:pet-tts-assets` 与 `bench:playlist` 脚本；`README.md` 增补「Windows 离线神经语音资源（VITS aishell3）」章节，说明文件清单、gitignore / resources 映射、获取与预检命令、缺失回退行为。
    - `scripts/probe-windows-contract.mjs` 新增契约检查锁定预检脚本与基准脚本，`probe:win` 270 passed / 0 failed。
    - 本机实测 `npm run verify:pet-tts-assets` 与 `--installed "$env:LOCALAPPDATA\Programs\FluxHub"` 均全部通过。

- [x] **播放列表大数据量性能基准**
  - 现象：当前已有搜索/分组/收藏筛选与分页/渲染逻辑，但缺少 5000+ 条列表的导入、搜索、收藏切换耗时基线。
  - 动作：用 5000/10000 条合成 m3u 做基准，记录导入、搜索输入、切换收藏筛选、重新加载的耗时与首屏渲染；若出现卡顿再引入输入防抖或虚拟滚动。
  - 验收：形成可复现基准数据；交互帧耗时满足桌面流畅阈值后再决定是否加虚拟化，避免过早优化。
  - 结果（2026-12-29）：
    - 新增 `scripts/bench-playlist.mjs`（`npm run bench:playlist`）：经 `scripts/probe/bundle.mjs` 打包加载 `playlistModel`，5000/10000 条 × 24 分组合成数据，每场景预热 1 次 + 取 7 轮 median/min/max（毫秒，纯模型计算不含 DOM），支持 `--n/--n2/--runs`。
    - 实测 median（5000 条 / 10000 条）：首屏 0.60 / 0.89；多词跨组搜索 2.92 / 5.04；分组+搜索+排序 0.67 / 0.83；收藏筛选（300 条）0.37 / 0.19；收藏+搜索+分组 0.42 / 0.20。
    - 结论：1 万条纯模型计算仍 < 6ms，无需引入虚拟滚动或输入防抖；DOM 渲染耗时列为后续观察项（若实际低端机列表出现掉帧再评估虚拟滚动）。

### P2

- [x] **主壳神经语音短时缓存**
  - 现象：每次自动播报都重新调用 sherpa-onnx CLI（实测单次约 70ms，属可接受范围），同一文案重复播报时可进一步省去合成。
  - 动作：评估在 `%LOCALAPPDATA%\fluxhub` 增加按 `voice + rate + text` 哈希的 LRU 缓存（上限 32 个 WAV，读失败自动重建）；若收益不明显则保持现状。
  - 验收：重复播报无重新合成耗时；缓存不无限增长；失败不影响回退链路。
  - 结果（2026-12-29）：
    - `windows-shell/src/neural_tts.rs` 新增 `%LOCALAPPDATA%\fluxhub\tts-cache` 磁盘缓存：键为 `voice + length_scale_milli + clean_text` 的 FNV-1a 64 哈希；上限 32 个 WAV，命中刷新 mtime 作为 LRU 依据，损坏或读取失败自动删除并按未命中重新合成。
    - 缓存只存未缩放 PCM16，命中后按本次播报音量缩放并写独立临时文件，切换音量不会污染缓存；缓存读写全部 best-effort，失败不影响原 SAPI 回退链路。
    - 单测覆盖：缓存键稳定/音色/语速/文本敏感、LRU 淘汰到上限、损坏文件按未命中重建、非法内容不落盘、真实模型首次合成写入缓存且二次命中字节一致且更快、不同音量输出隔离。`windows-shell` 全量 **405 passed / 0 failed / 15 ignored**。

- [x] **收藏与设置备份的统一入口**
  - 现象：设置导出在「设置」页，收藏导出/导入在播放页收藏面板，两处备份格式独立。
  - 动作：评估在设置导出中附带收藏摘要或提供「一键导出设置 + 收藏」；保持各自独立导入校验，收藏导入仍按 URL 去重合并。
  - 验收：备份文件可识别、坏数据不覆盖现有收藏/设置。
  - 结果（2026-12-29）：
    - 新增纯逻辑模块 `src/lib/stores/settingsBackup.ts`：`buildSettingsBackup` / `parseSettingsBackup`。`fluxhub-settings.json` 顶层新增 `app: 'FluxHub'`、`kind: 'settings'` 与 `favorites` 数组，导出前仍将本机 `playlist.recents` 清空；解析同时兼容带壳对象与旧版裸设置对象，并照旧剥离 `recents`。
    - 设置导入确认条显示附带收藏数量（或 favorites 格式无效将跳过的提示）；确认后设置走 `setSettings`，收藏独立调用 `importFavorites` 按 URL 去重合并且不清空现有收藏；`favorites` 非数组只跳过并提示，不阻断设置导入、不改动现有收藏。收藏面板的独立 `fluxhub-favorites.json` 导入导出保持不变。

- [x] **可访问性与遥控器焦点回归**
  - 现象：本轮收藏面板新增了搜索框、清空、备份按钮与「收藏当前」按钮；已有键盘/遥控焦点模型，但未做完整无障碍回归。
  - 动作：核查 `aria-label`、`aria-pressed`、可见焦点环、Tab 顺序与 Esc 关闭层级；对新增按钮补充键盘可达性验证。
  - 验收：所有操作可仅用键盘完成，焦点不落到不可见节点，读屏名称明确。
  - 结果（2026-12-29）：
    - 修复抽屉打开时 `keydown` 全局拦截 Enter/空格：焦点位于按钮/链接等控件上时交还原生激活（导出收藏、清空收藏、收藏当前等可正常键盘触发），方向键/Esc/F1 仍走遥控面板导航。
    - 抽屉关闭后焦点恢复到打开前控件或「媒体库」按钮，不再落到 body；指针悬停打开/关闭不抢焦点。
    - 收藏面板补齐无障碍名称与状态：收藏当前按钮动态 `aria-label` + `aria-pressed`；清空收藏按钮 `aria-pressed` + 动态 `aria-label`（确认态）；备份按钮组 `role=group aria-label="收藏备份"`；隐藏文件输入 `tabindex="-1"` + `aria-hidden`；行内标题 `aria-hidden` 防读屏重复；结果提示 `role=status aria-live="polite"`。核对焦点环（`focus-corner` / `.md-link` / `.md-clear` / `.md-input`）与 Tab 顺序（收藏当前 → 备份 → 搜索 → 清空 → 列表行 → 取消收藏）。
    - 契约探针新增 P2 检查锁定上述属性与键盘分支，`probe:win` **271 passed / 0 failed**。

- [x] **新增导入/修复逻辑的单元测试覆盖**
  - 现象：收藏导入合并、播放列表重新加载的 URL 保留与差异统计目前主要由契约探针覆盖，缺少纯逻辑单测。
  - 动作：为 `importFavorites`（重复/无效/超限/旧格式裸数组）与重新加载的状态保持逻辑补充独立测试；将纯函数从组件脚本拆出或经现有 probe harness 调用。
  - 验收：边界场景有自动断言，回归不依赖人工点击。
  - 结果（2026-12-29）：
    - 新增 `scripts/stores-probe.mjs`（`npm run probe:stores`，**39 项全过**）：覆盖 `importFavorites` 旧版裸数组、重复/无效/超长 URL/非法时间、带壳备份去重合并、300 条上限溢出、坏结构整份拒绝且不改现有收藏、导出回导；`settingsBackup` 构建/解析、旧格式兼容、坏 favorites 隔离与合并；`planPlaylistReload` 分组保留/回退、按 URL 找回选中、主动取消选中不落回第一条、空列表、差异计数与提示。
    - 从 `PlaylistImport.svelte` 抽出纯逻辑 `src/lib/stores/playlistReload.ts`（`diffPlaylistUrls` / `resolveReloadGroup` / `resolveReloadSelection` / `planPlaylistReload`），组件只负责调用与异常保留旧列表；契约探针同步改为读取新模块断言。

### P3

- [x] **同步 README 测试基线**
  - 现象：`README.md` 中仍记录旧基线（`probe-windows-contract` 265 项等）。
  - 动作：在下次提交前更新为当前实测值（`probe:win` 269 项、`probe:pet` 27 项、桌宠 `ipc::tests` 2 项等）。
  - 验收：文档与实际探针输出一致。
  - 结果（2026-12-29）：
    - README 测试基线更新为当前实测：`fluxhub` 内核库 347 passed；`windows-shell` **405 passed / 0 failed / 15 ignored**；`pet-shell` **11 passed / 0 failed**；`probe:win` **272/272**、`probe:pet` 27/27、`probe:playlist` ALL PASS、`probe:stores` **41 项 ALL PASS**、`probe:sync` ALL PASS；补充 `bench:playlist` 与 `verify:pet-tts-assets` 工具基线。
    - 契约探针新增 P3 检查锁定 README 中的基线数字，防止文档再次漂移。

- [x] **超大组件渐进拆分**
  - 现象：`PlayerView.svelte`、`SettingsView.svelte`、`PlaylistImport.svelte` 单文件体量较大，改动时需同步维护契约探针字符串。
  - 动作：优先抽出纯函数/模型与独立小组件（如收藏备份逻辑、设置分区），保持探针可验证；避免一次性大重构。
  - 验收：拆分不改变行为与探针约定，单文件复杂度下降。
  - 结果（2026-12-29）：
    - 新增 `src/lib/components/FavoritesBackupTools.svelte`：把收藏面板的导出/导入按钮、隐藏文件输入、结果提示与样式从 `PlayerView.svelte` 整体抽出，组件直接订阅 `favorites` store，切走收藏标签即重置提示。
    - `favoritesStore.ts` 新增 `favoritesImportNote` 与 `FAVORITES_BACKUP_MAX_BYTES`（导入结果文案与大小上限统一口径，补入 `probe:stores` 2 项断言）；`PlayerView.svelte` 删除对应状态/函数/样式，仅保留 `<FavoritesBackupTools />`。
    - 连同 P2 抽出的 `settingsBackup.ts` 与 `playlistReload.ts`，本轮已将备份与重载纯逻辑移出大组件；契约探针同步读取新模块，`probe:win` **272 passed / 0 failed**。后续若继续拆分，优先候选为设置页导出导入条与收藏面板列表（保持同样「先纯函数/小组件、探针同步」节奏）。

## 三、建议执行顺序

1. 清理主壳 9 条编译 warning（低风险、提升构建健康度）。
2. 神经语音资源预检与打包可复现（避免换机后悄悄退回系统语音）。
3. 播放列表大数据基准，根据实测决定是否做虚拟化/防抖。
4. 可访问性回归与新增逻辑单测。
5. 神经语音缓存评估、备份入口收敛、文档基线同步。

## 四、验证命令

```powershell
$env:PATH = "D:\tools\nodejs\node-v26.15.1-win-x64;$env:PATH"
npm run check
npm run probe:playlist
npm run probe:stores
npm run probe:pet
npm run probe:win
npm run probe:sync
npm run bench:gsearch
cargo test --manifest-path pet-shell/Cargo.toml
cargo test --manifest-path windows-shell/Cargo.toml
cargo build --release --manifest-path windows-shell/Cargo.toml
cargo build --release --manifest-path pet-shell/Cargo.toml
```

## 五、安装包真机验收记录（2026-12-29）

环境：`%LOCALAPPDATA%\Programs\FluxHub` 覆盖安装 P3 release，桌面快捷方式启动，通过 WebView2 调试通道对真实运行窗口操作（非模拟 Host）。

- **设置备份导出/导入**：设置页键盘/点击导出 `fluxhub-settings.json`，文件包含 `app/kind`、设置组与 `favorites`（原有 2 条收藏）；构造含「新增 + 重复 + 无效 + null」条目的备份并写入真实隐藏 file input，确认后提示「收藏合并 +1（跳过重复 3 / 跳过无效 2）」，原有 2 条收藏未清空，合并后共 3 条。
- **离线神经语音缓存**：设置页选择 `neural:soft` 连续两次试听同一文案。首次日志 `[tts] speak engine=neural ... synthMs=1705` 并生成 `tts-soft-d89628e3b2aedc6b.wav`；第二次日志 `synthMs=1`，该缓存文件修改时间由 14:25:31 刷新为 14:25:53（命中并触达 LRU 刷新），未重新合成。
- **收藏与键盘操作**：F1 打开媒体库抽屉，方向键切换标签到「收藏」；聚焦「导出收藏」按 Enter 触发下载 `fluxhub-favorites.json`（3 条收藏）并显示导出成功提示；聚焦「收藏当前播放」按空格切换 `aria-pressed true→false→true`、`aria-label` 同步变化；焦点在抽屉内按 Esc 关闭后焦点回到「媒体库」按钮。
- **清理与恢复**：验收后将音色恢复为 `default`、收藏恢复为原 2 条，删除验收产生的下载/临时文件并停止测试进程；`verify:pet-tts-assets --installed` 通过。

## 六、第二轮优化（2026-12-29，真机验收后）

- **宠物 TTS 缓存与主壳隔离（修复跨进程误删 + 原子落盘）**
  - 现象：主壳与桌宠共用 `%LOCALAPPDATA%\fluxhub\tts-cache`；桌宠 `prune_cache` 原先按 `.wav` 全量统计（上限 64）淘汰，会把主壳 `tts-*.wav`（另一套上限 32）连带删掉；且桌宠合成直接写目标文件、命中只查大小不校验 RIFF/WAVE，半截文件可能被误当缓存。
  - 动作（`pet-shell/src/tts.rs`）：
    - 淘汰只统计 `pet-*.wav`，保留目录内主壳缓存与其它文件；新增 `prune_cache_to` 便于测试。
    - 缓存命中用 `read_cached_wav` 校验 RIFF/WAVE 并刷新 mtime（LRU 命中），损坏文件删除重建。
    - 合成改为先写 `.%pet-*.tmp-*` 再原子 rename 到缓存文件，命令失败/成片非法时清理临时文件，避免半截 WAV 污染缓存。
  - 验证：`pet-shell` 新增 2 条单测（前缀隔离/主壳缓存保留、损坏与伪 RIFF 清理），全量 **13 passed / 0 failed**；README 基线同步为 13。

## 七、第三轮优化（2026-12-29）

- **备份下载可靠性与导入边界校验**
  - 现象：设置（`fluxhub-settings.json`）、插件配置（`fluxhub-config.json`）、收藏（`fluxhub-favorites.json`）、主题令牌（`fluxhub-theme-*.json`）四处各自手写 `Blob → createObjectURL → a.click → 立即 revokeObjectURL`；点完同步释放 object URL 在下载异步接管前可能中断/落成 0 字节，且设置页两处 `click()` 未把锚点挂进文档。设置/插件配置备份导入没有体积上限，误选大文件会整份读入并 `JSON.parse`；插件配置导入也未校验顶层是否为 JSON 对象。
  - 动作：
    - 新增 `src/lib/download.ts`：`downloadBlob` 统一把临时 `<a download>` 挂到 `document.body` 再点、点完移除，并把 `revokeObjectURL` 延迟 1.5s；`downloadJson` 统一 2 空格缩进 JSON。
    - 替换 4 处手写下载：`SettingsView.svelte`（导出设置/导出插件配置，删除本地 `saveJson`）、`FavoritesBackupTools.svelte`、`ThemeDemo.svelte`。
    - 导入边界：`settingsBackup.ts` 新增 `SETTINGS_BACKUP_MAX_BYTES`（2MB）与 `settingsBackupSizeError(size)`，`pickSettings` 在 `readTextFile` 之前拦截超限文件；`pluginStore.ts` 新增 `PLUGIN_BACKUP_MAX_BYTES`（2MB），`pickBackup` 先查体积再校验顶层为 JSON 对象（数组/null/标量明确报错）。
  - 验证：
    - `npm run check`（version:check / tsc --noEmit / vite build）通过。
    - `probe:stores` 新增 3 项体积边界断言（上限值、0/临界放行、超限文案），**44 项 ALL PASS**。
    - `probe:win` 新增 R3 契约检查（统一 helper 挂载锚点/延迟 revoke、4 处替换无残留 `revokeObjectURL`、两处导入校验接线），**273 passed / 0 failed**；`probe:playlist` ALL PASS、`probe:pet` 27/27、`probe:sync` ALL PASS。
    - `windows-shell` release 重建并覆盖安装 `fluxhub.exe`（19,283,968 B），安装版冒烟启动正常：`fluxhub` / `fluxhub-pet` / `llama-server` 均拉起，停止宿主后由 Job 回收无残留；`pet-shell` 未改动。
    - README 测试基线同步为 `probe:win` 273、`probe:stores` 44。

## 八、第四轮优化（2026-12-29）

- **TTS 测试隔离与孤儿临时文件清理**
  - 现象：① 主壳 `neural_tts::synth_to_wav` 与桌宠 `tts::synth` 的真实模型合成测试直接写用户真实 `%LOCALAPPDATA%\fluxhub\tts-cache`（可能把真实缓存记录挤进 32/64 条 LRU 淘汰，或留下测试条目）；② 主壳 `cleanup_orphan_temp_files` 只按当前 PID 前缀清 `%TEMP%\fluxhub-tts-*`，宿主崩溃/被强杀后遗留的临时 `.txt/.wav/.ready/.go` 永远不会被清理。
  - 动作：
    - `windows-shell/src/neural_tts.rs`：拆出 `synth_to_wav_in(..., cache_override: Option<&Path>)`，公开 `synth_to_wav` 走默认缓存目录；真实模型合成测试改传 `test_cache_dir("synth")` 临时目录并在结束后删除。
    - `pet-shell/src/tts.rs`：拆出 `synth_in(..., cache_override: Option<&Path>)`，公开 `synth` 走默认缓存目录；真实模型测试改传 `test_dir("synth")` 并补断言「首次 cached=false、二次 cached=true 且音频一致」。
    - `windows-shell/src/tts.rs`：`cleanup_orphan_temp_files` 抽出 `is_tts_temp_name`，本进程文件不等年龄立即清；其它进程的 `fluxhub-tts-*` 只清 mtime 超过 24h 的孤儿（`ORPHAN_TEMP_MAX_AGE`），较新文件不动；只处理普通文件不碰目录。
  - 验证：
    - 新增单测 `cleanup_removes_own_temp_and_only_stale_foreign_temps`（本进程立即清/他进程新文件保留/他进程 48h 孤儿清/非前缀文件不动）；`windows-shell` 全量 **406 passed / 0 failed / 15 ignored**，`pet-shell` **13 passed / 0 failed**。
    - 测试后核对真实 `tts-cache` 5 个文件时间戳未变、无测试条目写入。
    - `npm run check` 通过；`probe:win` 新增 R4 契约检查（隔离缓存注入、24h 孤儿常量与单测锁定），**274 passed / 0 failed**；`probe:stores` 44 项 ALL PASS、`probe:playlist` / `probe:sync` ALL PASS、`probe:pet` 27/27。
    - release 重建并覆盖安装：`fluxhub.exe`（19,280,896 B）、`fluxhub-pet.exe`（10,308,096 B）；冒烟启动 `fluxhub` / `fluxhub-pet` / `llama-server` 均拉起，停止宿主后残留 0。
    - README 基线同步为 `windows-shell` 406、`probe:win` 274。

## 九、第五轮优化（2026-12-29）：插件市场

- **目录元数据补齐与浏览条件记忆**
  - 现象：本地仓库已嵌入 13 个真实 `.fxp`（`com.acme.asr` / `fluxdown` / `gallery-dl` 后续上架），但 `MarketView.svelte` 的 `INDEX_COPY` 只覆盖原 10 个，三个插件卡片回退成「xxx（本地仓库 .fxp）」、无评分/标签；且 `MarketView` 随视图切换卸载重挂载，搜索词/分类/排序/筛选每次都重置。
  - 动作：
    - `INDEX_COPY` 按三个插件真实清单补齐摘要/标签/评分/发布者（13 个仓库包一一对应），README 的插件市场章节同步为 13 个真实 `.fxp`。
    - 新增 `src/lib/stores/marketSession.ts`：`defaultMarketQuery` / `normalizeMarketQuery` / `rememberMarketQuery` / `resetMarketQuery` 与模块级 `marketQuery`；`MarketView` 挂载时恢复、变化时写回，不落盘（与 `playlistSession` 同口径）。
  - 验证：`probe:stores` 新增 7 项市场会话断言，**51 项 ALL PASS**。
- **加载与确认流程健壮性**
  - 现象：`loadRepo` 挂载、安装后、卸载后多次触发，晚到的旧响应可能覆盖新列表；仓库读取失败只有横幅没有重试入口；安装确认条打开期间仍可点其他卡片发起 inspect（会覆盖宿主暂存安装计划），详情抽屉关闭后焦点落到 body；空态「查看全部插件」只切筛选未清分类/搜索词。
  - 动作：
    - `loadRepo` 增加 `repoSeq` 序号，只有最新请求能写 `demo` / `repoErr` / `repoLoading`；错误横幅补「重新加载」按钮。
    - `act` / 文件安装 / 路径预检 / 卸载确认 / 一键重装统一在 `pending` 确认条打开时拦截并提示；确认条保持唯一。
    - 详情抽屉记录触发元素，点 × / Esc 关闭后回焦；侧载「选择 .fxp 更新」保留自己的路径聚焦；触发元素已不在 DOM 时退回搜索框。
    - 空态「查看全部插件」与「清空筛选」统一调用 `resetFilters()`（清搜索词/分类/筛选，保留排序）。
  - 验证：
    - `npm run check` 通过；`probe:win` 新增 R5 契约检查，**275 passed / 0 failed**；`probe:playlist` / `probe:pet` 27/27 / `probe:sync` ALL PASS。
    - release 重建 `fluxhub.exe`（19,281,920 B）覆盖安装；启动冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 均拉起，停止宿主后残留 0；`pet-shell` 未改动。
    - README 基线同步：`probe:win` 275、`probe:stores` 51；插件市场章节 10 → 13 个真实 `.fxp`。

## 十、第六轮优化（2026-12-29）：插件市场宿主扫描缓存与门禁对齐

- **宿主仓库 / 本机目录源扫描缓存**
  - 现象：`plugin_repo_list` 在市场每次打开、每次安装/卸载后都会重读 13 个嵌入 `.fxp` 解 zip、解析清单并算 sha256；开启 `FLUXHUB_LOCAL_REPO_DIR` 时还要把目录里每个 `.fxp` 全量读入再算摘要，`plugin_install_inspect` 按 entryId 取包又会再扫一遍。包内容没变却反复做同样的工作。
  - 动作：
    - `src-tauri/src/shell/market_repo.rs`：`list()` 改为 `OnceLock<Vec<RepoPackageInfo>>` 静态缓存（`build_list` 只跑一次），返回克隆；静态包字节不变时不重复解包/摘要。补单测 `list_is_cached_and_covers_all_embedded_packages`。
    - `src-tauri/src/shell/local_repo.rs`：生产路径 `list()` 走 `list_cached(dir, excluded)`，按目录第一层 `.fxp` 的路径/体积/mtime 指纹缓存扫描结果；文件增删改或换包自动重扫；缓存保存不带 `excluded` 的全量结果，命中后再按调用方名单过滤，不同名单不互相污染。补单测 `cached_list_reuses_scan_and_invalidates_on_file_change`；文档里「已上架 10 个」漂移同步为 13 个。
    - `MarketView.svelte`：侧栏分类计数改为 `$derived.by` 一次遍历合并数组，避免 11 个分类键各扫一遍。
  - 验证：`fluxhub` 内核库 `347 → 349 passed`；`market_gate` 修复前端镜像断言与当前视图文案漂移后 `14 passed`（此前测试引用的 `命中 …`、`去选择 .xfp 更新` 等文案在 HEAD 已不存在）；`windows-shell` `406 passed / 0 failed / 15 ignored` 保持；`probe:win` 新增 R6 契约检查 `276 passed / 0 failed`。
- **安装与文档**
  - release 重建 `fluxhub.exe`（19,309,056 B）覆盖安装；冒烟启动 `fluxhub` / `fluxhub-pet` / `llama-server` 均拉起，停止宿主后残留 0；`pet-shell` 未改动。
  - README 基线同步：`fluxhub` 349、`probe:win` 276；`probe:stores` 51、`probe:pet` 27、`windows-shell` 406 不变。

## 十一、第七轮优化（2026-12-29）：下载链路健壮性

- **同名落盘避让与并发写保护**
  - 现象：直链 `download_start` 直接用 `目录/文件名` 落盘，重复下载同一地址会覆盖已有文件，两个同名任务并发时互相截断/抢写；FluxDown 虽会追加 `-1`，但只检查磁盘是否存在，两个任务先后启动且首个尚未创建文件时仍会拿到同一路径。另有取消/失败后的任务仍留在列表时路径可被复用。
  - 动作：
    - `windows-shell/src/external_task.rs` 新增 `Hub::reserved_paths()` 与 `unique_save_path(path, reserved)`：磁盘已存在或已被任意任务（含已结束/在途）占用时按 `-1`、`-2`… 递增；保留扩展名、无扩展名直接追加；按小写路径比较（Windows 大小写不敏感）。
    - `download::start`、`fluxdown::start` 统一改用 `unique_save_path(..., &mgr.reserved_paths())`，`fileName` 同步为实际落盘名；删除 FluxDown 本地 `unique_path`。
  - 验证：新增单测 `unique_save_path_avoids_existing_and_reserved_paths`、`same_name_downloads_get_unique_paths`（首个任务尚未落盘时第二个任务得到 `same-1.bin`）。
- **取消竞态与线程启动失败回收**
  - 现象：① 直链 `run_task` 启动时无条件 `cancel=false` 并置 `Running`，取消请求落在 spawn 与线程启动之间会被吞掉，任务照常下载；② FluxDown `run_task` 在启动前已取消时仍拉起 FFmpeg，且 cancel 在 pid 落表前发生时无人杀进程；③ 直链/FluxDown/gallery-dl `spawn_worker` 失败时任务留在队列（直链 `download_start` 甚至忽略返回的错误），界面一直显示排队中。
  - 动作：
    - 直链与 FluxDown 的 `run_task` 开头检查已取消状态/取消位直接收尾（FluxDown 清掉半截输出）；FluxDown 在 `pid` 落表后若 cancel 已置位立即 `kill_pid`。
    - 三引擎 `spawn_worker` 失败时从任务表移除并返回错误（直链 resume 失败置 `Failed` 并记错误）。
  - 验证：新增 `run_task_ignores_pre_cancelled_task`（直链与 FluxDown 各 1 条，确认预取消不改状态、不建/不留文件）。
- **下载面板轮询防陈旧覆盖**
  - 现象：`DownloadPanel.svelte` 每 700ms 发起一次三引擎列表请求，慢响应可能晚于后续刷新返回，把较新的进度/任务列表覆盖成旧数据。
  - 动作：新增 `refreshSeq` 请求序号，`fetchList` 携带本次序号，仅最新序号允许写 `tasks`/`dir`/错误/不支持状态；失败/提示也只在最新请求生效。
- **验证与安装**
  - `npm run check` 通过；`probe:win` 新增 R7 检查 **277 passed / 0 failed**；`probe:stores` 51 项、`probe:playlist`、`probe:pet` 27/27、`probe:sync` ALL PASS；`windows-shell` 全量 **410 passed / 0 failed / 15 ignored**（406 → 410）；`pet-shell` 未改动。
  - release 重建 `fluxhub.exe`（19,358,208 B）覆盖安装；7 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 均拉起，停止宿主后残留 0。
  - README 基线同步：`windows-shell` 410、`probe:win` 277。

## 十二、第八轮优化（2026-12-29）：设置页左栏分组导航

- **左栏分组目录**
  - 需求：设置页 8 个分组（外观 / 播放 / 语音播报 / 桌宠 / 阅读 / 翻译与 AI / 插件 / 存储与诊断）只靠纵向滚动寻找，长页面定位慢。
  - 动作：`SettingsView.svelte` 新增 `.settings-layout` 两栏布局（桌面 176px 左栏 + 820px 内容列）：左栏 `nav[aria-label="设置分组"]` 纵向分组项，`position: sticky` 跟随主区滚动；点击 `jumpToGroup` 滚动到目标卡片。
  - 当前分组高亮：监听 App `<main>` 滚动（rAF 节流），按卡片顶端越过阈值判定 `aria-current="location"` + `.on` 高亮；滚到底自动高亮最后可见分组；滚动宿主解析兼容缺失 `<main>` 的情形。
  - 状态计数：左栏分组显示「已改 N 项」角标（外观/播放/语音播报/阅读/翻译与 AI，存储与诊断取隐私组）；搜索或「只看已改」时切换为命中条数，无命中分组置灰禁用，并在当前分组被过滤掉时回落到第一个可见分组。
  - 窄屏收起：`@media (max-width: 1279px)` 左栏收起为「分组导航 · 当前分组 ▾」按钮（`aria-expanded`/`aria-controls`），点击展开分组列表，选择后自动收起；触控目标高度走 `--ctl-h`。
- **手写缓动滚动兼容**
  - 现象：首次浏览器实测发现这些环境会忽略 `scrollTo({ behavior: 'smooth' })`，点击分组后 `main.scrollTop` 保持 0（仅高亮变化）。
  - 动作：改为 `animateScroll()` 用 rAF + ease-out 直接写 `scrollTop`（`prefers-reduced-motion` / `data-motion=reduce` 时瞬时定位）；程序化滚动期间暂停滚动监听，动画结束校准当前分组。二次实测：点击「存储与诊断」`scrollTop 0 → 3339.2`、点击「外观」`3339.2 → 125.6`，高亮与卡片位置均正确；窄屏折叠按钮展开/收起通过。
  - `applyFilter` 卡片选择器同步改为 `.settings-cards > .card`，并回写 `groupHits` 供左栏过滤联动。
- **验证与安装**
  - `npm run check` 通过；`probe:win` 新增 R8 检查 **278 passed / 0 failed**；`probe:stores` 51 项、`probe:pet` 27/27 保持通过。
  - 浏览器实测通过：左栏 8 组（桌宠仅在桌宠可用时显示）存在、点击跳转滚动、滚动高亮、搜索「日志」命中计数、窄屏折叠展开。
  - release 重建 `fluxhub.exe`（19,360,256 B）覆盖安装；7 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 均拉起，停止宿主后残留 0。

## 十三、第九轮优化（2026-12-29）：分组导航补全

- **键盘导航**：左栏分组项支持 `ArrowDown` / `ArrowUp` / `Home` / `End` 在可用分组间移动焦点并立即跳转；跳过搜索/已改过滤下的禁用项；窄屏展开时按 `Escape` 收起列表并把焦点交还「分组导航」切换按钮；窄屏选择分组后焦点回落到切换按钮，避免落到 body。
- **会话内分组记忆**：离开设置页再回来时按 `sessionStorage['fluxhub.settings.group']` 恢复上次停留分组与滚动位置（写入失败不影响跳转）；`applyFilter` 过滤显隐变化后在下一帧重新校准高亮，修复清空搜索后高亮与实际滚动位置脱节。
- **滚动接管与无障碍**：用户滚轮/触摸时立即停止程序化缓动动画（`wheel` / `touchstart` 监听），不再和用户抢滚动条；分组按钮补充含已改/命中计数的 `aria-label`，切换按钮补充动态 `aria-label`。
- **验证**：`npm run check` 与 `probe:win` **278 passed / 0 failed** 保持通过；浏览器实测：聚焦「外观」按 `ArrowDown` 跳到「播放」（`scrollTop 568`）、按 `End` 跳到「存储与诊断」（`scrollTop 3339.2`）、切到时间轴再回设置恢复同一分组与滚动位置、`aria-current="location"` 高亮一致。
- **安装**：重打 release `fluxhub.exe`（19,360,768 B）覆盖安装并做 7 秒冒烟（三进程拉起、停止宿主残留 0）。

## 十四、第十轮优化（2026-12-29）：全局左导航分组

- **分组可折叠并持久化**：`App.svelte` 左栏分组标题改为可折叠按钮（`aria-expanded` + ▾/▸ 箭头），点击折叠/展开该组；折叠状态写入 `localStorage['fluxhub.nav.collapsed']`，刷新后保留；初始「主页」组自动保持展开避免当前页不可见；通过快捷键/状态栏/指令跳到被折叠分组内的视图时自动展开该组。
- **分组键盘导航**：分组标题纳入左栏 roving focus 链（Tab 仍只进一个入口）：`↑/↓` 依次经过分组标题与视图项，`Home/End` 首尾，`PgUp/PgDn` 按分组跳到上一/下一组首个可用项，`←` 在视图项上收起所在组并把焦点交给分组标题，在分组标题上 `←/→` 折叠/展开；`Enter`/空格原生触发。
- **搜索联动**：输入视图搜索时忽略折叠状态只显示命中分组，分组标题右侧显示该组命中数（`.rg-count`）；无命中时显示空态提示。
- **三形态分组一致**：竖屏导航抽屉与手机「全部视图」底部抽屉改用同一份 `navGroupedAll` 数据渲染，手机端补齐分组标题（原先为平铺列表）。
- **验证与安装**：`npm run check` 通过；`probe:win` 新增 R9 检查 **279 passed / 0 failed**；浏览器实测：四组标题按钮与折叠/展开正常，折叠「系统」后按 `Ctrl+Shift+3` 跳设置自动展开并激活，时间轴上按 `↓` 先到「观看」组标题再到「播放列表」，`←` 收起分组并回焦标题，搜索「字幕」仅显示管理组与命中数 1。release 重建 `fluxhub.exe`（19,361,280 B）覆盖安装并 7 秒冒烟通过（三进程拉起、残留 0）。

## 十五、第十一轮优化（2026-12-29）：导航与搜索细节

- **视图搜索相关度**：顶栏搜索按「标题前缀 > 标题包含 > 说明包含」排序（同档保持 NAV 顺序），输入「播放」时「播放列表」排第一；切视图 `go()` 清空搜索词，点击结果/快捷键/品牌按钮不会再让左栏长期停在过滤态。
- **折叠分组状态可视化**：折叠后的分组标题显示隐藏视图数角标；若当前视图在该组内（手动折叠当前组时）显示 accent 圆点，按钮 `aria-label` 补充「N 个视图 / 已展开·已折叠 / 含当前视图」。
- **竖屏抽屉 / 手机「全部视图」**：`modalFocus` 初始焦点改为当前 `.active` 行（不再落第一行），并用 `$effect` 在打开时把当前行 `scrollIntoView({ block: 'center' })` 滚入可视区；手机端保留上一轮补齐的 4 个分组标题（`.sheet-group`）。
- **去插件设置滚动可靠化**：`goSettingsPlugins()` 改用 `scrollMainToElement()` 手写 rAF 缓动（沿用设置页验证过的方案），避免部分环境忽略 `scrollIntoView({behavior:'smooth'})`。
- **状态栏键位提示**：补充 `←/→ 分组` 与 `PgUp/PgDn 换组`，与左导航实际按键一致。
- **验证与安装**：`npm run check` 通过；`probe:win` 新增 R10 检查 **280 passed / 0 failed**；浏览器实测（1536 宽）：折叠「主页」后标题显示数量 1 与 `.rg-active-dot`、展开恢复；搜索「播放」结果顺序正确，回车后进入播放列表且搜索框清空、导航恢复未过滤；折叠「观看」`aria-label` 为「观看，3 个视图，已折叠，含当前视图」。手机视口缩放受浏览器工具限制未直接验证（静态探针锁定 `.sheet-row.active` 与滚动逻辑）。release 重建 `fluxhub.exe`（19,362,304 B）覆盖安装并 7 秒冒烟通过（三进程拉起、残留 0）。

## 十六、第十二轮优化（2026-12-29）：EpgGrid 性能

- **二维虚拟化**：原实现仅纵向虚拟化（可视行 ±3），横向整天所有节目块都会渲染；新增 `viewportW`/`scrollLeftState` 与 `visibleRows`，横向只渲染当前视口 ±1 小时内的节目，并在此派生中一次算好 `programmeGeometry`，模板不再逐块重复算几何。
- **滚动状态节流**：`onGridScroll` 统一接管滚动：左侧频道栏改为 `.sidebar-rows` 内层 `transform: translateY(-scrollTop)` 直接同步（不经过响应式状态），纵向仅在虚拟行窗口变化时更新 `scrollTop`（不再每个滚动像素重渲染节目块）；横向按 30px 分桶更新 `scrollLeftState`（±1h 缓冲保证新露出列提前渲染）。
- **当前节目预缓存**：新增 `currentByChannel` 派生 `Map`（随 `now` 变化整表扫描一次），模板频道行与 `currentOf` 由逐行 `find` 降为 O(1) 查询。
- **验证与安装**：`npm run check` 通过；`probe:win` 新增 R11 检查 **281 passed / 0 failed**；浏览器实测（样例 3 频道 37 节目）节目单正常渲染、无可见错误，滚动到最右下后仅 13 个节目块在 DOM/可视区（横向窗口生效、非空白）。release 重建 `fluxhub.exe`（19,362,816 B）覆盖安装并 7 秒冒烟通过（三进程拉起、残留 0）。

### 滚动性能实测与二次优化（2026-12-29）

用无头 Edge（144Hz 虚拟刷新，CDP 注入 200 频道 × 96 节目 = 19,200 条，15 分钟/档）做 rAF 帧间隔基准，先发现纵向滚动不达标并继续优化：

- **首轮问题**：二维虚拟化后纵向快速滑过 200 行时 p50 ≈ 20.8ms、p95 ≈ 27.9ms（每次行窗口变化都重建 350–455 个节目块，模板重复算 fmt/key/isCurrent）。
- **二次优化**：新增 `cellsByChannel` 按频道预计算节目块几何、key 与时间文案；`visibleRows` 行视图按「频道:绝对行号 + 横向窗口」缓存，纵向滚动时未变化行引用不变，仅新进入行创建 DOM；`selectedKey` 派生避免每块比较时重复 `key(selected)`；横向分桶 30px → 60px（±1h 缓冲仍远大于步长）。
- **复测结果（3 次中位数）**：
  - 空闲基线：p50 6.9ms / p95 7.3ms（约 144fps）。
  - 常规纵向（5s 扫完 200 频道 ≈ 40 行/秒）：p50 7.0ms / p95 **7.3ms**（三次最大 13.9ms），无长任务。
  - 快速纵向（2.5s 扫完 200 频道 ≈ 80 行/秒）：p50 7.0–13.9ms / p95 13.9–27.8ms（中位 20.8ms），偶发 48–215ms 长任务（DOM 大量换行后的 GC/极端 fling 抖动，列为后续优化项）。
  - 横向（2.5s 扫完 24h）：p50 6.9ms / p95 **7.1ms**，无长任务。
  - DOM 规模：19,200 条节目下常驻节目块 350–455 个（纵向可见 10–13 行、横向窗口内约 30–40 块/行），横向滚动 315–360 个；旧实现同窗口需渲染约 850–1,250 个（全行节目不截断），节点数下降约 58%–64%。
- **安装**：二次优化后再次重建 release `fluxhub.exe` 覆盖安装并 7 秒冒烟通过（三进程拉起、残留 0）。

## 十七、第十三轮优化（2026-12-29）：顶部全局搜索（跨模块/跨端）

- **顶栏搜索升级为全局搜索**：原「过滤左导航视图」改为跨模块全局搜索下拉，左导航恢复常驻完整分组（保留折叠/计数/当前组圆点）；手机顶栏新增放大镜按钮，打开全屏搜索层（手机/平板/桌面共用同一结果模型与 keyboard 处理）。
- **覆盖范围（10 类）**：视图 13 · 播放列表（频道） · 收藏 · 节目单（频道 + 节目） · 点播（片库源 + 已加载片库 + 点播搜索结果） · 观看记录 · 插件（已装 + `plugin_repo_list` 懒加载仓库，可重试） · 设置项 28（8 分组） · 直播源（发现源 + 已确认源） · 阅读进度（最近跨书章节）。空查询面板直接列出各类范围与条目数。
- **检索与展示**：多词 AND；标题精确/前缀 > 标题包含 > 副标题/关键词命中，同分保持索引顺序；按 `KIND_ORDER` 分组，单类最多 8 条并提示「共 N 条 / 显示前 M 条」；标题/副标题用 `createHighlighter` 每次查询只编译一次并分段高亮。
- **交互与无障碍**：输入框 `role=combobox` + `aria-expanded/controls/activedescendant`，结果 `role=listbox`/`option` + `aria-selected`；`↑↓` 循环移动、`Home/End` 首尾、`Enter` 执行、`Esc` 关闭清词并还焦点；鼠标悬停同步高亮、点击外部/失焦关闭；`Ctrl+K` 聚焦（设置页仍让给设置搜索）；切视图 `go()` 统一收口面板与关键词。
- **结果深跳**：
  - 视图 → 直接切换到对应视图；
  - 设置项 → 切到设置并按分组卡片手写 rAF 滚动定位（`grp-*`）；
  - 播放列表 / 收藏 → 切到播放列表并经 `globalJump` 写入检索词、清分组/只看收藏/选中限制；
  - 插件（已装/市场）→ 切插件市场并经 `globalJump` 重置分类/筛选并填搜索词；
  - 节目单频道/节目 → 切节目单并经 `globalJump` 选中节目、清频道筛选、横向纵向滚动定位；保留挂载期的全局定位不被 `jumpNow()` 覆盖；
  - 点播源 → 点播页；片库/搜索结果/观看记录 → 切点播并 `runVodSearch(title)`；阅读进度 → `requestReader` 直达章节与偏移；直播源 → 源管理。
- **索引缓存**：播放列表按 `data` 引用缓存（改搜索词/排序不重建上万条）；节目单频道+节目按 store 引用缓存并用快速本地 `HH:mm` 避免 19k 条一次性格式化开销；片库列表按引用缓存；插件仓库在 initBridge / 聚焦搜索时懒加载；纯规则在 `src/lib/stores/globalSearchModel.ts`（可在 node 侧单测），聚合在 `src/lib/stores/globalSearch.ts`。
- **验证与安装**：`npm run check` 通过（无 a11y warning）；`probe:stores` 新增 8 项全局搜索断言 → **59 项 ALL PASS**；`probe:win` 更新 R9/R10 并新增 R12 → **282 passed / 0 failed**。浏览器实测（1536 宽）：空态计数 视图13/播放列表0/收藏0/节目单40/点播0/观看记录0/插件11/设置28/直播源2/阅读0；搜「体育」命中节目单 17 条且左栏 4 组不变；搜「语音播报」Enter 打开设置并滚到语音播报组；搜「下载」命中「直链下载」进入市场且搜索词/卡片正确；搜「体育」Enter 深跳节目单选中节目并提示「已定位：体育现场」；未知词显示空结果提示。release 重建 `fluxhub.exe`（19,367,424 B）覆盖安装并 7 秒冒烟通过（三进程拉起、残留 0）。

## 十八、第十四轮优化（2026-12-29）：全局搜索增强

- **最近搜索**：执行任意结果时把当前关键词置顶写入 `localStorage['fluxhub.gsearch.recent']`（去空、忽略大小写去重、单条截断 60 字、最多 6 条）；空查询面板新增「最近搜索」chips，点击直接回填查询并重新搜索，「清空」一键清除；纯函数 `normalizeRecentQueries` / `pushRecentQuery` 放在 `globalSearchModel.ts` 并补单测。
- **分类展开全部**：分类命中数超过默认展示 8 条时显示「显示全部 N 条」，展开后该分类放宽到上限 100 条（超出提示「已显示 x / N 条，继续输入可缩小范围」），可随时「收起」；输入变化/重新打开自动收起并重置键盘游标；支持 `Home/End` 在展开后的结果内跳转。
- **输入框清空**：桌面顶栏与手机搜索层在有关键词时显示 `×` 清空按钮，清空后保持面板打开并聚焦输入框（比 Esc 更轻量）；`Tab` 失焦时收起面板。
- **检索性能**：`searchGlobal` 用 `WeakMap` 缓存条目小写标题，多词/重复按键不再对 2 万条索引重复 `toLowerCase`；`searchGlobal` 新增 `expandedKind` 参数只对展开分类放宽截断。
- **交互修复（浏览器实测发现）**：初版面板用 `onfocusout` 关闭，导致点击「显示全部 / 最近搜索 chips / 清空」时面板被提前收起；改为焦点离开仅在 `Tab` 时收起、鼠标外部点击由 window `pointerdown` 兜底，并给面板内按钮加 `mousedown preventDefault`，实测面板点击后保持展开。
- **验证与安装**：`npm run check` 通过；`probe:stores` 新增 4 项（展开上限、最近搜索归一化/置顶/非数组）→ **63 项 ALL PASS**；`probe:win` 保持 **282 passed / 0 failed**（R12 扩锁新标记）。浏览器实测：搜「体育」显示前 8 条 → 点击「显示全部 17 条」显示 17 条且出现「收起」，收起恢复 8 条、面板始终打开；最近搜索记录「体育」、点击 chip 回填并显示 17 条、清空后 chips 消失且面板保持打开；× 清空查询回到范围面板。release 重建 `fluxhub.exe`（19,367,936 B）覆盖安装并 7 秒冒烟通过（三进程拉起、残留 0）。

## 十九、第十五轮优化（2026-12-29）：全局搜索索引按需化

- **节目单索引延迟构建**：此前 `globalSearchIndex` 作为 store 在 App 初始化即被订阅，EPG 频道/节目加载时就会在主线程构造全部 2 万条搜索条目（即使从未打开搜索）；现把 EPG 索引拆为 `epgSearchEntries(chs, progs)` 纯缓存构建函数，App 的 `gsearchAllEntries` 仅在搜索面板打开或有关键词时才拼接，面板关闭且无关键词时不读取 EPG store。EPG 数据加载和日常播放不再承担索引构造成本，首次打开搜索时才按需建立。
- **时间文案分钟桶缓存**：`epgSearchEntries` 内用 `Map<分钟, HH:mm>` 缓存时间格式化，15 分钟粒度的一天节目从约 3.8 万次 `Date` 构造降到约 96 次；仍按 `epgChannels` / `epgProgrammes` 引用缓存整份 EPG 条目。
- **验证与安装**：`npm run check` 通过；`probe:win` 更新 R12 锁住按需拼接与分钟桶标记 → **282 passed / 0 failed**；`probe:stores` 保持 **63 项 ALL PASS**。浏览器实测：Ctrl+K 空态计数仍为 节目单 40 / 插件 11 / 设置 28；搜「体育」仍命中节目单 17 条并 Enter 深跳显示「已定位：体育现场」；搜「语音播报」点击「播报音色」进入设置且语音播报标题在视口内。release 重建 `fluxhub.exe` 覆盖安装并 7 秒冒烟通过（三进程拉起、残留 0）。

## 二十、第十六轮优化（2026-12-29）：修复收藏结果定位

- **问题**：全局搜索的收藏结果此前发的是普通播放列表跳转（按标题过滤），收藏标题与列表标题不同/重名/改名时定位不到；且没有精确选中与滚动目标行。
- **修复**：
  - `GlobalAction` 新增 `{ type: 'favorite'; url; title }`，收藏索引条目带原 URL；App 命中后发 `kind:'playlist'` 的 `globalJump`（附带 `url`）。
  - `playlistModel.ts` 新增纯函数 `planFavoriteJump(items, url, title)`：
    - URL 在当前播放列表 → 精确按 URL 找原条目，返回其后端 `index`（不受标题改动/重名影响），清空搜索词/分组/只看收藏；
    - URL 不在当前列表 → 回退按标题筛选并提示「当前播放列表未包含该收藏地址，已按标题筛选：…」；
    - 尚未导入列表 → 返回空计划。
  - `PlaylistImport.svelte` 消费收藏跳转：定位计划为 URL 时选中目标行、调用既有 `focusRow(index, pos)` 滚动并聚焦 `.row[data-row]`，横幅提示「已定位收藏：…」；回退模式重置滚动并显示提示。
- **验证与安装**：`npm run check` 通过；`probe:stores` 新增 4 项收藏定位断言 → **67 项 ALL PASS**；`probe:win` 扩展 R12 锁住 favorite action / URL 跳转 / `planFavoriteJump` / `focusRow` → **282 passed / 0 failed**。通过 CDP 在浏览器预览注入 60 条播放列表 + 1 条「改名后的收藏45」（URL 指向第 45 条 index=44）实测：搜索收藏并点击结果后，切到播放列表、查询框清空、`.row.on[data-row="44"]` 选中且在视口内、焦点落到该行、横幅显示「已定位收藏：改名后的收藏45」。release 重建 `fluxhub.exe`（19,368,448 B）覆盖安装并 7 秒冒烟通过（三进程拉起、残留 0）。

## 二十一、第十七轮优化（2026-12-29）：「我的播放列表」

- **策略**：永久保存「来源引用」而不是频道副本；默认保存，也可在导入卡取消勾选仅本次使用。只对已有的稳定本地来源（m3u 文件路径 / 媒体目录 / 下载入库文件路径）落库；拖入或临时选择的 File 没有固定路径，仅本次使用并明确提示。设置/备份里不含频道列表或本机来源路径。
- **模型与落盘**：新增 `src/lib/stores/playlistLibrary.ts`，结构 `{ id, name, kind, source, addedAt, lastOpenedAt, lastCount, lastError }`，落 `localStorage['fluxhub.playlist.library']`，上限 20 个来源；纯函数负责坏数据隔离、按 `kind+source` 去重、最近打开排序、同来源 upsert 保留自定义名称、重命名裁剪截断、失败标记、重新加载同步条数；移除只删记录不碰源文件。
- **界面与流程**：`PlaylistImport.svelte` 页头新增「我的播放列表 N」按钮与库面板（打开 / 重命名 / 移除、失效标记「源不可用」+ 最近失败原因、路径与条数展示）；导入卡新增「导入成功后保存到我的播放列表」复选框（默认勾选）；启动且无会话列表时自动重读库中最近一条；打开失败保留当前列表并在面板/空态给出错误，不删除条目；`reloadCurrent` 成功后同步条数、失败标记失效；说明面板补充持久化口径。
- **验证与安装**：`npm run check` 通过；`probe:stores` 新增 20 项库模型/store 断言 → **87 项 ALL PASS**；`probe:win` 新增 R13 锁住库存储、临时策略、重启恢复与失效标记 → **283 passed / 0 failed**，其余探针保持通过。浏览器预览实测：默认勾选保存导入 `D:\demo.m3u` 后列表加载 3 条、提示「已保存到我的播放列表」、页头出现「我的播放列表 1」；刷新后自动恢复「已打开「demo.m3u」：3 条」；库面板显示名称/类型/条数/路径，重命名与移除生效、移除提示「源文件未删除」且当前列表保留；取消勾选后导入提示「仅本次使用：未保存到我的播放列表」且库无记录。release 重建 `fluxhub.exe` 覆盖安装并 7 秒冒烟通过（三进程拉起、残留 0）。

## 二十二、第十八轮优化（2026-12-29）：播放列表库续 · 订阅地址与容量反馈

- **订阅地址入库**：`PlaylistLibKind` 新增 `url`，类型标签「订阅地址」；`librarySourceName` 对 HTTP(S) 地址取路径末段（去 query/hash、URL 解码，空路径回退主机名）。`PlaylistImport` 路径输入同时接受本地路径与 `http(s)` 订阅地址，自动分派 `m3u_url_import`；保存到「我的播放列表」只存 URL 引用，打开/重新加载时由宿主重新下载解析。
- **敏感参数默认临时**：新增 `isSensitivePlaylistUrl`（查询参数 token/access_token/key/api_key/auth/password/passwd/pwd/sign/signature/sig/secret/user/expires 等，以及 userinfo 地址）。检测到敏感地址时自动取消「保存到我的播放列表」勾选、不写入最近导入，并提示仅本次使用；用户确认本机安全时可手动勾选保存。离开敏感地址后恢复默认保存。
- **上限淘汰反馈与当前项**：`savePlaylistToLibrary` 返回 `{ created, evicted }`，库满 20 新增条目时页面提示被挤掉的最久未打开条目；库面板对当前工作台来源显示「当前」标记，当前项按钮变为「刷新」并复用 `reloadCurrent` 保留分组/搜索/排序/收藏/选中，其余项仍为打开。
- **宿主网络通路**：`net_transport` 新增 `download_bytes_with(..., allow_private)`（EPG/爬取仍走原 `download_bytes` 保持 SSRF 底线）；Windows 壳新增 `windows-shell/src/m3u_url.rs` 与 `host_command` 的 `m3u_url_import`，用 WinHTTP 下载（≤16 MiB、http/https、允许用户填写的局域网 IPTV 源）后交给内核同一份 `shell::playlist::from_bytes` 解析；浏览器预览补同形 mock（含 `/fail` 模拟失败）。
- **验证与安装**：`npm run check` 通过；`probe:stores` 新增 7 项订阅地址/敏感参数/淘汰反馈断言 → **94 项 ALL PASS**；`probe:win` 新增 R14 锁住 URL 库类型、敏感默认临时、当前项刷新、淘汰提示与壳侧命令 → **284 passed / 0 failed**；`windows-shell` 新增 3 项 `m3u_url` 单测（缺参/非法 scheme 拒绝、本地 HTTP 起服务下载解析、非 200 报错）→ **413 passed / 0 failed / 15 ignored**。浏览器预览实测：导入 `https://demo.local/live.m3u` 后提示「已保存到我的播放列表：live.m3u（打开时重新读取订阅地址）」、页头「我的播放列表 1」；刷新后自动恢复「已打开「live.m3u」：3 条」；面板显示「当前」与「订阅地址 / 3 条」；输入 `https://demo.local/live.m3u?token=abc` 时保存复选框自动取消勾选、提示 token/密钥参数，导入后提示「仅本次使用：地址含 token/密钥参数，默认不保存到我的播放列表」且库条目未增加。release 重建 `fluxhub.exe` 覆盖安装并 7 秒冒烟通过（三进程拉起、残留 0）。

## 二十三、第十九轮优化（2026-12-29）：播放列表库备份恢复与设置备份元数据

- **库级备份/恢复**：`playlistLibrary.ts` 新增 `buildLibraryBackup`（`fluxhub-playlists.json`，`kind: 'playlist-library'`，只含来源引用元数据）、`mergeLibraryEntries`（合并式导入：按 `kind+source` 去重、不覆盖已有条目、不挤掉现有条目，接近上限时只补空位并统计 `overflow`、id 冲突自动分配、坏项与非法 URL 拒绝）、`libraryImportNote` 与落盘入口 `importPlaylistLibrary`；单条校验抽成 `sanitizeLibraryEntry` 与持久化归一化共用（来源长度上限 4096）。
- **库面板导出/导入**：`PlaylistImport.svelte` 面板头新增「导出」「导入」按钮与隐藏文件选择；导出 `fluxhub-playlists.json` 并提示来源数量；导入限制 256KB，JSON 解析失败/结构非法给出明确错误且不改现有库，成功后提示新增/重复/无效/超限计数并保留现有列表与工作台。
- **设置备份附带来源元数据**：`settingsBackup.ts` 的导出载荷新增 `playlistLibrary`（来源引用元数据，不含频道副本），`buildSettingsBackup` 增加可选第 5 参数保持旧调用兼容；解析兼容旧文件缺省字段与坏字段标记 `playlistLibraryInvalid`。`SettingsView.svelte` 导出设置带上当前库并更新提示文案，导入确认框显示附带来源数量，确认后合并导入库（现有库不清空，坏字段只跳过并提示）。
- **验证与安装**：`npm run check` 通过；`probe:stores` 新增 10 项备份/合并/设置元数据断言 → **104 项 ALL PASS**；`probe:win` 新增 R15 锁住库备份/合并导入、面板按钮、设置备份元数据与旧文件兼容 → **285 passed / 0 failed**（其余探针保持通过）。浏览器预览实测：面板出现「导出」「导入」；通过文件输入导入含 `D:\backup-test.m3u` 的备份 JSON 后，提示「已导入 1 个播放列表来源，共 2 个（现有库未清空）」且面板新增「备份源 / M3U 文件 / D:\backup-test.m3u」。release 重建 `fluxhub.exe` 覆盖安装并 7 秒冒烟通过（三进程拉起、残留 0）。

## 二十四、第二十轮优化（2026-12-29）：播放列表库备份补齐与验收

- **导出前敏感确认**：库备份是明文 JSON，此前点了「导出」就直接落盘，含 token/密钥的订阅地址会被静默写进文件。现在 `exportLibrary` 先统计敏感地址：>0 时只展开确认条（写明「将写入 N 个来源，其中 M 个带 token/密钥参数」），再点「确认导出」才写文件；5 秒无操作自动收回，Esc 也可取消。纯函数 `sensitiveLibraryCount` / `libraryExportNote` 收口计数与成功文案。
- **覆盖恢复二次确认 + 影响预览**：导入预览条此前只报「覆盖恢复得到 N 个」，不提示现有库会被替换多少。`libraryReplaceImpact` 按 `kind+source` 比对，预览条补「将移除现有 N 个来源」；「覆盖恢复」第一次点击只进入确认态（按钮变「确认覆盖（移除 N）」并高亮危险色），第二次点击才真正替换，同样 5 秒自动收回。恢复成功文案改由 `libraryRestoreNote` 统一生成。
- **读取与焦点**：读取备份文件期间 `libBusy` 禁用导出/导入并显示「读取中…」，避免重复选文件；合并导入、覆盖恢复、取消三条路径结束后焦点回到「导入」按钮，收起面板时焦点回到「我的播放列表」切换按钮（库为空导致按钮卸载时回落到页头「说明」）；`notice` 横幅补 `role="status"`，导出/导入按钮补明确 `aria-label`。
- **顺带修正**：`mergeLibraryEntries` 的探针按「接受裸数组」约定编写，实现却已改成严格外壳校验，导致 `probe:stores` 在第十九轮基线后实际不可全过。现把合并入口抽成 `entriesForMerge`（裸数组与带壳都接受），`importPlaylistLibrary` / `restorePlaylistLibrary` 仍只认带壳备份，并补断言锁定这一区分。
- **验证**：
  - `npm run check` 通过；`probe:stores` 新增 9 项（敏感计数、导出文案两口径、覆盖影响 kept/dropped/名称、恢复文案三口径、裸数组与带壳区分）→ **113 项 ALL PASS**；`probe:win` 新增 R16 并修正 R15 旧断言 → **286 passed / 0 failed**；`probe:playlist` / `probe:sync` / `probe:pet` 27/27 保持通过。
  - 无头 Edge（1440×950，注入 3 个来源含 1 个 token 地址）实测 16 项全过：导出先出确认条（明文提示正确）→ 确认后提示含明文提醒；导入预览显示「合并新增 1 / 覆盖 2 个 / 将移除现有 2 个来源」；覆盖恢复第一次点击只进入「确认覆盖（移除 2）」且库未被改动，第二次点击才替换为「新目录 / 本地源」；确认后焦点回到导入按钮，localStorage 同步为 2 条。
  - 版本号同步升到 **0.6.97**（`VERSION` 单源 → package.json / package-lock / 三处 Cargo.toml / 三处 Cargo.lock / 两处 tauri.conf.json），`version:check` 通过；主程序与桌宠都按 0.6.97 重建（`fluxhub.exe` 19,371,008 B / `fluxhub-pet.exe` 10,308,096 B）并覆盖安装到 `%LOCALAPPDATA%\Programs\FluxHub`，两者安装版 FileVersion 均为 0.6.97 且与构建产物 SHA256 一致；7 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 均拉起（PID 5040 / 30124 / 40428），停止宿主后残留 0。

## 二十五、第二十一轮优化（2026-12-29）：播放语义统一与共享工具收敛

- **直播/点播判定统一（P1 行为修正）**
  - 现象：旧 `isLiveUrl` 把所有 http(s) 地址都判为直播（且不认 `rtmps`），而界面徽标/进度行用的是按扩展名的 `isLiveSource`。结果**点播（http mp4 或点播源 m3u8）播完被当成「直播线路已中断」**，触发换线重播、`watchOnEof` 不执行（观看记录不落 finished、续播位不清零）；同一地址在界面按点播、在恢复逻辑按直播。
  - 动作：删除 `isLiveUrl`，新增唯一判定入口 `playbackKind(url, vodDeclared)`（起播方声明 `playerContext.watch === 'vod'` 时一律点播，否则按协议/扩展名），并清掉 `isLiveSource` 末尾重复的 `return true` 分支；`PlayerView.svelte` 用 `isLivePlayback()` 统一 `player:eof` / `player:error` / `player:buffer`（欠载）/`liveFault`/`scheduleStableMark`/调台横幅与 `liveNow`（进度行）口径。删除声明后从未被引用的 `isLive` 派生（死代码）。
  - 效果：点播 m3u8/mp4 播完正常进「已播完」终态并写观看记录；直播（含 `rtmps`）才参与换线、卡死与欠载恢复。
- **剪贴板回退共享（P2）**
  - 新增 `src/lib/clipboard.ts::copyText`：优先 `navigator.clipboard`，被拒/不可用时回退临时 `textarea` + `execCommand('copy')`，`finally` 移除节点，返回布尔不抛错。`PlaylistImport` 删除本地 `writeClipboard`，App 诊断日志「复制」同样改用它（此前 WebView2 剪贴板被拒时日志复制直接失败、无回退）。
- **体积文案统一（P2）**
  - `SettingsView` 的「已存配置 N KiB」改用 `format.ts::fmtBytes`（B/KB/MB/GB，与下载面板、诊断一致），删除本地 `sizeText`。
- **壳侧播报场景对齐（P2）**
  - `windows-shell/src/announce_producer.rs::is_live_source` 原按「是否网络协议」判断，http(s) 的 mp4 点播也会被归到 `live` 播报场景（「直播播放失败」）。现与前端同一份协议/扩展名规则：`rtsp/rtmp/rtmps/udp/rtp` 与 http(s) 的 `.m3u8/.flv/.ts`/无扩展名直链为直播，常见点播扩展为点播；`player.rs` 的 `SourceKind` 与失败播报随之修正。
- **验证**：
  - `npm run check` 通过（tsc + vite build）；`probe:stores` 新增 2 项 `playbackKind` 断言 → **115 项 ALL PASS**；`probe:playlist`（含 `probe/cases/liveRecovery.mjs` 改写为新语义）ALL PASS；`probe:win` 新增 3 项契约（语义唯一入口 / 剪贴板共享 / `fmtBytes` 统一）→ **289 passed / 0 failed**；`probe:pet` 27/27、`probe:sync` ALL PASS；README 基线同步为 289 / 115。
  - `windows-shell` 全量 **413 passed / 0 failed / 15 ignored**（`announce_producer` 新增 rtmps、带 token 的 m3u8、http mp4/mkv 用例）。
  - 版本号升到 **0.6.98**（`VERSION` 单源同步 10 处清单，`version:check` 通过）；`fluxhub.exe` 与 `fluxhub-pet.exe` 按 0.6.98 重建并覆盖安装到 `%LOCALAPPDATA%\Programs\FluxHub`，FileVersion 与 SHA256 均与构建产物一致；7 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起（12872 / 2912 / 9012），停止宿主后残留 0。

## 二十六、第二十二轮优化（2026-12-29）：前端组件类型检查接入（svelte-check）

- **缺口**：`npm run check` 此前只跑 `sync-version --check && tsc --noEmit && vite build`，而 `tsc` **不解析 `.svelte`**，仓库也没有 `svelte-check`——所有组件 `<script lang="ts">` 的类型错误与模板 a11y 从未被检查。本轮把这条门禁补上并用它做了一次全量体检。
- **接入**：`svelte-check@^4.8.2` 写入 `devDependencies` 与 `package-lock.json`，`check` 脚本改为 `... && tsc --noEmit && svelte-check --threshold error && vite build`（error 阻断、warning 不阻断）。
- **首扫结果与其定性**：58 errors / 313 warnings / 24 files。用最小探针（含故意 `string→number`、`maybe.a` 未收窄）证明工具确实检查新文件、报错真实；据此把 26 条判定为**变量名 `state` 与 `$state` rune 撞名**：
  - 症结：`let state = $state<T>(...)` 会让 TS 服务把 `state` 判成「在自己初始化式里被引用」并连带把同文件后续所有 `$state<...>` 视为未类型化（`Untyped function calls may not accept type arguments`），`state` 退化为 `any` 后又级联出 `(t)=>`/`(it)=>`/`(a)=>` 隐式 `any`、PetApp `Record<...>` 以 `any` 索引报错。
  - 处置：**纯改名**——`PlayerView.svelte` 的 `state`→`snap`、`PetApp.svelte` 的 `state`→`mood`（脚本精确排除 `$state` / `player:state` 主题串 / `d.state` 载荷字段 / `state-*` CSS 与 `class="pet state-{...}"` 前缀 / `{ state: true }` 对象键）。去掉撞名后级联错误一次性清零。
- **真实错误修复（改名后剩余 16 条）**：
  - `App.svelte`：`GlobalAction` / `GlobalEntry` 实际定义在 `globalSearchModel.ts`，改为从该模块 `import type`（此前误从未导出的 `globalSearch.ts` 取）。
  - `SettingsView.svelte`：`AiSnapshot` 补 `cloudAiEnabled?: boolean`（对应 `ai_guard::ai_status` 顶层字段，旧宿主可缺失）；5 处 `<span class="label" for=...>` 语义错误改为 `<label class="label" for=...>`（`for` 只对 `<label>` 有意义，顺带获得点标签聚焦控件的可访问性，样式仍走 `.label` 类）。
  - `VodHub.svelte`：候选源加入源列表时补 `script: ''`（`VodSourceEntry.script` 为必填，tvbox 脚本默认空）。
  - `PlaylistImport.svelte`：`importDownloadedFile` 里闭包内 `data.items` 的 `null` 收窄失效 → 先 `const baseItems = data.items`；`playError` 按钮回调闭包内改为 `if (playError) ...` 空检查。
  - `PlayerView.svelte`：`slotActive`（引用 `playerBanner`）先于 `playerBanner` 声明（TDZ）→ 移到其后（`$derived` 惰性求值，运行期本无碍，改动消除静态告警并明确声明序）。
  - `PetApp.svelte`：snippet 形参补类型 `{#snippet handSide(cls: string)}`；气泡 `onclick` 回调内 `bubble` 改 `if (bubble && ...)`。
  - 同步源码文本断言：`probe-windows-contract.mjs` 5 处、`probe-pet.mjs` 2 处把锁定的 `state` 文案同步为 `snap`/`mood`（行为未变，纯改名）。
- **验证**：
  - `npm run check` 全绿：`version check ... 0.6.98` → `tsc --noEmit` → `svelte-check found 0 errors and 8 warnings in 5 files` → `vite build` 通过。
  - `probe:win` **289 passed / 0 failed**、`probe:stores` **115 项 ALL PASS**、`probe:playlist` ALL PASS、`probe:sync` ALL PASS、`probe:pet` **27 passed / 0 failed**；README 基线同步加入 `svelte-check`。
  - 本轮仅前端类型/组件与工具链改动，**无 Rust 变更**；未改变功能语义，版本维持 **0.6.98**（不触发升版）。

## 二十七、播放列表库面板操作闭环（2026-12-30，R31）

- **问题（都是可达路径，不是理论风险）**
  - 点「重命名」后按钮立刻被输入框替换，焦点没有任何落点 → 掉到 `body`；键盘用户必须从头 Tab 回来才能改名。
  - 点「移除」把整行（含当前焦点按钮）从 DOM 删掉，焦点同样掉到 `body`；而移除只删记录，误点后没有反悔入口。
  - 面板 20 条来源时打开不会定位「当前」条目，要自己滚；面板内按 Esc 不能收起（只有「收起」按钮）。
- **动作**
  - `playlistLibrary.ts`：新增纯函数 `restoreLibraryEntry(list, entry)`——按原 id / 时间戳放回（排序仍按最近打开，位置与移除前一致）；库满 20、同 id、同 `kind+source`、坏条目一律返回 `null` 且不改库。落盘入口 `undoRemoveFromLibrary(entry): boolean`。
  - `PlaylistImport.svelte`：
    - `startRename` 在 `tick()` 后聚焦并全选 `.lib-name-input`（不点输入框直接键入即可）；`cancelRename` / `commitRename` 结束把焦点交回该行「重命名」按钮。
    - `removeLibrary` 先取相邻条目（下一条优先、末条取上一条），移除后焦点交相邻行主按钮，最后一条回落到「导入」按钮。
    - 新增撤销条 `.lib-undo`（`role="status"`）：「已移除「X」（源文件未删除）」+「撤销」，`LIB_UNDO_MS = 6000` 自动收回；成功后提示「已恢复「X」…」并回焦恢复的行，失败（库满/来源重复）在面板错误条说明。
    - `onLibraryKey` 接管面板内 Esc：先收「导入预览 / 导出确认」，再退出重命名，最后才收起面板（`stopPropagation`，不误伤其他抽屉）；行补 `data-lib-id`（按 dataset 比对，不把备份里的 id 拼进选择器），重命名/移除按钮补带条目名的 `aria-label`；组件卸载清理撤销定时器。
    - 打开面板时 `scrollIntoView({ block: 'nearest' })` 定位「当前」条目。
- **验证**
  - `npm run check`：`version check 0.6.110` → `tsc --noEmit` → `svelte-check found 0 errors and 313 warnings` → `vite build` 通过。
  - `probe:stores` 新增 5 项（恢复原槽位、拒绝重复 id/来源/坏条目、满库拒绝、落盘同步、重复撤销 false 且不改库）→ **129 项 ALL PASS**。
  - `probe:win` 新增 R31 并同步 README 基线锁（303→304、124→129）→ **304 passed / 0 failed**；`probe:playlist` / `probe:sync` ALL PASS、`probe:pet` 27/27。
  - `windows-shell` 全量 **413 passed / 0 failed / 15 ignored**（无 Rust 改动，回归确认 `include_str!` 文本断言未被前端改名影响）。
  - 浏览器预览（vite dev，真实组件）实测：导入 `D:\demo.m3u` → 面板「移除」出现「已移除「demo.m3u」（源文件未删除）」+「撤销」→ 点撤销后提示「已恢复「demo.m3u」到我的播放列表（源文件未改动）」、计数 2→3、条目回到第一行；点「重命名」后不点输入框直接键入「测试改名」回车即保存；面板内 Esc 收起。
  - 版本升到 **0.6.110**（`VERSION` 单源同步 10 处清单，`version:check` 通过）；按 0.6.110 重建前端（`npm run check` + `npm run build:pet`，避免 bundle 里 `__APP_VERSION__` 落后一版）后重打两个外壳：`fluxhub.exe`（19,365,888 B）与 `fluxhub-pet.exe`（10,308,096 B）覆盖安装到 `%LOCALAPPDATA%\Programs\FluxHub`，安装版 SHA256 与构建产物一致；7 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起（2600 / 42648 / 49776），停止宿主后残留 0。

## 二十八、全局搜索覆盖「我的播放列表」来源库（2026-12-30，R32）

- **缺口**：全局搜索覆盖视图 / 播放列表 / 收藏 / 节目单 / 点播 / 观看记录 / 插件 / 设置 / 直播源 / 阅读共 10 类，唯独漏了来源库——存了 20 个来源后想打开的旧来源，只能先进播放列表再展开面板逐个找；而收藏与播放列表频道都能直接搜到。
- **动作**
  - `globalSearchModel.ts`：`GlobalKind` 新增 `library`（`KIND_META` 标签「我的播放列表」，顺序插在「收藏」之后，其余分类顺延）；`GlobalAction` 新增 `{ type: 'library'; id; name }`；新增纯函数 `libraryEntries(seeds)`：key `lib:<id>`、副标题「我的播放列表 · 类型 · N 条 / 源不可用 · 来源」、检索串含名称 / 路径 / 订阅地址 / 类型与「来源库 · 播放列表」关键词，可在 node 侧单测。
  - `globalSearch.ts`：索引并入 `playlistLibrary`（来源引用变化即重建，最多 20 条，成本可忽略），由 `libraryKindLabel` 映射类型；`GlobalJump` 与 `requestGlobalJump` 新增 `library` 分支。
  - `App.svelte`：`executeGlobalAction` 新增 `case 'library'` → `requestGlobalJump({ kind:'library', id, name })` 后切播放列表；搜索面板说明与 Ctrl+K 提示补「我的播放列表」。
  - `PlaylistImport.svelte`：消费 `library` 跳转——展开来源库并把该来源重新读取打开（面板在成功后按既有行为收起）；若当前工作台已来自它，则只展开面板、定位该行并提示「已定位当前来源「X」」，不重复读取（判断不看 `canReload`，浏览器预览态同样成立）。
- **验证**
  - `npm run check`：`version check 0.6.111` → `tsc --noEmit` → `svelte-check found 0 errors and 313 warnings` → `vite build` 通过。
  - `probe:stores` 新增 3 项（来源库条目字段 / 动作 / 检索串、`KIND_ORDER` 11 类且 `library` 紧跟收藏、命中后独立成组）→ **132 项 ALL PASS**。
  - `probe:win` 新增 R32 并同步 README 基线锁（304→305、129→132）→ **305 passed / 0 failed**；`probe:playlist` / `probe:sync` ALL PASS、`probe:pet` 27/27。
  - 浏览器预览（vite dev，真实组件）实测：Ctrl+K 输入 `live` → 「我的播放列表」分组命中「live.m3u（我的播放列表 · 订阅地址 · 3 条）」→ 点击后切到播放列表并提示「已打开「live.m3u」：3 条」、加载 3 个频道、面板收起；再次点击同一结果时面板展开、live.m3u 行标「当前」并提示「已定位当前来源「live.m3u」」，频道未重新加载。
  - 版本升到 **0.6.111**（`VERSION` 单源同步 10 处清单）；按 0.6.111 重建前端后重打两个外壳：`fluxhub.exe`（19,371,008 B）与 `fluxhub-pet.exe`（10,308,096 B）覆盖安装，安装版与构建产物 SHA256 一致；7 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起（47824 / 47804 / 5188），停止宿主后残留 0。

## 二十九、EpgGrid 极端 fling 的每帧工作量收敛（2026-12-30，R33）

- **背景**：第十二轮二维虚拟化后，常规纵向已达标，但「200 频道 / 2.5 秒扫完」这种极端 fling 仍偶发 48–215ms 长任务，当时列为后续优化项。本轮先把「卡不卡」变成可复现数字，再按实测逐项收敛。
- **可复现基准（新增）**：`scripts/bench-epg-fling.mjs`（`npm run bench:epg`）——起 vite dev（127.0.0.1:5319）+ 无头 Edge（`--remote-debugging-port`），经 CDP 注入 200 频道 × 96 档（15 分钟/档，19,200 条）后直接驱动 `.grid-scroll` 的 scrollTop / scrollLeft，采集 rAF 帧间隔、`longtask`、DOM 增删量、常驻节目块，并按轮取中位数；`--trace` 输出 devtools.timeline 的累计/单次最长事件（Layerize / Paint / Layout / GC），`--profile` 输出 CPU 自耗时，`--check` 跑点击详情 / ←→ 切节目 / Esc / 频道筛选 / 回到现在 / 现在线的交互冒烟，`--shot` 存截图。
- **定位**：同机 5 轮基线（极端纵向，2.5s / 200 行）——主线程任务合计 2217–2448ms（≈90–98% 占用），常驻节目块 **560**、每轮 DOM 增删 **7770 / 7602**；trace 里 `Layerize` 累计 **883–946ms**（单次最长 **40.2ms**）、`Paint` 410–478ms、`Layout` 331–348ms、`UpdateLayoutTree` 267–306ms，`MajorGC` 27–33ms × 2。即：每帧 ~30 个节目块增删把整张网格的合成层反复重建，长任务来自「图层重建大尖峰 + 节点分配触发的 MajorGC」。
- **动作**
  - **横向渲染缓冲减半**：`X_BUFFER = HOUR_W / 2`（±1h → ±0.5h），横向分桶 60px → **30px**；最坏情况仍有 1 个节目块（30px）的提前量，常驻节目块 560 → **504**，每轮增删 7770/7602 → **7030/6916**。
  - **grid-inner 提为独立合成层**：`.grid-inner { will-change: transform }`。滚动改由合成器承担，主线程不再每帧重建图层树：`Layerize` 累计 883–946ms → **492ms**，单次最长 **40.2ms → 2.5ms**（大尖峰消失）。
  - **「现在」竖线只画虚拟窗口**：原来是一条 `shownChannels.length * ROW_H`（1.2 万像素）高的绝对定位线，滚动时整段参与绘制；改为 `top = AXIS_H + first * ROW_H`、`height = (last - first) * ROW_H`，圆点拆成独立元素固定在时间轴下方（内容坐标，滚出视口即不可见，与旧行为一致）。视觉与交互不变。
  - **失败过的两次尝试（已回滚，记录备查）**：给 `.programme` 加 `contain: layout paint` —— 每块多一层绘制包含，主线程任务 2360 → 2532–2647ms、帧率反降；节目块文字改用 `::before/::after` + `data-*` 属性（每块 1 个元素）—— 生成内容让样式重算变贵（样式 272 → 340–462ms），长任务 4 次/轮。两者都不如原写法，说明这里的瓶颈是「合成层 + 节点增删」而非元素个数。
- **复测（同机同脚本 5 轮中位数）**
  - 极端纵向 fling：帧数 231–285 → **313–374**（同等 2.5s 内单帧更便宜）；p50 10.1–12.1ms → **6.1–9.9ms**；p95 14.1–15.9ms → **14.4–17.1ms**；主线程任务合计 2360 → 2266ms；长任务 0–3 次（56–86ms）→ **0–1 次（64ms）**；`MajorGC` 27–33ms → 15.7–19.5ms。
  - 常规纵向（5s / 200 行）：帧数 715–866 → **1626–1949**，p50 4.3–6.3ms → **1.6–1.8ms**，长任务 0–1 次。
  - 极端横向（24h / 2.5s）：主线程任务合计 871–994ms → **734–854ms**（−12%），无长任务。
  - 空闲基线保持 17.4–17.6ms（60Hz 无头窗口的正常值）；本轮 p50 受无头环境帧调度影响，跨版本只能连同「帧数 / 长任务 / trace 分解」一起读。
  - 交互冒烟 `npm run bench:epg -- --check` **7/7 通过**：首屏渲染、点击详情、→ 切下一个节目、Esc 收起、频道筛选、回到现在、现在线高度受控。
- **验证**：`npm run check` 通过（svelte-check 0 errors）；`probe:win` 新增 R33 并同步 README 基线锁（305→306）→ **306 passed / 0 failed**；`probe:stores` 132 项、`probe:playlist`、`probe:sync`、`probe:pet` 27/27 全通过；浏览器预览截图核对频道列、两行节目文字、当前节目高亮、时间轴与「现在」线渲染正常（`bench:epg -- --check` 亦覆盖首屏与交互）。
- **版本与安装**：升到 **0.6.112**（`VERSION` 单源同步 10 处清单），`npm run check` 与 `build:pet` 通过后重打两个外壳：`fluxhub.exe`（19,365,888 B）与 `fluxhub-pet.exe` 覆盖安装，安装版与构建产物 SHA256 一致（`339AB5EC…C394` / `E167C463…DEE0`）；7 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起，停宿主后残留 0。



## 三十、全局搜索按键路径收敛（2026-12-30，R34）

- **背景**：R32 把「我的播放列表」来源库并入顶栏全局搜索后，索引条目从约 1 万涨到 **2.9 万**（1 万播放列表 + 1.9 万节目单）。按键路径上有三笔可省的开销：每次按键都重建索引数组、全量统计一遍分类条数、`searchGlobal` 对**每个**条目先取一次小写标题（WeakMap）。本轮把这三笔收敛掉，搜索语义与排序规则不变。
- **可复现基准（新增）**：`scripts/bench-gsearch.mjs`（`npm run bench:gsearch`）——10000 播放列表 + 19000 节目单 = 29000 条，9 次连续输入（`c` → `cctv 6 综合`，覆盖 1/2/3 词），把「重建数组 / 分类统计 / 检索」分开计时，并内置一份**冻结的旧实现**（WeakMap 取标题 + 每键重建）在同一进程里做对照；`--pl / --epg / --runs` 可调。
- **定位（同机 7 轮中位数）**：旧路径 **7.33ms/按键**；其中 `searchGlobal` 7.30ms、重建数组 0.55ms、分类统计 0.62ms。检索的大头是「每个条目都要先取一次小写标题」——2.9 万条 × `WeakMap.get`，而真正需要计分的只是命中条目。
- **动作**
  - `GlobalEntry` 增加 `titleLower` 字段：索引在构建时就落小写标题（`globalSearch.ts` 12 处 + App 视图条目 + `libraryEntries`）；`searchGlobal` 直接读字段，外部构造的条目仍回退现算（探针/基准语义不变）。
  - `searchGlobal` 改两段扫描：先用 `search` 串判命中（未命中即跳过），命中后才读标题算分，省掉对全表的标题取值。
  - App 侧索引复用：新增 `gsearchIndexView(base, epg, withEpg)`，把「拼接索引数组 + 分类条数统计」按三个引用键缓存。输入词变化只重跑检索；展开/收起、EPG 加载、存储变化才重建。面板关闭且无关键词时仍不读 EPG store（保留 R32 的按需构建）。
- **复测（同机同脚本 7 轮中位数）**
  - 整条按键路径 **7.33ms → 3.88ms（−47%）**；其中 `searchGlobal` 7.30 → **3.53ms**；重建数组 0.55ms、分类统计 0.62ms 在按键路径上**归零**（命中缓存）。
  - 单查询复核：`cctv` 7.29 → **3.54ms**、`cctv 6` 7.94 → **4.39ms**、`综合` 3.62 → **2.33ms**；无节目单的 1 万条场景同样减少约 40%，说明收益来自「每键不再取 2.9 万次标题」而不是某个查询的巧合。
  - 收尾复跑（同机、有后台负载）：旧 8.06ms → 新 3.90ms（−52%），与上面一轮的 −47% 在同一区间；两轮都显示「重建数组 + 分类统计」在按键路径上消失。
- **验证**：`npm run check` 通过（svelte-check 0 errors / 313 warnings）；`probe:stores` 新增 2 项（`titleLower` 预存与缺失回退结果一致、标题命中优先于仅副标题命中）→ **134 项 ALL PASS**；`probe:win` 新增 R34 并同步 README 基线锁（306→307）→ **307 passed / 0 failed**；`probe:playlist`、`probe:sync`、`probe:pet` 27/27 全通过；浏览器（vite dev）实点顶栏搜索框输入「设置」，面板正常展开「视图 / 设置」两组结果与「共 2 条结果 2 个分类」统计，无错误覆盖层。
- **版本与安装**：升到 **0.6.113**（`VERSION` 单源同步 10 处清单），`npm run check` 与 `build:pet` 通过后重打两个外壳：`fluxhub.exe`（19,371,520 B，`1897D695…B4442ED9`）与 `fluxhub-pet.exe`（10,308,096 B，`010D46B7…6339E6AD`）覆盖安装，安装版与构建产物 SHA256 一致；7 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起，停宿主后残留 0。

## 三十一、Windows 壳补上单向遥测通道（2026-12-30，R35）

- **背景**：前端有四类单向遥测——`ui_first_frame`（首帧已上屏）、`boot.report`（module eval → mount → 双 rAF 首帧的分段耗时）、`perf.report`（`FLUXHUB_PERF=1` 时的采样报告）、`theme.report`（当前主题）。它们只有一条出口：`window.webkit.messageHandlers.fluxhub`；那个 handler 由 **Linux 壳**的 C shim 安装，并在命令分发之前就截住这四个名字（`src-tauri/src/shell/webview.rs::on_message`）。Tauri 壳（Windows）没有 `window.webkit`，`handler?.postMessage` 的可选链把每一次上报都静默吞掉——**没有报错，也没有日志**。
- **实测证据（安装版 boot.log）**：本轮改动前的 212 次启动记录里，`[boot] js` 与 `ui first frame painted` **各 0 条**，只有宿主的 `[window] setup begin/ready`、`[storage]`、`[pet]` 行；`perf.report` 只落在浏览器 console，主题切换在宿主侧完全无痕。也就是说 Windows 上「启动慢」只能靠感觉：bundle 求值、mount、首帧绘制三段耗时全都拿不到。
- **动作**
  - `src/lib/telemetry.ts` 新增 `postTelemetry(name, args)`：有 webkit handler 就发同一条 JSON 字符串（Linux 行为逐字不变），否则回落 `invoke('ui_telemetry', { name, args })` 并 `.catch(() => {})`——**单向**，调用方不等结果、失败也不冒泡成未处理的 Promise 拒绝。
  - `src/main.ts` 的 `ui_first_frame` / `boot.report`、`src/lib/perf.ts` 的 `perf.report` 全部改走它；`main.ts` 里自建的那段 `window.webkit` 类型断言随之删除（**只剩一条出口**，以后加遥测不会漏掉某个平台）。
  - `windows-shell/src/main.rs` 新增 `ui_telemetry` 命令：四个名字分别落 `[boot] ui first frame painted`、`[boot] js {args}`、`[perf] {args}`、`[theme] {theme}`，与宿主已有的 `[window]` / `[storage]` 行同一条 boot.log 时间线；未知名字静默忽略，永不失败、不回业务数据（前端发完即忘）。权限清单 `permissions/fluxhub.toml` 与 `generate_handler!` 同步加名。
  - 共享层 `shell::crash_hook` 是 `#[cfg(unix)]`，Windows 壳不装崩溃钩子，所以 `theme.report` 这条**只落日志**——不假装已经接上崩溃报告（首版曾调 `crash_hook::note_theme`，在 Windows 目标上编译失败 `E0433: could not find crash_hook in shell`，据此收敛为纯日志）。
- **验证**：`npm run check` 通过（svelte-check 0 errors）；`probe:win` 新增 R35 并同步 README 基线锁（307→308）→ **308 passed / 0 failed**（断言：命令注册 + 权限放行 + `generate_handler!` + 四个名字分支 + 前端单出口 `postTelemetry` + `main.ts`/`perf.ts` 不再摸 `messageHandlers`）；`probe:stores` 134 项、`probe:playlist`、`probe:sync`、`probe:pet` 27/27 全通过。
- **真机复测（同一台机器，覆盖安装后首次启动）**：boot.log 立刻出现
  `[boot] ui first frame painted` 与 `[boot] js {"dom_nodes":330,"module_ms":122.5,"mount_ms":159.1,"paint_ms":335.3,"mount_cost_ms":36.6,"paint_cost_ms":176.2}`，
  以及两条 `[theme] A`（启动首报 + MutationObserver 观察到位）。至此 Windows 侧的启动分段与 Linux 壳同构：`[window] setup begin` → `setup ready` → `[boot] js` 三段可直接相减。同一次记录里 `[boot] js` 全库仍只有这 1 条（历史 211 次启动都没有），可直接作为「改动前缺失」的对照。
- **版本与安装**：升到 **0.6.114**（`VERSION` 单源同步 10 处清单），`npm run check` 与 `build:pet` 通过后重打两个外壳：`fluxhub.exe`（19,384,320 B，`8A6E7074…93E836AC`）与 `fluxhub-pet.exe`（10,308,096 B，`2AC1E803…3BAB6AA6`）覆盖安装，安装版与构建产物 SHA256 一致；7 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起，停宿主后残留 0。

## 三十二、遥控按键与焦点移动（2026-12-30，R36）

- **背景**：遥控链路本身是通的——宿主把键翻译成动作，前端 `remote.ts::apply` 落地。但**焦点移动几乎没有**：只有时间轴、节目单网格、播放页、播放列表、设置这几个视图各自写了方向键处理（都 `preventDefault`），其余页面（市场、源管理、字幕、阅读、主题、状态记忆、调试壳）按方向键毫无反应，遥控用户在这些页面上只能一路 Tab。另外两个真 bug：宿主已把 `BrowserBack` 翻译成 `back`，前端 `apply` 却没有这个分支，落到 default 打出「该动作尚未在宿主界面层落地」；`home` 只弹一条 OSD 不导航。
- **产品决定（本轮确认，写在代码注释里避免以后被"优化"掉）**
  - **←/→ = 整组跳**：直接切到左右相邻的焦点分组，组内横向交给控件自己（按钮行、分段控件、表格行本来就有自己的左右语义）；没有可跳的分组才退化成组内空间移动。
  - **↑/↓ = 组内移动**：先在作用域里按几何找上方/下方的邻居，到顶/到底再整组跳。
  - **遥控「返回」= 逐层返回**：面板 → 全局搜索 → 抽屉/更多 → 播放页 → 视图返回栈 → 已在主页；Esc 与遥控返回共用同一套层级。
  - **跳到分组的落点 = 组内首个可聚焦项**（不是分组的第一个按钮，也不是空白处）。
- **动作**
  - 新增 `src/lib/a11y/spatialFocus.ts`，刻意分成三层：`pickDirectional` 是**纯几何打分**（主轴间距 + 垂直重叠零惩罚 + 无重叠重罚 + 中心必须越过起点防抖），能被 node 侧探针直接断言；`moveFocusSpatial` 是 DOM 胶水（`aria-modal` 浮层优先取作用域，否则 `<main>`；焦点不在作用域时先送进首个可聚焦项，避免"空按"）；`jumpFocusGroup` 收集显式 `[data-focus-group]`，几何优先、DOM 顺序兜底，`scrollIntoView({block:'nearest'})` 只做最小滚动。
  - `App.svelte` 的 `onAppKey` 在输入态判定之后加方向键兜底：只要 `!event.defaultPrevented` 才动手——组件自己处理过的键一律不重复消费，**一次按键永远只产生一次移动**。Esc 与遥控返回共用新的 `goBack()`（帮助面板 → 搜索 → 抽屉 → 播放页 → 视图栈），返回栈 `viewHistory` 上限 20，`go(id, record=false)` 让"回退"这一步不把自己压进栈。
  - 新增 `src/lib/stores/remoteNav.ts`（与 `chronoSearch` 同款 seq 请求）：`remote.ts` 只写请求，`App` 用 `$effect` 消费。视图栈与浮层层级留在页面层，遥控层继续不认识导航。
  - `remote.ts::apply` 补 `case 'back'`（不再落到 default 报「尚未落地」）、`case 'home'` 改为请求回主页；原来的 `show('首页', …)` 纯 OSD 删除，回显改由 App 给出（「返回 / 时间轴」「已在主页」）。
  - 组标记落在主要视图的块上：设置页 7 张卡、市场（工具条 / 分类栏 / 插件栅格）、源管理（发现源 / 候选清单）、播放列表（页头 / 来源库 / 分组栏 / 工具条 / 频道列表）。
  - 设置页分段控件（`rove`）改成**只拦 ←/→**：此前四方向全拦，遥控进入某张卡片后 ↑↓ 也被吞，整页再也出不来（遥控没有 Tab）。↑↓ 交回空间导航后，"卡内换行 → 到边换卡"成立，组内横向仍归控件自己（选中即生效）。
  - 导航条选中视图后**把焦点交给内容区**（`.rail` 内激活才触发，时间轴卡片跳转不受影响）：导航组自己吃掉 ↑↓、←→ 又是折叠分组，不交接的话换了页面方向键还困在导航里。
  - 分组跳的目标组没有可聚焦项时**停住不动**，不再回退成线性移动——回退会挑到页面另一头"看着在右边"的元素（实测从源管理左栏按 → 会飞到顶栏「说明」按钮），比"这一下没动"更糟。
  - 顺带清掉 `onMount` 里那条独立的抽屉 Esc 监听——两处都拦会让一次 Esc 关两层（抽屉关完又把视图退走）。
- **验证**：`npm run check` 通过（svelte-check 0 errors）；`probe:stores` 新增 9 项几何断言（同行优先、同列优先、整行无候选时走斜向、无候选返回 null、中心未越过起点不算、对齐行压过错行、分组整块跳）→ **143 项 ALL PASS**；`probe:win` 新增 R36 并同步 README 基线锁（308→309、134→143）→ **309 passed / 0 failed**；`probe:playlist`、`probe:sync`、`probe:pet` 27/27 全通过。
- **浏览器复验（vite dev，三轮）**
  - 方向键：插件市场分类栏连按 ↓ 逐项移动、按 → 从分类栏整组跳到插件栅格（焦点环落在卡片内首个按钮），符合「↑/↓ 组内、←/→ 整组跳」。
  - **抓到一个回归并修掉**：首版把 Esc 交给 `goBack` 后，一次 Esc 会既关掉视图内浮层（插件详情 / 市场说明）又退回上一个视图——组件级浮层的 Esc 监听注册得比 App 晚，App 先跑且不认识它们。中间还试过「延后一拍再看浮层」，方向是反的：组件已经把浮层收掉，延后判定就误认为"没浮层"，照样退视图。
  - 最终口径：`goBack` 里按**可见性**（`[role="dialog"] / [role="alertdialog"] / [role="menu"] / [aria-modal]`，不看焦点——内联详情面板打开时焦点仍停在触发按钮上）判定，按下 Esc 的那一刻浮层还开着就让路，由组件自己收；遥控返回没有真实按键，改由 App 补一次带 `__fluxhubSynth` 标记的合成 Esc（App 自己的监听看到标记直接让路，避免"替组件关浮层"又触发一次返回）。
  - 复验结果：插件详情 → Esc 关闭详情且仍停在「插件市场」→ 再 Esc 才回「时间轴」；市场说明面板同上。空分组不再把焦点扔到 `tabindex=-1` 的容器上（看不见焦点环等于死路），组内无可聚焦项就不动。
  - 设置页：从「外观」卡的主题分段控件连按 ↓ 依次落到密度组、播放卡片、音量滑块——↑↓ 真的能出卡片；同一分段控件按 → 只在组内切换（选中即生效）。
  - 播放列表：焦点在频道行按 ← 整组跳到左侧「分组」栏的「全部」，再按 → 整组跳回频道列表；列表右侧没有相邻分组时 → 退化成行内移动（行内「收藏」按钮），符合"没有目标才降级"的口径。
  - 备注：设置页的 Ctrl+K 归设置自己的搜索框（App 层让路），全局搜索的 Esc 分级以顶栏搜索按钮打开验证：面板收起、视图不变。
  - 源管理：左栏「添加」按 → 停在原位（右侧候选面板此时没有任何可聚焦控件），← 在栏内左移到「发现源地址」——不再是"飞到顶栏说明按钮"。
  - 导航交接：点导航「阅读器」后不碰鼠标直接按 ↓，焦点落在主区第一个按钮（「翻译选中」），再按 ↓ 到「第一章 · 初雪」，全程不回到导航条。
  - 点播：↓ 从页头「配置」→「观看记录」页签 →「搜索点播」框；「点播源配置」抽屉（`aria-modal`）按 Esc 只关抽屉、不退回上一个视图（`overlayVisible` 守卫在 App 先跑时生效，组件自己的 preventDefault 变成幂等）。
  - 节目单：网格的 ←/→ 归 `stepProgramme`（换节目）、↑/↓ 只有焦点在 `.grid-scroll` 里才换频道行——这是网格自有语义，全局层不抢。底部「节目详情」条原先是个无 role 的 div，App 看不见它 → Esc 会同时收起详情并退回上一个视图；补 `role="dialog" aria-label="节目详情"` 后与其它浮层同口径：Esc 只收详情，视图不动（实测点击「体育现场」后 Esc，详情消失、仍停在「节目单」）。
  - 双语字幕：↓ 从页头按钮 →「播放进度」→ 字幕条目；「导入字幕」面板同样补 `role="dialog"`，Esc 只收面板、视图不动（←/→ 在这个视图归 `step()` 逐步走字幕，属视图自有语义）。
  - 状态记忆：原生滑杆（`input[type=range]`）原先被输入态判定整个交给浏览器，四方向全用来调值，遥控停上去就出不来；现在 **←/→ 调值、↑/↓ 离开控件**（实测 ↓ 从「主题权重」跳到「同源权重」，→ 仍把 0.5 调到 0.6）。
  - 调试壳：↓ 依次走到「探测主机 → 发送 → 仅失败」；Esc 按视图栈退回「时间轴」——**回退后焦点原本掉到 body**（旧视图节点已卸载），补一次交接后落在主区「快捷入口」，再按 ↓ 到「已播」，焦点链连续。
  - 至此十个视图全部走查：方向键在每个视图都有落点；浮层（插件详情、市场说明、点播配置、节目详情、导入字幕）Esc 只退一层；列表/网格/滑杆这类自有语义控件保留自己的方向键。
  - **窄屏/平板（headless Edge + CDP 视口模拟，`Emulation.setDeviceMetricsOverride` + `Input.dispatchKeyEvent`，一次性脚本用完即删）**：
    - 手机 390×844：底部四页签（4 个）+ 顶栏「全局搜索 / 全部视图 / 键盘 / 主题」；点「设置」页签后方向键直接进主区（说明 → 导入设置）。
    - 手机「全部视图」抽屉（`role="dialog"`）：Esc 只关抽屉、视图仍是「设置」；关掉后再按 ↓ 焦点回到主区。
    - 手机「全部视图」抽屉内部：焦点随 ↓ 逐行移动（设置 → … → 调试壳，到底停住、不越界），→ 无相邻候选时不动；Esc 关抽屉后焦点还给触发按钮（`modalFocus` 归还）。
    - 内容场：↓ 逐项（播放 → 动画精选 → 更多相关）、→ 跨卡片（更多相关 → 纪录片·地球），Esc 退回「时间轴」且焦点交给主区「快捷入口」。
    - **快捷键真值表逐条核对**（CDP `Input.dispatchKeyEvent` 打真按键，与 `src/lib/shortcuts.ts` 对齐）：`?` 开面板（焦点落在「关闭快捷键面板」）→ Esc 只关面板、视图不变；`Ctrl+3` → 点播、`Ctrl+9` → 阅读器、`Ctrl+Shift+4` → 调试壳、`Ctrl+,` → 设置；设置页 `Ctrl+K` 聚焦**设置自己的**搜索框（placeholder「搜索设置项（Ctrl+K）」，不是全局搜索）；`Ctrl+Shift+T` 主题 A → B。七条口径与实际行为一致。
    - 竖屏平板 900×1200：导航与说明入口都在（`视图导航` / `视图说明与配置`），方向键在主区内移动。
    - 平板横屏 1100×800：左导航 + 视图导航按钮，焦点正常在主区。
- **真机遥控按键：未验证**（本机无物理遥控；浏览器预览的 `BrowserBridge` 没有事件发射点，`remote:key` 的音量/媒体/返回/语音无法注入）。页面侧等价物（方向/OK/菜单/数字/F1–F4 都是 DOM KeyboardEvent）已用真实按键覆盖；宿主翻译与 `back → goBack`、`home → goHome` 接线由 `probe:win` 锁定。仍需真机确认的只有壳钩子那条：`BrowserBack` / `BrowserHome` 是否真的驱动导航并弹「返回 时间轴 / 已在主页」OSD。
- **版本与安装**：升到 **0.6.115**（`VERSION` 单源同步 10 处清单），`npm run check` 与 `build:pet` 通过后重打两个外壳：`fluxhub.exe`（19,385,856 B，`0C6C86B9…642A525C`）与 `fluxhub-pet.exe`（10,308,096 B，`3E6EF32F…BD721C56`）覆盖安装，安装版与构建产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起，boot.log 有 `[boot] ui first frame painted` 与 `[boot] js` 分段，停宿主后残留 0。

## 三十三、快捷键扩容（2026-12-30，R37）

- **背景**：主窗口只有 7 条全局键。视图之间只能靠 Ctrl+1…9 / Ctrl+Shift+1…4 硬记编号，没有「上一屏 / 下一屏」；返回只能按 Esc（遥控侧 R36 才刚有逐层返回）；外观（密度 / 动效 / 字号）只能在设置页里点。桌宠壳体早在 v0.7 就注册了 `Ctrl+Alt+W`（桌面漫步），但快捷键面板的 `PET_SHORTCUTS` 一直漏列——键能用、用户不知道。
- **动作**
  - `src/lib/shortcuts.ts`：`GLOBAL_SHORTCUTS` 7 → 14 条，按「导航 → 外观 → 面板」分组排序；`PET_SHORTCUTS` 补上早已注册的 `Ctrl+Alt+W`。新增：`[ / ]`（上一 / 下一个视图）、`Alt+←`（逐层返回）、`Alt+Home`（回主页）、`F1`（等同 `?`）、`Ctrl+Shift+D`（密度）、`Ctrl+Shift+M`（减少动效）、`Alt+= / Alt+- / Alt+0`（文字缩放三档 / 复位）。
  - `App.svelte::onAppKey` 新增四个分支，**旧顺序一字未动**（面板收口 → Ctrl 组合 → 滑杆 ↑↓ → 输入态 → 方向键 → Esc → `?` → 调试壳单键）：
    - `F1` 与 Alt 族放在输入态判定**之前**——它们不产生文本，在搜索框里退一层、调字号是常见诉求，不该先让用户点出输入框；`F1` 同时并入面板打开时的收口条件（面板里按 F1 也关）。
    - `[` / `]` 放在 `if (typing) return` **之后**：输入框里要能正常打方括号；`event.code`（BracketLeft / BracketRight）兜底非 US 布局与输入法。
    - `cycleView(delta)` 按 `NAV` 顺序循环、两端绕回，与 Ctrl+1…9 共用同一份清单，不另抄顺序。
    - `Alt+←` 调 `goBack(false, true)`：`goBack` 增加第二参数 `synthComponents`（默认跟随 `fromRemote`）。Esc 仍由组件自己收，遥控返回和 Alt+← 替组件补一次合成 Esc——否则在插件详情 / 节目详情这类浮层上按 Alt+← 会"什么都不发生"，看起来像键坏了。
  - 外观三键只经 `setSettings`（唯一写入点），`html.dataset.density / motion / textScale` 由 themeStore 的 settings 订阅落——按键层自己再写一次 dataset 就会分裂成两套真值（早先「切了没用」的成因）。`probe:win` 里直接断言 App 不出现 `documentElement.dataset.density / textScale`。
  - 刻意**不用** `Ctrl+ +/- / Ctrl+0`：那是 WebView2 自带的整页缩放加速键，页面 `preventDefault` 拦不住，同一组键两边都响应就是「按一下缩两次」。同理避开 F5 / Ctrl+R / Ctrl+F。文字缩放改成 Alt 族，并且**到档位尽头停住**（150% 再按仍是 150%），不绕回 100%。
  - `SHORTCUT_NOTE` 语义不变：单键仍只在非输入态生效，Ctrl / Alt 组合在输入框内同样生效，组字中（`isComposing`）一律不抢键。
- **验证**
  - `npm run check` 通过（svelte-check 0 errors）；`probe:win` 新增 R37 一条（真值表 7 条新行——`?` 并入 `? / F1`——加桌宠 1 条、App 的 9 处新分支/函数 + `setSettings` 单写入点 + **顺序链 markers**：面板收口 → `matchViewShortcut` → `if (typing) return;` → `jumpFocusGroup(dir) || moveFocusSpatial(dir)` → Esc 判定 → `?` 判定 → `if (view !== 'debug') return;` 必须依次出现），并同步 README 基线锁 **309 → 310** → **310 passed / 0 failed**；`probe:stores` 143 项、`probe:playlist`、`probe:sync`、`probe:pet` 27/27 全通过。
  - **CDP 真按键复核（headless Edge + `Input.dispatchKeyEvent`，一次性脚本用完即删，35 项 35 通过）**：
    - 导航：`]` → 播放列表、`[` → 时间轴；`Alt+←` 从播放列表退回时间轴（视图栈，与遥控返回同一套）；`Alt+Home` 从播放列表回时间轴。
    - 外观：`Alt+=` 100 → 120 → 150，再按停在 150；`Alt+-` 回到 120；`Alt+0` 复位 100；`Ctrl+Shift+D` 单档 ↔ 紧凑；`Ctrl+Shift+M` 跟随系统 ↔ 减少动效。三者的 `html.dataset` 均与设置页同源。
    - 面板：`F1` 打开、再按关闭；`?` 仍能打开；面板内列出全部 9 条新条目（含 `Ctrl+Alt+W`）；Esc 关闭。
    - 输入态：焦点在全局搜索框时 `]` 不切视图；`Alt+=` 仍放大文字且**不往输入框塞字符**（value 保持空）；单键 `j` 无副作用（新键没有破坏调试壳的单键白名单）。
    - 逐层返回：`Ctrl+5` 进插件市场 → 点「说明」打开 `#market-info`（`role="dialog"`）→ `Alt+←` **只关浮层、仍停在插件市场** → 再按一次才退回时间轴。说明第二参数 `synthComponents` 生效，键盘返回与遥控返回在"替组件收浮层"这一步一致。
- **版本与安装**：升到 **0.6.116**（`VERSION` 单源同步 10 处清单），`npm run check` 与 `build:pet` 通过后重打两个外壳：`fluxhub.exe`（19,380,224 B，`E6A02AFE…D19A860D`）与 `fluxhub-pet.exe`（10,308,096 B，`0E653B25…FD82DE99`）覆盖安装，安装版与构建产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起，boot.log 有 `[boot] ui first frame painted` 与 `[boot] js` 分段，停宿主后残留 0。

## 三十四、焦点分组的键盘跳转（2026-12-30，R38）

- **背景**：R36 把四方向做成了空间导航（←/→ 整组跳、↑/↓ 组内挪），但那套只对"遥控 + 恰好落在分组里"成立：13 个视图里只有 4 个手打了 `[data-focus-group]`，其余视图按 ←/→ 只能在元素间蹭；而且缺一个**与屏幕几何无关**的切换键——竖排单列里"右边没有东西"不等于"没有下一块"。键盘用户要的是"下一个区域"，不是"我右边那一块"。
- **动作**
  - `src/lib/a11y/spatialFocus.ts` 新增 `cycleFocusGroup(delta)`（`F6` / `Shift+F6`）：按 DOM 顺序在可见分组之间循环、首尾绕回，落点仍是组内首个可聚焦项；少于两个分组返回 `false`，把键让回去（只有一块就没有"切换"可言）。
  - **只加这一对键**（按反馈"快捷键多，精简"收敛）：组内移动不另设键——`Tab` / `Shift+Tab` 是原生线性移动，`←↑↓→` 是本仓库的空间导航（遥控同一条路径）。中途试过 `Ctrl+↑/↓` 做组内顺序步进，验证后撤掉，额度留给真正缺键的地方。
  - `focusGroups()` 增加兜底分组 `autoGroups()`：没有 ≥2 个显式标记时，沿"含可聚焦项最多的那条链"往下走，直到出现 ≥2 个各自含可聚焦项的兄弟块，把这层子块当分组（页头 / 工具条 / 列表 / 侧栏 / 底栏天然各成一块），深度上限 4。手打标记的 4 个视图（设置 8 块、市场 3 块、源管理 2 块、播放列表 5 块）口径不变。
  - `App.svelte::onAppKey`：`F6` / `Shift+F6` 放在输入态判定**之前**（不产生文本，搜索框里也能换组），与 `F1` 同一层；`Ctrl` 组合、方向键、Esc、`?`、调试壳单键的既有顺序一字未动。
  - 旧语义不变：←/→ 仍是几何整组跳，↑/↓ 仍是组内几何移动；F6 是它们的"顺序版"——几何版管方位、F6 管先后。
- **验证**
  - `npm run check` 通过（svelte-check 0 errors）；`probe:win` 的 R37 检查扩为 **R37/R38**（真值表 1 行 + `cycleFocusGroup` + 兜底分组三处 + App 分支 + 旧顺序链 markers 不变，另加两条**反向**断言：真值表与代码里都不许再出现 `Ctrl+↑/↓` / `stepFocusInGroup`，防止键位又长回去）→ **310 passed / 0 failed**；`probe:stores` 143 项、`probe:playlist`、`probe:sync`、`probe:pet` 27/27 全通过。
  - **CDP 真按键复核（headless Edge + `Input.dispatchKeyEvent`，一次性脚本用完即删）**：设置页 `F6` 把焦点从导航送进主区第一组（`grp-appearance`）→ 再按进入 `grp-playback` → `Shift+F6` 退回 → 连续 `F6` 走到第 7 组后**绕回第 1 组**；节目单（无显式标记）`F6` 也能换组（兜底分组命中）；输入框里的普通按键仍归控件。
- **版本与安装**：升到 **0.6.119**（`VERSION` 单源同步 10 处清单），`npm run check` 与 `build:pet` 通过后重打两个外壳：`fluxhub.exe`（19,386,880 B，`4DA31173…BC6CBABC`）与 `fluxhub-pet.exe`（10,308,096 B，`D6B3D6C4…DA0D70BF`）覆盖安装，安装版与构建产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起，停宿主后残留 0。

## 三十五、播放页快捷键（2026-12-30，R39）

- **背景**：播放页只有遥控那套 `F1`–`F4` 加空格 / ←→（±5s）/ ↑↓（音量）/ `f` / Esc。静音、±10s、±1s 微调、±30s 翻页、首尾跳、倍速、音轨、字幕轨、流信息、画中画全都要用鼠标点按钮——而播放页恰恰是最该"手不离键"的一屏。
- **动作（`PlayerView.svelte::onKey`）**
  - 新增 12 个分支：`K` 播放/暂停（与空格同一条 `togglePlay`）、`M` 静音（走 `mute` 命令，真值留在引擎，不在本地另记一个开关）、`J` / `L` ±10 秒、`,` / `.` ±1 秒（精确微调）、`PgUp` / `PgDn` ±30 秒、`Home` / `End` 回到开头 / 跳到结尾、`[` / `]` 减速 / 加速、`P` 画中画、`A` 音轨菜单、`C` 字幕轨菜单、`I` 流信息。
  - 新增三个小函数：`stepSpeed(delta)`（按 `SPEED_STEPS` 六档双向走，到头**停住**不绕回 2× → 0.5×，避免手一抖从 2 倍速跳回 0.5）、`toggleMute()`（与静音按钮同一条命令）、`seekTo(ms, label)`（绝对定位）。
  - **`End` 刻意留 1 秒余量**：正好落在 `duration` 上会立刻触发"已播完"结算，连片尾字幕都来不及看。
  - 位置放在 `F1`–`F3` 之后、空格之前：到这里已经过了"输入框 / 下拉 / 模态抽屉让路"，字母键不会和控件原生激活打架；空格仍保留 `inControl` 判断（按钮/开关的原生激活就是空格），`Esc` / `f` / 方向键的既有语义一字未改。
  - 播放页帮助面板的「快捷键」一行同步列全，避免键位只活在代码里。
- **验证**
  - `npm run check` 通过（svelte-check 0 errors）；`probe:win` 的 F1–F4 检查扩为含 **R39**（12 个新分支 + 3 个新函数 + 两条顺序断言：新键必须在空格之前、必须在 `tag === 'INPUT'` 让路之后；帮助文案含 `J/L 10 秒`）→ **310 passed / 0 failed**；`probe:stores` 143 项、`probe:playlist`、`probe:sync`、`probe:pet` 27/27 全通过。
  - **播放页按键未做浏览器真按键验证**：浏览器预览的 `BrowserBridge` 不推 `player:opened`，App 不会进播放页；试过把 `PlayerView` 单独挂到隔离容器（动态 `import` 组件 + `mount`），Vite 下组件模块动态导入失败，方案作废。这批键目前只有静态契约 + 逻辑审读，**需在桌面壳真机复核**（打开任一源进播放页，逐个按 K/M/J/L/,/./[ ]/P/A/C/I/PgUp/PgDn/Home/End）。
- **版本与安装**：升到 **0.6.118**（`VERSION` 单源同步 10 处清单），`npm run check` 与 `build:pet` 通过后重打两个外壳：`fluxhub.exe`（19,386,368 B，`5723B4E7…896D1DC3`）与 `fluxhub-pet.exe`（10,308,096 B，`4C94C5D5…FC29D6BF`）覆盖安装，安装版与构建产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起，停宿主后残留 0。

## 三十六、播放页左栏面板：搜索、行内收藏、分类快捷键与悬停键权（2026-12-30，R40）

- **背景**：左栏媒体库有四个页签，但只有「收藏」页能搜、只有播放列表视图（另一屏）的频道行才有五角星；页签切换只能点鼠标或用方向键逐格挪；鼠标靠左缘会立刻弹出面板，并把整页快捷键一起"接管"——空格、方向键全部失效，看起来像播放器卡住。视频区的单击 / 双击 / 滚轮 / 右键虽然早就在壳侧实现（`windows-shell/src/player.rs::PointerGate`），但页面上没有任何说明，用户只能靠猜。
- **动作（`PlayerView.svelte`）**
  - **频道页搜索框**：`channelQuery` + `channelQueryNorm`，命中标题 / 地址 / 分组，大小写不敏感；有搜索词时**跨分组**搜（分组列仍可切换，换范围不丢搜索词），无搜索词才按选中分组收窄。空态分两句：有词说「没有匹配『x』的频道」，没词说「这个分组还没有频道」。切换页签离开频道页时清空，和收藏页的 `favQuery` 同一套约定。
  - **每行五角星**：频道列表改成 `li.md-fav`（行按钮 + 星按钮并列，**不嵌套 button**），`aria-pressed` / `title` 与播放列表视图同款；状态查 `favUrlSet`（`$derived(new Set(...))`，从 O(n) 降到 O(1)），点击走同一个 `toggleFavorite`，与「收藏」页签、`F2`、收藏备份完全同源。星标常显，不做 hover 才出现。
  - **分类快捷键 `Alt+1…4`**：与左栏四个页签同序（频道 / 本地文件 / 收藏 / 最近观看），面板没开时一并打开并把焦点落到列表，↑↓ 立刻能选台；输入框内不劫持。播放页说明面板同步补这一行。
  - **悬停键权分流**：新增 `drawerKeyMode` / `panelHasFocus()`。键盘 / 遥控打开、或已经点过面板 = 遥控焦点模式（方向 / OK / 返回归面板，行为与 R36 一致）；鼠标只是停在左缘（悬停预览）时**只认 Esc / F1 收起**，空格、←→、↑↓、K/M/[ ] 等播放器快捷键照旧生效。以前是一律整页让位。
  - **悬停打开加停留判定**：`DRAWER_HOVER_DWELL_MS = 240`，指针须在 `x ≤ 8` 停留 240ms 才展开，离开立即取消；`dragging` 期间不触发（拖进度条到 0 时指针必经左缘，以前会凭空弹面板）。收起条件不变：鼠标离开面板右侧 12px 外。
  - **顺手修掉一处监听器泄漏**：`onMount` 注册的是 `pointermove → onPointerMove`，清理时却 `removeEventListener('pointermove', wakeChrome)`，永远摘不掉；改成同一个引用并同时清掉悬停计时器。
  - **说明面板补两行**：「鼠标（桌面）」写清单击 = 播放/暂停（壳侧先挂起 300ms，判定不是双击才兑现，避免双击先暂停再暂停、净效果等于没暂停）、双击 = 全屏、滚轮 = 音量 ±5%、右键 = 播放器菜单；「鼠标靠左缘」写清停留触发、画面右移缩小不断播、移开自动收起、按钮/F1 打开的是固定面板。
- **验证**
  - `npm run check` 通过（svelte-check **0 errors** / 314 warnings，均为存量警告）；`probe:win` **310 passed / 0 failed**（未新增 check：把「左栏遥控焦点」一条扩成同时锁搜索框、`md-star`、`favUrlSet`、`Alt+1…4`、键权分流，另把「媒体抽屉」与「沉浸自动隐藏」两条里被改写的字符串同步成新写法）；`probe:stores` 143 项、`probe:playlist`、`probe:sync`、`probe:pet` 27/27 全通过。
  - **未做真机 / 浏览器验证**：播放页在浏览器预览里进不去（`BrowserBridge` 不推 `player:opened`，隔离挂载的动态 `import` 在 Vite 下失败），本轮改动仍是静态契约 + 逻辑审读，**需在桌面壳复核**：① 频道页搜索框输入是否即时收窄、空态文案是否分流；② 每行五角星点击后「收藏」页签是否立刻多一条、再点是否移除；③ `Alt+1…4` 四个页签直达；④ 遥控（方向 + OK + 返回）三区焦点仍能走通、焦点在星标上按 Enter 是切收藏不是切台；⑤ 鼠标停在左缘约 0.2 秒才弹面板，移开自动收，弹着的时候空格仍能暂停；⑥ 视频区单击暂停 / 双击全屏 / 滚轮音量 / 右键菜单。
- **版本与安装**：升到 **0.6.120**（`VERSION` 单源同步 10 处清单），`npm run check` 与 `build:pet` 通过后重打两个外壳：`fluxhub.exe`（19,387,904 B，`2A8BDB06…6CCBD2`）与 `fluxhub-pet.exe`（10,308,096 B，`0A9DA6B9…DCE9CAE`）覆盖安装，安装版与构建产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起，停宿主后残留 0。

## 三十七、遥控焦点进出控制条（2026-12-30，R41）

- **背景**：播放页的方向键全给了「进度 / 音量」（←→ ±5s、↑↓ ±5%），而控制条上的播放、静音、音轨、字幕、倍速、画中画、流信息、全屏**没有任何 D-pad 入口**——遥控器只有四方向 + OK + 返回，没有 Tab，等于这些按钮只能用鼠标点。左栏面板有自己的一套三段焦点（R36/R40），控制条却是空白。
- **动作（`PlayerView.svelte`）**
  - **画面 OK（Enter）→ 控制条**：`enterControls()` 先 `wakeChrome()`（沉浸隐藏时控制条是 `display:none`，取不到盒子），`requestAnimationFrame` 里再落焦点到「播放 / 暂停」主键；面板开着（悬停预览）会先收起面板再进。焦点已在按钮 / 滑杆上时 Enter 仍归控件原生激活（沿用 `inControl` 判断）。
  - **控制条内 ←/→ 换焦点**：`controlFocusables()` 按 DOM 顺序收集控制条里的 `button:not([disabled]) / input:not([disabled]) / [tabindex="0"]`（含进度条、音量条），`stepControlFocus()` 首尾绕回，遥控连按不会停在最后一个键上，并 `scrollIntoView` 防窄窗裁切。
  - **↑ / ↓ / 返回（Esc）→ 回画面**：`leaveControls()` 把焦点 blur 回页面根，方向键恢复「快进快退 / 音量」。进度条（`role="slider"`）的 ←/→ 仍归它自己的 `onSeekKey`（元素级先 `preventDefault`，窗口层直接让路）；音量条是原生 range，←/→ 归控件，只有 ↑/↓ 才是「离开控制条」。
  - **顶栏 ↓ → 控制条**：关掉媒体库后焦点回到「媒体库」按钮，按 ↓ 就是自然的下一步；这条也解决「面板 → 顶栏 → 控制条」的接力。
  - **焦点在控制条时暂停沉浸自动隐藏**：`controlsFocus` 并入 `canAutoHide`，否则 3 秒后控制条连焦点环一起消失。该标记**只由遥控路径置真**（`enterControls` / `stepControlFocus`），鼠标 `pointerdown` 一律清掉、`focusout` 离开控制条也清掉——否则鼠标点过一次按钮，焦点留在按钮上就再也不会自动隐藏。
  - **顺序保护**：控制条分支排在「↑/↓ 音量」「←/→ 快进」之前，并且 `[data-fluxhub-dropdown-open]` 时整体让路（音轨/字幕下拉的 ↑↓ 仍归下拉）。播放页「说明」面板新增「遥控器」一行，把这套键位写清楚。
- **验证**
  - `npm run check` 通过（svelte-check **0 errors** / 314 warnings 存量）；`probe:win` **310 passed / 0 failed**（未新增 check：把这批断言并进「F1–F4 / R39」那一条，并加一条顺序断言「控制条分支在 `applyVolume` 之前」；同步把「沉浸自动隐藏」里被改写的两处字符串换成新写法）；`probe:stores` 143 项、`probe:playlist`、`probe:sync`、`probe:pet` 27/27 全通过。
  - **未做真机验证**（同上：浏览器预览进不去播放页）：需在桌面壳用遥控复核——① 画面按 OK 是否唤出控制条并落在「播放/暂停」；② ←/→ 是否逐个换按钮（含进度条、音量、音轨、字幕、AI、全屏）且首尾绕回；③ 停在进度条上 ←/→ 是否仍是快退快进；④ ↑/返回 是否回到画面、方向键恢复音量/进度；⑤ 关面板后顶栏 ↓ 是否进控制条；⑥ 焦点在控制条里停留超过 3 秒，控制条是否保持可见。
- **版本与安装**：升到 **0.6.121**（`VERSION` 单源同步 10 处清单），`npm run check` 与 `build:pet` 通过后重打两个外壳：`fluxhub.exe`（19,382,272 B，`9F6120F0…078A20E9`）与 `fluxhub-pet.exe`（10,308,096 B，`4771CC7A…662C9F24`）覆盖安装，安装版与构建产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起，停宿主后残留 0。

## 三十八、调台横幅补墙钟时间（2026-12-30，R42）

- **背景**：播放页切换频道时，底部正中已有电视盒子式调台横幅（`channelBanner` / `.ch-osd`），显示「当前频道 n/total + 标题」与「下一个频道」，但**没有时间**——电视盒子换台的横幅通常都会带一个墙钟。另外要澄清它和右下角「交互 OSD」(`RemoteOsd`) 不是一回事：前者是**换台专属横幅**，后者是音量 / 播放暂停 / 快进 / 倍速 / 全屏这类按键的瞬时回显。
- **动作（`PlayerView.svelte`）**
  - `ChannelBanner` 加 `time: string`，`showChannelBannerFor` 里用 `bannerClock()` 取切换瞬间的 `HH:MM`（24 小时制、不跳秒，横幅只活 2.8 秒没必要再走秒）。
  - 模板在横幅右上角加 `.ch-clock`（绝对定位、`--text-3` 辅助色、等宽数字），不占主文案的横向空间，也不改横幅高度——照旧不参与 `player_area` 行高（换台不抖）。
- **验证**：`npm run check` 0 errors；`probe:win` **310 passed / 0 failed**（把「TV-box 频道横幅」那条的类型断言换成多行后的稳定子串，并加 `time: string;` / `class="ch-clock num"` 两个 marker，未新增 check）；其余探针照旧通过。
- **版本与安装**：升到 **0.6.122**（`VERSION` 单源同步 10 处清单），重打双壳覆盖安装：`fluxhub.exe`（19,387,904 B，`3BC97B93…A767CA7E4`）、`fluxhub-pet.exe`（10,308,096 B，`290AAD4D…7676363F`），安装版与产物 SHA256 一致；8 秒冒烟三进程拉起、停宿主残留 0。

### R43 微调（同节，2026-12-30）

- **精简横幅信息**：去掉「下一个频道」那一行（`nextCh` / `nextTitle` 字段、模板 `.ch-next` 块与对应 CSS 一并删除）。电视盒子换台横幅只留核心：大号频道号 `n/total` + 频道名 + 右上角墙钟。横幅更矮、信息更聚焦。
- **遥控调台改走横幅**：`remote.ts` 的 `showTuneOutcome` 在 `out.ok` 时不再弹右下角交互 OSD（之前成功会同时出「右下角胶囊 + 底部横幅」两套回显），改由 `PlayerView` 的 `player:track` 事件统一触发底部居中横幅；失败态仍走交互 OSD（横幅不承载错误）。
- **直播/点播统一**：`player:track` 里去掉 `isLivePlayback` 限制——只要新 URL 在播放队列里就弹横幅；不在队列（本地文件/最近观看）时 `showChannelBannerFor` 自行返回 false 不误报。
- **验证**：`npm run check` 0 errors（315 warnings 存量）；`probe:win` **310/0**（banner check 去掉 `nextTitle` / `ch-next-label` 断言，描述改为「n/total + 频道名 + 墙钟时间」）；`probe:stores` 143、`probe:playlist`、`probe:pet` 27/27、`probe:sync` 全通过。
- **版本与安装**：升到 **0.6.123**，重打双壳覆盖安装：`fluxhub.exe`（19,387,392 B，`0934A026…68F3B9D3`）、`fluxhub-pet.exe`（10,308,096 B，`5C2B1F69…B43BF297`），SHA 一致；8 秒冒烟三进程拉起、残留 0。

## 三十九、换台语音播报（2026-12-30，R44）

- **背景**：用户报「语音播报不起作用」。查 `%LOCALAPPDATA%\fluxhub\boot.log` 证明播报链路本身是通的——配置 `enabled=true preset=important scenes 全开 quietActive=false`，试听 `Speak started → completed exitCode=0`，且当晚有一次真实的 `live.error` 自动播报完整走完 `Enqueue → Duck(applied) → Speak(completed) → Restore(restored)`。真正缺的是**换台没有接入播报**：`announce_producer` 只有 `voice_result / task_done / playback_failed / live_error / disk_low / component_fault` 六类，切台/切集一个都没有，所以换台只弹横幅、不出声。
- **宿主（`windows-shell/src/announce_producer.rs`）**
  - 新增 `EventKind::ChannelSwitch`：`scene=playback`、`priority=P1`（默认预设 `important` 只放行 P0/P1，写 P2 会被静默过滤，等于白做）、`source=channel`、`eventKey=channel.switch`、默认文案「已切换频道」；`parse` 认 `channel_switch` / `channel` / `switch_channel`。
  - **按频道去重**：`dedupKey` 从固定 `channel.switch` 改成 `channel.switch.{台名}`。固定的 3s 去重窗口会把「连按换到别的台」吞掉（第一台播完，后面几台全静音）；按台名各自去重后，同一台 3s 内不重复，换台不受影响，连按的噪音交给调度器既有的「每分钟 3 条 + 保留最新」限流兜底。
  - 桌宠不跟播（`ChannelSwitch` 与 P0 类同走空分支）：换台太频繁，气泡会一直弹。
- **前端（`PlayerView.svelte` / `remote.ts`）**
  - `AnnouncementKind` 加 `channel_switch`；`showChannelBannerFor()`（抽屉点台 / 队列切集 / 遥控调台三入口的唯一汇聚点）在**直播**换台时调 `produceAnnouncement('channel_switch', 台名)`，台名为空退成「第 N 台」。
  - 只对直播播报：点播切集每集都念一遍会很吵；横幅照旧全量显示（视觉不受影响）。
- **顺带修掉的既有测试假失败**：`main.rs::tests::source_vod_commands_are_routed` 用 `rfind("match name.as_str() {")` 找路由区，但 R35（`acacc80`）给 `ui_telemetry` 加了一个同名 `match name.as_str()`，`rfind` 抓到它之后再找 unknown-command 臂必然失败（该用例自 0.6.114 起一直红）。改为先锚唯一的 `_ => Err(format!("unknown command: {name}"))`，再向前取最近的路由 `match`——意图不变，锚点不再被别的分派抢走。
- **验证**：`npm run check` 0 errors；`probe:win` **310 passed / 0 failed**（把 `channel_switch` / `EventKind::ChannelSwitch => "playback"|"P1"` / 按频道去重键 / 前端 `produceAnnouncement('channel_switch'` 并进既有两条 check，未新增 check 数量）；`probe:stores` 143、`probe:playlist`、`probe:pet` 27/27、`probe:sync` 全通过；`windows-shell` **413 passed / 0 failed / 15 ignored**（`--test-threads=1`；并行跑时 `ai_derived` 的 6 条共用全局计数会互踩，属既有的测试隔离问题）；`announce_producer` 7 条单测含新增的换台映射与去重键断言全绿。
- **真机待复核**：设置里开「启用播报」→ 遥控频道 ± 连续换台，应听到台名且不堆积（同一台重复按不念、换台立刻改口）；点播切集不应出声；免打扰时段内换台不发声。
- **版本与安装**：升到 **0.6.124**，重打双壳覆盖安装：`fluxhub.exe`（19,387,904 B，`952F5D46…1A1ACFF1`）、`fluxhub-pet.exe`（10,308,096 B，`7F7EEB4D…69CB369E47B9`），SHA 一致；8 秒冒烟三进程拉起、残留 0。

## 四十、喊「果果」唤醒（2026-12-30，R45）

- **背景**：桌宠此前只能「按住果果 ≥600ms」才说话——人在屋里叫名字它没反应。这一轮只做 S1：**喊「果果」→ 应答 → 自动接一轮对话**；唐诗宋词 / 儿歌 / 讲故事（S2）、新闻天气、打开文件软件与左栏面板直达（S4）留到后续。默认关闭：常听会一直占着麦克风。
- **宿主（`windows-shell/src/pet_wake.rs` 新增）**
  - 单线程常听循环：`asr::voice_start` 起录 → 立刻转 tap 自动收尾（`asr::voice_stop {mode:"tap"}`）→ `asr::voice_wait_ended` 等壳侧能量 VAD 判完一句（上限 12s，tap 自身上限 10s）→ `voice_stop {route:false}` 只取识别文本（不进指令路由、不下发动作）。
  - 命中唤醒词：`notify("talk.wake")` → 桌宠气泡 + 语音应一声；**同一句里已经带了问题**（「果果，今天天气怎么样」）就直接答；只有名字就再听一轮问题，再走 `pet_talk::converse`（**同一人设、同一 3 轮记忆**）→ `notify("talk.reply")`。
  - 不抢麦：桌宠隐藏时不听；用户按住果果 / 遥控语音键起录时 `pet_wake::stand_down()` 取消常听会话并静默 1.5s 让路；应答念完再开麦（1.6s / 2.8s），自己说完话静默 2.6s——避免把自己的尾音当成唤醒词。
  - 失败按码退避（没听到 300ms、被别人占麦 500ms、插件 / 引擎 / 麦克风不可用 20s），日志只记字数 / 用时 / 错误码，不落识别原文。
- **ASR（`windows-shell/src/asr.rs`）**：新增 `voice_busy()`（是否有活着的会话，唤醒循环据此让路）与 `voice_wait_ended(id, timeout)`（同步等看门狗置 `ended`；会话被取走 / 回收一律按没等到返回）。
- **设置与页面**
  - `settingsStore.ts`：新增 `voice.wake {enabled, word}`（默认 `{false, '果果'}`）+ `sanitizeVoiceWake`（去空白 / 标点、1–6 字、写空回默认），旧设置深合并自动补齐，无需 bump `v`。
  - `SettingsView.svelte`：语音播报卡片加「喊「果果」唤醒」开关与唤醒词输入（1–6 字），说明常听会占麦克风、隐藏时不听、与按住说话互斥。
  - `main.rs`：启动读库与 `settings_set` 两处都调 `pet_wake::apply_settings`，`setup` 里起常听线程；`PetApp.svelte` 新增 `talk.wake` 分支（happy + 气泡 + 语音，柔声 / 童声各一档语气）。
- **验证**
  - `npm run check` 0 errors；`probe:win` **310 passed / 0 failed**（唤醒断言并进既有「pet P3 talk」check，未新增条数）；`probe:stores` 143、`probe:playlist`、`probe:sync`、`probe:pet` 27/27 全通过。
  - `windows-shell` **418 passed / 0 failed / 15 ignored**（`--test-threads=1`；新增 `pet_wake` 5 条：唤醒词清洗、唤醒词命中与剩余问题、最短问题字数、失败退避、兜底文案）。
  - **未做真机语音验证**（自动化里没法对麦克风说话）：需桌面壳复核——① 设置页打开唤醒，说「果果」应听到「诶，我在呀」；②「果果，讲个笑话」应一句话直接回答；③ 只说「果果」再问问题应接得上；④ 常听期间按住果果说话不应报「等一下呀」（应让路并正常对话）；⑤ 隐藏桌宠后叫名字不应有反应；⑥ 关掉唤醒后麦克风占用应释放。
- **版本与安装**：升到 **0.6.125**（`VERSION` 单源同步 10 处清单），`npm run build` / `build:pet` 后重打双壳覆盖安装：`fluxhub.exe`（19,386,880 B，`7F0572C2…95680A0E`）、`fluxhub-pet.exe`（10,308,096 B，`D05DA5AD…554236F1`），安装版与产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起，停宿主后残留 0。

## 四十一、播放时果果自动让开画面（2026-12-30，R46）

- **背景**：桌宠是置顶小窗，用户看直播电视 / 本地视频时它会盖住画面一角。已有的「全屏避让」只认前台全屏 / 演示模式，内置播放页在普通窗口里放视频时不成立，所以看片时果果一直在。这一轮让它在**内置播放页出现视频轨时自动让位**，出画 / 停播自动回位。
- **宿主（`windows-shell/src/player.rs` / `pet_ipc.rs`）**
  - 判据用 mpv 的 `video-format` 属性变化：有格式（直播 / 本地文件 / 点播都是视频）→ `pet_ipc::playback_hide(true)`；变成 `null`（纯音频，如电台）→ `false`。外置播放（`embedded=false`）没有这条事件，桌宠不躲——它本来也不在视频窗口上。
  - 回位点三处：`stop_locked`（正常停播 / 关播放页）、引擎意外退出（mpv 被杀）、以及 `play_open` 起新一轮前面先撤掉上一轮标记。
  - `pet_ipc::playback_hide()` 只发边沿（状态没变不发），走非阻塞 `notify` 推 `sys.playback {hidden}`（停播由 UI 线程命令路径触发，不能等管道连接）；桌宠重启时 `sync_state` 会补发一次当前状态。
- **桌宠壳（`pet-shell/src/main.rs` / `ipc.rs`）**
  - 新增 `PLAYBACK_HIDDEN`，与 `AUTO_HIDDEN` 同层：`is_visible()`、`apply_visible` 的 `show_now` 都并入，IPC 门禁照旧「不可见就丢事件」。
  - 抽出 `should_hide_window(auto, playback)` 纯函数与 `sync_window_hidden()`（两条让位标记的并集切窗口显隐）：避免全屏避让退出时把「因播放而隐藏」的窗又 show 出来，回位时仍尊重用户偏好（用户关了就一直关）。启动时把 `WINDOW_HIDDEN` 与初始避让对齐，否则「启动即在全屏」退出全屏后不会回位。
  - `sys.playback` 在显隐偏好的 `is_visible` 门禁**之前**处理（隐藏时也必须能收到让位 / 回位），不写 pet.json、不动托盘勾选、不发 `sys.visibility`。
- **顺带**：唤醒常听（R45）在播放让位期间停麦——用户看电视时不插嘴、不占麦克风；开始播放的瞬间调 `pet_wake::stand_down()` 立刻让麦。
- **验证**
  - `probe:win` **310 passed / 0 failed**（把播放让位断言并进既有「pet fullscreen avoidance」check，含 `is_visible` 新口径与 `sys.playback` / `playback_hide` 标记，未新增条数）；`probe:pet` **27/27**（事件白名单 check 并入 `sys.playback`）；`probe:stores` 143、`probe:playlist`、`probe:sync`、`npm run check` 0 errors。
  - `pet-shell` **14 passed / 0 failed**（新增 `playback_hide_merges_with_fullscreen_avoidance`：两种让位任一成立即隐藏）；`windows-shell` **418 passed / 0 failed / 15 ignored**（`--test-threads=1`）。
  - **未做真机验证**（浏览器预览进不去播放页）：需桌面壳复核——① 直播电视起播后 1 秒内果果消失，停播 / 关播放页后回到原位；② 本地视频文件同样让位，本地**音频**文件不应让位；③ 播放中打开全屏（F11 / 全屏键）再退出，果果不应在全屏期间冒出来；④ 播放期间果果隐藏，停播后位置、大小、气泡开关都不变；⑤ 播放期间喊「果果」不应有应答（唤醒停麦）。
- **版本与安装**：升到 **0.6.126**（`VERSION` 单源同步 10 处清单），重打双壳覆盖安装：`fluxhub.exe`（19,310,080 B，`3C6F8233…8CE3C602`）、`fluxhub-pet.exe`（10,236,416 B，`CAF3C046…79CAC7F5`），安装版与产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起，停宿主后残留 0。

## 四十二、语音全局搜索（2026-12-30，R47）

- **背景**：R5/D11 的语音搜索（「搜索 CCTV」）只落到**时间轴**检索，范围是观看历史 / 节目时间轴；频道表、收藏、播放列表、点播片库、插件与设置项都搜不到。这一轮按用户选择把通用「搜索 + 关键词」改到**顶栏全局搜索**，带「时间轴」字样的说法仍走时间轴，两条互不影响。
- **内核（`src-tauri/src/plugins/s7_ai_chain.rs`）**
  - 触发词拆两张表：`TIMELINE_SEARCH_TRIGGERS`（时间轴里找 / 时间轴检索 / 时间轴搜索 / 检索时间轴 / 搜索时间轴）→ `x.fluxhub.chrono.search`；`SEARCH_TRIGGERS`（搜索 / 查找 / 帮我找 / 搜一下 / 查一下 …）→ 新增白名单动作 `x.fluxhub.search`。两处都要求「去掉触发词与虚词后仍有关键词」，只喊「搜索」「语音搜索」仍是 `VoiceTrigger`。
  - 判定顺序：时间轴触发词先匹配（`搜索时间轴` 不会被通用表抢走），再通用表，最后才落到原复合词表——R5/D11 的时间轴行为逐字不变。
- **前端**
  - 新 store `src/lib/stores/globalSearchRequest.ts`：与 `chronoSearch` 同款「遥控层只写请求、页面层才是真值」，空关键词直接忽略。
  - `remote.ts::apply` 新增 `case 'x.fluxhub.search'`：新增 `globalSearchKeyword()` 抽词——只去触发词与句首客套，**标题里的「的 / 里 / 中」一律保留**（时间轴那套停用词会把「我和我的祖国」改成「我和我祖国」，全局索引就一条都命中不了）→ `requestGlobalSearch(kw)`；没有关键词时 OSD 提示「没有可用的搜索关键词」并返回未执行。
  - `App.svelte` 新增消费 effect（按 `seq` 只处理新请求）：`query = kw` + 展开结果面板 + 聚焦搜索框，桌面 / 手机两种形态各走既有 `focusGlobalSearch()` / `openPhoneSearch()`；不切视图、不自动起播、零出网。
- **验证**
  - `npm run check` 0 errors；`probe:win` **310 passed / 0 failed**（把两层触发词、新动作、新 store、App 消费断言并进既有「p3 part C voice search」check，未新增条数）；`probe:stores` 143、`probe:playlist`、`probe:sync`、`probe:pet` 27/27 全通过。
  - 内核库 **349 passed / 0 failed**（Windows 上必须 `--lib --no-default-features`，默认特性会拉 `platform-linux` 的 x11rb/libc 而编不过）；`s7_ai_chain` 单测把原用力改用例重写为 `voice_search_rule_splits_global_and_timeline`：`搜索 CCTV` / `查找 新闻` / `帮我搜一下 电影` → `x.fluxhub.search`，`时间轴里找 纪录片` / `时间轴搜索 电影` → `x.fluxhub.chrono.search`，只喊触发词仍是 `VoiceTrigger`。
- **真机待复核**：① 遥控语音键说「搜索 CCTV」→ 顶栏搜索框应填入「CCTV」并列出频道 / 节目单命中，方向键 + OK 可打开；②「查找 新闻」应同样落全局搜索；③「时间轴里找 纪录片」仍切到时间轴并提示命中数；④ 只说「搜索」不出搜索面板（仍按语音触发）；⑤ 无关键词的「帮我搜一下」应给一句 OSD 提示、不弹面板。
- **版本与安装**：升到 **0.6.127**（`VERSION` 单源同步 10 处清单），`npm run build` / `build:pet` 后重打双壳覆盖安装：`fluxhub.exe`（19,323,904 B，`9A035D24…459161E5`）、`fluxhub-pet.exe`（10,236,416 B，`75330001…C3DCBDB2`），安装版与产物 SHA256 一致；8 秒冒烟三进程拉起、停宿主残留 0。

## 四十三、背唐诗宋词 / 唱儿歌 / 讲故事（2026-12-30，R48）

- **背景**：R45 落地 S1 唤醒后，S2「唐诗宋词 / 儿歌 / 讲故事」一直是空档——问「背首唐诗」只能走通用小模型，答案短、易编造且每次白花推理。离线语料库（300 篇：唐诗 100 / 宋词 80 / 儿歌 60 / 故事 60，含标题、作者、朝代、正文）已生成，本轮接入桌宠：按住说话与喊「果果」两条入口命中即直出，不占模型、不出网。
- **宿主**
  - 新增 `windows-shell/src/pet_content.rs`（`main.rs` 声明 `mod pet_content;`）：四份 `assets/corpus/*.json` 编译期 `include_str!`，首次使用时解析并缓存；坏条目跳过不拖垮整类。`answer(heard)` 先按标题命中最长标题（「静夜思」可精确点播，多命中取长），再按类别词（唐诗 / 古诗 / 诗、宋词 / 词、儿歌 / 童谣 / 歌、故事 / 寓言 / 童话）判类并同类轮转取下一篇（连续点播换篇）；都不沾边返回 `None` 交回普通对话。`recite_event` 用 `lines[]` 承载正文，绕开 `pet_ipc::notify` 对 `text` 的 200 字截断。
  - `pet_talk.rs`：`on_stop` 识别出文本后先过 `pet_content::answer`，命中走新函数 `deliver_recite` → `notify("talk.recite", recite_event)`，不改人设多轮记忆；旧轮 `seq` 守卫丢弃；日志 `[pet] talk recite seq=… kind=… chars=… lines=… heardChars=… turns=… ms=…`（只记类别 / 字数 / 段数，不落识别原文与语料正文）。
  - `pet_wake.rs`：唤醒后的问题同样先过语料，命中 `talk.recite {seq:0}` 直出；朗读期间按字数估算等待（`WAKE_RECITE_CHAR_MS = 240`，上限 120s）再开麦，避免把自己的朗读听成唤醒词。
- **桌宠页（`src/pet/PetApp.svelte`）**
  - 新增 `talk.recite` 分支（`seq` 守卫同 `talk.reply`，`seq=0` 来自唤醒路径）；气泡显示《标题》+ 首句预览（超 24 字截断）、副行「类别 · 作者（朝代）」；气泡带 `sticky` 标记，不按短句时长自动收，念完 / 点击 / 停念（`stopAloud`）才收尾。
  - 语音新增 `reciteChunks` + `speakRecite`：按行切片（单行超 160 字再按标点切，全语料最长单行 121 字），逐片走离线神经 TTS（新语气 `talk.recite`，柔声 0.94 / 童声 1.0），失败回落系统 Web Speech，长故事不会被 `MAX_SPEAK_CHARS = 160` 截断；`playAudioClip` / `speakNeural` / `speakWithSynth` 增加可选 `onDone` 以串起续播，旧调用行为不变。
  - `bubble-text` 加 `white-space: pre-line` 让标题与首句分行；`petLog` 只记 `talk recite seq=… kind=… chars=… lines=…`。
- **验证**
  - `npm run check` 通过（svelte-check 0 errors）；`probe:win` **310 passed / 0 failed**（把 R48 语料断言并进既有 `pet P3 talk` check，未新增条数）；`probe:pet` **27/27**（事件白名单加 `talk.recite`，同步 `showBubble` / `showTalkBubble` 新签名）；`probe:stores` 143、`probe:playlist`、`probe:sync` 全通过。
  - `windows-shell` **424 passed / 0 failed / 15 ignored**（`--test-threads=1`；新增 `pet_content` 6 条：四类条数 100/80/60/60 与字段非空、类别词命中、标题优先、普通闲聊不命中、同类轮转换篇、`recite_event` 保留 `lines`）。
  - **未做真机语音验证**：需桌面壳复核——① 按住果果说「背首唐诗」→ 气泡《标题》+ `voice start tag=talk.recite` 逐句念完；②「讲龟兔赛跑」按标题直出整篇故事不截断；③ 连说两次「来首唐诗」应换篇；④ 普通闲聊「今天天气怎么样」仍走模型；⑤ 唤醒开着时喊「果果，背首宋词」同样直出，朗读期间不应把自己的声音当成唤醒词；⑥ 静音 / 隐藏 / 播放让位时正常收声收泡。
- **版本与安装**：升到 **0.6.128**（`VERSION` 单源同步 10 处清单），`npm run build` / `build:pet` 后重打双壳覆盖安装：`fluxhub.exe`（19,677,184 B，`79F10B59…08391FE8`）、`fluxhub-pet.exe`（10,236,928 B，`7B7752DB…320106DD`），安装版与产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起、停宿主残留 0。

## 四十四、离线语料点播增强（2026-12-30，R49）

- **背景**：R48 让桌宠能背唐诗 / 念宋词 / 唱儿歌 / 讲故事，但点播只认「完整标题 + 四个大类别」：用户说「背首水调歌头」「讲一下赤壁怀古」命中不了（标题带 `·` 副标题），说「背苏轼的蝶恋花」会在苏轼 / 柳永 / 晏殊三篇里撞运气，说「李白的诗」「五绝」「童话」「摇篮曲」仍从整个大类里轮转，念完一首说「再来一首」只能落到通用模型。本轮把离线语料的选择逻辑补成「听得懂人话」。
- **动作（`windows-shell/src/pet_content.rs`）**
  - **标题别名**：`title_keys` 为每篇生成「完整标题 + `·` 前主标题 + `·` 后副标题（≥3 字才收，避免『春景』这类误触）」；`by_title` 按命中长度优先（「赤壁怀古」4 字压过唐诗《赤壁》2 字），同长度再按完整标题、作者吻合（+50）决胜，解决同名主标题（蝶恋花 ×3 / 清平乐 ×4 / 念奴娇 ×2）定位。
  - **作者收窄**：`detect_author` 扫语料库作者（跳过「佚名」），「李白的诗」「苏轼的词」按作者 + 类别过滤后轮转；「苏轼的念奴娇」由作者加权选中《念奴娇·赤壁怀古》。
  - **体裁 / 词牌收窄**：`Item` 载入 `subcategory`，`detect_sub` + `SUB_ALIASES` 支持「五绝 / 七绝 / 五律 / 七律 / 五古 / 七古 / 寓言 / 童话 / 神话 / 摇篮曲 / 绕口令 / 数数歌 / 手指游戏 / 成语故事 …」同义词；只说体裁时用 `kind_of_sub` 反推类别（「背首五绝」→ 唐诗·五言绝句）。
  - **续播**：新增 `LAST` 收窄条件与 `wants_more`（「再来一首 / 再来一个 / 换一个 / 下一首 …」），沿用上一次的类别 / 作者 / 体裁并轮换下一篇；标题点播后记住「类别 + 作者」，所以《静夜思》之后「再来一首」会换李白另一首。
  - 标题匹配不收录单字标题（《蝉》），避免单字误触；普通闲聊（「今天天气怎么样」「打开设置」）仍返回 `None` 交回模型。
- **验证**
  - `npm run check` 通过（svelte-check 0 errors）；`probe:win` **310 passed / 0 failed**、`probe:pet` **27/27**（把 R49 的 `title_keys` / `detect_author` / `detect_sub` / `SUB_ALIASES` / `wants_more` / 两条新单测标记并进既有 check，未新增条数）；`probe:stores` 143、`probe:playlist`、`probe:sync` 全通过。
  - `windows-shell` **427 passed / 0 failed / 15 ignored**（`--test-threads=1`；`pet_content` 6 → 9 条：新增标题别名 + 作者定位、体裁同义词 + 反推类别、续播沿用上次条件三条；测试统一加 `TEST_LOCK` 串行，避免共享 `LAST` 互相踩）。
  - **未做真机语音验证**：需桌面壳复核——①「背首水调歌头」「讲一下赤壁怀古」应命中对应篇目；②「背苏轼的蝶恋花」应是苏轼那首；③「背首李白的诗」「背首五绝」「讲个童话」「唱首摇篮曲」应按作者 / 体裁收窄；④ 念完一首说「再来一首 / 换一个」应换篇且保持同一作者 / 体裁；⑤ 普通闲聊仍走模型。
- **版本与安装**：升到 **0.6.129**（`VERSION` 单源同步 10 处清单），`npm run build` / `build:pet` 后重打双壳覆盖安装：`fluxhub.exe`（19,750,400 B，`FF15D4E6…FAEC27E91`）、`fluxhub-pet.exe`（10,236,928 B，`5C196F43…BCEB4AF8`），安装版与产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起、停宿主残留 0。

## 四十五、朗读期间的让麦与跟读（2026-12-30，R50）

- **背景**：R48/R49 的朗读链路有两个交互缺口：① 只有唤醒路径在朗读前算等待，按住果果说话起录的朗读不收窄唤醒常听的静默窗口，开着唤醒时可能把外放的故事当成提问；② 朗读上半段时长文的「静默估算」用一次性 `sleep`，用户中途按住果果说话时 `stand_down` 叫不醒它；③ 长故事播放中再按住果果说话，旧朗读不停、旧气泡还压在「我在听」前面；④ 气泡只显示标题 + 首句预览，朗读到哪一句看不出来。
- **宿主**
  - `pet_content.rs` 抽出 `recite_wait_ms(chars)`（240ms/字，夹在 2.6s–120s），`pet_wake` 与 `pet_talk` 共用同一口径。
  - `pet_wake.rs` 新增 `QUIET_UNTIL_MS` / `hold_quiet(ms)` / `quiet_now()`：常听循环在静默窗口内不开麦；`stand_down()` 清掉旧静默窗口（用户按住说话 / 遥控起录优先）；朗读等待改为 `quiet_sleep` 分段睡眠，被 `stand_down` 打断时提前退出。
  - `pet_talk.rs::deliver_recite` 在推送 `talk.recite` 前调用 `hold_quiet(recite_wait_ms(...))`，覆盖按住说话起录这条路径。
- **桌宠页（`src/pet/PetApp.svelte`）**
  - `beginTalk` 先 `stopAloud()`（停朗读 + 收 sticky 气泡）再进入「我在听」；`talk.reply` / `talk.error` / `talk.wake` 同样先停旧朗读再出声，旧语料不会和新回答叠音。
  - `speakRecite` 增加 `onChunk(index, total, chunk)` 回调：每念一句更新气泡正文（当前句超 42 字截断）与副行进度 `n/N`，并重新上报命中区；`voiceOn` 中途关闭时立即收尾。
- **验证**
  - `npm run check` 通过（svelte-check 0 errors）；`probe:win` **310 passed / 0 failed**、`probe:pet` **27/27**（把 `hold_quiet` / `QUIET_UNTIL_MS` / `recite_wait_ms` / `onChunk` / `showChunk` 标记并进既有 check，未新增条数）；`probe:stores` 143、`probe:playlist`、`probe:sync` 全通过。
  - `windows-shell` **429 passed / 0 failed / 15 ignored**（`--test-threads=1`；新增 `pet_content::recite_wait_estimate_is_clamped` 与 `pet_wake::hold_quiet_suppresses_wake_until_user_interrupts`）。
  - **未做真机语音验证**：需桌面壳复核——① 开着唤醒说「背首长故事」后朗读期间不应自己再次触发；② 朗读中途按住果果说话，朗读立即停、气泡收起、松手后正常接话；③ 让果果讲长故事时气泡逐句切换并显示 `n/N`；④ 对讲中途唤醒应答不会和朗读叠音。
- **版本与安装**：升到 **0.6.130**（`VERSION` 单源同步 10 处清单），`npm run build` / `build:pet` 后重打双壳覆盖安装：`fluxhub.exe`（19,750,912 B，`DACE4DE8…3592D4D28`）、`fluxhub-pet.exe`（10,236,928 B，`24C03310…4477433C`），安装版与产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起、停宿主残留 0。

## 四十六、全链路让麦与停读（2026-12-30，R51）

- **背景**：R50 的静默窗口只覆盖了离线语料朗读，其余外放仍靠固定等待：① 按住说话的 `deliver` 发 `talk.reply` / 兜底前不设静默窗口（开着唤醒时可能把果果自己的回答听进去）；② 唤醒应答与唤醒回复只睡固定 `1.6s / 2.8s / 2.6s`，最长 40 字的回复念到一半就开麦；③ 朗读中点击气泡只收泡不停声，新一篇 `talk.recite` 到达时不先停旧朗读，还可能排在普通气泡后面。
- **宿主**
  - `pet_content.rs::recite_wait_ms` 口径统一为「1.2s 首包合成余量 + 240ms/字」，夹在 2.6s–120s；朗读 / 应答 / 回复 / 兜底共用。
  - `pet_talk.rs::deliver` 在 `notify("talk.reply")` 前 `hold_quiet(recite_wait_ms(text 字数))`，按住说话这条路径的回复 / 失败兜底也进入静默窗口。
  - `pet_wake.rs::on_heard` 去掉固定 `WAKE_ACK_GAP_MS` / `WAKE_ASK_GAP_MS`：唤醒应答按 `ack` 字数 `hold_quiet + quiet_sleep`；唤醒回复（成功 / 失败同一口径）按回复字数 `hold_quiet + quiet_sleep(max(wait, WAKE_QUIET_MS))`，长回答不再说一半就被自己的麦克风听到；用户按住说话时 `stand_down` 仍可打断等待。
- **桌宠页（`src/pet/PetApp.svelte`）**
  - `talk.recite` 分支先 `stopAloud()`（停旧朗读 + 收旧 sticky 气泡），并接管当前普通气泡（清定时器、`bubbleSeq++`、置空）再把新朗读气泡顶上来，不再排在旧气泡后面。
  - 气泡点击：sticky（朗读）气泡点击改为 `stopAloud()` —— 停止朗读并收泡；普通气泡仍是点击关闭。
- **验证**
  - `npm run check` 通过（svelte-check 0 errors）；`probe:win` **310 passed / 0 failed**、`probe:pet` **27/27**（把 `deliver` 的 `hold_quiet`、唤醒 `quiet_sleep(wait.max(WAKE_QUIET_MS))`、`if (bubble.sticky) stopAloud();` 并进既有 check，未新增条数）；`probe:stores` 143、`probe:playlist`、`probe:sync` 全通过。
  - `windows-shell` **429 passed / 0 failed / 15 ignored**（`--test-threads=1`；`recite_wait_estimate_is_clamped` 更新为含首包余量的新口径）。
  - **未做真机语音验证**：需桌面壳复核——① 开启唤醒后普通问答长回复（接近 40 字）应念完再开麦；② 朗读中点气泡应立刻停声并收泡；③ 连续两次点播新篇时旧朗读/旧气泡应先让位；④ 唤醒应答与追问等待随文案长短变化。
- **版本与安装**：升到 **0.6.131**（`VERSION` 单源同步 10 处清单），`npm run build` / `build:pet` 后重打双壳覆盖安装：`fluxhub.exe`（19,751,936 B，`9851044F…6EB33715`）、`fluxhub-pet.exe`（10,236,416 B，`E24E924F…12A337A9`），安装版与产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起、停宿主残留 0。

## 四十七、源管理左栏优化与 Relay 中枢对接（2026-12-31，R52）

- **背景**：源管理页左栏（发现源 / 已确认源）此前只做纯文本追加：地址不校验，`abc` 或 `ftp://` 也照收；重复地址可反复加入；删除源 / 发现源无提示、无撤销，误点即丢配置；且与 D 盘 Relay 中枢（`D:\FluxHub\FluxHub_Relay_Rust`，默认 `http://127.0.0.1:8787`，输出 `/sub/m3u?key=<订阅密钥>`）没有联动，用户只能手动抄地址并自己想到要开「允许私网地址」。
- **纯函数（`src/lib/stores/sourceModel.ts`）**
  - `normalizeFeedUrl`：去空白；无协议自动补全（本机 / 内网 `http://`，公网 `https://`）；只放行 http(s)，空 / 非法 / 非 http(s) 给明确中文提示。
  - `findFeedDuplicate`：按规范化 URL 在发现源、已确认源中查重；`isPrivateFeedUrl` 判定本机 / 局域网（含 127/10/172.16-31/192.168/169.254/localhost/::1/.local/.lan）。
  - `relayOutputUrl(base, key, format)`：拼 Relay 中枢输出（默认 `/sub/m3u?key=`，可选 `catalog.json`），保留反向代理路径前缀，key 做 URL 编码；缺地址 / 缺密钥给提示并返回 `needsPrivate`。
  - `maskRelayOutputUrl`：界面预览只露 key 前 4 位；`isRelayOutputUrl` 供列表打 `Relay` 标签。
- **Store（`src/lib/stores/sourceStore.ts`）**
  - 新增 `addSourceEntry(url, kind='m3u')` 直接加入已确认源（无需先走发现候选）；`restoreDiscoveryEntry` / `restoreSourceEntry` 供撤销按原位置放回（重复 id 幂等）。
- **左栏 UI（`src/lib/components/SourceManager.svelte`）**
  - 发现源「添加」走规范化 + 查重，错误 / 重复保留输入并给提示。
  - 发现源「删除」、已确认源「移除」后结果条出现「撤销」按钮（普通 notice 仍走统一 `.v-banner`，未改全局样式约束）。
  - 新增「Relay 中枢订阅」区块：中枢地址（默认 `http://127.0.0.1:8787`）+ 订阅密钥（password 输入，草稿存本机 `fluxhub.source.relay.v1`，不写入源配置），实时预览打码后的输出地址；本机中枢未放开私网时提示「加入时会自动开启允许私网地址」。
  - 「加入已确认源 / 作为发现源」一键导入；本机 Relay 自动把 `allowPrivate` 置真并在结果条说明；列表里 Relay 输出带 `Relay` 标签；重复导入拦截。
- **验证**
  - `npm run check` 通过（svelte-check 0 errors）；`probe:stores` **154 项 ALL PASS**（新增 11 项：地址规范化、私网判定、Relay 输出拼装 / 编码 / 缺参、打码、标签识别、查重）；`probe:win` **310/310**（R52 标记并入既有 `allowPrivate` / SourceManager 检查）；`probe:pet` 27/27、`probe:playlist`、`probe:sync` 全通过。
  - `windows-shell` **429 passed / 0 failed / 15 ignored**（本轮未改 Rust）。
  - **未做真机 Relay 联调**：需桌面壳 + D 盘 Relay 运行后复核——① 填入中枢地址与订阅密钥，预览地址打码且「加入已确认源」成功；② 本机中枢导入后 `allowPrivate` 自动开启并有提示；③ 刷新并发布能从 Relay 输出拉到频道；④ 发现源添加非法 / 重复地址有提示且不落库；⑤ 删除 / 移除后点「撤销」能原位恢复。
- **版本与安装**：升到 **0.6.132**（`VERSION` 单源同步 10 处清单），`npm run check` / `build:pet` 后重打双壳覆盖安装：`fluxhub.exe`（19,753,472 B，`59564843…56A028C5D`）、`fluxhub-pet.exe`（10,236,928 B，`B2BF710C…37BF78DB`），安装版与产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起、停宿主残留 0。

## 四十八、源管理左栏的效率与 Relay 细节（2026-12-31，R53）

- **背景**：R52 落地后左栏还有几处摩擦：① 用户从 Relay 后台「输出预览 / 订阅密钥」复制的是完整 `/sub/m3u?key=…` 地址，得自己拆中枢地址与 key；② 密钥输入框只能盲填、生成后的完整输出地址没有复制入口（给外部播放器 / 排障时只能手抄）；③ 发现源 + 已确认源列表变长后没有筛选；④ Relay 预览打码但用户仍看不到密码原文核对。
- **纯函数（`src/lib/stores/sourceModel.ts`）**
  - `parseRelayOutputUrl(raw)`：从完整中枢输出地址反解 `{base, key, format, ok}`——支持 `/sub/m3u` 与 `/sub/catalog.json`、反代前缀、编码 key；非 Relay 输出或缺 key 返回 `ok:false` 不误解析。
- **左栏 UI（`SourceManager.svelte`）**
  - 「中枢地址」「订阅密钥」任一栏粘贴完整输出地址即自动拆出地址 + 密钥并落草稿，结果条提示「已从完整输出地址解析出中枢地址与订阅密钥」。
  - 订阅密钥输入框旁新增「显示 / 隐藏」切换（`aria-pressed`），配合打码预览不泄露明文。
  - 新增「复制输出地址」：完整 URL（含 key）写入剪贴板（Clipboard API → textarea + `execCommand` 兜底），结果条以 warn 提醒「含订阅密钥，请勿外传」；失败给手动复制指引。
  - 发现源 / 已确认源上方新增共用筛选框（按地址、类型、`Relay` 标签过滤，支持「清空」）；列表在有数据但无匹配时显示筛选空态，不影响移除撤销的原位置索引（始终按全量配置查找）。
- **验证**
  - `npm run check` 通过（svelte-check 0 errors）；`probe:stores` **157 项 ALL PASS**（R53 新增 3 项：解析完整输出地址本机 m3u / 反代 catalog 编码 key / 非 Relay 与缺 key 不误解析）；`probe:win` **310/310**（R53 标记并入既有 SourceManager 检查）；`probe:pet` 27/27、`probe:playlist`、`probe:sync` 全通过。
  - `windows-shell` **429 passed / 0 failed / 15 ignored**（本轮未改 Rust）。
  - **未做真机复核**：需桌面壳复核——① 粘贴完整输出地址能拆成地址 + key；② 「显示 / 隐藏」与「复制输出地址」在 WebView2 剪贴板下可用；③ 列表筛选含 Relay 标签与无匹配空态；④ 筛选状态下删除 / 撤销仍按原位恢复。
- **版本与安装**：升到 **0.6.133**（`VERSION` 单源同步 10 处清单），`npm run check` / `build:pet` 后重打双壳覆盖安装：`fluxhub.exe`（19,754,496 B，`15FA6A26…CEA8612C`）、`fluxhub-pet.exe`（10,236,416 B，`8929AFA3…25FFCBE5`），安装版与产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起、停宿主残留 0。

## 四十九、已确认源启用 / 优先级与批量开关（2026-12-31，R54）

- **背景**：后端 `SourceEntry` 早就有 `enabled` 与 `priority`（`source_iptv.rs` 刷新只取 `s.enabled`，排序在同分时按 priority 降序），但左栏「已确认源」只显示 `kind + url + 移除`：用户想临时停用某个源只能删掉再重新发现；优先级无法调整；发现源多选开关也没有批量操作入口。
- **Store（`src/lib/stores/sourceStore.ts`）**
  - `toggleSourceEnabled(id)`：已确认源启用 / 停用（保留配置，停用不参与刷新发布，HUD「已配置 N 源」随 `enabledSources` 派生联动）。
  - `setSourcePriority(id, priority)`：优先级 0–100，四舍五入 + 越界收敛（对齐后端校验上限 100）。
  - `setAllDiscoveryEnabled(enabled)` / `setAllSourcesEnabled(enabled)`：批量启用 / 停用。
- **左栏 UI（`SourceManager.svelte`）**
  - 已确认源每行新增启用复选框（停用后地址置灰）、优先级数字输入（`0–100`，非法 / 空值回落原值，越界收敛并回写输入框）与「优先级 0–100，同分时高优先」提示。
  - 发现源与已确认源标题行新增「全部停用 / 全部启用」批量按钮（条目数 > 1 时显示，按当前是否全启用切换文案），操作后结果条汇报条数。
  - 停用的发现源地址同样置灰；筛选、撤销、移除逻辑保持兼容。
- **验证**
  - `npm run check` 通过（svelte-check 0 errors）；`probe:win` **310/310**（R54 标记并入既有 SourceManager 检查）；`probe:stores` 157 项、`probe:pet` 27/27、`probe:playlist`、`probe:sync` 全通过。
  - `windows-shell` **429 passed / 0 failed / 15 ignored**（本轮未改 Rust）。
  - **未做真机复核**：需桌面壳复核——① 停用某源后「刷新并发布」不再拉它，HUD 源数减少；② 调整优先级后刷新排序在验效同分时生效（保存配置值 0–100）；③ 超界（如 150 / -5 / 空）自动收敛回写；④ 批量停用 / 启用按钮文案与结果条条数正确。
- **版本与安装**：升到 **0.6.134**（`VERSION` 单源同步 10 处清单），`npm run check` / `build:pet` 后重打双壳覆盖安装：`fluxhub.exe`（19,755,008 B，`40381901…28A4A7E8`）、`fluxhub-pet.exe`（10,236,416 B，`038D30A4…F70947904`），安装版与产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起、停宿主残留 0。

## 五十、Relay 占位符拦截与候选批量勾选（2026-12-31，R55）

- **背景**：R54 后按「确认 Relay 接口条件」核对源码发现两处可优化：① Relay 后台「输出预览」的复制按钮复制的是占位地址 `http://…/sub/m3u?key=<key>`，FluxHub 此前会把 `<key>` 当真密钥收下，加入后刷新必 401；② 右栏「发现候选」没有批量勾选入口，候选多时只能逐条点。
- **Relay 占位符（`src/lib/stores/sourceModel.ts` + `SourceManager.svelte`）**
  - `parseRelayOutputUrl` 对缺 key / 含 `<` `>` 的占位 key 不再返回可用密钥：仍提取 `base`（与 `format`），占位符场景返回 `placeholder: true`、`ok: false`。
  - 左栏粘贴完整输出地址时：占位符地址自动填入干净的中枢地址并清空旧密钥，结果条 warn 提示「密钥仍是占位符 `<key>`：请填中枢『订阅密钥』页签发的 key」；缺 key 地址同理提示补填。不再把无效 key 写进已确认源 / 发现源。
- **候选批量勾选（`SourceManager.svelte`）**
  - 右栏「发现候选」标题行新增「仅高可信 / 全选 / 清空」三个按钮（高可信数为 0 时禁用仅高可信，已勾选为 0 时禁用清空），仅作用于当前候选集合，刷新确认条数与勾选统计继续沿用 `$sourceSelected`。
- **验证**
  - `npm run check` 通过（svelte-check 0 errors）；`probe:stores` **158 项 ALL PASS**（新增 `<key>` 占位符拦截并保留 base 检查）；`probe:win` **310/310**（R55 标记并入既有 SourceManager 检查）；`probe:pet` 27/27、`probe:playlist`、`probe:sync` 全通过。
  - `windows-shell` **429 passed / 0 failed / 15 ignored**（本轮未改 Rust）。
  - **未做真机复核**：需桌面壳复核——① 粘贴 Relay 输出预览的 `<key>` 占位地址，应只填入中枢地址并提示补 key（不生成输出地址）；② 填入有效 key 后可加入源；③ 候选面板「仅高可信 / 全选 / 清空」与刷新确认条数一致。
- **版本与安装**：升到 **0.6.135**（`VERSION` 单源同步 10 处清单），`npm run check` / `build:pet` 后重打双壳覆盖安装：`fluxhub.exe`（19,755,008 B，`DC4414CB…637B0FCCC4`）、`fluxhub-pet.exe`（10,236,416 B，`F6ABE18F…F0C3C6E95B`），安装版与产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起、停宿主残留 0。

## 五十一、候选筛选与编辑映射撤销（2026-12-31，R56）

- **背景**：① R55 的候选批量勾选没有筛选与可信度概览，候选多时无法先收窄再勾选，且「全选 / 仅高可信」固定作用于全量；② 编辑映射「删」按钮仍是瞬时删除、无撤销，误删已配置的改名 / 隐藏 / 置顶规则无法恢复。
- **右栏发现候选（`SourceManager.svelte`）**
  - 标题行下新增可信度概览「高可信 X · 中 Y · 低 Z；批量勾选作用于当前筛选结果」。
  - 新增候选筛选框（按地址 / 可信度原值 / 中文标签，如 `high` / `高可信`；支持「清空筛选」）；无匹配显示筛选空态。
  - 「仅高可信 / 全选 / 清空」：前两者作用于当前筛选结果并给出结果条条数提示；清空清掉全部勾选；筛选框清空按钮与「清空」勾选按钮文案区分。
- **编辑映射（`sourceStore.ts` + `SourceManager.svelte`）**
  - Store 新增 `restoreChannelEdit(edit, index)`：撤销移除时按原位置放回（重复 key 幂等跳过）。
  - `doDeleteEdit(edit)` 改为快照 + 移除 + 可撤销：结果条带「撤销」，恢复时 `flushSourceConfig` 落盘；编辑中删除仍会重置编辑表单。
- **验证**
  - `npm run check` 通过（svelte-check 0 errors）；`probe:win` **310/310**（R56 标记并入既有 SourceManager 检查）；`probe:stores` 158 项、`probe:pet` 27/27、`probe:playlist`、`probe:sync` 全通过。
  - `windows-shell` **429 passed / 0 failed / 15 ignored**（本轮未改 Rust）。
  - **未做真机复核**：需桌面壳复核——① 候选筛选地址 / 可信度后「仅高可信 / 全选」只改当前筛选集合且结果条条数一致；② 筛选无匹配空态与两处「清空」按钮语义正确；③ 编辑映射删除后点「撤销」能按原位置恢复并重新保存。
- **版本与安装**：升到 **0.6.136**（`VERSION` 单源同步 10 处清单），`npm run check` / `build:pet` 后重打双壳覆盖安装：`fluxhub.exe`（19,756,032 B，`62B1B6A4…EB1B4A68`）、`fluxhub-pet.exe`（10,236,416 B，`8F689215…05FF82`），安装版与产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起、停宿主残留 0。

## 五十二、全面核查与门禁修复（2026-12-31，R57，运行时版本仍 0.6.136）

- **核查范围**：`design/windows/*.md`（desktop-pet / player-interaction / vod / chrono-home / player-engines 及复核文档）、`docs/design-*.md`（source crawl / vod crawl / osd / ai-p0 / voice-key / hls-audio / source-plugin）、本清单 R1–R56 闭环状态、README 基线、前端与桌宠与三套 Rust 工程的全部自动化门禁。
- **设计完成度结论**：**设计文档中的功能项均已落地**，未发现「文档要求但代码缺失」的功能缺口；文档里的剩余「未做/仍未做」均为明确非目标或平台/硬件边界：
  - Windows 主形态非目标：透明洞字面形态、内置示例媒体、NSIS（需网络）、其它候选播放引擎（FFmpeg / Media Foundation / HTML5 / VLC 已取消）、像素回读（Windows 如实为 `null`）、Linux WebKit / Qt6 `nativeMenu`；
  - 明确分期/边界：HLS 逐帧精确对齐、多音轨跟随 `aid`、电影场景 HLS 录制、VOD 追剧/更新提醒/收藏（非目标）、Xtream 真账号实测。
  - 仍需人工真机复核（自动化无法覆盖）：桌宠语音听感/麦克风唤醒与让麦、播放页真按键（K/M/J/L 等）、Relay 中枢运行态联调、物理遥控器实键、真实 Xtream 账号。
- **核查发现的真实门禁缺陷与修复**
  1. `src-tauri/Cargo.toml`：为 Linux-only 示例 `s2d_capture` 增加 `required-features = ["platform-linux"]`，Windows 上 `--tests/--examples` 不再因缺 `s2d` 编译失败。
  2. `host_contract_gate`：播放驱动停用预警断言从旧 `window.confirm(` 同步为当前实现（按钮原地两段式 `pluginConfirm`、`再点一次确认停用`）。
  3. `market_gate`：本机目录源契约由已移除的 `tag src` 改为当前 `{#if e.source === 'local'}` 标记。
  4. `perf_gate`：基线路径断言改用 `Path::ends_with`，修复 Windows 路径反斜杠导致误红。
  5. `s3_remote_gate`：自愈契约移除已废弃 `HOOK_REREG_MS`，改为 `HOOK_HEAL_POLL_MS` / `try_install_hook`（对应 2026-12-26 起「运行中不周期卸载重装」的定案）。
  6. `s9_gate` + `packaging/build-pkg.sh`：版本单源断言跟随 workspace（内核继承根 `Cargo.toml` `[workspace.package]`，构建脚本改从根读取）；启动屏 `fh_show_staged` 断言兼容 rustfmt 多行与尾逗号；`hwdecode` Linux 真跑（依赖 bash 与 `/sys/class/vdec_class`）在非 Unix 上 `ignore`。
  7. 文档与探针基线同步：`README.md` 测试基线更新为 0.6.136 实测值（429 / 14 / 158 / 全集成套件 0 failed）；`probe-windows-contract.mjs` 中 26 处锁定旧 README 数字（413 / 13 / 143）同步为 429 / 14 / 158；`design/windows/desktop-pet.md` 状态行更新（P1 已落地，后续 v0.2–v0.12 + R48–R51 完成）。
- **验证结果（修复后全量）**
  - `npm run check` 0 errors；`probe:win` 310/310、`probe:stores` 158 项、`probe:pet` 27/27、`probe:playlist`、`probe:sync` ALL PASS；`verify:pet-tts-assets` 通过。
  - `fluxhub` 内核库 **349 passed / 0 failed**；全部非 Linux 集成套件（`cargo test --manifest-path src-tauri/Cargo.toml --no-default-features --tests --offline`）**全部 0 failed**（`s9_gate` 1 ignored = Linux 硬解真跑）；`market_gate` 14、`host_contract_gate` 24。
  - `windows-shell` **429 passed / 0 failed / 15 ignored**；`pet-shell` **14 passed / 0 failed**；`cargo check` 双壳 0 warning。
  - 本轮只改测试、打包脚本与文档，未改运行时源码，版本保持 **0.6.136**（已安装双壳与该版本一致）。

## 五十三、Relay 输出「仅直播」开关（2026-12-31，R58）

- **背景**：R57 核对 Relay 接口条件确认 `/sub/m3u` 不带 `kind` 时会导出 live/vod/music 全量；在未做项清单里列为可选优化。FluxHub 是直播源管理，用户可能需要只导入直播流。
- **动作**
  - `sourceModel.ts`：`relayOutputUrl(base, key, format, liveOnly)` 新增第 4 参数，勾选时在 `/sub/m3u?key=…`（或 `catalog.json`）后追加 `&kind=live`；`parseRelayOutputUrl` 识别 `kind=live` 返回可选 `liveOnly: true`（无该参数时不产生额外字段，保持旧深比较兼容）。
  - `SourceManager.svelte`：Relay 中枢订阅区新增「仅直播频道（输出地址追加 kind=live）」复选框；状态进草稿 `fluxhub.source.relay.v1` 的 `liveOnly`（读不到默认 false）；粘贴带 `kind=live` 的完整输出地址时同步勾选；预览 / 打码 / 复制 / 加入已确认源 / 作为发现源全部沿用同一个输出地址；补充说明「默认全量 live/vod/music」。
- **验证**
  - `npm run check` 通过（svelte-check 0 errors）；`probe:stores` **160 项 ALL PASS**（R58 新增 2 项：追加 `kind=live`、解析保留 liveOnly 且普通 URL 为 false）；`probe:win` **310/310**（R58 标记并入既有 SourceManager 检查）；`probe:pet` 27/27、`probe:playlist`、`probe:sync` 全通过；`verify:pet-tts-assets` 通过。
  - `windows-shell` **429 passed / 0 failed / 15 ignored**（本轮未改 Rust 逻辑；只随版本号重编）。
  - **未做真机复核**：需启动 Relay 后勾选「仅直播」→ 输出地址含 `&kind=live` → 刷新并发布只拉回直播流；取消勾选恢复全量；粘贴带 `kind=live` 的输出地址自动勾选；刷新页面后草稿保留勾选状态。
- **版本与安装**：升到 **0.6.137**（`VERSION` 单源同步 10 处清单），`npm run check` / `build:pet` 后重打双壳覆盖安装：`fluxhub.exe`（19,756,032 B，`0DBC720A…BD3CA8ED`）、`fluxhub-pet.exe`（10,236,416 B，`3DFB1CD4…19D93B4C`），安装版与产物 SHA256 一致；8 秒冒烟三进程拉起、停宿主残留 0。

## 五十四、Relay 中枢在线状态 / 频道数探测（2026-12-31，R59）

- **背景**：R57 核对 Relay 接口条件时确认 `/sub/m3u` 返回 `#EXTM3U`（库空也 200 仅头），无 key / 错 key / 吊销 / 过期一律 401 `{"error":"invalid key"}`。此前源管理只能把地址填进源列表等刷新后才知道通不通；未做项清单「Relay 在线状态 / 流数量探测」本轮落地。
- **动作**
  - `windows-shell/src/net_transport.rs`：新增 `count_m3u_entries`（按 `#EXTINF` 行计数）与 `source_relay_probe{url, allowPrivate?}`：走既有 `WinHttpTransport`（8s 超时、4 MiB 上限、SSRF 校验沿用 `allowPrivate`），200 且去 BOM / 空白后以 `#EXTM3U` 开头 → `{ok:true, online:true, status:200, channels, elapsedMs}`；200 非 M3U → `online:false` 并说明「缺少 #EXTM3U」；401/403/404/429 及其他状态给中文原因；超时 / 网络失败统一返回 `online:false` 而非抛错；日志只记 `online/status/channels/elapsedMs`，**不打印含 key 的完整 URL**。
  - `windows-shell/src/main.rs`：`host_command` 新增路由 `"source_relay_probe" => net_transport::source_relay_probe(&args)`。
  - `src/lib/stores/sourceModel.ts`：新增 `RelayProbeReply` 类型与 `relayProbeSummary`（在线 → `中枢在线 · 返回 N 个频道（M ms）`；失败 → `探测失败：<原因>`；无原因按 `HTTP N` / `中枢不可达` 回退；空结果返回空串）。
  - `src/lib/components/SourceManager.svelte`：Relay 操作区新增「探测中枢」按钮（探测中显示「探测中…」并禁用），结果行 `role="status"` 按在线 / 失败着色；探测按当前草稿 + `仅直播` 勾选生成地址并带上 `allowPrivate`；修改草稿 / 保存草稿会清空上次探测结果；**同时修正复制输出地址 / 加入已确认源 / 作为发现源也传 `relayLiveOnly`**（R58 时这三处仍用默认全量地址，与预览不一致）。
  - `src/lib/bridge/index.ts`：预览模式新增 `source_relay_probe` mock 分支（返回在线 3 频道演示）。
- **验证**
  - `npm run check` 通过（svelte-check 0 errors）；`probe:stores` **162 项 ALL PASS**（R59 新增 2 项：在线摘要含频道数与耗时、失败原因 / HTTP 回退 / 不可达 / 空结果）；`probe:win` **313/313**（R59 新增 3 项：路由与日志脱敏、UI + mock + 摘要、复制/加入/预览/探测 4 处均带 `relayLiveOnly`）；`probe:pet` 27/27、`probe:playlist`、`probe:sync`、`verify:pet-tts-assets` 全通过。
  - `windows-shell` **430 passed / 0 failed / 15 ignored**（新增单测 `relay_probe_counts_extinf_and_validates_input`：统计 `#EXTINF` 行 / 空 M3U 为 0 / 缺 url 报错）。
  - **未做真机复核**：需启动 Relay → 填中枢地址与真实 key → 点「探测中枢」应显示「中枢在线 · 返回 N 个频道（M ms）」且 N 与 `/sub/m3u` 条目数一致；错 key 显示「探测失败：HTTP 401：订阅密钥无效、已吊销或已过期」；停止 Relay 显示不可达 / 超时；勾选「仅直播」后探测只计直播条目；修改地址 / 密钥后旧结果消失。
- **版本与安装**：升到 **0.6.138**（`VERSION` 单源同步 10 处清单），`npm run check` / `build:pet` 后重打双壳覆盖安装：`fluxhub.exe`（19,730,944 B，`A180CA08…1C30814B`）、`fluxhub-pet.exe`（10,236,416 B，`F5795688…34EFB80F`），安装版与产物 SHA256 一致；8 秒冒烟三进程拉起、停宿主残留 0。

## 五十五、播放器视频区唤醒 / 跨屏 DPI 主动重报 / 按协议缓存参数 + 两项评估（2026-12-31，R60–R62）

- **背景**：R57 整理未做项清单时，[`design/windows/player-interaction.md`](../design/windows/player-interaction.md) §6 的 3 条候选优化（视频区 hover 控制条淡出、`WM_DPICHANGED` 主动重报、按协议选 mpv 缓存参数）与两条评估项（`set_hit_regions` 无调用方、本地模型并发/摘要）仍在列；本轮逐项处理。
- **R60：视频区鼠标移动唤醒沉浸控制条**
  - 根因：视频画面是 mpv `--wid` 嵌进主窗口的 `STATIC` 子窗口，鼠标消息到不了 DOM；此前泵线程吞掉 `WM_MOUSEMOVE`，沉浸条（顶栏 / 控制条）隐藏后，在视频区上移动鼠标无法唤回，只能靠键盘或把鼠标移到页面边条。
  - 改动 `windows-shell/src/player.rs`：`RawPointer` 新增 `Move`；`pump_once` 把一轮泵里积压的 `WM_MOUSEMOVE` 合并成 1 条（真实鼠标 125–1000Hz，泵 15ms 一轮）；指针 worker 按 `POINTER_WAKE_MIN_MS = 80`（约 12Hz）节流 `emit("player:pointer", {})`，不发任何播放命令；`PlayerView.svelte` 收到 `player:pointer` 调 `wakeChrome()` 唤回并重置 3 秒自动隐藏计时（静止后仍按既有逻辑淡出）。
- **R61：跨屏 DPI 变化（`WM_DPICHANGED`）主动重报**
  - 根因：跨屏 DPI 变化时页面 CSS 矩形可能不变，宿主只靠下一次 `player_area` 才按新 `scale_factor` 换算；等 ResizeObserver / window.resize 碰运气，拖到不同 DPI 显示器时视频子窗可能短暂错位。
  - 改动 `windows-shell/src/main.rs`：`on_window_event` 主窗新增 `tauri::WindowEvent::ScaleFactorChanged`（tao 在 `WM_DPICHANGED` 时派发）→ `engine::emit(window.app_handle(), "player:dpi", {scale})`；`PlayerView.svelte` 收到后 `requestAnimationFrame(() => reportArea(true))` 强制重报（`set_area` 每次现读窗口 `scale_factor()` 换算并移动子窗）。
- **R62：按协议选 mpv 缓存参数**
  - 改动 `windows-shell/src/player.rs`：`push_mpv_network_options(cmd, source: Option<&str>)` 改为按 `cache_tier_for(source)` 分档：`Http`（http/https）维持 `--cache=yes --demuxer-readahead-secs=15 --demuxer-max-bytes=128MiB --demuxer-max-back-bytes=128MiB --audio-buffer=0.4 --network-timeout=15`；`Live`（rtsp/rtsps/rtmp/rtmps/udp/rtp/srt）降为 5s 预读 / 32MiB / 10s 超时（首帧更快）；`None`（本地文件 / `file://` / 未知协议 / 无法判定）不加剧参数、保持 mpv 默认。内嵌 idle 启动按 `url.or(Some(source_url))`、外置窗口按解析后的 `play_url` 分档。
  - 单测：`mpv_network_options_cover_buffer_and_timeout` 扩为三档断言；新增 `pointer_wake_is_throttled_for_video_area_moves`。
- **两项评估（不改运行时）**
  - `set_hit_regions` 调用方：Windows 已实现窗口 region 应用（`applied:true,input_capture:"window-region"`），但 `SetWindowRgn` 会同时裁剪可见区，且 D16 已定案不在原生视频子窗上叠 DOM 穿透层；**结论：前端有意不调用**，命令保留给壳 / 测试 / 未来非视频穿透区，不再是缺口；[`design/windows/README.md`](../design/windows/README.md) §8 与 [`design/windows/player-interaction.md`](../design/windows/player-interaction.md) §6 已同步措辞。
  - 本地模型并发 / 摘要：本机 `llama-server` 单实例 8080（Qwen3-4B，`-np 1` 单槽，单实例是此前显存实测后的定案）；`net_transport` 的 `AI_AUX_MAX_INFLIGHT = 2` 与 `MT_MAX_INFLIGHT = 8` 分桶隔离（aux：摘要 / EPG / 语音语义；mt：译文不互挤）；`ai_summary` 每 `MIN_SEGS = 4` 句定稿触发、窗口 `WINDOW = 12`、超时 `AI_AUX_TIMEOUT_MS = 6000`、缓存键带 `summary-v2` 版本、TTL 7 天，Busy / 超时静默跳过不影响播放。**结论：当前并发与摘要配置合理，保持现状**；若后续要再提摘要/翻译并发，需先评估 `-np` 上调带来的 KV 显存占用与 4K 硬解余量。
- **验证**
  - `npm run check` 通过（svelte-check 0 errors）；`probe:win` **316/316**（R60–R62 新增 3 项：视频区移动唤醒、DPI 事件强制重报、缓存三档）；`probe:stores` 162 项、`probe:pet` 27/27、`probe:playlist`、`probe:sync`、`verify:pet-tts-assets` 全通过。
  - `windows-shell` **431 passed / 0 failed / 15 ignored**（新增 1 条移动节流单测；缓存参数单测扩三档；全量 release 构建通过）。
  - **未做真机复核**：桌面壳起播后在视频区上移动鼠标应唤回控制条、静止 3 秒淡出（点击/双击/滚轮/右键语义不变）；双屏不同缩放比例间拖动主窗，播放中视频子窗不偏位；rtmp/rtsp 源首帧与 HTTP HLS 缓冲档位按预期生效（日志可对照 `play_open` 参数）。
- **版本与安装**：升到 **0.6.139**（`VERSION` 单源同步 10 处清单），`npm run check` / `build:pet` 后重打双壳覆盖安装；随后 `npx --no-install tauri build --bundles msi` 生成 MSI 时 Tauri 对 `fluxhub.exe` 写入 bundle type 信息并重新落盘，已将该产物再次覆盖安装：`fluxhub.exe`（19,729,920 B，`FBA2FEFE…C377D17576`）、`fluxhub-pet.exe`（10,236,928 B，`76DADEE6…70CB839`），安装版与产物 SHA256 一致；8 秒冒烟三进程拉起、停宿主残留 0。

## 五十六、工程流程收尾：MSI 重生成与验收归档（2026-12-31，0.6.139）

- **MSI 重生成**：在 `windows-shell/` 执行 `npx --no-install tauri build --bundles msi`（WiX 3.14.1 本机缓存命中），产出 `windows-shell/target/release/bundle/msi/FluxHub_0.6.139_x64_en-US.msi`（135,049,216 B / 128.79 MiB，SHA256 `77BD288C544A3B6CFCAAE2359B93A2F8A4CB34589BCF35123AD960130A55242B`）；Tauri 打包时对 `fluxhub.exe` 写入 bundle type 信息导致二进制哈希变化，已重新覆盖安装并复核 SHA256 一致（`FBA2FEFE…C377D17576`），8 秒冒烟三进程拉起、停宿主残留 0。
- **验收归档**：新增 [`docs/acceptance-0.6.139-2026-12-31.md`](acceptance-0.6.139-2026-12-31.md)，汇总 0.6.139 的构建产物哈希、自动化门禁实测（`npm run check`、`probe:win` 316/316、`probe:stores` 162、`probe:pet` 27/27、`probe:playlist` / `probe:sync`、`verify:pet-tts-assets`、`windows-shell` 431、`pet-shell` 14、内核库 349 与集成套件 R57 全量口径）、R58–R62 功能证据与 16 组待人工真机验收索引（含 Xtream 真账号与 Linux 平台门禁两项环境边界）及复现命令。
- **提交推送**：`git add -A && git commit`（`3fee42b`，R58–R62）+ `git push origin main`（推送时临时经系统代理 `127.0.0.1:7897`，未改 git 配置）；工作区干净，`main` 与 `origin/main` 同步。

## 五十七、启动关窗竞态修复与验收脚本稳定化（2026-12-31，R63）

- **背景**：跑官方验收驱动 `windows-shell/verify.ps1` 时暴露真问题——`closes within 5s` 失败（`still running after WM_CLOSE, killed`）：主窗刚出现就发 `WM_CLOSE`，主窗消失但进程一直不退。复现定位两处：
  1. **应用侧**：主窗按 `tauri.conf.json` 默认 `visible: true` 在事件循环启动前已可见；此时到达的 `WM_CLOSE` 未走到 tao 的 `CloseRequested`（`api.prevent_close` + `request_exit`），而被默认窗口过程直接销毁窗口 → Tauri 收不到 `Destroyed/CloseRequested`，进程变成无主窗残留。
  2. **验收脚本侧**：tao 的 `Tao Thread Event Target` 也是可见顶层窗口（空标题），主窗尚未显示时 .NET `Process.MainWindowHandle` 可能指到它；脚本原先只等 `MainWindowHandle != 0`，会把 `WM_CLOSE` 发给错误窗口并提前测几何。另 bundle 检查取目录里第一个 `*.msi`，0.6.140 构建后仍显示旧 0.6.139 文件名。
- **改动**
  - `windows-shell/tauri.conf.json`：主窗新增 `"visible": false`。
  - `windows-shell/src/main.rs`：`setup` 只 `set_size(1120x700)`，不再在启动早期 `show`；`.run()` 增加 `tauri::RunEvent::Ready` 分支——事件循环已开始泵消息后 `unminimize + show + set_focus`，此时 `WM_CLOSE` 稳定走 `CloseRequested`；退出清理仍只在 `RunEvent::Exit` 执行。
  - `windows-shell/verify.ps1`：等待主窗改为「`MainWindowHandle != 0` 且 `MainWindowTitle -eq 'FluxHub'`」；bundle 检查取最新 `*.msi`（`Sort-Object LastWriteTime -Descending`）。
  - `scripts/probe-windows-contract.mjs`：新增 R63 静态断言（`visible: false` + `RunEvent::Ready` + `window.show()` + verify 标题等待），并把单实例检查里 `window.is_minimized()` 旧锚点换成 `RunEvent::Ready` + `unminimize`；探针总数 316 → **317**（README 与探针基线同步 317）。
- **验证**
  - `windows-shell/verify.ps1`：**17 pass / 0 fail / 1 unsupported / 0 skipped**（`OK`；unsupported 为 Windows 按设计不支持的 crash reporting）；`window appears` / `client area 1120x700 (logical) 1400x875px at dpi 120` / `closes within 5s exit code 0` / `msi/nsis bundle FluxHub_0.6.140_x64_en-US.msi (128.8 MiB)` 全 PASS。
  - `npm run check` 通过（svelte-check 0 errors）；`probe:win` **317/317**；`probe:stores` 162 项、`probe:pet` 27/27、`probe:playlist`、`probe:sync`、`verify:pet-tts-assets` 全通过；`windows-shell` **431 passed / 0 failed / 15 ignored**。
  - **未做真机复核**：双击启动主窗显示时机与此前无肉眼差异；启动瞬间点关闭不再残留无主窗进程；重复运行 `verify.ps1` 稳定。
- **版本与安装**：升到 **0.6.140**（`VERSION` 单源同步 10 处清单），`npm run check` / `build:pet` 后重打双壳与 MSI 并覆盖安装：`fluxhub.exe`（19,685,376 B，`7A75DF58…218A1A40`）、`fluxhub-pet.exe`（10,236,928 B，`477458E0…78D45C60`）、`FluxHub_0.6.140_x64_en-US.msi`（135,045,120 B，`4DB87626…FDBE15BB9`），安装版与产物 SHA256 一致；8 秒冒烟三进程拉起、`CloseMainWindow` 优雅退出、残留 0。

## 五十八、NSIS 安装包补齐（2026-12-31，R64）

- **背景**：R57 全面核查后整理的工程/设计遗留里，`design/windows/README.md` §6/§8 的「NSIS 安装包（需网络）」是唯一仍可自动产出的交付项；此前因 GitHub 下不动 `nsis-3.13.zip` 只产出 MSI。
- **结果**：经系统代理下载 Tauri 官方 `nsis-3.13.zip` 到 `E:\AI\.cache\nsis-3.13.zip`（2,363,925 B，解压到 `E:\AI\.cache\nsis-3.13\nsis-3.13`），用 `NSISDIR` + `PATH` 指向完整 NSIS 3.13，并在 `windows-shell/` 执行 `npx --no-install tauri build --bundles nsis`，产出：
  - `windows-shell/target/release/bundle/nsis/FluxHub_0.6.140_x64-setup.exe`（104,294,260 B / 99.46 MiB，SHA256 `30B1809064727C8B5BF2E5CD1A0DF888D16ECCC81463D64C3637CF8928B8DEF8`）
- **踩坑与结论（已写进 `design/windows/README.md` §6）**：
  1. 本机 `D:\tools\nsis\share\nsis\Stubs` 只有 `amd64-unicode` 系列，缺 x86 stub；直接 `tauri build --bundles nsis` 会 `reading stub "...zlib-x86-unicode"` 失败。需用完整官方 `nsis-3.13` 目录并设 `NSISDIR`、把它放到 `PATH` 最前（避开 `D:\tools\nsis\bin`）。
  2. 失败重试前要清掉 `windows-shell/target/release/nsis` 残留目录，否则报 `目录不是空的 (os error 145)`。
  3. Tauri 对 exe 的 bundle type 标记：MSI 构建后 `target/release/fluxhub.exe` 为 `7A75DF58…`（与安装目录一致）；NSIS 构建会把 target 内 exe 重标记为 nsis 型（`649800D9…`，同源 0.6.140，仅标记字节不同），MSI 内仍是 `7A75DF58…`。安装目录保持 MSI 版，两份安装包各自自洽。
  4. `tauri.conf.json` 的 `targets` 维持 `["msi"]`（`release.ps1` / `verify.ps1` 均显式 `--bundles msi`，不受影响）；NSIS 按需 `--bundles nsis` 产出。
- **未做项清单（R64 收尾后）**：
  1. 16 组人工真机验收（`docs/acceptance-0.6.139-2026-12-31.md` §4，含 R63 启动瞬间关窗复核与 R64 NSIS 静默安装/卸载实测）；
  2. 真实 Xtream 账号实测（`docs/xtream-golive-checklist-2026-12-26.md` §7.4）；
  3. Linux 平台门禁（`packaging/verify-pkg.sh` / `verify-rpm.sh` / `verify-desktop-install.sh`、`s9_gate` 硬解真跑需 Linux 实机）；
  4. 明确非目标 / 设计边界：透明洞字面形态（已改子窗口方案）、安装包不内置示例媒体、Linux WebKit/Qt6 `nativeMenu` 与 Qt6 `setSubtitle` 不实现、Windows 像素回读 `non_black_ratio`/`misalignment_px` 如实为 null、其它候选播放引擎不接。
