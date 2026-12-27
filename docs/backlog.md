# 待办：下一轮

> 只记「已经确认、有证据、但这一轮没做」的事。做完就删掉并把结论写进对应交付文档。

## 已关闭

- **P1 · 内容场节点挤右下且重叠**（2026-12-09 关闭）：根因是视图写死 1000×1000 画布 + 语义半径当像素 + 分页节点扎堆。
  已改为「语义布局 / 屏幕放置」两层 + 扇区轮转分页，新增 3 条门禁（两两 gap ≥ 16px、不压主卡、两档视口），
  结论见 `docs/s11-delivery.md` §10、细节见 `docs/flux-field-layout.md`。
- **B · 性能第一步 / 第二步（启动）**：基线 + 采样钩子 + 启动分段打点，见 `docs/perf-baseline.md`。
- **C · 崩溃上报**：内核 + 信号/panic 钩子 + 前端提示，见 `docs/crash-report.md`。
- **P2 · 时间轴稳态**（2026-12-10 关闭）：**没有按原计划改 rAF**——先量出 `ppm≈3.13 px/min`，
  蓝线约 19 秒才走 1 像素；rAF 每帧推 transform 会把 60 次无意义写入变成 125 次，方向反了。
  改成 `next_wake_ms` 边界驱动（1 像素 / 整分 / 卡片相位），唤醒 3600 次/时 → 约 225 次/时。
  帧时间无可测改善（idle p95 14→16），收益是少做无用响应式失效，不是帧率。
  见 `docs/perf-baseline.md` §7、`docs/chrono-rail-delivery.md` §10。
  内容场「布局一次算」实际已由 `$derived(layoutFit(...))` 满足，无需再动。
- **「双击桌面图标没反应」**（2026-12-10 关闭，**真因是 KYSEC 执行控制**）：二进制被标成
  `exectl=unknown`，Peony → `sh -c` 拉起时没有授权令牌 → 弹窗 35s 超时 → `execve` 返回 `EACCES`。
  `kysec_set -n exectl -v trusted` 一条命令解决（普通用户即可，标签按路径记、升级不掉），
  已封装进 `scripts/install-local.sh`。见 `docs/s9-packaging.md` §6.13。
  下面两条是同期一并修掉的真问题，但都不是拦路的那一个：
- **启动体感**：不是启动失败，是**窗口 5–6 秒后才 map**——
  `show_all` 挂在 load-changed FINISHED 上，冷启动 `dom-ready` 5.19s + map→可见 1.1s。
  改成两段加载（1KB 启动屏先画、立刻 map，再换真页面）：窗口可见 **2.45s → 0.70s（热）/ 0.81s（冷）**，
  `dom-ready` 也顺带从 2.7s 降到 1.03s。同时更正一条错前提：**本机有 GPU**（hisi-dpu-drm），
  之前「无 /dev/dri」是开发沙箱私有 /dev 造成的误判。见 `docs/perf-baseline.md` §6.3 更正 + §6.6。
- **「桌面点击出来窗口但黑屏」**（2026-12-10 关闭）：根因是 `/dev/dri` 存在时 WebKit 走 GPU 合成，
  hisi-dpu 上「首帧回调正常但不提交上屏」。已改成**无条件**关合成（`FLUXHUB_COMPOSITING=1` 留逃生门）。
  第三次复验不再用终端跑，而是用 `xdotool` 在桌面图标位置**真双击**（与用户操作同一条事件链）：
  284ms map / `dom-ready` 775ms / `first-paint` 1103ms、界面完整、截图 `docs/desktop-dblclick-ok.png`。
  另附「用户自助判定表」（看 `boot.log` 停在哪一层）。见 `docs/perf-baseline.md` §6.8。
  同期查清「`fluxhub_ui` / `fluxhub-ui` 双名并存」并非写错（安装脚本装两份、包内只装下划线那份），
  真问题只是本机 `StartupWMClass` 与 `Exec` basename 不一致 → 新增门禁锁一致性。

## P2 · release 口径复核（2026-12-10 **已完成**）

四处改动全部落地：基线按 profile 分文件（`docs/perf-baseline{,.release}.json`）、
release 上限改用实测 `min × 6`（废掉没量过的 `0.25`）、`perf-probe.sh` 支持
`FH_PERF_PROFILE` / `FH_PERF_DISPLAY` + `FH_PERF_ALLOW_DESKTOP`（真机 :0 需二次确认）、
基线带 `machine` 指纹。release 实测比 debug 快 8–65 倍，release 下四条门禁全绿。

顺带修掉方案里没写到的丢数据路径：`perf_report.py` 原先「跳过比对」后仍落盘，
换后端跑一次就把另一后端的基线覆盖了；现在只有 `--update` 或文件不存在才写，并有门禁盯着。

**一处判据被实测推翻**：原定「真机 p95 ≤ Xvfb 的 1/2」不成立——真机 `@2x` 要画 4 倍像素，
实测只慢 6%–31%（按每像素算反而更快）。正确口径是分文件、不跨后端比。
详见 `docs/perf-baseline.md` §2.1 / §3.3 / §3.4 / §4。

## P3 · Windows 壳（**已定 A**，**2026-12-10 按决定搁置**）

方案见 `docs/p3-windows-acceptance.md`：已确定按 **A（Tauri 2 + WebView2）** 推进，A′ 仅作退路。

本轮把 Linux 侧能做的都做完并跑通：`fluxhub_selftest` bin（无 `platform-linux` 依赖，
两平台同一条命令、输出固定 JSON）+ 4 条门禁（语义 / 形状冻结 / 字节级可重复 / 白名单可用）。
等价口径已更正为**只有六项允许不同**（`arch`、`os`、`platform`、`renderer`、`state_dir`、
`capabilities.crash_report`），白名单唯一来源是 `scripts/selftest_diff.py` 的 `ALLOWED`；
早先文档写的「三个字段」是错的，按那个比第一台 Windows 机就会满屏假差异。
另新增 `windows-shell/verify.ps1`（一条命令跑完 11 项矩阵并出 JSON）与
`.github/workflows/windows-shell.yml`（无机器时的 CI 退路）。
预修 `icon.ico` 缺失、`state_dir()` 落 `%TEMP%`、未知命令文案与「播放未实现」混同。

**真卡点仍是需要一台 Windows 机或 CI**，不是代码问题。到了那台机器上：
`powershell -ExecutionPolicy Bypass -File windows-shell\verify.ps1`，
把 `verify-selftest.json` 拿回 Linux 跑 `python3 scripts/selftest_diff.py` 看退出码。
`verify.ps1` 本机没有 PowerShell，**一行都没实跑过**——第一次跑失败请贴输出。

## 播放解码 / 多显示器 / 休眠唤醒（2026-12-10）

**已关闭（都在真机 `:0` 上复现并修掉，Xvfb/CI 一条都照不出来）**：

- **真桌面画不出来**：不是 `/dev/shm` 沙箱限制（那只解释了「为什么在 agent 沙箱里裸 mpv 也黑」），
  产品路径的真因是 `vo=gpu` 不认 `--wid`——帧进 GPU 后台缓冲、mpv 另开自己的顶层窗口。
  wid 兜底路径现在把任何带 gpu 的 vo 收敛成 `x11`，真机复验 `vo_current=x11`、
  `hwdec_current=vaapi-copy`、首帧 183–428ms、0 丢帧。
- **窗口一被 WM 收进 frame 就判「已关闭」**：`alive()` 原来要求「还在 root 的直接子窗口里」，
  有 WM 时窗口 reparent 后必然不满足 ⇒ 播放器 0.3s 自行退出（mpv 被拆掉）。
  改判 `map_state != UNMAPPED`。
- **`misalignment_px=818.35`（真机恒错位）**：三个叠加——没写 `WM_NORMAL_HINTS`
  （WM 按自己策略摆）、`screen_geometry()` 非 attached 时返回相对父窗口坐标（reparent 后恒 0,0）、
  `_NET_FRAME_EXTENTS` 的 `left,right,top,bottom` 顺序读错（差一个 76px 标题栏）。
  修完 `misalignment_px=0.00`，并新增 `REPORT window_id` / `window_requested` / `window_absolute`。
- **首帧回读偶发 `BadMatch`**（连跑 3 次栽 1 次）：WM reparent 中间态窗口短暂不可视图。
  `capture()` 按「等回 viewable 再重试」处理，`play()` 先 `wait_settled(800ms)`。
- **多显示器摆放**：原来按整屏并集居中，双屏时窗口正好劈在接缝上。新增
  `shell/s2d/monitor.rs`（RandR 1.5 monitor 列表 + 指针位置，取包含指针且面积最小的一块），
  虚拟双屏实测：指针在右屏 → 窗口整块落在右屏，在左屏 → 落左屏，单屏行为不变，错位均 0.00px。

**整机休眠唤醒：已验（2026-12-10，真挂起 78s）**。`scripts/suspend-wake-check.sh` 在真机上跑通，
`verdict=PASS PASS=8 FAIL=0 SKIP=0`：进程存活、窗口 `IsViewable`、窗口两帧都非黑白且有 18.7 万像素差、
`audio-pts=51.150s`、崩溃记录 0→0。证据在 `docs/suspend-wake/`。

- **这次跑出来的第一件事是门禁自己在骗人**，三处已修（否则「黑屏」会被判成通过）：
  1. `hwdec-current` 读到字面量 `none` 时，`[ -n ]` 判空照样给 ✓——现在 `none` 记 SKIP；
  2. 唤醒后截 **root** 图量亮度，桌面把分数撑到 0.68，播放器实际全黑也看不出来——
     现在抓窗口自身像素，且要求「两帧都非黑 + 有像素差」（只看像素差会把「彩条→黑屏」判成「在动」）；
  3. 素材 10s 却采样 60s，采样点落在 EOF 之后，mpv 属性全空，门禁把「已经播完了」判成「仍正常」——
     现在有 ffmpeg 就用 `-stream_loop -c copy` 合成够长素材，并给 ffmpeg 加 `-nostdin`
     （`bash < file` 时它会吃掉脚本剩余内容）。
- **无 `/dev/dri` 的机器**（本机就是）：默认渲染路由起不了首帧（卡在 `X11 snapshot`），
  脚本自动置 `FLUXHUB_ALLOW_SOFTWARE_GL=1` 并声明「链路验收，不是 GPU/硬解验收」。
  因此本机 `hwdec-current=no` 是正确值，硬解能力本身仍未验。

**新发现（未修，属播放器行为）**：唤醒后**不是无缝续播**。OSD 证据：挂起前 ~10.0s →
唤醒后 2s 时 4.566s（回跳 ~5.5s）→ 再 2s 后 7.120s（2 秒推进 2.55 秒，在追赶），
`dropped_frames=613`，60s 采样点音频时钟 51.150s（未挂起对照 60.218s）。
怀疑是 ao 重开后时钟重基（video 跟 audio 走），需要一次单独定位；用户观感是「跳回几秒」。

**仍未验（下一步就这三条）**：

- **显示器休眠（DPMS）/ 输出重配**：本 X server 无 DPMS 扩展，`xrandr --output --off`
  与 `--fb` 都被 `BadMatch (RRSetScreenSize)` 拒绝 ⇒ **不可验**，不是没做。
- **真两块物理屏 / 混合 DPI / 热插拔**：本机只有一块 96dpi 屏；虚拟双屏只覆盖坐标与摆放。
- **出声**：「音频时钟有没有走」已验（`audio_pts_after_4s` = 4.139 / 4.132 / 4.153，与墙钟同步）；
  早先读到 0.086s 是**播放器被 `alive()` 提前判死**的副作用，不是音频问题。
  要断言「能听见」仍得按 `docs/s9-packaging.md` §6.11 的两跳 RMS 口径重测。

结论与实测数字见 `docs/decode-chain.md` §4–§7。

## P4 · 高分屏 / 超宽屏的内容场容量

`page_capacity` 上限 9 与 `fit_scale` 下限 0.3 只在 1120×760 / 1400×900 两档软光栅下验过；
2560 宽未实测。200% DPI 已用真机 `:0` 验过一档（`viewport=1120x760@2`，设备像素 2240×1520，
`docs/perf-ui-baseline.release.json`），渲染正常、p95 只比 @1x 离屏高 6%–31%。
「关合成后 p95 失效」那个坑已由「基线按 profile + 后端分文件」堵掉（`docs/perf-baseline.md` §2.1）。

## P5 · 播放列表导入（2026-12-10 已落地，含一个真缺陷）

需求是「别再让我手敲 URL」。落成 `shell/playlist.rs`（宿主侧：读盘 / 判编码 / 上限 / 分组统计）
+ `host_api::m3u_import` + `src/lib/components/PlaylistImport.svelte`，解析复用
`plugins::core_m3u::parse_m3u`，没有第二份 EXTINF 实现。

**实测缺陷（会误导用户的那种）**：`parse_attrs` 直接对整个 `body` 找 `=`，
而 `body` 是 `-1 group-title="央视",CCTV-1` 这种形态——首个属性的 key 被拼成
`-1 group-title`，于是 `group` 恒 `None`。界面表现是**整列「未分组」**，
用户会以为自己的列表没写分组。修法：先按最后一个 `,` 切出标题、再解析属性段；
补两条回归锁住「属性在时长后面」与「引号内逗号」两个常见写法。

**编码**：本项目不为一个转码拉编码表 crate（离线构建），走系统 `iconv`
（GB18030→UTF-8）；`iconv` 不在或失败时降有损解码 + 明写警告，不静默乱码。
`detect_gbk` 是启发式（连续双字节高位字节占比），所以 `gbkDetected` 只是「疑似」，最终以 `encoding` 为准。

**验收**：31 条库单测口径里新增 7 条（`playlist::tests` 5 + `core_m3u::attr_tests` 2）；
全量 `cargo test --offline` 41 目标 714 passed / 0 failed；Xvfb `:94` 真导入真起播出画
（`docs/playlist-import.png` / `docs/playlist-playback.png`）。

**拖拽导入（2026-12-11 落地）**：WebKit 的 `File` 对象**拿不到真实路径**（安全沙箱），
所以拖拽不能复用 `path` 通路。改为：前端 `FileReader.readAsDataURL` 取 base64 →
`m3u_import` 新增 `base64 + fileName` 入参 → 后端新增 `playlist::decode_base64`
（手写 ~25 行、无新依赖）解码出**原始字节** → 复用 `playlist::from_bytes`。
**关键**：必须把字节交给后端判定编码，前端读成文本会让 GBK 列表乱码——这正是本项目
专门修过的坑。`from_bytes` 补了字节上限（base64 分支绕过了 `import_path` 的 `meta.len()`
检查）。命令表不变（`m3u_import` 加分支，不是新命令），selftest/bridge 基线零改动。

**未做**：系统文件选择器（WebKit 壳取不到真路径，拖拽是其可行替代）、
网络 URL 列表直导（仍走 CLI）、列表持久化（不落库）。

## P6 · UI 核查与壳体令牌化（2026-12-10）

用户口径：「对照本目录设计技术文档，进行 UI 核查和设计、改进」。完整报告 `docs/ui-audit.md`。

**核心发现**：壳体和视图是两套语言——壳体浅色演示页 + 10 tab，视图一半浅色一半已按 §7B 深色；
`theme.css` 的令牌只有「主题」视图自己用。量化：464 处硬编码颜色 / 200 个值，字号最小 9px，
无顶栏/左导航/底栏，无焦点环，主题不跨视图生效，窗口 1120×760 落在规格「平板带」。

**处置**：新增 `src/shell.css` 语义令牌桥 + 焦点环/动效降级/等宽数字；按 §7A.3 重建 `App.svelte`；
`themeStore.ts` 收敛为唯一主题写入点；5 个浅色视图接令牌；窗口按屏算 1280×800。

**实测缺陷（本轮揪出来的）**

- `pxPerMin(trackW)` 的入参是「轨内容区宽」（已排除 278 队列栏），公式却再减一次 278
  → ppm 偏小 38%，卡片被压窄、文字互糊。改为传「整行宽」。
- 卡片 `left` 含负偏移且 `.track-lane` 没裁切 → 卡片压在左侧「直播/点播」标签列上。
- `ReaderDemo` 把 `--ink`（#2B2A28）写在根节点，页头标题深字压深底 → 几乎不可见。
- `ChronoRail` / `FluxField` 的全局 keydown 抢走左导航的 ↓/Enter（「点了导航没反应，
  反而开始播放节目」）。加 `ownsKey()` 作用域闸。
- `.shell` 单列没写 `minmax(0,1fr)`：主区超宽内容撑开网格，顶栏右端被推出窗口。

**未修**：`--text-3` 在 A/C 只有 4.10/3.61:1，是规格内部冲突（§7.1 定值 vs §7A.6 阈值），
动令牌会与内核表 + `theme_gate` 不一致 → 需规格侧先裁定；`MarketView` 9.5/10px 同理（§661 明文）；
平板/手机骨架、跨内容全局搜索、EPG 空态文案未做。

## P7 · 播放页/控制条插件化装配（2026-12-10 已落地，4 个真 bug）

**目标**：播放页与控制条由插件 manifest 装配，宿主不硬编码。

**关键发现（排查结论）**：内核插槽机制一直是**活的**——`slots.rs` 有白名单/仲裁/`when` 求值，
`core.mpv` 早已声明 `play_engine` + `control_action`，`core.list-single` 声明 `view`；
但**前端一次都没消费过**（无 `types/slots.ts`、无渲染器），宿主桥也没有解析命令。
所以这是「接通空转的机制」，不是从零造插件系统。

**落地**：`host_api::slots_resolve` + `is_known_slot()`；`types/slots.ts`（与内核逐字同序）；
`slotStore.ts`（3s 缓存 + 失效）；`slotRegistry.ts` + `SlotHost.svelte`（查不到组件显式报错）；
`PlayerView` 控制条按钮改由 `control_action` 渲染；`playerContext` store 承载运行时状态；
`player:opened` 带 `component/plugin`，由 `view_contribution("player")` 从插槽取。

**实测揪出的 4 个真缺陷**

- manifest 写简写 `"control_action"` → 只注册 1 条 `payload=None` 的贡献，控制条渲染成一个圆点。
  改逐条完整对象 + `priority` 定序（50/40/30/20/10，正好 5 条不触发浮层）。
- `⏸⏪⏩⏮⏭` 在 WebKitGTK 上缺字形 → 5 个豆腐块。改内联 SVG（`ActionIcon.svelte`）。
- 进度条「占位但不可见」：① 轨道用 `--divider`（A 主题 #1A212C）与底色 #0B0F15 几乎同色；
  ② 换 `--text-3` 后窄的音量条能画、宽的进度条整条不绘制（原生 range 在 WebKitGTK 的行为）。
  最终弃用原生 range，自绘 track/fill/thumb，pointer 拖动松手才 seek，支持 ←/→。
- `.player` grid 4 行（中间留给 `{#if}` banner）但正常态只有 3 个子元素 → 控制条落进 `1fr` 行，
  跑到窗口正中间压在视频上。改固定 3 行 + banner 绝对定位浮层。

**未验 / 已知不一致**

- ~~全屏：Xvfb 无 WM 导致尺寸不变~~ → **已验（2026-12-10）**：Xvfb :95 + ukui-kwin_x11 真实 WM，
  按 F 走应用自身路径，窗口 1280×800 → 1920×1080，`_NET_WM_STATE` 置 `FULLSCREEN`，可逆，播放中出画。
  详见 `docs/player-slot.md` §5A。教训：验证全屏必须在视频播放途中取样，别在 EOF 后（9s 测试片）。
- 多音轨/多字幕切换：测试素材只有 1 音轨、无字幕，下拉不出现，该路径未被真正走到。
- `skeleton_panel`：内核 `SINGLE_OCCUPY` 有它、`SLOT_WHITELIST` 没有 → 「能被仲裁、无法被合法声明」。
  前端类型用 `string` 规避，未改内核（属既有问题）。
- `contributes.views`：`register_manifest` 只处理 `slots`，`views: [{id, slot}]` 声明了没人读。
- 边界：`component` 是字符串 id，组件必须已在 `slotRegistry.ts` 注册；插件自带新组件需要
  「插件包内含 JS + 前端加载器」，本轮没做，也不假装做到。

详见 `docs/player-slot.md`，证据 `docs/player-slot/*.png`。

## P8 · 设置区缺失与三层边界（2026-12-10 方案已出，未实现）

**核查结论**：规格 §7.2/§7A.3 未定义设置区，代码里也没有。现状是 5 个散落 `localStorage` 键
（`fluxhub.theme` / `fluxhub.player.mode` / `fluxhub.reader.theme` / `fluxhub.playlist.recent` /
`fluxhub.state.snapshot.v1`）+ 1 项无持久化（界面密度，`ThemeDemo` 局部 `$state`，刷新即丢），
设置散在 4 个视图（播放列表=播放形态、主题=主题/密度、插件市场=启停、调试壳=测试片），
主题有 3 处重复入口（顶栏 ◐ / 底栏 A·B·C / 主题页）。

**两个内核能力空转**：
- `config_schema`（`manifest.rs:38`）只做类型白名单校验（`manifest.rs:267`），无默认值合并、
  无读取、无写入、无表单 → 插件配置实际靠插件自己写死 ns（`plugins/translate.rs:70`），宿主不知情。
- `kv(ns,key)` API 完整（`storage.rs:165+`），但 `Storage` **只有 `open_in_memory()`**（`storage.rs:107`），
  全仓零 db 路径；`epg_import` 每次新建内存库（`host_api.rs:296`）——看起来存了，进程退出就没了。
  且 `SHARED_COMMANDS` 无任何 settings 命令，前端无法读写内核 kv。

**方案**：`docs/settings-plan.md`。三层边界（AppSettings 用户意图 / PluginConfig 插件参数 /
StateMemory 现场恢复），存储四级演进 L0 单键 → L1 内核持久化 → L2 插件配置，优化拆 P0–P3。
**P0 进展（2026-12-10 四条全部落地并真机实测）**：P0-1 删底栏 A/B/C（第三处重复主题入口）；
P0-2 播放形态拆两层——「本次播放」是局部 state 不落盘，「记住为默认」是唯一 `setPlayerMode` 调用点；
P0-3 密度移入 `themeStore` 与主题同构；P0-4 散键收敛到 `fluxhub.settings.v1`（新建
`stores/settingsStore.ts` 作唯一写入点，`themeStore`/`playerMode` 降为 `derived` 适配层，
`ReaderDemo` 改读 `settings.reader.theme`）。实测（Xvfb :97 + KWin，release）：
点外置不点「记住」→ 重启回内置；点了「记住」→ 重启仍外置；紧凑密度重启后仍高亮；
WebKit localStorage 库里**只有 `fluxhub.settings.v1` 一个键**；把库改成「只有 4 个旧键」再启动
→ 首帧即 `B 柔光护眼`、`v1` 自动生成且四值全搬对、旧键原样保留；阅读器按钮点一次 →
落库 `reader.theme:"warm"`，旧键 `fluxhub.reader.theme` 不动。`npm run check` Exit 0。
**待做**：P1 设置页（读写主体）；L1 的 `settings_get/set` 前端调用点（当前落点仍只有 localStorage）。
**坑一**：`webview.rs:312` 用 `include_str!` 内嵌前端，改完前端必须 `cargo build --release` 重编，
否则跑旧 bundle（`npm run check` 通过但界面没变）。判据：`grep -ac "fluxhub.settings.v1" target/release/fluxhub_ui` = 1。
**坑二**：改完 TS 后如果又跑了 `cargo build` 却没重跑 `npm run check`，内嵌的还是上一份 bundle——
本次就撞上了：`sanitize` 的修复没进二进制。顺序必须是 `npm run check` → `cargo build --release`。

**L1 进展（2026-12-10，壳 1 已打通，详见 `docs/settings-plan.md` §5「L1 进度」）**：
`Storage::open(path)`（WAL + busy_timeout + 迁移）落地，`host_api` 加持久库单例 +
`settings_get`/`settings_set` 进 `SHARED_COMMANDS`，`epg_import` 不再每次新建内存库、
启动从库里回灌节目单投影。真机实测：导入 37 条 → 关窗 → 重启回灌 3 频道/37 节目，
启动只多 3.4ms；`FLUXHUB_DATA_DIR=/proc/...` 时降级为 `ephemeral` 并在回包里明说。
**壳 2（Qt6）已接线（2026-12-10）**：走「独立生命周期符号」而非惰性打开——
`capi.rs` 新增 `fh_host_init(shell)` / `fh_host_shutdown()`，`host_bridge.cpp` 声明并实现
`storageInit()/storageShutdown()`，`main.cpp` 在 `view.load()` **之前**调 init、`aboutToQuit` 调 shutdown；
门禁 `qt_shell_opens_the_persistent_db_before_loading_the_page` 断言 init 必须早于 load。
**为什么不做惰性打开**：命令侧一旦能开磁盘库，单测又会长回「写真实用户目录」的毛病（L1 之前的坑），
除非再塞 `cfg(test)` 分支——那等于让测试不再测生产路径。
**验证边界（诚实）**：本机无 Qt6/g++，C++ 未编译；已验的是 Rust 侧同符号往返（`capi` 单测走
`fh_host_init`/`fh_host_shutdown`，含「关库后重开能升级回持久库」）+ `nm -D` 确认四个符号在
`libfluxhub.so` 里导出 + 源码门禁。
**壳 3（Windows Tauri2）已接线（同日）**：`main()` 里 `storage_init()` 在 `tauri::Builder` **之前**、
`RunEvent::Exit` 调 `storage_shutdown()`；门禁 `windows_shell_opens_the_persistent_db_before_building_the_app`
断言「init 早于 Builder」「退出必关库」「壳不许自己 `Storage::open`」。本机无 MSVC target，未编译。

**前端双写已打通（同日，L1 收口）**：新建 `src/lib/stores/settingsSync.ts`——启动对账一次
（`settings_get`）+ 每次写入防抖 400ms 双写（`settings_set`）；`settingsStore` 加 `rev` 并拆出
`adoptSettings`（采纳库里的值保留原 rev，避免「最后启动的壳」盖掉「最后修改的壳」）；
`App.svelte` 在 `applyStoredAppearance()` 后调 `initSettingsSync()`。
真机实测（Xvfb :96 + KWin，release）：首次启动库里就有 `app.settings/v1`（前端写种子）；
点主题 → 库里 `appearance.theme` = `B`、`rev` = 当时毫秒；**清空 localStorage 后重启 → 仍 `B 柔光护眼`**，
且 localStorage 被回填成库里的 rev。回归脚本 `npm run probe:sync`（假宿主桥，五组组合全 PASS）。
**P1 设置页已落地并真机验过（同日第三轮）**：`SettingsView.svelte`（外观/播放/阅读/插件/存储与诊断）
挂进 NAV，所有控件只经 `setSettings` 写；细节与证据见下一条。
**待做**：`Registry` 的 plugin_config 域仍是内存库（L2）。
**决策**：落点走 `XDG_DATA_HOME` 而非 `state_dir()`（数据 vs 状态）；持久库只由壳显式打开，
命令侧不偷偷开库——否则单测会往真实用户目录写东西（已验：跑完全量测试 `~/.local/share/fluxhub` 不存在）。

**P1 设置页打磨 + 首帧引导闭环（2026-12-10 第三轮）**
- 门禁修正：`boot_settings_are_injected_by_the_shell_and_read_by_the_store` 原来拿
  `webview.find("fh_show_staged")` 比位置，命中的是文件开头 `extern "C"` 里的**声明**，
  于是「注入早于加载」永远成立（假绿）。改成找调用点 `fh_show_staged(view, window` 后才是真比对。
- 设置页加「首帧来源」诊断行（本地缓存 / 旧散键迁移 / 壳注入 / 出厂默认 + 「壳已注入库里的设置」）：
  这条契约此前只存在于字符串里，退化时肉眼只能看到「闪一下」，说不清是没注入还是被盖掉。
  `settingsStore` 导出 `settingsOrigin()` / `bootInjected()`，`read()` 在每条分支上记一笔。
- 修 `<select>` 深色主题白底白字：WebKitGTK 把下拉交给原生控件画，改 `background/color` 无效，
  只有 `color-scheme` 能让它跟着主题亮暗（C 主题显式回 `light`）。真机对照：修前 A/B 主题下
  「日志级别」是一个纯白空格子，修后是深色底 + `warn`。
- 真机（Xvfb :98，release，`XDG_DATA_HOME=/tmp/fh-v1/xdg`）：首次启动 → 设置页 `首帧来源=壳注入`；
  切 C → 关窗 → 重启 → `本地缓存` + 仍 C；切 B → 关窗后库里 `kv.v1.appearance.theme = "B"`、
  `rev=1796914690157`；**把 `webkitgtk/localstorage` 整个移走再启动** → 首帧采样 `(20,17,14)`
  （B 的 `#17130F`，A 是 `#0F141C`，B>R 判得出来）且设置页仍显示 `壳注入`——即「清缓存后不闪」有像素证据，
  不再只是「看起来没有」。

**L2 插件配置落库（2026-12-10 第四轮）**
- 起因：`plugin_config` 表从 v1 就在 schema 里，**全仓没人写过**；`Registry` 每次
  `plugin_scan_all` 都 `open_in_memory()` 现建一份，所以「插件配置存了」只是错觉。
- `storage.rs` 新增 `PLUGIN_CONFIG_TABLE` + `PluginConfigRow` + `plugin_config_save/load/all/delete/count`
  （另起 `impl Storage` 块，不动既有代码）；`plugin_config_tests` 三条：CRUD/覆盖/删除幂等、
  与设置域和阅读进度隔离、**跨连接存活**（关连接=一次进程退出，再开能读到）。
- `registry.rs`：`uninstall()` 连 `plugin_config` 一起清，残留按该 id 算——只清 kv 不清表，
  重装同名插件会读回上一轮参数。
- `host_api.rs`：`plugin_config_get/set/list/delete` 进 `SHARED_COMMANDS` + 分发；
  `pluginId` 校验字符集/长度（它是清域的唯一线索，允许空串就会出现「存得进去、删不掉」的行），
  `config` 必须是对象且 ≤32KiB；`list` 只回 `{pluginId,bytes,updatedAt}`，正文按 id 取。
  单测 `l2_plugin_config_roundtrip_validation_and_isolation` 覆盖：未配过回 null、
  写读一致、list 不回正文、与设置互不影响、删不存在回 `deleted:false`、四类非法入参报错、
  关库后自报 `ephemeral`。
- 前端：`pluginStore` 加 `pluginConfigs` + `loadPluginConfigs()` / `clearPluginConfig()`；
  设置页插件行显示「已存配置 36B」+「清空」，删除后重拉列表（不做乐观更新）；
  预览桥补 mock（空列表 + `ephemeral`），否则会落到 `unsupported` 被画成红字。
- 真机（Xvfb :99，release）：直接往库里插一行 core.mpv 配置 → 设置页出现「已存配置 36B」→
  点「清空」→ 界面徽章消失、`count(*) from plugin_config` = 0、`kv.v1`（用户设置）仍 240 字节。
- **边界**：`config_schema` 表单与导入导出仍属 P3。

**插件启停做成进程级单例（2026-12-10 第五轮）**
- 病根：`plugin_scan_all` / `slots_resolve` / `view_contribution` **每条命令都
  `load_common_plugins()` 现建**一份注册表，`enabled` 恒为「全部启用」。所以「停用」不是
  「没落盘」，而是**连本次进程内都留不住**——改的是一份即将被丢弃的对象。
- `host_api`：`static PLUGINS: OnceLock<Mutex<Option<Registry>>>`（与 `DbHandle` 同构），
  三个读命令全走 `with_registry`；新命令 `plugin_set_enabled` 走 `with_registry_mut`。
  停用名单落 `kv(ns = app.plugins, key = disabled)`：存**停用**而非启用（默认全启用，新插件
  不必补记录），名单为空就 `ns_del` 整行（新增 `Storage::ns_del`）。
- 内核：`Registry::disabled_ids / set_enabled / apply_disabled / resolve_slot / view_contribution`，
  `topo_order()` 抽出给 `reload_topo` 与 `apply_disabled` 共用；`SlotRegistry` 加
  `resolve_among / overflow_among`，**过滤在截断之前**（否则 `control_action` 前 5 条里
  停用一个插件会连带吞掉「第 6 条本可顶上来」的动作）。停用只撤下发，不撤声明。
- 锁序：**注册表 → 库**。`storage_shutdown` 改为先 `plugins_shutdown()` 再关库；`ensure_registry`
  只在创建时对一次账（每次都对会把「临时库里刚做的、界面已明说不落盘」的启停悄悄改回去）。
- **坑**：`persisted_disabled` 一开始用 `storage_status()` 判形态，而它会 `ensure_db()` ——
  「看一眼插件清单」就凭空造出临时库，`fh_host_shutdown` 的 `closed` 从此不可解释，
  `capi::init_and_shutdown_round_trip_through_the_c_abi` 当场红（并行跑时偶发）。
  改成 `storage_is_persistent()`（只读、不建句柄）后复现消失。
- 单测：`plugin_enable_toggle_is_process_wide_and_persisted`（扫描→停用→再扫描仍是停用；
  `control_action` 清空；`plugins_shutdown`+关库重开仍停用；启用后整行删除；未知 id/非布尔/缺 id
  报错；无库时自报 `ephemeral`）+ `s1_core_gate` 两条（启用集与插槽过滤、`apply_disabled` 忽略
  未知 id 且重复应用为空操作）。全量 41 个测试二进制 **736 用例 0 失败**。
- 真机（Xvfb :100，release）：设置页停用 MPV → 灰点「停用」+ 库 `["com.fluxhub.core.mpv"]`；
  关窗重启 → 日志「从库恢复停用状态：名单 1 条 / 实际停用 1 个」且仍是停用；再点回启用 →
  `count(*) from kv where ns='app.plugins'` = 0。
- **边界**：`PlayerSession` 与真实播放路径（`play_open`）仍不经这份启用集——启停影响的是
  **下发到界面的插槽贡献**，不是播放引擎本身；要贯穿播放链路得另做。

**P3 schema 表单 + config.json 导入导出（2026-12-10 第五轮）**
- 病根：6 个 acme 插件的 `contributes.config_schema` 是扁平 map，而 `Manifest` 只认顶层
  JSON-Schema 风格；`Contributes` 无此字段 + `serde(default)` → schema 被静默丢弃，`scan` 恒 null。
- `manifest.rs`：`Contributes.config_schema` + `Manifest::config_schema()` 归一化两种写法；
  `CONFIG_FIELD_TYPES = string/number/boolean/enum/array`；`values` 别名转 `enum`；顶层覆盖 contributes。
  `core.mpv` 补 3 个真实字段（硬解/字幕字号/记住位置），否则界面上没东西可验。
- `host_api.rs`：`plugin_config_export/import` 进共享表。备份容器带 format/v/exportedAt；
  导入校验版本、configs 数组、id 字符集与已装载、config 对象、32KiB；默认拒绝未装载插件，
  `skipUnknown:true` 跳过并列出；单测覆盖往返、重复 id 后者胜出、7 类坏输入、ephemeral 自报。
- `storage.rs`：`plugin_config_upsert_many()` 一次事务——逐行写中途失败会留半份备份。
- 前端：`ConfigSchema` 类型；预览桥用 Map 模拟 CRUD/导入导出；设置页按 `type` 渲染 5 种控件，
  草稿只在展开期间存在，保存整份覆盖；「导出」用 Blob 下载，「导入」用 FileReader（File.text() 在
  这套 WebKitGTK 上不稳）。
- 真机（Xvfb :101）：展开 MPV 表单 → 改字号 30/硬解 no → 库里 `{"hwdec":"no",...subtitleSize:30}`；
  点导出得到 `~/下载/fluxhub-config.json`；清空后把备份里字号改 44 再导入 → 库里 44 且时间戳保留、
  UI 提示「已从 backup-44.json 恢复 1 项」；关窗重启 → 表单读回 yes / 开 / 44。
- **坑**：GTK 文件对话框里 `xdotool type` 绝对路径会被中文输入法组合成乱码；先按 `Shift`
  切到英文再输入才正确。
- **边界**：schema 只覆盖标量字段；嵌套 object、字段联动、插件自带 JS 表单都未做。

**P9 遥控器接入：五层从"实现"到"能按"（2026-12-11）**
- 病根：`kernel/input/` 五层（evdev/归一化/策略/反馈/router）**全部实现但零接线**——全仓库除模块
  自身外无一处调用方，按键永远到不了业务层。这不是缺功能，是缺"运行中的壳 ↔ 五层"这一段。
- **路径选择**：不走 evdev 抓 `/dev/input`（X11/Wayland 下要 root，还会与壳自身和其他窗口抢设备），
  走页面 `KeyboardEvent.key` 上报。三壳都有 WebView，`key` 已是归一化键名；代价是拿不到被系统
  吃掉的键与原始 HID 码（留在 `device_profiles.calibration` 待校准，不作通路前提）。
- `shell/remote.rs`：`feed(dom_key, down|up, at_ms, profile?)` → 动作。优先级
  **已启用设备 profile → 标准键盘快捷键表 → 核心键表**；16ms 帧桶 + 50ms 同源去抖 + 长按连发复用策略层。
- **键表是插件数据**：`com.acme.g23pro` 的 `contributes.device_profiles` 经
  `Registry::device_profiles()`（只取 enabled 且声明 `input_provider` seam 的）取出，停用即失效。
- `plugins::load_host_plugins()` 收成"宿主装了什么"的单点定义（常用 12 项 + 设备 profile）。
  起因是踩坑：先把 g23pro 塞进 `host_api::build_registry()`，结果 `plugin_scan_all` 有 13 项、
  `load_common_plugins()` 是 12 项，两条路径各写一份清单直接分叉——**同一件事只能有一个定义点**。
  README O8「常用集 12 项不变」保持；profile 作为设备插件叠加。
- 共享命令三个：`input_key` / `input_commit` / `input_state`（诊断），进 `SHARED_COMMANDS`。
- 前端 `stores/remote.ts`：只上报按键 + 落地动作，**不自建键表**（复制真值 = 停用插件对它无效）；
  `RemoteOsd.svelte` 右下角 2.2s 淡出、`pointer-events:none`；数字键 1.5s 无输入提交。
- **坑（真机抓到）**：数字键动作 `channel_digit` 也走了 `apply()` → 落 `default` 分支，把
  「频道 12」覆盖成「该动作尚未落地」。**"输入"和"动作"在 OSD 上是两回事**：数字只累计位、不落地。
- 门禁 `tests/s3_remote_gate.rs` 3 条：三壳共享命令表、前端单一入口且无私有键表、宿主按启用集
  翻译（停用 g23pro 键表消失、停用 core.keyboard 给原因、数字提交、去抖）。
- 真机（Xvfb :107/:108，release）：`xF86AudioRaiseVolume`×2 → `["volume_up"]`×2、
  `xF86AudioMute` → `volume_mute`、`1`/`2` → 两次 `channel_digit` + 「频道号提交 12」；
  OSD 依次显示「频道 12 / 输入完成后自动提交」→「频道 12 / 播放列表尚未接入频道号，仅回显」；关窗干净退出。
- 全量 42 个测试二进制 **758 用例 0 失败**。
- **边界**：`ch_next`/`ch_prev`/`cc_toggle` 无播放列表频道号可切，只回显不假装切台；
  未做长按/双击在 UI 层的差异化反馈（策略层有手势，业务层只用短按）。
