# FluxHub 0.6.44 变更说明

日期：2026-12-19

## 方向

按 `docs/ui-audit.md` 的 **P2（剩余待办）** 收尾：最近导入的管理、旧 WebKit 的 CSS 兼容、图标与错误态文案、控制条主次区分，以及 §8.5 规格空白的裁定落地。

### 1. 最近导入：可删、可清、可过滤、不外带

- **`playlistModel.ts`**
  - 新增 `isHiddenRecentPath(path)`：只检查**目录段**是否以 `.` 开头（`.tmp-verify` 这类仓库内测试临时目录），不拦用户自己的隐藏文件（如 `.m3u` 结尾的文件名）；空路径视为应拦。
  - 新增 `splitPath(path)`：拆成「所在目录 + 文件名」，空态最近导入改为文件名做主行、目录做次行，同名文件一眼可分、长路径不把文件名截掉。
- **`settingsStore.ts`**
  - `cleanRecents(raw)`：去非字符串、trim、去空、去重、上限 5 条，并剔除命中 `isHiddenRecentPath` 的路径；读回 / 迁移旧版 `fluxhub.playlist.recent` 都走同一个函数。
- **`PlaylistImport.svelte`**
  - `remember(p)`：隐藏目录路径直接不记；写入前先去重再前置，仍受 5 条上限约束。
  - 新增 `removeRecent(p)`（行尾 ✕）与 `clearRecents()`（「清空记录」）。
  - 新增 `looksLikeMissingFile(reason)`：导入失败且原因为「文件不存在」类（no such file / os error 2 / 找不到文件 / cannot find the file）时，把该路径从最近记录里**惰性剔除**，避免死记录一直挂在空态上。
  - 模板：最近导入标题行改为「最近导入（点击重新导入）」+ 右侧「清空记录」；每条为「文件名（主）/ 目录（次）」+ 显式「导入」按钮 + 独立 ✕ 移除，不再整行只有一个可点区域。
- **`SettingsView.svelte`**
  - 导出设置时剥掉 `playlist.recents`（本机路径含用户名与目录结构，不外带）。
  - 导入设置时删除对方文件里的 `playlist.recents`，不覆盖本机记录；若剥离后 `playlist` 为空则整组丢弃。
  - `playlist` 其它字段与 `appearance` / `playback` 的合并校验逻辑不变。

### 2. CSS 兼容：移除 `color-mix()` 与 `clamp()`

- **`shell.css`**（A / B / C 三主题各一份显式值）
  - 新增 `--track-bg: var(--surface-3)`（进度 / 音量轨道，表面三级而非文字三级，避免轨道偏亮抢已播蓝条）。
  - 新增 `--accent-soft` / `--accent-edge`：三主题分别 `rgba(66,133,244,.18/.45)`、`rgba(224,164,88,.18/.45)`、`rgba(37,99,235,.16/.45)`，取代旧 WebKit 不支持的 `color-mix(in srgb, …)`。
- **`SettingsView.svelte` / `StateMemoryDemo.svelte` / `ThemeDemo.svelte`**：`color-mix()` 全部改为 `--accent-soft` / `--accent-edge`。
- **`PlayerView.svelte`**：`.seek-track` 与音量轨道改用 `var(--track-bg)`（2 处）。
- **`FluxField.svelte`**：`.canvas` 高度 `clamp(240px, 100vh - 294px, 680px)` 改为 `height: calc(100vh - 294px)` + `min-height: 240px` + `max-height: 680px`（QtWebKit 5.212 不支持 CSS 数学函数，原写法整条 `height` 会退回 auto）。
- **`ChronoRail.svelte`**：`--rail-h` / `--rail-min` / `--rail-max` 的三值 clamp 写法改为 `height` + `min-height` + `max-height`，窄屏媒体查询保留 490px 固定档。

### 3. 图标、错误态文案与控制条主次

- **`App.svelte` 顶栏**：`ⓘ`（视图说明）与 `◐`（主题切换）由字符改为内联 SVG（圆环 + 半填充圆），保留 `aria-label` / `aria-expanded` / `title`。旧 WebKit 不再赌字体是否有这两个字形。
- **`PlayerView.svelte`**
  - 状态 pill 文案 `statusText`：`error ? '出错' : recovering ? '恢复中' : ended ? '已结束' : ready ? '播放中' : '载入中'`。线路全挂 / 解码失败时 `ended` 也会置真，原先把「已结束」挂在错误上会像正常播完；现在错误优先。
  - 空态占位文案区分错误与正常结束：`error ? '无法播放' : '播放结束'`。
  - 控制条：主键（播放 / 暂停）与次键之间加竖分隔（`.acts .play.main + .play::before`，1px × 16px，`--divider`），未到可用状态的次键 `opacity: .5`，避免 5 枚圆键连成一排分不出主次。
- **`ActionIcon.svelte`**
  - 暂停 / 播放：暂停改为两根圆角竖条（`rect`），播放为三角。
  - 快退 / 快进：改为双三角（`⏪` / `⏩` 语义），与「上一集 / 下一集」的单三角 + 竖杠明确区分。
  - 上一集 / 下一集：竖杠 + 单三角，方向相反。

### 4. §8.5 规格裁定与 `FluxField` 收敛

- **`docs/ui-audit.md` §8.5** 由「仍未裁定」改为「裁定（2026-12-19 · 0.6.44）」：
  1. `MarketView` 61 处 hex / 9.5–10px：现状仅 1 处注释内 hex，字号全部走 `--fs-11` 及以上，该条为 0.6.41 快照，**保留为历史记录、不再作为待办**。
  2. `FluxField` 9px 角标与 §7A.6 的 11px 下限：9px 只出现在 `top: -9px` 与内边距，不是字号；§7A.2 的 11px 下限约束字号而非任意 `px`，**不冲突、无需改动**。
  3. 固定 hex「色岛」分两类：`FluxField` 的 `--fx-*` 与 `ReaderDemo` / `SourceManager` / `SubtitleDemo` 的画布色是 §7B.2 给定的「内容面」，**属允许的例外**；同类语义各写各值的零散 hex 要收敛。
- **`FluxField.svelte`**（第 3 条落地）
  - 画布作用域新增派生变量：`--fx-hi: #8fb6ff`（eyebrow / detail 标题，原 #8fb6ff 写了 3 处）、`--fx-btn: #1e2734`、`--fx-btn-edge: #2a3542`、`--fx-btn-ink: #c9d4e0`。
  - `.mc-eyebrow` / `.detail-head` → `var(--fx-hi)`；画布按钮 → `var(--fx-btn)` / `var(--fx-btn-edge)` / `var(--fx-btn-ink)`；`.src-tag` 字色 `#0b0f15` → `var(--fx-deep)`；连线 `stroke="#2A435C"` → `style="stroke: var(--fx-line)"`。
  - 图例圆点不再各自硬编码四色：`.dot.m3u / .dot.local / .dot.book / .dot.xtream` 删除，改为 `LEGEND_SOURCES = Object.keys(SOURCE_HUE)` 循环 + `sourceHue(s)`，与节点角标共用同一张来源色表。

### 5. 探针

- **`scripts/playlist-probe.mjs`**：新增 `isHiddenRecentPath` 7 项断言（仓库内 `.tmp-verify` 拦截、通用隐藏目录、Windows 隐藏目录、普通目录放行、仅文件名放行、隐藏文件名但目录普通放行、空路径拦截）。
- **`scripts/probe-windows-contract.mjs`**：新增 P2 断言 8 项——最近导入可删 / 可清 / 导出剥离、错误终态显示「出错」、组件样式无 `color-mix(in`、视图样式无 `clamp(`（先剥 CSS 注释再判，避免说明文字误报）、顶栏图标为内联 SVG、轨道走 `--track-bg`、控制条快退/快进与上一集/下一集图标区分、`FluxField` 同一语义单值（派生变量 + 图例共用 `SOURCE_HUE`）。

## 验证记录

- `npm run check`（`tsc --noEmit` + `vite build`）：通过。
- `node scripts/probe-windows-contract.mjs`：**97 passed / 0 failed**。
- `node scripts/playlist-probe.mjs`：**ALL PASS**。
- Rust（GNU 工具链，`--no-default-features`，Windows 可跑项）：
  - `cargo test --lib`：**305 passed**；
  - `theme_gate` 23 / `host_contract_gate` 9 / `installer_gate` 23 / `s1_core_gate` 6 / `s6_gate` 3 / `shell_gate` 12：全部通过。
  - （Linux 专属 `s2d_gate` 需要 `x11rb`，Windows 下不编译，属既有约束。）
- 构建：`release.ps1 -Bump patch -SkipInstall` → **0.6.44**（package.json / package-lock / Cargo.toml ×3 / tauri.conf.json / marketModel.ts / Cargo.lock ×2），MSI `FluxHub_0.6.44_x64_en-US.msi`（94.51 MiB，SHA-256 `18767DDE1300C01D859B5204480CEBCE51EB73E0CD536471C1CD044A66FEC40B`）。
- 安装：`user-install.ps1 -Msi …0.6.44…` 用户级覆盖安装全项 PASS（卸载旧 0.6.43 → 覆盖 → exe SHA-256 与 MSI 载荷一致 → 快捷方式 → HKCU 卸载项）；Explorer 启动，进程存活、`boot.log` 正常、持久库回灌 EPG 278 频道 / 15951 节目。
- 真机走查（截图归档 `docs/ui-audit-0.6.41/verify-0.6.44/`）：
  - `01-home.png` 首页正常、`02-flux-field-legend.png` 内容场图例四色与节点角标一致、`03-recent-two.png` / `04-recent-removed.png` 最近导入两条 → 行尾 ✕ 删到一条、`05-topbar-svg.png` 顶栏主题图标为 SVG 半圆；
  - `06-playlist-empty.png` 空态标题层级（文件名主行 + 目录次行）、「清空记录」、每行「导入」+ ✕；
  - `07-playlist-bad-import.png` 导入 `bad-list.m3u` 成功（1 条）；
  - `08-player-error.png` / `09-player-error-head.png` / `10-player-error-controls.png`：页头 pill 显示红色「出错」（非「已结束」）、占位「无法播放」+ URL、banner「当前频道的线路均不可用（已重试并尝试同名备用线路）」在控制条上方；控制条图标为 SVG（暂停双竖条、快退/快进双三角、上一集/下一集竖杠+单三角）且主键右侧有分隔线；
  - 隐藏目录路径 `E:\AI\FluxHub\.tmp-verify\bad-list.m3u` 导入后**未**进入最近导入（按设计过滤）；
  - `11-recents-restored.png`：测后重新导入「中国直播源_合并版.m3u」再换源，最近导入恢复原有两条（合并版 + 我的直播源）、列表回到空态。

## 已知限制 / 未做

- §8.5 第 3 条中 `ReaderDemo` / `SourceManager` / `SubtitleDemo` 的固定 hex 未逐一收敛（裁定为演示画布色例外；本轮只收敛了 `FluxField`）。
- 上一集 / 下一集与快退 / 快进图标只在桌面 1400×900 布局截图核对，未单独在手机断点下截图。
- `s2d_gate` 仍只能在 Linux/X11 环境运行。
