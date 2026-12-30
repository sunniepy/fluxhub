# FluxHub 优化清单（2026-12-29）

> 扫描范围：前端视图与 stores（`src/`）、插件市场（`MarketView.svelte` / `marketModel.ts` / `marketSession.ts`）、桥接与设置同步、播放列表与收藏、Windows 主壳（`windows-shell/`：TTS、播报、AI、日志、下载）、桌宠壳（`pet-shell/`：IPC、离线 TTS、日志）、探针与构建脚本。
>
> 当前基线（2026-12-30，R36 后实测）：`npm run check` 通过（svelte-check 0 errors）；`probe:playlist` ALL PASS；`probe:stores` 143 项 ALL PASS；`probe:pet` 27/27；`probe:win` 309/309；`probe:sync` ALL PASS；`fluxhub` 内核库 349 passed / 0 failed；`market_gate` 14 passed；`windows-shell` 413 passed / 0 failed / 15 ignored（编译 0 warning）；`pet-shell` 13 passed / 0 failed；桌宠 `ipc::tests` 2/2。
>
> 最近提交：`acacc80`（R35）；本清单 R36 一节对应改动仍在工作区，待提交推送。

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
- **版本与安装**：升到 **0.6.115**（`VERSION` 单源同步 10 处清单），`npm run check` 与 `build:pet` 通过后重打两个外壳：`fluxhub.exe`（19,385,856 B，`0C6C86B9…642A525C`）与 `fluxhub-pet.exe`（10,308,096 B，`3E6EF32F…BD721C56`）覆盖安装，安装版与构建产物 SHA256 一致；8 秒冒烟 `fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起，boot.log 有 `[boot] ui first frame painted` 与 `[boot] js` 分段，停宿主后残留 0。
