# FluxHub 0.6.46 变更说明：演示画布令牌化收尾 + 手机 390 断点核对

日期：2026-12-19 ｜ 版本：0.6.45 / 0.6.46（0.6.45 为首次构建试装，发现真机长 URL 挤压后修一版并重发 0.6.46）

## 背景

0.6.44 变更说明「已知限制 / 未做」遗留两项：

1. `ReaderDemo` / `SourceManager` / `SubtitleDemo` 里还有零散固定 hex 与带 hex 回落的 `var(--x, #hex)`；
2. 上一集 / 下一集等图标只在桌面核对，未在手机断点截图。

本轮把这两项收尾，并顺手清掉全库剩余的 `var(--x, #hex)` 与裸 px 字号。

## 改动

### 1. `SourceManager.svelte` 全面令牌化

- 删掉 19 处裸 px 字号（11 / 12 / 13 / 18px）→ `var(--fs-*)` 刻度。
- 删掉全部 `var(--x, #hex)` 回落（`--surface-1/2/3`、`--accent`、`--danger`、`--warning`、
  `--text-on-accent`、`--radius-md`）与 `#0B0F15`；改用 `--card-bg` / `--card-border` /
  `--btn-border` / `--track-bg` / `--divider` 与 `--ok-soft|--ok-fg|--warn-soft|--warn-fg|--err-soft|--err-fg`。
- 删掉本地对 `.vhead` / `.v-eyebrow` / `.v-title h3` / `.v-title small` / `.v-hud` / `.v-pill` /
  `.v-pill.ok` / `.v-pill.warn` 的重写，交由 `shell.css` 全局类统一（§7A.3 同一套页头与胶囊）。
  仅保留 `.src .vhead { margin-bottom: 0; }` 的间距收口与局部 `.dot` 圆点。
- 真机窄屏修两处：
  - `.grid` 最小列宽 `360px → 300px`：390 手机内宽 350，360 下限会横向撑破一列；
  - `.url` 补 `flex: 1 1 auto; min-width: 0;`、`.btn` 补 `white-space: nowrap`：
    真机配置里长 URL 会把右侧「删除」挤成竖排两字。

### 2. `SubtitleDemo.svelte` 画布色收进局部变量

- 视频框 `.frame` 属 §8.5 裁定的「内容面」例外（三主题固定深色，不代表色岛），不改色值；
  7 个画布 hex 统一声明为 `.frame` 上的 `--vid-bg-hi / --vid-bg-lo / --vid-edge /
  --vid-ink-dim / --vid-ink / --vid-ink-bright / --vid-accent`，样式规则全部改引用变量。
- pill 的「AI 未译出 · 仅原文」底色文字 `#b9c6d8` 改用 `var(--subtitle-fg-dark)`（主题自适应）。

### 3. `ReaderDemo.svelte` 暖色纸面调色板收口

- `.reader` 新增 `--accent-soft: rgba(201, 143, 60, .16)`、`--hl: #E0A458`、
  `--hl-soft: rgba(224, 164, 88, .22)`（= 旧 `#E0A45838`），颜色值不变；
  `.chapter.active` 与 `.note` 分别改用 `var(--accent-soft)` / `var(--hl-soft)` / `var(--hl)`。
- 修一处文案泄漏：页头副标题原先直接显示「· 进度用 --warning」（令牌名露给用户），已删除。

### 4. 全库剩余遗留

- `PlaybackDeniedNotice.svelte`：去掉 `var(--warn-fg, #E0A458)`、`var(--warn-soft, rgba(...))`、
  `var(--chip-bg, rgba(...))` 回落；圆形标记字色 `#1a1305` → `var(--bg-base)`（与 `CrashNotice` 一致）。
- `PlaylistImport.svelte`：4 处字面量 `10px`（`.prewarn .mark`、`.mi .box`、两处 `kbd`）→ `var(--fs-10)`。

### 5. 探针

`scripts/probe-windows-contract.mjs` 新增 4 项，共 **101 passed / 0 failed**：

- `source manager styles use tokens only`：SourceManager 剥注释后零 hex、零 hex 回落、无裸 px 字号、不重写 `.v-pill` / `.v-eyebrow`；
- `subtitle video frame colors live in --vid-* vars`：7 个变量均有定义且被引用、无属性位置 hex、`#b9c6d8` 已去除；
- `reader palette owns highlight and accent-soft`：三变量存在且 `.note` / `.chapter.active` 引用、无属性位置 hex；
- `remaining fallback hex and bare 10px fonts are gone`：PlaybackDeniedNotice 与 PlaylistImport 的遗留写法清零。

（初版断言误报注释里的 `var(--x, #hex)` 示例，已改为对剥离 CSS 注释后的文本判断。）

## 验证记录

- `npm run check`（`tsc --noEmit` + `vite build`）：通过。
- `node scripts/probe-windows-contract.mjs`：**101 passed / 0 failed**。
- `node scripts/playlist-probe.mjs`：**ALL PASS**。
- Rust（GNU 工具链，`--no-default-features`，Windows 可跑项）：
  - `cargo test --lib`：**305 passed**；
  - `theme_gate` 23 / `host_contract_gate` 9 / `installer_gate` 23 / `s1_core_gate` 6 / `s6_gate` 3 / `shell_gate` 12：全部通过。
  - （`s2d_gate` 需 Linux/X11 的 `x11rb`，Windows 不编译，既有约束。）
- 构建：`release.ps1 -Bump patch -SkipInstall`：0.6.45 → 0.6.46；MSI
  `FluxHub_0.6.46_x64_en-US.msi`（94.52 MiB，SHA-256 `a63f60d332ae91dfc0f46afc1aa963e8e295a68538f7a1ece51424c86a86f0cd`）。
- 安装：`user-install.ps1` 用户级覆盖安装全项 PASS；Explorer 启动 PID 9256，界面底部显示 **v0.6.46**。
- 真机桌面走查（截图归档 `docs/ui-audit-0.6.41/verify-0.6.46/` 01–04）：
  - 源管理：页头 eyebrow 走全局 accent、胶囊走全局 `.v-pill`（「无失效提醒」绿软底 /「已配置 1 源 · 候选 0」中性）、面板与输入框跟随令牌；长 URL 省略、右侧「删除」单行；
  - 双语字幕：视频框仍固定深色、pill 与轨道正常；
  - 阅读器：页头副标题不再出现 `--warning`；批注高亮与当前章淡底正常；
  - 播放列表：空态与「最近导入」两条（标题主行 + 目录次行、行尾「导入」+ ✕、「清空记录」）保持 0.6.44 行为。
- 手机 390×844 断点（Edge CDP 精确设备尺寸，截图 05–08）：
  - `SourceManager` 单列、无横向溢出（`docScroll === 390`）；胶囊与横幅软色正常；
  - `SubtitleDemo` 视频画面 390 宽单列、无溢出；`ReaderDemo` 正文前置、目录/侧栏下移，高亮与当前章正常；
  - `PlaylistImport` 路径行（输入 + 导入）完整不裁切、无横向溢出。
- 主题 B / C 下 Dev 环境复验：`SourceManager` 面板、输入、按钮、胶囊软色随主题切换，不再有旧深色回落；
  `SubtitleDemo` 仅原文 pill（mystery phrase）在 B/C 下可读。

## 已知限制

- `s2d_gate` 仍只能在 Linux/X11 环境运行。
- 手机断点截图由 Vite 开发服务 + Edge CDP 390×844 完成（Tauri 窗口 minWidth 960，真机窗口无法缩到 390）；真机只做桌面 0.6.46 走查。
- 手机截图右侧偶见的圆形小浮标为 Edge 无头截图的瞬时滚动指示，不属于产品界面（真机截图无此物）。
