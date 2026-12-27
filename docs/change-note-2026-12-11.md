# 变更说明 · 2026-12-11

**主题：插件启停贯穿播放链路；停用后果可感知；播放列表拖拽导入；遥控器接线**

一句话：停用播放插件现在**真的**让播放不可用（不再只是把按钮变灰），并且从设置页到播放页都能看见
"为什么不能播、去哪恢复"；同时 `kernel/input` 五层从"只有实现"变成"真能按"。

- 版本：`0.6.0`（未 bump）。库无 schema 迁移，降级回旧版安全。
- 命令表：`SHARED_COMMANDS` 23 → 26（新增 `input_key` / `input_commit` / `input_state`）。
  播放准入刻意**不进**命令表（否则 selftest 基线、预览桥、三壳文档要连锁改），仍是共享层纯函数。
- 壳体覆盖：linux-webkit 全链路真机验证；linux-qt / windows-tauri 只过源码门禁（本机未编译运行）。

---

## 1. 启停贯穿播放链路

**问题**：启用集的唯一真值是进程级 `Registry`（落 `kv(app.plugins, disabled)`），但播放链是唯一
没吃这份真值的消费者——停用 `core.mpv` 后界面按钮灰了、控制动作没了，**引擎照旧起播**。

**改法（判据同源，不新增第二份口径）**

| 位置 | 改动 |
|---|---|
| `kernel/registry.rs` | `enabled_playback_driver()`：只认**已启用且声明 `play_engine` seam** 的插件，不硬编码 id |
| `shell/host_api.rs` | `playback_admission()`：纯函数，返回 "能不能播 / 谁播 / 渲染组件 / 拒绝原因" |
| `plugins/player.rs` | `PlayerSession::with_engine_and_disabled()` 按同一份停用名单构造；`playback_admissible()` 门禁 `open_channel`，拒 `E_PLAY_DRIVER_DISABLED`；`declared_by()` 只认已启用插件的声明 |
| `shell/webview.rs` | `play_open` 起播前先问准入；embedded 组件取自启用集，不再硬编码回落；运行中停用 → 主动停播 |

**两个产品决策**（单人会话拍板，理由写在这里以免后来者反复）：允许停用最后一个驱动 = 不能播
（既有门禁已把"停用 core.mpv"当合法操作，尊重显式意图）；播放中停用**立即停播**（否则"已停用却仍在播"
正是要修的退化）。

## 2. 停用后果可感知

后端拒绝如果只有一行日志，用户看到的就是"点了没反应"。三处补齐：

- **徽章**：`plugin_scan_all` 每项下发 `playDriver`（来自 manifest 的 seam 声明），设置页在该行显示
  「播放驱动」。徽章描述的是**能力归属**，不是启用状态——停用后徽章仍在（否则用户失去"这插件为什么特殊"的线索）。
- **停用前预警**：点播放驱动的开关先弹 `confirm`，写清「停用后所有节目都将无法播放（不只是界面变灰）」
  与恢复路径；确认后照停，不拦。
- **播放页提示**：`stores/playbackDenied.ts` + `PlaybackDeniedNotice.svelte`。调试壳的 `run` 与播放列表的
  `play` 两个入口，只要 `play_open` 失败就上报宿主原文（"播放引擎已停用：请在 设置 → 插件 中重新启用播放驱动"），
  顶层渲染醒目提示条 + 一键跳设置。前端不自判"是不是驱动停用"。

附带：设置页插件区顶部显示遥控诊断行（模式 / 键表来源 / 核心键表是否在），因为遥控是"按了看不见"的设备。

## 3. 播放列表拖拽导入

WebKit 的 `File` 对象**拿不到真实路径**（安全沙箱），拖拽无法复用 `path` 通路。

- 链路：前端 `FileReader.readAsDataURL` → `m3u_import` 新增 `base64 + fileName` 入参 →
  `playlist::decode_base64`（手写约 25 行，无新依赖）→ 复用 `playlist::from_bytes`。
- **关键**：字节必须交给后端判编码。前端读成文本会让 GBK 列表乱码——这正是本项目专门修过的坑。
- `from_bytes` 补了字节上限（base64 分支绕过了 `import_path` 的 `meta.len()` 检查）。
- 命令表不变（`m3u_import` 加分支，不是新命令），selftest / 预览桥基线零改动。

## 4. 遥控器接入（P9）

**问题**：`kernel/input/` 五层（evdev / 归一化 / 策略 / 反馈 / router）全部实现，但全仓库除模块自身外
**零调用方**——按键永远到不了业务层。缺的不是功能，是"运行中的壳 ↔ 五层"这一段。

- **路径**：不走 evdev 抓 `/dev/input`（要 root、与壳自身和其他窗口抢设备），走页面 `KeyboardEvent.key`。
  三壳都有 WebView，`key` 已是归一化键名。代价：拿不到被系统吃掉的键与原始 HID 码（留给
  `device_profiles.calibration`，不作通路前提）。
- `shell/remote.rs`：`feed(dom_key, down|up, at_ms, profile?)`，优先级 **已启用设备 profile → 标准键盘
  快捷键表 → 核心键表**；16ms 帧桶 + 50ms 同源去抖，长按连发复用策略层。
- **键表是插件数据**：`Registry::device_profiles()` 只取 enabled 且声明 `input_provider` seam 的插件，
  停用 `com.acme.g23pro` 键表立刻消失，回落键盘快捷键与核心键表。
- 前端 `stores/remote.ts` 只做两件事：上报按键、落地动作，**不自建键表**（复制真值 = 停用插件对它无效）；
  `RemoteOsd.svelte` 右下角 2.2s 淡出、`pointer-events: none`；数字键 1.5s 无输入自动提交。
- **清单单点**：`plugins::load_host_plugins()` = 常用 12 项 + 设备 profile，收成"宿主装了什么"的唯一定义。
  起因是踩坑：先往 `build_registry()` 里塞 g23pro，结果 scan 13 项 vs 装载 12 项，两条路径分叉。

## 5. 行为变化（用户可感知）

| 场景 | 之前 | 现在 |
|---|---|---|
| 停用 `core.mpv` 后起播 | 界面变灰但仍能播 | 被拒，提示原因并可一键去设置 |
| 播放中停用播放驱动 | 继续播 | 立即停播 |
| 把 `.m3u` 拖到导入区 | 无反应 | 解析并导入，编码由后端判定（GBK 不乱码） |
| 遥控器按键 | 无反应 | 音量 / 静音 / 数字 / 上下文键生效并回显 OSD |
| 停用 `g23pro` | 无影响 | 该设备键表消失，回落键盘快捷键与核心键表 |
| 遥控数字键 | — | 只累计、不落地；1.5s 后提交（避免覆盖 OSD 动作回显） |

## 6. 改动文件

| 层 | 文件 | 说明 |
|---|---|---|
| 内核 | `kernel/registry.rs` | `enabled_playback_driver()`、`device_profiles()` |
| 共享层 | `shell/host_api.rs` | `playback_admission()`、`playDriver` 下发、`m3u_import` base64 分支、遥控三命令 |
| 共享层 | `shell/remote.rs` | **新增**：`Remote::feed`、键表优先级、数字缓冲、单测 |
| 共享层 | `shell/playlist.rs` | `decode_base64` + `from_bytes` 字节上限 |
| 壳体 | `shell/webview.rs` | 起播前查准入、embedded 取启用集、运行中停用即停播 |
| 插件 | `plugins/player.rs` | `with_engine_and_disabled`、`playback_admissible`、`declared_by` 动作过滤 |
| 插件 | `plugins/mod.rs` | `load_host_plugins()` 单点装载清单 |
| 前端 | `App.svelte`、`SettingsView.svelte`、`PlaylistImport.svelte` | 拒绝提示接入、徽章与确认、拖放区 |
| 前端 | `stores/playbackDenied.ts`、`stores/remote.ts`、`components/PlaybackDeniedNotice.svelte`、`components/RemoteOsd.svelte` | **新增** |
| 前端 | `bridge/index.ts`、`bridge/types.ts` | mock 扩展、`playDriver` 类型 |
| 门禁 | `tests/s1_core_gate.rs`、`tests/host_contract_gate.rs`、`tests/s3_remote_gate.rs`、`tests/testkit.rs` | 新增 7 条断言；testkit 去掉硬编码 12 |
| 文档 | `README.md`、`docs/backlog.md`、`docs/settings-plan.md`、`docs/plugin-driver-shots/` | 接线说明、P9 段、截图证据 |

## 7. 验证

- `cargo test --offline`：**42 个测试二进制 / 758 passed / 0 failed**（本次重跑，`EXIT=0`）。
- `npm run check`（tsc + vite build）：`EXIT=0`，176 modules，产物 280.81 kB。
- 新增门禁：`s1_core_gate` 1 条（播放驱动 = 已启用的 `play_engine` 贡献者）、`host_contract_gate` 3 条
  （起播前查启用集、播放拒绝可见且有回设置的路、拖拽走 base64 而非第二个解析器）、`s3_remote_gate` 3 条
  （三壳共享命令、前端无私有键表、按启用集翻译）。
- 其中 `host_contract_gate` 的后两条是**真调用**而非源码字符串断言：真的 `plugin_scan_all`
  看 `playDriver` 的 true/false、真的停用再查 `playback_admission()` 的拒绝与恢复、同一份字节走
  `path` 与 `base64` 两条通路比对 `items` 逐字段相等、`from_bytes` 直接喂 `MAX_BYTES+1` 字节验上限。
  测试把 `FLUXHUB_DATA_DIR` 指到临时目录，不读开发机上的真实停用名单。前端接线（`window.confirm`、
  `readAsDataURL`）因门禁不起 WebView，仍是源码断言。
- `cargo build --release`：通过（9m50s）；装到 `~/.local/bin/fluxhub-ui`（`exectl=trusted`），
  冒烟启动后渲染与截图集一致，无白屏/报错。
- 真机（Xvfb + 隔离 `XDG_DATA_HOME`，release 二进制）：音量 ×2 / 静音 / `1`+`2` 的 OSD 与日志一致；
  拖放区提示可见；设置页徽章、停用确认弹窗、停用后状态、浅色主题对比度均正常。
- 证据：`docs/plugin-driver-shots/01–07`（插件卡片深/浅色、徽章 2.5× 特写、悬停说明、确认弹窗、停用后）。

## 8. 已知边界

- 频道切换 `ch_next` / `ch_prev` / `cc_toggle` 无播放列表频道号可切，**只回显不假装切台**。
- 「运行中停用即停播」的**触发面**只有内嵌播放器，分界在「已在放的那一路」，不在「能不能播」：
  - 准入对所有形态一致 —— `play_open` 在 `embedded` 分支之前就查 `playback_admission()`
    （`webview.rs:174`），驱动停用时内嵌与外置的新起播**都**被拒，不存在外置绕过启用集的通路；
  - 停播动作在三项合取成立时才发出（`webview.rs:164-169`）：`plugin_set_enabled` 返回 ok ∧
    `player_window::is_open()` ∧ 准入被拒；而 `is_open()` 只反映 `PLAYER` 单例，即
    `player_window::open` 建的实例；
  - 外置模式（`mode: "external"`）停不掉是机制约束而非取舍：`play_sample()` 在线程内
    `S2dEngine::open`，实例活在该线程栈帧、随线程结束释放，且 `S2dEngine` 非 `Send`
    （内含 X11 连接与 mpv 句柄），跨线程拿不到可施令的引用，线程里只有
    `while alive() { next_event(0.05) }` 一个泵，没有命令通道 —— 壳侧没有「可停的对象」。

  后果：停用后新起播两条路径都被拒；正在放的外置窗口继续放到用户关窗（`alive()` 转 UNMAPPED
  → 泵退出 → `engine.stop()`）。内嵌与外置可并存（`PLAYING` 只拦第二路外置），故「内嵌已停、
  外置仍放」是可复现的组合；`player_cmd` 同样到不了外置（返回 `player not running`），
  遥控/控制条对外置本就不生效，停用停不掉只是这个「壳外形态」的一个表现，非本次新增缺陷。
- 插件配置 schema 只覆盖标量字段；嵌套 object、字段联动、插件自带 JS 表单未做（JS 表单是红线，破坏信任边界）。
- 遥控走 DOM 键名：被系统吞掉的键、原始 HID 码、长按/双击的 UI 差异化反馈均未做。
- 未做系统文件选择器（WebKit 壳取不到真路径）、网络 URL 列表直导、列表持久化。
- Qt6 / Windows 壳未编译运行，仅源码门禁。

## 9. 回退

- 单个开关即可恢复：设置 → 插件 → 重新启用播放驱动（`kv(app.plugins)` 那行被删掉即回到默认全启用）。
- 无数据库迁移、无新表，旧版二进制可直接跑在新库上。
- 若遥控行为异常，可只停用 `com.fluxhub.core.keyboard` 或设备 profile 插件，不影响播放。
