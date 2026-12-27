# 0.6.95 变更说明（2026-12-25）时间轴「减线」：去格线 / 去短刻度 / 去卡片描边与色条

## 一、需求

用户：「时间轴线条多，乱。」（承接 0.6.92「单屏工作台」重新设计，本次只做轨道区视觉降噪，不改布局结构与任何契约。）

对照 0.6.94 安装版截图（`docs/ui-audit-0.6.41/verify-0.6.95/00-before-0.6.94-dark.png`），轨道区叠了 6 类线：

1. 整点竖线 `.grid-line` 贯穿四轨（被卡片遮住又被间隙切开，形成一段段断线）；
2. 轴底分隔线 + 半小时短刻度 `.half-tick`；
3. 每张卡片左侧 3px 轨道色条 `.card::before`（四轨色条在卡片起点处挤成一列竖线）；
4. 每张卡片全周四边描边：已播实线 / 可预约虚线框 / 正在播 accent 实线；
5. 焦点卡在「正在播」accent 边之外再叠 2px outline（双线框）；
6. 轨道标签列右竖线 + 右栏左竖线（两条贴得很近的竖向分隔线）。

## 二、改动（仅 `src/lib/components/ChronoRail.svelte` 的模板 / 样式 + 探针；script 逻辑与几何零改动）

### 1. 轨道里只留两条「有含义」的长竖线

- 删整点格线与半小时短刻度（含 `halfTicks` 派生）：轴带只保留整点时刻文字（20:00 / 21:00 / 22:00），时刻对位看刻度文字与卡内时段（`20:00–21:00`）；`.axis` 去掉 `border-bottom`。
- 长竖线只剩：「现在」蓝线（`now-line`，2px accent + 「现在」pill）与加入意图后才出现的虚线标记（`intent-marker`，未加入时不渲染）。

### 2. 卡片不画边框：三档纯底色 + 字色/角标分层

- 删 `.card::before` 左侧色条；删已播实线 / 可预约虚线 / 正在播 accent 边。
- 三档底色（三主题令牌）：已播 `--surface-1` + 标题 `--text-2`/时间 `--text-3`；可预约 `--surface-1` + 标题 `--text-1`/「可预约」标 `--text-2`；正在播 `--surface-2` + 角标 `--accent`（进度条只留已播段，轨道底改透明）。悬停（非焦点）统一 `--surface-2`，已播悬停同。
- 焦点只画一圈：`.card.focused { outline: 2px solid var(--accent); outline-offset: 1px; }`，不再叠 `border-color: transparent` 的边。
- 焦点落空格的 `focus-cell` 由虚线框改为纯 `--accent-soft` 圆角块（无描边）。

### 3. 去掉两条相邻的竖向分隔线

- `.track-label` 去 `border-right`（标签列靠留白与轨名/色点区分）；`.side` 去 `border-left`（右栏 `--surface-1` 与轨区 `--bg-base` 的底色差已区分；堆叠态/手机断点仍保留 `border-top` 分隔）。

### 4. 未改（契约与逻辑）

- `chronoModel.ts` 一个常量都不动（`LABEL_W 90` / `QUEUE_W 278` / `TICK_H 26` / `TRACK_H 104` / `AUDIO_TRACK_H 82` / `TRACK_GAP 12` / `FOCUS_STEP_MS`）——卡片位置、宽度、点击落点、焦点格、蓝线位置全部照旧。
- 单时钟 `$effect`、`cardList` 唯一候选集、`ownsKey` 顺序、`activate` 三态、意图只标记、D7/D14、键位文案与帮助面板、图例、页头/控制条结构、右栏焦点详情与意图队列全部未动。
- 样式仍只用令牌与 `--fs-*`，无裸 hex、无 `clamp(`、无 `color-mix(in`。

### 5. 探针

- `scripts/probe-windows-contract.mjs` 新增 1 条 `chrono declutter: no grid lines or ticks, borderless state-tiered cards, single focus ring`（锁：无 `halfTicks`/`half-tick`/`grid-line` 模板与 CSS、无 `.card::before`、无 `border: 1px solid var(--accent);`、三档底色与单圈焦点描边精确串、`axis` 无 `border-bottom`、标签列与右栏样式精确串、无 `border-left: 1px solid var(--divider)`、`focus-cell` 无描边）→ **208 passed / 0 failed**（原 207）。

## 三、验证

- 预览（Chrome headless 1418×922，`src-tauri/assets/index.html`，`.workbuddy/tmp/chrono-clean/shot.py` / `shot_themes.py`）：三主题截图 `verify-0.6.95/01-after-dark-A.png`、`02-after-dark-B.png`、`03-after-light-C.png`。
- 真机（安装版 0.6.95，CDP `Runtime.evaluate` 核对 + `Page.captureScreenshot`；脚本 `.workbuddy/tmp/chrono-clean/real_check.py`，截图 `verify-0.6.95/10-real-0.6.95-dark-A.png`）：
  - `gridLines = 0`、`halfTicks = 0`，轴带刻度 `["20:00","21:00","22:00"]`；
  - 12 张卡（已播 4 / 正在播 4 / 可预约 4）：三种状态 `borderTopWidth = 0px`、`borderTopStyle = none`，`::before` `content = none`；
  - 底色：已播/可预约 `rgb(19,25,35)`（`--surface-1`）、正在播 `rgb(30,39,52)`（`--surface-2`）；
  - 焦点卡：`outlineStyle = solid`、`outlineColor = rgb(66,133,244)`、`borderTopWidth = 0px`（单圈）；
  - `axis` 下边框 0、`.track-label` 右边框 0、`.side` 左边框 0；`.now-line` 1 条、`.intent-marker` 0 条；`.c-progress` 底透明。
- 门禁：`npm run check` PASS（bundle 734.18 kB / gzip 231.17 kB）；`probe:win` **208 / 0**；`probe:playlist` ALL PASS；`release.ps1` 全链（含 `build:pet` 60 KiB、MSI 构建）PASS。

## 四、产物与收尾

- MSI：`FluxHub_0.6.95_x64_en-US.msi` 101.89 MiB（106,835,968 B），SHA-256 `89040039A978527CB28C4AD6AF0A6C915311D8F4F8B1FC091C2ED4916DBEBAF0`。
- 安装 `fluxhub.exe`：30,589,185 B，SHA-256 `276DFB679B59CE244594DE2E600FAB3DCA45D1FB85776785A00CDF84543B9D00`（FileVersion 0.6.95）；`user-install.ps1` 全项通过。
- 收尾：清 User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`、重启 Explorer 后经 Explorer 正常启动（fluxhub PID 46644 / pet PID 27224，`setup ready`，9222 已关闭，无 mpv/ffmpeg 残留）。
