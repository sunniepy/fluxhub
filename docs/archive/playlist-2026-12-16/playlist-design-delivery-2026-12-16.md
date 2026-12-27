# S5 播放列表界面 · 设计交付说明

> **状态：已于 2026-12-16 实施（见 §6 实现清单）。** 设计稿与截图保持定稿快照，版本仍为 0.6.23。
> 所有截图由 `build/design-preview/*.tpl.html` 套用真实的 `src/theme.css` / `src/shell.css` 令牌，用 Chrome headless 以 1280×800 逻辑尺寸、1.25 倍渲染（输出 1600×1000）；三套主题 A 纯黑沉浸 / B 柔光护眼 / C 浅色清爽各一份。

## 1. 交付物索引

| 稿件 | 截图（`docs/`） | 模板（`build/design-preview/`） | 内容 |
| --- | --- | --- | --- |
| 主稿 · 三区工作台 | `design-playlist-{A,B,C}-2026-12-16.png` | `playlist-mockup.tpl.html` | 单行页头、160px 分组栏、两行式列表、定高详情条 |
| 状态与交互 | `design-playlist-states-{A,B,C}-2026-12-16.png` | `playlist-states.tpl.html` | 8 面板：无源态、搜索无命中、解析失败/条目截断、导入被拒（解析器停用）、中窄屏 768–1023、手机 <768、菜单与清空确认、解析中 |
| 边界与上下文 | `design-playlist-edges-{A,B,C}-2026-12-16.png` | `playlist-edges.tpl.html` | 8 面板：无分组源、分组上下文、搜索叠加分组、无标题/4 位序号、长标题详情条（定稿现行）、被拒（宿主）、不可达（起播后）、联动落地 |
| 详情条两态 | `design-playlist-detailbar-{A,B,C}-2026-12-16.png` | `playlist-detailbar.tpl.html` | 选中态；未选中态仅显示 `#—` |
| hover / focus | `design-playlist-{hover,focus}-{A,B,C}-2026-12-16.png` | `playlist-hover.tpl.html` / `playlist-focus.tpl.html` | 悬停层级、焦点环与 Tab 顺序 |

## 2. 定稿参数（摘要）

- **断点**：≥1024 三区常驻；768–1023 分组收进下拉、行高 56、详情条按需出现；<768 行高 60、隐藏分组芯片、选中行原地展开。主窗最小宽 960 落在中档，分组下拉是真实会用到的布局。
- **尺寸**：分组栏 160px；序号列 28px（容纳 4 位数）；列表行 `min-height: 52`；详情条 `min-height: 66`；列表容器 `scrollbar-gutter: stable`。
- **列表**：两行式（标题行 + 等宽 URL）；虚拟滚动按首行实测高度；播放队列按完整筛选结果写入。
- **长标题**：取现行——详情条标题 1 行省略（`title` 悬停看全文）+ 地址最多 2 行（全文可「复制地址」），高度锁 66；变体（标题 2 行 + 地址 1 行）弃用。
- **超宽屏**：不设最大内容宽度，主区满宽（与壳层除调试壳 `.debug` 1120 外的约定一致）；若 2560 实测扫视困难，纯 CSS 加 `max-width` 可回退。
- **层级**：全屏唯一实心主按钮在详情条；选中行按钮描边高亮；行内按钮统一「播放」；首版只标「上次」（accent 描边徽标），「在播」列为 v1.1 预留不画。非选中的行，行内按钮静止时隐藏（`opacity: 0` + `pointer-events: none`，72px 列占位保留、仍在 Tab 序里），悬停 / `:focus-within` / 选中时显示（「在播」预留同样显示），触屏 `@media (hover: none)` 常显；详情条未选中态保持只显示 `#—`，不借机加播放按钮。
- **队列条数**：不新增常驻指示器；仅播放按钮 tooltip「播放（队列 n 条）」+ 列表下方既有说明行 + 外置形态起播提示。
- **主题**：只用语义令牌，无硬编码色值；字号 11 / 12 / 14 / 18；圆角 6 / 8 / 12。

## 3. 跨视图与插件关联

### 3.1 总览

| 对象 | 关联 | 共享的接口 / 状态 | 对设计的约束 |
| --- | --- | --- | --- |
| 内置播放页 `PlayerView` | **强** | `playQueue`（当前筛选结果 + 下标） | 详情条「播放」＝以筛选结果建队列；队列条数要可感知 |
| 调试壳 | **强** | `play_open`、`playbackDenied` | 被拒文案与提示条只有一份（宿主原文 + 主区顶部） |
| 设置 `SettingsView` | **强** | `playback.mode`、`appearance.theme`、`appearance.textScale` | 输出菜单读写同一键；字号 120/150% 必须撑开行高 |
| 插件市场 · `com.fluxhub.core.mpv` | **强** | 停用后 `play_open` 返回 `E_PLAY_DRIVER_DISABLED` | 页头预告条 + 被拒提示条两级 |
| 插件市场 · `com.fluxhub.core.m3u` | 强（补拦截后） | 停用后宿主 `m3u_import` 拒绝解析 | 导入区内联错误条 + 去启用（states 08） |
| 插件市场 · 其它 | 弱 / 无 | `core.theme-*` 只投令牌；`core.list-single`、`core.keyboard` 不接管 | 不假设它们对列表生效 |
| 时间轴 / 内容场 | 无 | `intentQueue` 只在二者之间传递 | 不画联动 |
| 节目单 EPG | 无（留口子） | 仅 `tvg-id`（解析存为 `item.id`）↔ `channel_id` | 首版不画 |
| 状态记忆 | 无 | 五域 `HomeFocus / FluxWeights / GraphView / Player / Sidebar` | 「上次」不落盘就只是会话态 |
| 双语字幕 / 阅读器 | 无 | 仅共享令牌、字号档位、焦点规范 | — |

### 3.2 强关联细目

**1）内置播放页 `PlayerView`**

- `PlaylistImport.svelte` 在「内置播放」起播时调用 `setPlayQueue(items, pos)`：`items` 是当前筛选（分组 + 搜索 + 排序）后的**完整结果**，不是可见窗口。
- `PlayerView.svelte` 的上一集 / 下一集只读 `playQueue`（`peekQueueStep(±1)` + `stepQueueIndex(±1)`），没有队列就置灰，不假装能切。
- `App.svelte` 的 `closePlayer()`（Esc / 返回）与 `player:closed` 事件都会 `clearPlayQueue()`；`PlaylistImport` 清空列表时也已调用 `clearPlayQueue()`，实施时保留。
- `beforePlayer` 初始值是 `'playlist'`；从播放页返回落回进入前的视图，默认就是播放列表。
- 设计落点（定稿）：详情条「播放」旁不新增常驻队列控件，只用 tooltip「播放（队列 n 条）」+ 保留列表下方既有说明行与外置形态起播提示（内置形态整屏切走，notice 看不到，不依赖它）。「在播」首版不做：内置模式回来时已 `player:closed`，外置窗口路径（`embedded:false`）宿主不推 opened/closed 事件，要做需改 Rust；首版只保留「上次」，按 URL 记入会话级 store（不落盘，列表本身不跨启动保留）。

**2）调试壳**

- 与播放列表共用 `play_open`。任一入口失败都把宿主原因写进 `playbackDenied`（`denyPlayback(reason)`），由 `<main>` 顶部的 `<PlaybackDeniedNotice>` 统一渲染，文案来自宿主 `playback_admission()`：「播放引擎已停用：请在 设置 → 插件 中重新启用播放驱动」，按钮「去设置 → 插件」。
- 设计落点：edges 06。播放列表自身不写被拒文案、不预置禁用态、不重复第二条错误条。

**3）设置**

- `playback.mode`（内置页面 / 独立窗口）是默认输出形态，列表「输出」菜单与设置页读写同一项；「记住为默认」即写该键，不再另存副本。
- `appearance.theme` 是三主题来源。
- `appearance.textScale` = 1 / 1.2 / 1.5，改写 `--fs-zoom` → `--fs-*` 全部按比例放大；原先 `height: 52 / 66` 定高必然裁字。**本轮已拍板：改 `min-height`，虚拟滚动按首行实测高度，具体数值实施时实测再定**（edges 08 示意 52 → ≈76、66 → ≈96）。
- 「最近导入」现存于散键 `fluxhub.playlist.recent`（localStorage，5 条），未进唯一设置键 `fluxhub.settings.v1`，备份 / 同步 / 重置覆盖不到；重做时建议迁入 settings。

**4）插件市场**

- `com.fluxhub.core.mpv` 是唯一播放驱动；停用后 `play_open` 返回 `E_PLAY_DRIVER_DISABLED`。**本轮新增**：页头预告条（`warn-soft / warn-fg`，文案「播放驱动已停用，起播会失败」+「去启用」跳 设置 → 插件），点播后仍由全局提示条给出宿主原文，两者并存不重复。
- `com.fluxhub.core.m3u`：市场简介与现有导入卡文案都写「解析复用 com.fluxhub.core.m3u」，但宿主 `m3u_import` 直接调 Rust `core_m3u::parse_m3u`，不查注册表启停——停用它导入照常。**定稿（A 宿主补拦截）**：`m3u_import` 入口加准入检查，与 `playback_admission()` 同思路按注册表启用集判定（按 `source_provider` seam 找，不写死 id）；停用返回「M3U 解析器已停用：请在 设置 → 插件 中重新启用「M3U 源提供器」」。前端在导入区显示内联错误条（照抄宿主原文 + 「去启用」「重试」），**不**复用 `playbackDenied` 全局提示条（那是播放专用）；导入按钮不预置禁用态；路径与「最近导入」保留。市场卡片补一句「停用后无法导入新列表」。已落 states 08。代价：动 Rust 一处守卫 + 单测/门禁，突破 §6「仅前端」边界。
- `core.theme-a/b/c` 只投令牌（列表零硬编码色值已满足）；`core.list-single`（单列 / 分页）、`core.keyboard`（键位映射）不接管播放列表。

### 3.3 无数据关联

- **时间轴 / 内容场**：`intentQueue` 只在二者之间传意图卡；`FluxField` 数据里的 `source: 'm3u'` 只是演示标签。
- **节目单 EPG**：独立的 `epg_import` / `epgStore`，没有播放入口。唯一接口是 `tvg-id`：`core_m3u` 把它存成 `item.id`，EPG 节目有 `channel_id`；现在没接，首版不画。
- **状态记忆**：五域里没有播放列表域；`PlaylistImport` 的 `lastPlayed` 是组件 `$state`，切走视图重挂载即失、不跨启动。
- **双语字幕 / 阅读器**：数据独立（字幕走播放页，阅读器有自己的 theme / fontScale），只共享壳层令牌与焦点规范。
- **主题**：只换令牌；A / B / C 已逐张核对对比度与层级。

### 3.4 由关联落到设计的规则

1. **失败分三类**：`play_open` 被拒（驱动停用）= 宿主拒绝 → 主区顶部全局提示条、文案照抄宿主、卡片内静默（edges 06）；起播后失败 = 不可达 → 卡片内非模态错误条（重试 / 复制地址 / ✕，Esc 关闭、成功即消、多条折叠）（edges 07）；`m3u_import` 被拒（解析器停用）→ 导入区内联错误条 + 去启用 / 重试（states 08），不复用全局播放提示条。
2. **页头预告条**：`core.mpv` 停用时常驻于卡片顶部（页头之下、工具条之上），「去启用」直达设置 → 插件。已落 edges 08。
3. **字号**：行与详情条用 `min-height`；虚拟滚动按实测行高；120% / 150% 纳入验收。已落 edges 08。
4. **清空列表**必须保留 `clearPlayQueue()`，与关播同源。
5. **输出形态**只读写 `settings.playback.mode`。
6. **「最近导入」**若保留，写入 `fluxhub.settings.v1`。
7. **「在播」**列为 v1.1 预留；首版只保留「上次」——按 URL 记入会话级 store，导入新列表 / 清空列表时清除，不落盘。
8. **队列条数**：不新增常驻控件；tooltip + 既有说明行 + 外置起播提示。

### 3.5 不在首版范围的口子

- EPG 按 `tvg-id` 在列表行显示「正在播：…」。

## 4. 本轮拍板记录

| 议题 | 结论 | 落点 |
| --- | --- | --- |
| 字号 120% / 150% | 行与详情条改 `min-height`，虚拟滚动按实测行高，数值实测再定 | edges 08、§3.2.3 |
| 驱动停用页头提示条 | 加（首版） | edges 08、§3.2.4 |
| 错误面板 | 从原「反馈态」拆为 **06 被拒（宿主）** 与 **07 不可达（起播后）**，复制回执并入 07 | edges 06 / 07 |
| 边界稿布局 | 6 面板 3×2 改为 8 面板 4×2；新增 08「联动落地」 | `playlist-edges.tpl.html` |
| 非选中行按钮 | **默认隐藏**（opacity + pointer-events，占位可聚焦），hover / focus-within / 选中显示（在播预留同样显示），触屏常显；详情条未选中态不加播放按钮 | §2、主稿、hover 稿、focus 稿（静止隐藏态均已补画） |
| `com.fluxhub.core.m3u` | **A 宿主补拦截**：`m3u_import` 准入检查 + 导入区内联错误条（去启用 / 重试），不复用全局播放提示条 | states 08、§3.2.4、§6 |
| 状态稿布局 | 7 面板（上排 3×sp4、下排 4×sp3）改为 8 面板 4×2 均分；新增 08「导入被拒 · 解析器已停用」 | `playlist-states.tpl.html` |
| 详情条长标题 | 取**现行**（标题 1 行 + 地址最多 2 行，高度锁 66）；变体弃用 | edges 05 |
| 超宽屏 | **不设最大宽度**，维持主区满宽；2560 实测扫视困难再纯 CSS 回退 | §2（无视觉改动） |
| 「在播」 | **首版不做**，只保留「上次」；落点＝会话级 store（按 URL、不落盘），各稿移除「在播」徽标与「重播」 | 全部稿件、§3.2.1 |
| 队列条数 | **不新增常驻控件**：tooltip「播放（队列 n 条）」+ 既有说明行 + 外置起播提示 | §2、§3.2.1（无视觉改动） |

## 5. 待拍板（已清空）

原 6 条待定项全部拍板：第 3 条（行内按钮默认隐藏）、第 4 条（`core.m3u` 宿主补拦截）与其余 4 条（长标题现行 / 超宽屏不限宽 / 只留「上次」/ 队列条数仅 tooltip）均见 §4，无遗留。

## 6. 实施记录（2026-12-16 已落地）

原定边界（全部照此实施）：

- 前端为主：重写 `src/lib/components/PlaylistImport.svelte`；把筛选 / 排序 / 可见窗口计算抽到 `src/lib/stores/playlistModel.ts`（纯函数，node 单测）；「上次」放会话级 `src/lib/stores/playlistSession.ts`（`writable`，按 URL 记，不落盘）。不做「在播」、不加限宽、不加队列常驻控件。
- **一处宿主守卫（已拍板，§3.2.4）**：`src-tauri/src/shell/host_api.rs` 的 `m3u_import` 入口按注册表启用集拦截已停用的 `com.fluxhub.core.m3u`，返回上述宿主原文并补单测 / 门禁断言；`play_open`、`playQueue` 语义不变，不改 IPC 列表。
- 门禁保留断言字符串：`readAsDataURL`、`base64`、`fileName`、`ondrop`、`ondragover`、`denyPlayback(reason)`。
- 验证：`npm run check`、`host_contract_gate`、`theme_gate`、`probe:win`、`probe:sync`，并补 playlist 门禁断言；A / B / C 三主题在 1120×760 与窄屏下截图对照。

### 6.1 实际改动文件

| 文件 | 改动 |
| --- | --- |
| `src/lib/stores/playlistModel.ts`（新） | 纯模型：`splitTerms` / `filterItems` / `groupHits` / `sortItems` / `buildPlaylistView` / `visibleWindow` / `highlightParts` / `titleIsUrl` / `itemInitial` / `baseName` |
| `src/lib/stores/playlistSession.ts`（新） | 会话级 `lastPlayed`（`writable`，按 URL 记，不落盘）+ `setLastPlayed` / `clearLastPlayed` |
| `src/lib/components/PlaylistImport.svelte`（重写） | 三区工作台、虚拟滚动、详情条、分组/排序/输出菜单、清空确认、驱动停用预告条、三类失败呈现、窄屏退让、`.pbtn` 静止隐藏 |
| `src/lib/stores/settingsStore.ts` | `AppSettings.playlist.recents` + `cleanRecents`；旧散键 `fluxhub.playlist.recent` 迁入 `settings.v1`（含已存在 v1 但无 playlist 分支时的补迁回写） |
| `src/App.svelte` | `goSettingsPlugins()`（切到设置并滚到 `#grp-plugin`），注入 `PlaylistImport.onGoPlugins` 与 `PlaybackDeniedNotice.onGoSettings` |
| `src/lib/components/MarketView.svelte` | `com.fluxhub.core.m3u` 卡片补「停用后无法导入新列表，已导入的仍可播。」 |
| `src-tauri/src/plugins/core_m3u.rs` | 新增 `pub const PLUGIN_ID`（manifest 同文件，命令层不写死 id） |
| `src-tauri/src/shell/host_api.rs` | 新增 `m3u_admission()`（`with_registry` 读启用集）；`m3u_import` 入口拦截；既有测试加存储锁；新增 `m3u_import_rejects_when_parser_plugin_disabled` |
| `scripts/playlist-probe.mjs`（新）+ `package.json` | `npm run probe:playlist`：模型与会话态 node 单测（全通过） |
| `src-tauri/tests/host_contract_gate.rs` | 追加 3 条 playlist 门禁：三层拆分与门禁字面量、`recents` 迁移、`m3u_import` 准入链路与内联回退 |

### 6.2 与定稿的差异说明

- `m3u_admission` 的解析器身份取 `core_m3u::PLUGIN_ID` 常量而非「按 `source_provider` seam 动态找」：目录里另有 `local_file`、`s4_tvbox` 等同样声明该 seam 的 provider，动态挑会在停用任一时误伤；单常量与 manifest 同文件，不构成命令层硬编码。

### 6.3 验证结果

- `npm run check`：通过（bundle 486.08 kB / gzip 151.90 kB）。
- `npm run probe:playlist`：ALL PASS；`npm run probe:sync`：ALL PASS；`npm run probe:win`：20/20。
- Rust（Windows GNU 工具链 + `--no-default-features`，见下）：`cargo test --lib` 301 passed / 0 failed（含新增 `m3u_import_rejects_when_parser_plugin_disabled`）；`host_contract_gate` 22 passed / 0 failed（+3）；`theme_gate` 10 passed / 0 failed。
  - 本机 `platform-linux` 默认特性在 Windows 上会拉入仅 unix 的 `libc`（`s2d/ffi.rs`），故用 `--no-default-features` 跑内核与门禁。
- 真界面截图（`build/design-preview/ui-shots/`）：A / B / C 1120×760、B 900×760（分组收进下拉）、A 390×844（手机选中行原地展开、详情条隐藏）与设计稿一致。

### 6.4 复核补正（20:50，对照各稿逐条核查后）

| 对照稿 | 原实现问题 | 补正 |
| --- | --- | --- |
| detailbar 稿 | 「点击列表空白处取消选中」不可达（`$effect` 总是强制落回第一条，未选中态只有 0 命中时出现） | 加 `deselected` 标记：点 `.rows` 空白处清空选中（详情条回到 `#—`、高度不跳）；筛选 / 搜索 / 排序 / 导入 / 清空 / 点行才重新自动落回第一条 |
| focus 稿 | 「搜索框按 ↓ 直接进入列表并选中第一条命中」未实现 | 搜索框 `ArrowDown` → `enterRows()`：回到顶部、选中第一条命中并聚焦首行 |
| edges 01（无分组源） | 页头胶囊缺 `encoding`（稿为 `sample.m3u · utf-8 · 6 条`） | `groups ≤ 1` 时胶囊补 `encoding`，有侧栏时仍由侧栏 `.src` 承担 |
| edges 04（无标题） | 详情条把 `title === url` 的条目显示两遍（标题行 + 地址行） | 详情条同步 `titleIsUrl` 分支：标题位用等宽弱化样式显示地址一次，不再重复第二行 |
| states 06（输出菜单） | 菜单缺少「记住为默认」说明；且排序 / 输出 / 分组三个菜单可同时展开 | 菜单内补说明文案（`min-width 232`）；三个菜单互斥（`toggleMenu`），打开任一菜单或按 `/` 时收起其它菜单与清空确认框 |
| hover 稿 | 搜索框 / 路径框 hover 未转 `--card-border-strong` | `.sbox:hover` / `.path:hover` 补描边加强（focus 仍转 accent） |
| states 07 / 交互 | 手机展开行的「复制地址」双击会冒泡触发整行 `dblclick` 起播；拖入移过子元素时 `dragleave` 会闪 | 行 `dblclick` 忽略落在按钮上的事件；`.drop > * { pointer-events: none }` 消抖；复制回执按钮补 `aria-live="polite"`；`data.warning` 补 `title` 全文 |

验证：`npm run check` 通过（487.17 kB / gzip 152.18 kB，无 Svelte 告警）；`probe:playlist`、`probe:sync` ALL PASS；`probe:win` 20/20；`host_contract_gate` 22/22（复跑）；`s5_gate / market_gate / s2f_gate / shell_gate / state_memory_gate / selftest_gate` 共 42 passed；`cargo test --lib` 301 passed；`cargo clippy --no-default-features --lib` 退出 0（27 条均为存量告警，新代码未引入）。另注：`cargo fmt --check` 在整个仓库范围内本就不通过（大量存量文件），与本次改动无关。

### 6.5 全量集成测试盘点（21:00，Windows + GNU 工具链）

`cargo test --offline --no-default-features` 一次性跑全仓时，`crash_gate / crash_hook_gate / render_api_gate / first_frame_gate / audio_gate / attached_gate / s2d_capture` 无法编译（Unix-only 的 `shell::s2d` / `x11rb`）——与本次改动无关的存量平台差异，因此改为逐套点名运行：

- 通过：`chrono_gate`(11) `flux_field_gate`(13) `g23pro_gate`(9) `installer_gate`(9) `player_gate`(11) `s1_core_gate`(23) `s2e_gate`(13) `s3_feedback_gate`(15) `s3_input_gate`(15) `s3_remote_gate`(3) `s6_gate`(6) `s7_gate`(15) `s8_gate`(12) `s9_gate`(26) `surface_gate`(15) `surface_plan_gate`(12)；连同先前已过的 `host_contract_gate`(22) `theme_gate`(10) `s5_gate`(14) `market_gate`(3) `s2f_gate`(9) `shell_gate`(4) `state_memory_gate`(3) `selftest_gate`(9) 与 `--lib`(301)，合计 **601 passed / 0 failed**。
- 平台性失败（存量，非本次）：`s3_script_gate`(9 失败) 与 `s4_gate` 的 7 个 tvbox 用例报 `quickjs script host is unix-only`；`perf_gate::debug_and_release_baselines_never_share_a_file` 在 Windows 上因路径分隔符 `\` 匹配不到 `docs/perf-baseline.json` 而失败。三处均与播放列表 / `m3u_import` 无交集。
- `cargo fmt --check` 全仓存量不通过（存量文件未格式化），未对全仓格式化。

### 6.6 稿面收尾（focus 稿行静止态）

`build/design-preview/playlist-focus.tpl.html` 的行内按钮补成与主稿 / hover 稿一致的静止隐藏规则：`.pbtn { opacity: 0; pointer-events: none; transition: opacity 120ms }`，`.row.on / .row.kf-row / .row:hover / .row:focus-within` 显示，`@media (hover: none)` 常显；左下注释同步补「行内按钮：静止隐藏、保留列占位、仍在 Tab 序」一段。重渲 `focus-{A,B,C}.html` 与 `focus-{A,B,C}.png`，并覆盖 `docs/design-playlist-focus-{A,B,C}-2026-12-16.png`（1600×1000）。卡 A 首行（行聚焦）仍显形，作为 focus 态下的显形示例；其余行按钮隐藏、列占位不塌。

### 6.7 安装版键鼠走查（21:20，0.6.24 实机）

用 Win32 `SendInput` / `SetCursorPos` 对已安装的 `C:/Program Files\FluxHub\fluxhub.exe`（0.6.24，窗口 1500×920 物理像素）做了一轮真实点击与键盘输入，测试列表 `%TEMP%\fluxhub-e2e.m3u`（12 条 / 3 分组 / 含 1 条无标题条目）：

- 通过：侧栏进入播放列表（无源态 + 最近导入）、路径框输入 + Enter 导入、点击行切换选中、详情条复制地址（出现 1.6s「已复制 ✓」）、`/` 聚焦搜索、`cctv` 4 条命中 + 中文「 新闻」空格 AND 命中 1 条高亮、搜索框 `↓` 进入列表取首条、排序「按名称 A→Z」（选中项保留、详情显示 `原始 #n`）、侧栏分组「卫视」（5 条、零命中分组置灰）、点列表空白取消选中（`#—`）、输出菜单含说明文案、Esc 收菜单/收确认框、清空确认的取消与清空、最近导入点击重导、换源、不存在路径的导入失败（内联错误条 + 重试）、停用 M3U 源提供器后导入被宿主拒绝（原文 + 去启用/重试）、「去启用」跳设置并滚到 `#grp-plugin`、重开后经最近导入恢复、停用 MPV 播放引擎的确认弹窗与播放列表页头「驱动停用」预告条 +「去启用」跳转、重新启用恢复。
- 发现的实现缺陷（已修源码，**尚未进入已安装的 0.6.24**）：`.banner .msg { flex: 1 1 160px }` 在纵向错误条 `.banner.col` 里变成高度基线 160px，导致解析失败 / 解析器停用的内联错误条被撑到约 186 逻辑像素高，把「最近导入」挤出卡片与视口；补 `.banner.col .msg { flex: none; }` 后 `npm run check` 通过（488.24 kB / gzip 152.37 kB），待下一版发布带入。
- 观察（未改）：输出菜单选中「内置页面 / 独立窗口」后菜单不自动收起（分组、排序菜单会收起；若是有意方便接着勾「记住为默认」则保持现状）。
- 走查留下的数据：`settings.v1.playlist.recents` 首位多了 `C://Users//Guoguo//AppData//Local//Temp//fluxhub-e2e.m3u`（`//` 来自 Git Bash 参数路径转换，宿主与解析器正常接受），临时文件在 `%TEMP%\fluxhub-e2e.m3u`；M3U 源提供器、MPV 播放引擎、输出形态均已还原，测试实例优雅退出、`boot.log` 有「关库」、无残留进程。截图存 `build/design-preview/ui-shots/e2e-*.png`。
