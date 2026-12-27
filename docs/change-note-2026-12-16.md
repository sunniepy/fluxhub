# FluxHub 更新日志 · 0.6.24（2026-12-16）

主题：**左栏「播放列表」从一张导入卡升级为三区工作台**；同时补上解析器停用时的拦截闭环，并把 0.6.23 工作树里未发布的插件市场三项修复一并带上。

---

## 1. 概要

| 项 | 变更前 | 变更后 |
| --- | --- | --- |
| 播放列表页 | 单张导入卡 + 固定上限列表 | 分组栏 / 搜索排序工具条 / 虚拟滚动列表 / 底部详情条 三区工作台 |
| 大数据量列表 | 渲染上限 200 条 | 虚拟滚动（按实测行高切可见窗口），全量可滚动 |
| 搜索 | 子串匹配 | 空白分词 AND 匹配，命中片段高亮；IME 组合输入期间不抖动 |
| 「上次」 | 无 | 会话级标记（按 URL，退出即失，不落盘） |
| 最近导入 | 旧散键 `fluxhub.playlist.recent` | 迁入 `settings.v1` 的 `playlist.recents`（去重 / trim / 上限 5） |
| 解析器停用 | 停用后导入仍能正常解析 | 宿主 `m3u_import` 入口拦截，返回指路原文；导入区内联错误条 +「去启用」/「重试」 |
| 插件市场 | §32 三项修复只在工作树 | 随 0.6.24 一并发布（见 §6） |
| 安装包 | 0.6.23 | **0.6.24**（MSI 55.75 MiB，桌面 / 开始菜单快捷方式已重建） |

---

## 2. 播放列表三区工作台（`PlaylistImport.svelte` 重写）

- **三区布局**：≥1024 时左侧分组栏 160px 常驻（分组 ≤ 1 个时收起，源信息移到页头胶囊）；768–1023 分组收进工具条下拉；<768 手机行高 60、选中行原地展开动作、隐藏底部详情条。
- **工具条**：搜索框（`/` 聚焦，搜索框按 `↓` 直接进入列表并选中第一条命中）、命中计数、分组 / 排序 / 输出菜单互斥（打开一个自动收起其它与清空确认）。
- **排序**：原始顺序 / 按名称 A→Z（`zh-Hans-CN` locale）/ 按分组；有搜索时分组栏按命中数稳定排序，0 命中项保留位置。
- **列表行**：序号 + 首字母/台标 + 标题（两行式，标题即地址时只示等宽地址一行）+「上次」/ 分组 chip；行内「播放」按钮**静止隐藏**（保留列宽占位，选中 / 行悬停 / 行聚焦 / 触屏常显）。
- **详情条**：选中项的 `#位置`、标题（或地址）、分组、`原始 #n`（与当前位置不同时显示）、地址、复制地址 / 播放；点列表空白处可取消选中（回到 `#—` 且高度不跳）。
- **虚拟滚动**：根据实测首行高度切可见窗口，上下用占位 padding 撑起滚动条；`scrollbar-gutter: stable` 防止出现/消失滚动条时抖动。
- **三类失败分开呈现**：
  - `play_open` 被拒（播放驱动停用等）→ 仍走全局被拒提示条，卡片内保持静默；
  - 起播后不可达（外置窗口 `player:error`）→ 卡片内非模态错误条：重试 / 复制地址（1.6s「已复制 ✓」回执）/ ✕；
  - `m3u_import` 被拒（解析器停用）→ 导入区内联错误条：去启用 / 重试。
- **驱动停用预告**：检测到当前输出形态的播放驱动被停用时，页头提前提示「播放驱动已停用，起播会失败」并给「去启用」。
- **导入过程**：拖拽（`.drop` 整块可点、可键盘操作，子元素不抢事件）、路径输入回车或点导入、文件选择；超过 3 秒显示「解析中…」与取消；`importSeq` 防并发导入串台；`readAsDataURL` / `base64` 通路与门禁字面量保留。
- **无障碍**：行可聚焦、Enter/Space 选中、按钮 `aria-live` 回执、菜单 `role="menu"` / `menuitemcheckbox`、错误条 `role="alert"`。
- **窗口 / 字号**：行 `min-height: 52px`、详情条 `min-height: 66px`，120% / 150% 字号下按实测高度重算窗口。

## 3. 模型 / 会话 / 视图分层

- 新增 **`src/lib/stores/playlistModel.ts`**（纯函数，不依赖 Svelte / DOM / 桥）：`splitTerms`、`filterItems`、`groupHits`、`sortItems`、`buildPlaylistView`、`visibleWindow`、`highlightParts`、`titleIsUrl`、`itemInitial`、`baseName`。
- 新增 **`src/lib/stores/playlistSession.ts`**：会话级 `lastPlayed`（`writable`，按 URL 记），导入新列表 / 换源 / 清空时同步 `clearLastPlayed()`。
- 视图只经模型计算筛选 / 排序 / 可见窗口，不在模板里另写一套；`playlistSession` 不落盘、不走宿主。

## 4. 设置：最近导入迁入 `settings.v1`

- `AppSettings` 新增 `playlist: { recents: [] }`，`cleanRecents` 负责字符串、trim、去重、上限 5。
- 旧散键 `fluxhub.playlist.recent` 的迁移只在 `settingsStore.ts` 一处：首次读取时迁入并回写；已存在 `settings.v1` 但缺 `playlist` 分支且新键为空时也会补迁并回写。
- 视图只读写 `$settings.playlist.recents`，不再碰旧键；随设置同步一起走。

## 5. 宿主 `m3u_import` 准入拦截 + 市场文案 + 跳转

- `src-tauri/src/shell/host_api.rs`：新增 `m3u_admission()`（`with_registry` 读注册表启用集，与播放准入同源）；`m3u_import` 入口在解析之前拦截已停用的解析器，返回原文：`M3U 解析器已停用：请在 设置 → 插件 中重新启用「M3U 源提供器」`。
- `src-tauri/src/plugins/core_m3u.rs`：新增 `pub const PLUGIN_ID`（与 manifest 同文件，命令层不写死 id 字面量）。
- 新增单测 `m3u_import_rejects_when_parser_plugin_disabled`：正常导入 → 停用 `com.fluxhub.core.m3u` → `m3u_import` 被拒且含恢复路径原文 → 重新启用后恢复。
- `MarketView.svelte`：`com.fluxhub.core.m3u` 卡片补「停用后无法导入新列表，已导入的仍可播。」
- `App.svelte`：新增 `goSettingsPlugins()`（切到设置并滚到 `#grp-plugin`），同时注入播放列表的内联错误条与全局播放被拒提示条。
- `play_open`、`playQueue` 语义不变，未改 IPC 命令列表。

## 6. 随 0.6.24 一并发布：0.6.23 工作树的插件市场三项修复（§32）

0.6.23 装完后对插件市场做了一轮评审，三项修复当时留在工作树未发版，本次随 0.6.24 一起带上：

- **`on_unload` 资源回收**：`Plugin` trait 增默认空实现；`Registry::uninstall` 走「停用 → `on_unload` → 清配置 → 撤插槽 → 移除」，`disable/enable` 不触发。
- **卸载确认补全**：`plugin_scan_all` 增 `slots` / `seams`；确认条列出插件 ID、影响服务/插槽、依赖方、让出的权限、不可撤销；卸载成功落「已卸载」恢复条，可一键重装。
- **ED25519 双轨验签**：`TrustedVerifier` 支持 `ed25519:<128hex>` 内置公钥验签曲线 + `sha256:` 兼容旧包 + `unsigned` 标记；宿主三处安装入口切到 `TrustedVerifier`。

## 7. 验证

- 前端：`npm run check` 通过、无 Svelte 告警；`npm run probe:playlist` 78 条断言 ALL PASS；`npm run probe:sync` ALL PASS；`npm run probe:win` 20/20。
- Rust：`host_contract_gate` 22/22（新增 3 条播放列表门禁：三层拆分与门禁字面量、`recents` 迁移、`m3u_import` 准入与内联回退）；`theme_gate` 10/10；`cargo test --lib` 301 passed；逐套跑其余跨平台集成测试连同上述合计 **601 passed / 0 failed**。
- 平台性存量失败（与本次无关）：Windows 上 `s3_script_gate` / `s4_gate` tvbox 用例依赖 Unix-only 的 QuickJS、`perf_gate` 一条断言受 Windows 路径分隔符影响、`s2d` / `x11rb` 相关用例编不过；`cargo fmt --check` 全仓存量不通过。
- 真机截图：A/B/C 三主题 1120×760、B 900×760（分组下拉）、A 390×844（手机选中行展开）与定稿一致；另补画主稿 / hover / focus 稿的行按钮静止隐藏态并重渲归档。
- 安装版启动冒烟：两次冷启动无报错（`boot.log` 仅 3 行正常启动日志、窗口正常渲染、优雅退出留「关库」）。

## 8. 发布信息

- 版本：`0.6.24`（`package.json`、`package-lock.json`、三份 `Cargo.toml`、`tauri.conf.json`、`marketModel.ts` 同步）。
- 安装包：`windows-shell/target/release/bundle/msi/FluxHub_0.6.24_x64_en-US.msi`，55.75 MiB，sha256 `cbb104a65f7137cc22342d16…`。
- 发布脚本 `windows-shell/release.ps1` 14 项校验全 PASS：旧 0.6.23 卸载干净（剩余 0）、ARP `DisplayVersion=0.6.24`、安装 exe 哈希 == MSI payload == 本次构建、`tools/mpv/mpv.exe` 在位、桌面 / 开始菜单快捷方式重建并指向 `C:\Program Files\FluxHub\fluxhub.exe`、卸载快捷方式指向 `msiexec.exe`。
- 桌面：`C:\Users\Public\Desktop\FluxHub.lnk`；开始菜单：`C:\ProgramData\Microsoft\Windows\Start Menu\Programs\FluxHub\FluxHub.lnk`。
- 报告：仓库根 `release-report.json`。

## 9. 已知边界 / 与设计稿的差异

- `m3u_admission` 的解析器身份取 `core_m3u::PLUGIN_ID` 单一常量，而非「按 `source_provider` seam 动态找」——目录里另有 `local_file`、`s4_tvbox` 等同样声明该 seam 的 provider，动态挑会在停用任一时误伤导入。
- 首版不做「在播」行内标记、不加内容限宽、不加队列常驻控件；「上次」只活一次进程，退出即失。
- 设计归档（`docs/archive/playlist-2026-12-16/`）保留完整定稿与实施记录；实现验收截图在 `build/design-preview/ui-shots/`。
