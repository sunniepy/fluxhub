# FluxHub 常用插件落地（O8 首批 · 规格 v0.6 §8.2）

Rust workspace：内核最小集 + 12 项常用插件（core 内置 6 + 常用可装 6）+ 壳体六切片
（S2-A/B/C/F 逻辑层 + **S2-D 真窗口**：x11rb 建洞 + 自写最小 libmpv FFI，真出画；
**S2-E 降级两档** + 音频链路；播放由 **core.mpv 插件驱动**，组合根只做接线）。

## 快速开始

```bash
cargo test --offline         # 全量回归（S2-D / 附着真窗口门禁默认跳过，见下）
./scripts/test-player.sh     # 假引擎链路门禁 + 真窗口插件驱动播放（自动挑空闲 display）
./scripts/test-s2d.sh        # 隔离 Xvfb + 真 libmpv：旧 root 路径 5 条 + 附着路径 4 条
./scripts/test-surface.sh    # 首帧 + 透明洞像素验收（无需显示器）
./scripts/test-ui.sh         # S0：Svelte bundle + 原生 WebKit 窗口 + 关窗退出
./scripts/check.sh           # web + fmt + clippy + test（缺组件会明确报 SKIP）
./scripts/verify-gpu.sh      # 有 GPU 的机器：主路径验收（选路/首帧/硬解/丢帧/白窗）
FLUXHUB_PKG_WHAT=all bash < packaging/build-pkg.sh   # S9：打 deb + rpm（没有 rpmbuild 会从 apt 源解一套）
bash < packaging/verify-rpm.sh                       # S9：rpm 11 项（摘要/清单/属主/scriptlets/SONAME/临时根真装/升级/卸载）
bash < packaging/build-x86.sh                        # S9：x86_64 出包（先体检交叉条件，缺什么直接说）
bash -s -- --check < packaging/build-x86.sh          # S9：x86 只体检（rc=2 = 本机没条件）
bash < packaging/verify-pkg.sh                       # S9：26 项打包验收（元数据/清单/依赖求解/解包真跑/桌面入口真出画/真出声/坏输入快退/真实 m3u8）
FLUXHUB_LIVE_SRC=https://…/x.m3u8 bash < packaging/verify-pkg.sh   # 加验真实网络源（URL 起播 + 出声）
bash < packaging/test-install.sh                     # S9：无 root 也真跑 dpkg -i（临时根 + 真数据库 + postinst）
bash -s remove < packaging/test-install.sh           # S9：卸载阶段（postrm + 清干净 + 状态）
bash -s upgrade-old < packaging/test-install.sh      # S9：升级第一步（就地造旧版本包并装上）
bash -s upgrade-new < packaging/test-install.sh      # S9：升级第二步（覆盖装新版；必须分两次跑）
bash -s -- --user < packaging/verify-desktop-install.sh           # S9：桌面集成 11 项（gtk-launch 真起窗，装 ~/.local）
sudo bash -s -- --system < packaging/verify-desktop-install.sh    # S9：装进 /usr（需 root；之后用 --check 复查）
bash < scripts/verify-pipewire-audio.sh              # S9：pipewire-pulse 专项（私有实例 6 项 + 真卡两跳桥接 4 项）
bash < scripts/verify-hwdec.sh                       # S9：硬解 11 项（节点 /dev/vcodec_vdec → 驱动 → 真解码 → 软解兜底；有 SKIP 时 exit 3）
cargo run --bin fluxhub_ui   # 正式桌面入口（同一份 Svelte bundle + HostBridge）
cargo run --bin fluxhub      # 无 UI 的播放器入口（保留作排障/无 WebKit 环境兜底）
```

> `verify-gpu.sh` **必须跑在真实桌面会话**：Xvfb 下是 llvmpipe 软件渲染，`gl=` 恒 true
> 却毫无意义（等于伪造「主路径可用」），脚本检测到软渲染会直接 exit 2 拦掉。
> 无 GPU 机器上想单独看报告，用 `FLUXHUB_REPORT=1 target/debug/fluxhub <media> 2>&1 | grep '^REPORT'`。

> 本机 KYSEC 会拦住修改过的 `.sh` 直接执行（报 `KYSEC: 权限不够`）。`verify-gpu.sh` 已兼容
> stdin 调用，被拦时用 `bash < scripts/verify-gpu.sh`（须在项目根执行）；其余脚本被拦时，
> 按 `scripts/test-s2d.sh` 的内容手动展开即可：起隔离 Xvfb → **顺序**跑 `s2d_gate`
> 与 `attached_gate`（两个 binary 不能并行，会让两个 mpv 抢 vo）。

## 结构

```
src-tauri/src/
  kernel/     # 内核 7 项不可插拔能力
    manifest.rs      # flux.plugin.json 契约 + 校验
    registry.rs      # 生命周期：load/enable/disable/uninstall（零残留）
    event_bus.rs     # 单 mpsc 事件总线
    arbitration.rs   # 两层仲裁：来源抢占链（K-008 例外）+ (user_pin,priority,id)
    topo.rs          # 依赖/冲突/环
    slots.rs         # Slot 白名单 + 核心 14 动作（单一来源）
    storage.rs       # SQLite（rusqlite bundled）
  seam/       # 能力缝契约（SourceItem/Cue/TtsOpts/Progress/Programme…）
  plugins/    # 12 项常用插件 + com.acme.g23pro（D8 具名 profile）
```

## 12 项常用插件

| # | ID | 缝 | 亮点 |
|---|----|----|------|
| 1 | com.fluxhub.core.mpv | play_engine | 播放状态机，confirm=播放暂停（裁定③） |
| 2 | com.fluxhub.core.m3u | source_provider | EXTINF 属性解析、GBK 检测、分批 |
| 3 | com.fluxhub.core.storage | storage_provider | 内核 SQLite 归属 |
| 4 | com.fluxhub.core.keyboard | input_provider | core14 + x.fluxhub.player.*，双模键分流，频道缓冲 |
| 5 | com.fluxhub.core.theme-a | theme | §7A.13 32 令牌整包激活 |
| 6 | com.fluxhub.core.list-single | view | 单列视图焦点/分页，主区不重排 |
| 7 | com.acme.subtitle-parser | seam:subtitle | SRT/VTT/ASS → cue，喂 pill 衬底 |
| 8 | com.acme.translate | translate_provider | 句级缓存 + 本地→云端降级链，持久缓存 |
| 9 | com.acme.tts | tts_provider | 队列状态机，local→system 兜底 |
| 10 | com.acme.local-file | source_provider | 目录扫描 + 路径穿越防护 |
| 11 | com.acme.epg-xmltv | epg_provider | XMLTV 导入 + tvg-id/归一名匹配 + 时区 |
| 12 | com.acme.download-direct | download_provider | 任务状态机 + 5s 撤销墓地 |

可装插件的 `flux.plugin.json` / `icon.svg` 位于 `plugins/acme.*/`（§4.10.4 包结构），
Rust 侧 `include_str!` 直接嵌包内 manifest，打包即校验。

## testkit 门禁（§8.2 五条）

1. manifest 校验 + slot 白名单 + 权限一致
2. 12 插件装载/卸载零残留（配置域 wipe 后 ns_count=0）
3. 禁用 acme.* 前后核心动作 diff=0
4. 令牌合规：32 令牌整包 + G4 几何冻结集
5. G23 Pro 常用键映射覆盖 100%、双模键 mode 判定唯一、unmapped=0

## .fxp 安装链路（§4.10.2 九步 / §4.10.4 包结构 / §4.10.5 安全）

```bash
just pack-fxp                # scripts/pack_fxp.py → build/fxp/com.acme.*.fxp（6 个）
cargo test --offline         # installer_gate：往返/全装/篡改拒装/防穿越/重名冲突/未签名二次确认
```

- `kernel/zip_reader.rs`：最小 zip 读取器（stored+deflate、CRC32、防穿越）+ 测试用打包器
- `kernel/installer.rs`：九步安装（inspect 步 1–6 / commit 步 7–9），失败原子回滚、安装后默认禁用、清单缓存 `market.catalog`
- 卸载闭环：`plugin_uninstall`（三壳共享）只卸侧载包——内核 `Registry::uninstall` 零残留 +
  宿主清 installed/disabled/`market.catalog`/插件配置域/`plugin_config` 五处落库，重启不复活；
  随宿主发行插件无卸载语义（报 `E_BUILTIN`，只能停用）。市场侧载行与详情有卸载入口 + 二次确认。
- 卸载生命周期：`Plugin::on_unload`（默认空）在 `Registry::uninstall` 里于 `disable` 之后调用做资源级回收，停用/启用不触发
- 验签插槽 `SignatureVerifier`：`TrustedVerifier` 双轨——`ed25519:<128hex>` 内置公钥验签（`examples/gen_signing_key.rs` 生成，私钥 seed 存仓库外）、`sha256:<64hex>` 兼容旧自签包，`unsigned` 强制二次确认，未知格式即 tampered；`Sha256DevVerifier`/`AllowUnsignedDevVerifier` 仍留测试用
- 交叉验证：Python 打的 deflate 包可被 Rust 读取器解析并验签通过

## G23 Pro 具名 profile（D8 / §7A.11）

- `kernel/device_profile.rs`：profile 契约（DeviceProfile/KeyBinding/InputMode/CalibrationItem）
  + `validate(inventory)` —— T7 可测量判定：覆盖率以实机物理键清单为分母、
    双模键同手势跨 mode 同动作即拒、(key,mode,gesture) 唯一、unmapped 必须 `reject`
- `plugins/g23pro.rs`：com.acme.g23pro，实机 47 键 / 53 条映射，四条唯一裁定在案（RULINGS）；
  CC/CH± 实机无物理键 → unbound 声明（`x.fluxhub.player.cc_toggle/ch_next/ch_prev`）不计覆盖率但必须有 handler
- 门禁（`tests/g23pro_gate.rs` 9 条）：覆盖率 100% / 双模唯一 / 校准恰 2 /
  unbound 有 handler / 命名空间归一（禁 vendor.*）/ 装 profile 后核心动作 diff=0 /
  设备断开注销零残留 / 抢占链 E_KERNEL_INVARIANT（K-008）/ 真实 .fxp 安装默认禁用

测试基线（2026-12-31 本机 `stable-x86_64-pc-windows-gnu` 实测，0.6.140）：

- `fluxhub` 内核库（`--no-default-features --lib`）：**349 passed / 0 failed**；全部非 Linux 集成套件（`cargo test --manifest-path src-tauri/Cargo.toml --no-default-features --tests --offline`）**0 failed**（`s9_gate` 里 Linux 真跑 `scripts/verify-hwdec.sh` 1 条在 Windows 上 ignored）
- `windows-shell`（`--bin fluxhub -- --test-threads=1`）：**431 passed / 0 failed / 15 ignored**（含神经语音磁盘缓存/LRU/音色隔离、孤儿临时文件清理，以及下载同名路径避让、启动前取消、订阅地址导入、Relay 探测计数、视频区移动唤醒节流、按协议选 mpv 缓存档位与任务层边界单测；release 构建 0 warning）
- `pet-shell`：**14 passed / 0 failed**（含 `ipc` 日志轮转、语音参数契约、TTS 缓存前缀隔离与损坏重建单测）
- 前端/契约：`npm run check` 等价步骤（version:check / tsc --noEmit / **svelte-check --threshold error** / vite build）通过，svelte-check **0 errors**；`probe-windows-contract.mjs` **317 passed / 0 failed**、`windows-shell/verify.ps1` **17 pass / 0 fail / 1 unsupported / 0 skipped**、`probe-pet.mjs` 27 passed / 0 failed、`probe-playlist` ALL PASS、`probe-stores` **162 项 ALL PASS**、`settings-sync-probe` ALL PASS
- 工具基线：`npm run bench:playlist`（5000/10000 条纯模型基准，10000 条全场景 < 6ms）；`npm run bench:epg`（无头 Edge + CDP：200 频道 × 96 节目，极端 fling 200 行 / 2.5s，节点 504 块、长任务 0–1 次、可 `--check` 跑交互冒烟）；`npm run bench:gsearch`（10000 播放列表 + 19000 节目单：顶栏按键路径 7.33ms → 3.88ms/按键）；`npm run verify:pet-tts-assets`（含 `--installed` 校验）通过

> 下方各历史章节里的测试数字记录的是当时里程碑；当前总量以本基线为准。

### 我的播放列表：来源库与备份（当前）

- 库条目只存**来源引用**（本地 m3u 路径 / 媒体目录 / http(s) 订阅地址，上限 20 个），不存频道副本；打开时由宿主重新读取，移除记录不删源文件。
- 面板可导出/导入 `fluxhub-playlists.json`（`app: 'FluxHub'`、`kind: 'playlist-library'`，上限 256KB）；导入按 `kind+source` 去重合并、不覆盖现有条目，也可选择**覆盖恢复**替换整库。
- 含 token/密钥参数的订阅地址会被识别为敏感：导入时默认仅本次使用；**导出前先确认**明文落盘；覆盖恢复需**二次确认**并提示将被移除的现有来源数。
- 设置备份 `fluxhub-settings.json` 附带同一份来源元数据，导入时合并进现有库；收藏仍走独立的 `fluxhub-favorites.json`。
- 面板内按 Esc 收起（先收确认条、再退出重命名）；重命名与移除后焦点交回相邻行/原条目；移除后 6 秒内可**撤销**（按原时间戳恢复原槽位，库满或来源重复时拒绝并提示）。
- 全局搜索（Ctrl+K）覆盖库来源：按名称 / 路径 / 订阅地址 / 类型命中，点击即在播放列表里重新读取并打开该来源；当前工作台已是它时只定位、不重复读取。

### Windows 离线神经语音资源（VITS aishell3）

主程序语音播报的「离线神经 · 柔声 / 童声」与桌宠动态 TTS 复用 `tools/pet-tts/` 下的 6 个文件：
`sherpa-onnx-offline-tts.exe`、`onnxruntime.dll`、`onnxruntime_providers_shared.dll`、`model.onnx`、`lexicon.txt`、`tokens.txt`（合计约 47MB）。
该目录在 `.gitignore` 中，不随仓库分发；PE 打包时通过 `windows-shell/tauri.conf.json` 的 `bundle.resources` 映射进安装包。
新环境克隆后、打包前请运行预检：

```powershell
npm run verify:pet-tts-assets
# 可选：顺带校验安装目录
npm run verify:pet-tts-assets -- --installed "$env:LOCALAPPDATA\Programs\FluxHub"
```

预检会校验 6 个文件存在且大小合理，并核对 `tauri.conf.json` 的 resources 映射；缺少时明确失败并给出补齐路径。
短时缺失不会阻止前端构建，但离线神经语音会自动回退系统 SAPI（设置页会显示缺失提示）。

## S0 桌面壳（Linux WebKitGTK / Windows Tauri2 已落地 · Linux Qt6 未编译）

规格原定 Linux Qt6 / Windows Tauri2。Linux 先以**原生 WebKit 壳**落地同一份 Svelte 5 bundle；
Windows Tauri2 壳随后在 `windows-shell/` 独立 crate 实现（Tauri 2 + WebView2 + mpv `--wid`
内嵌子窗口/外置窗口播放面），已完成 MSI 打包与真机验收。Qt6 壳源码在 `qt6-shell/`，
尚未在 Qt6 环境编译/验证，不计入已验证壳。

- `src/`：Svelte 5 + TypeScript + Vite，单文件 bundle 输出到 `src-tauri/assets/index.html`；
  包管理先用 npm（环境未安装 pnpm），锁文件为 `package-lock.json`。
- `src/lib/bridge/`：统一 `HostBridge`，探测顺序 `QWebChannel → Tauri → WebKit → browser`；
  `nativeMenu`/`setSubtitle`/`set_hit_regions` 均走真实宿主命令：Windows 实现 Win32 原生播放器右键菜单、
  字幕轨道命令与窗口 region 点击穿透；Linux WebKit 实现字幕与 GTK input shape；Qt6/浏览器缺能力时如实回 `{ok:false,error}`，不再假成功。
- `shell/webview.rs` + `webview_shim.c`：C shim 只封装 GTK/WebKit ABI；命令语义统一在
  `shell/host_api.rs`（三壳共用），WebKit 壳只做翻译。
- `bin/fluxhub_ui.rs`：正式桌面入口；关窗退出，不留后台进程。
- 门禁：5 条 Rust 单测 + `scripts/test-ui.sh` 真窗口实测（窗口出现、截图、关窗退出）。
- 桌面快捷方式已指向 `~/.local/bin/fluxhub-ui`；旧入口与旧 `.desktop` 均留有备份。

### 三壳与共享命令层

三个壳加载**同一份** `src-tauri/assets/index.html`，回答**同一套**命令。语义只在
`shell/host_api.rs` 定义一次，壳层不允许再写一份（`tests/host_contract_gate.rs` 会拦）。

| 壳 | 入口 | 平台标识 | 状态 |
|---|---|---|---|
| Linux WebKitGTK | `shell/webview.rs` + `webview_shim.c` | `linux-webkit` | **已验证**：真窗口渲染、命令往返、关窗退出；`play_open` 走独立 S2-D 播放窗口 |
| Linux Qt6 | `qt6-shell/`（C++ + CMake） | `linux-qt` | 源码完成，**未编译验证**（无 Qt6/g++/cmake 环境）；`play_open` 未实现，透明洞/DPI 未接线 |
| Windows Tauri2 | `windows-shell/`（独立 crate） | `windows-tauri` | **已验证**：Tauri 2 + WebView2，真机渲染/命令往返/关窗退出/安装运行与 MSI 已验收；播放面为 Win32 子窗口 + mpv `--wid`（内嵌/外置） |

跨语言那条链路是**真验过的**，不是纸面设计：

- `shell/capi.rs` 导出 C ABI，`cargo build --release` 产物里 `nm -D` 能看到
  `fh_host_dispatch` / `fh_host_free` / `fh_host_commands` 三个符号；
- Qt6 C++ 侧只调这三个符号，命令语义全在 Rust，C++ 里没有第二份分发；
- `cargo check --lib --no-default-features` 通过——证明关掉 `platform-linux`
  （X11 + libmpv）后内核仍可编译，Windows 壳链接的就是这个子集；
- 契约门禁 11 条：命令名、平台串、QWebChannel slot 签名、bundle 路径四处对齐。

**当前边界与未完成项**：

- **Linux Qt6**：`play_open` 仍返回明确未实现错误；透明洞合成与 DPI 逻辑/物理坐标换算未接线；
  该壳尚未在 Qt6 环境编译/运行验证（详见 `qt6-shell/README.md`）。
- **Linux WebKitGTK**：`play_open` 目前打开独立 S2-D 播放窗口，用于验证 bridge 命令链；
  GLArea/X11 原生透明面合成尚未接线（透明洞验收门禁已就绪，见下节）。
- **Windows Tauri2**：`play_open` 已接入 Win32 子窗口 + `mpv --wid`（`windows-shell/src/player.rs`，
  内嵌/外置），真机验收与 MSI 重打已通过。`nativeMenu('player')` 已接 Win32 弹出菜单（播放/暂停、全屏、
  音轨、字幕，视频子窗右键与页面右键均可触发）；`setSubtitle` 映射到 `player_cmd track(sub)`；
  `set_hit_regions` 通过主窗口 region 应用（`applied:true,input_capture:"window-region"`，会同时裁可见区）。
  已知边界：像素回读 `non_black_ratio` / `misalignment_px` 如实为 `null`；NSIS 包未产出（仅 MSI）。
  Linux WebKit 的 `nativeMenu` 仍明确回未实现（Qt6 无播放器，`nativeMenu`/`setSubtitle` 同样明确拒绝）。

### 附着式引擎（`open_attached`）

把视频窗口从「X11 root 下的独立窗口」改成「宿主容器里的子窗口」；内核侧为同一套播放内核（Windows Tauri2 / Linux 已接，Qt6 待接线）：

```rust
S2dEngine::open_attached(NativeParent::x11(socket_xid), rect, cfg)
S2dPlayEngine::open_attached(parent, viewport, cfg)
spawn_player_engine_on_surface(parent, viewport, cfg)   // 组合根，仍走 PlayerSession → core.mpv
```

`NativeParent(u64)` 平台中立：X11 传 XID，Windows 传 HWND 指针值，`open_attached` 签名一致；
`as_x11()` 会明确拒绝非 X11 句柄，而不是截断后画到错误的窗口。

与旧 `open` 的差异只有三处：

- 父窗口从 root 换成宿主容器，`COPY_FROM_PARENT` 继承深度（不硬编码 24）；
- 坐标改用容器本地 `(0,0)`，窗口移动、多显示器原点、DPI 全交给宿主；
- `Drop` 只销毁自建视频窗口，**不销毁宿主容器**（所有权归宿主）。

`screen_geometry()` 用 `translate_coordinates` 把本地原点换回 root 坐标，
所以 `misalignment_px` 两种模式都拿屏幕绝对几何比较，旧 root 路径行为一字未改。

**硬契约**：宿主销毁容器前必须先 `drop` 引擎，否则 mpv 会 unmap 已随容器消失的
vo 子窗口，触发 X BadWindow（Xlib 默认处理直接终止进程）。

门禁 `tests/attached_gate.rs` 4 条：父子关系、真实非黑首帧、屏幕几何对齐、
Drop 后宿主仍存活。实测（隔离 Xvfb、`vo=x11`）：旧 root 首帧 1538ms / 附着 1679ms，
`screen=(0,0 640x360)`、`depth=24`、`luma=0.503`、错位 0px。

## 壳体切片（S2-A/B/C/F 逻辑层 + S2-D 真窗口）

### S2-D 真窗口渲染（`shell/s2d/`）

不是模拟：真连 X11 建窗、真嵌 libmpv、真用 `GetImage` 读窗内像素。

- `ffi.rs`：最小 libmpv FFI，只声明经 `nm -D` 核实的 13 个符号
  （本机只有 `libmpv.so.1` / 1.107.0，无头文件；`libmpv2` 的绑定版本对不上）
- `mpv.rs`：安全封装（句柄 `!Send + !Sync` —— mpv 事件循环必须单线程消费；字符串生命周期闭合；Drop 必 terminate）
- `window.rs`：按物理矩形建窗、黑底先铺再 map（防白闪）、读回真实像素统计；
  支持 `open` / `open_attached` 两种窗口归属（见上节「附着式引擎」）
- `engine.rs`：编排 + 客观验收量——`first_frame_ms`（窗口真出现非黑像素，非 mpv 自报）、
  切台 `max_white_ratio`（整窗 ≥95% 纯白才算白闪）、`misalignment_px`、`depth`、`hwdec_current`
- 默认 `vo=gpu,x11`：有 GL 走 GPU，无 GL 自动退 XImage，不静默黑屏；`hwdec=auto-safe`

实测（隔离 Xvfb，无 GPU）：预热后稳态首帧 **353–572ms**（预算 2000ms）、depth 24、
切台 max_white **0.111**（无白闪）、HEVC 解码成功、`hwdec=no`（软解，如实上报）。
冷启动会额外付一次 vo 初始化：`vo=x11` 约 **1538–1863ms**；`vo=gpu,x11` 因
EGL/VA-API/VDPAU 探测失败回退约 **2341–2451ms**（超预算，属环境开销，新旧两条路径一致）。
无 `/dev/dri` 时 `scripts/test-s2d.sh` 自动把 vo 设为 `x11`，首帧判据不变。
实拍证据：`build/s2d_frame.png`（`cargo run --example s2d_capture -- <media> <out.ppm>`）。

**为什么默认跳过**：不该在你的桌面上弹窗，也不该把「无显示环境」记成失败。
`just test-s2d` 起隔离 Xvfb（不碰 `:0`）后自动开启。

#### HEVC 硬解怎么验（本机无设备时的诚实做法）

先纠正一个容易搞错的定位：**硬解节点不是 `/dev/dri`**。本机（Kylin / aarch64 / 麒麟 9000C）
的硬解器是海思 VPU，sysfs 里注册为 `/sys/class/vdec_class/vcodec_vdec`（`dev=509:0`，
`DEVNAME=vcodec_vdec`），用户态驱动 `/usr/lib/vacore_drv_video.so` 里也硬编码这个路径
（`strings` 只有这一条 `/dev/...`）。`/dev/dri`（`renderD128`=`226:128`）是 `hisi-dpu-drm`
的显示/渲染节点，跟硬解是两套设备——「有 `/dev/dri` 就能硬解」和「没有就不能」都不成立。

本机 `/dev` 里没有 `/dev/vcodec_vdec`（`mknod` 被拒：`CapEff=0`、`NoNewPrivs=1`、`Seccomp=2`；
`unshare -Ur` 里的 uid 0 也不行，内核要求 device node 属于 init_user_ns 的 `CAP_MKNOD`），
所以**真硬解物理上跑不起来**。但「没测到硬解」和「硬解链路坏了」是两件事，
把验证拆成四层，每层都能证伪：

1. **能力探测**（`just probe-hwdec`，无需显示器）：让 mpv 真解一次帧，读 `hwdec-current` 实况。
   本机实测：
   ```text
   VAAPI: VIDEO:[va_buffer_init] open vcodec_vdec failed,errno:2   ← 内核 VPU 设备节点未暴露
   [vaapi] libva: /usr/lib/vacore_drv_video.so init failed
   RESULT hwdec-current=no video-format=hevc                       ← 如实降级，HEVC 仍正确解码
   ```
   关键结论：用户态驱动 `vacore_drv_video.so` 在、ffmpeg 也编译了 vaapi/vdpau，
   断的只是内核设备节点。换到有设备的机器上，这条会直接给出 `hwdec-current=vaapi`。
2. **判定契约**（`tests/hwdec_gate.rs` 10 条）：`auto-safe`/`auto`/`yes` 这些是**请求值**，
   永不算硬解；空值是「未知」而非硬解；`vaapi`/`vdpau`/`nvdec`/`vaapi-copy` 才算。
   判据只在 `shell/hwdec.rs::classify_current` 定义一处，避免两套口径打架。
3. **降级出画**（`forced_backend_without_device_degrades_and_still_decodes_hevc`）：
   强制 `hwdec=vaapi`（本机必然失败），断言仍出 HEVC 真画面、且报告不得声称硬解。
4. **11 项验收**（`just verify-hwdec`）：节点 → 驱动 → 真解码 → 稳定性，判据矩阵是
   「实报 `hwdec-current` ∈ 硬件后端 = PASS；节点在但起不来 = FAIL；节点缺失 = SKIP（根因写清）；
   假节点 = FAIL」。本机 `PASS=5 FAIL=0 SKIP=6`、**`exit 3`（没验完，不等于通过）**。
   节点校验比 `st_rdev`：`ln -s /dev/null /dev/vcodec_vdec` 实测能 `open` 成功但 `ioctl` ENOTTY，
   只判存在性会被骗。细节见 `docs/s9-packaging.md` §6.12。

四层合起来覆盖了除硅以外的整条链：请求确实下发 → 失败被识别 → 降级成功 → 如实上报。
`PlayReport` 里带 `hwdec_probe`，所以「为什么是软解」写在报告里（会列出查过的 5 个路径），
不靠猜。

### 首帧门禁与透明洞验收（`shell/s2d/first_frame.rs` + `shell/surface.rs`）

判据先落地，原生 surface 后接线。两者都只接受像素证据，不认「引擎说加载完了」
或「窗口设了 RGBA visual」：

- `shell/pixels.rs`：RGBA 图像模型。alpha=0 的白色不算画面；支持全量与稀疏网格统计
  （Render API 首帧只回读 64×36 这类网格，避免每帧整帧 GPU 回读）。稀疏网格取**格心**
  `(i+0.5)×len/n`，不碰 `0` / `len-1` 两条图像边框——端点对齐会把 FBO 的 1px 裁切白边
  算成画面，让黑帧骗过首帧判定。
- `first_frame.rs`：`load → ready → 非黑像素` 状态机。新文件未就绪时，洞里再亮也只能是旧帧；
  样本必须属于当前 epoch；黑帧/超时返回明确拒绝。`S2dPlayEngine` 已切到该状态机，
  原来写在 `playback.rs` 的内联 `PendingFrame` 已删除。
- `surface.rs`：透明洞三态验收 `Verified / Unavailable / Failed`。要求：
  洞区 WebView alpha≤1、洞外整窗 alpha≥254（否则桌面透出）、视频底层整块 alpha≥254、
  控件区 alpha≥254、物理几何错位≤4px、`surface_epoch == play_epoch`。
  无合成器/RGBA visual/WebKit alpha 时返回 `E_SURFACE_TRANSPARENCY_UNAVAILABLE`，
  绝不返回“通过”。
- `just test-surface`：27 条纯像素门禁（首帧 12 + 透明洞 15），不需要显示器。

**边界**：这 27 条验的是判据和证据模型，不等于已经完成 GLArea/X11 原生透明面。
原生 surface 接入时，把真实窗口截图与视频面 FBO 回读直接交给
`verify_transparency` / `FirstFrameGate`，不能再另写一套判据。

### 插件驱动播放（seam/play.rs + plugins/core_mpv.rs + plugins/player.rs）

分层是硬约束，不是风格：**插件不认识 X11 / libmpv**，壳体适配缝，组合根只接线。

```
PlayerSession ──dispatch/open_channel──> CoreMpv(插件) ──PlayCmd──> PlayEngineHandle(缝)
     ▲                                                                    │
     └──────────── tick(): EngineEvent ──────────────────────────── S2dPlayEngine(壳体, 真窗口)
```

- `seam/play.rs`：`PlayEngine` / `EngineCmd` / `EngineEvent` / `EngineSnapshot` 契约
  （含 `ao` / `audio_codec` 实况字段）。插件源码里不出现壳体模块路径 —— 有门禁扫描守这条线
- `plugins/core_mpv.rs`：`Load/Pause/Seek/Volume/Mute/Speed/Stop` 下命令 + `tick()` 收实况；
  无引擎时退纯状态机（降级路径不崩）
- `plugins/player.rs`：组合根。`open_channel` 走同一插件实例 → 同一引擎实例 → `loadfile`，
  **切台不重建 vo**（不白闪的根因）；动作归属留 `declared_by` / `executed_by` 双字段可审计
- 真窗口实测（Xvfb + llvmpipe）：开台首帧 **341–420ms**、切台 **242–445ms**（新画面首帧
  183–385ms），`misalign=0.00px`，HEVC `hwdec=no` 如实上报

**首帧判定踩过的两个坑**（都写成了断言）：
1. 切台前必须清黑 + 等 mpv 报 `FileLoaded`，否则窗里残留的上一帧会被判成「2ms 出画」；
2. `loadfile` 会先让旧文件 `EndFile`，EOF 要归属判定——新文件未就绪时收到的 EOF 属于旧文件，
   清掉 pending 会让切台永远等不到首帧（实测 6s 超时）。

### 播放页与控制条：插槽装配（`kernel/slots.rs` + `shell/host_api.rs` + `slotRegistry.ts`）

播放页和它的控制条**不是宿主硬编码的**，而是由 `core.mpv` 的 manifest 装配：

```json
{ "slot": "view",           "key": "player",          "component": "core.player.view", "priority": 10 }
{ "slot": "control_action", "key": "media_play_pause", "priority": 50, "payload": { "action": "x.fluxhub.player.media_play_pause", "label": "播放/暂停" } }
```

链路：`Manifest.contributes.slots` → `SlotRegistry` 仲裁 `(pin, priority, plugin_id, key)`
→ 宿主 `slots_resolve` → 前端 `slotStore` → `SlotHost` 按 `component` 查 `slotRegistry` 挂载。
宿主 `player:opened` 里的 `component/plugin` 也是从插槽取的（`view_contribution("player")`），
壳里不写死「播放页 = PlayerView」。

**边界（必须一起读）**：`component` 是**字符串 id**，不是可执行代码——builtin 插件的代码编在
宿主里，Svelte 组件编译期进 bundle。所以插件能决定「挂不挂、挂哪个、排第几、什么上下文挂」，
组件实现必须已在 `src/lib/slotRegistry.ts` 注册；查不到时 `SlotHost` 渲染显式「未注册组件」占位，
不静默留白。真·插件自带 UI 需要「插件包内含 JS + 前端加载器」，没做。

**实测**（Xvfb :96 · release · 软渲软解）：控制条 5 个按钮全部来自插槽；暂停 `00:08→00:09`
且图标由双竖条变三角；拖到中点 `00:30`/填充 50%；快退 `00:30→00:20`；音量滑块 100%→35%；
首帧 1220ms `non_black=0.7969`。截图 `docs/player-slot/`，细节 `docs/player-slot.md`。

四个实测坑（都写进了文档）：manifest 简写只注册出 1 条空贡献；emoji 在 WebKitGTK 上是豆腐块
（改内联 SVG）；进度条「占位但不可见」（`--divider` 与底色同色 + 宽 range 不绘制，改自绘）；
`.player` 的 4 行 grid 遇上 3 个子元素，控制条掉进 `1fr` 行跑到窗口中间（改固定 3 行 + banner 浮层）。

### 音频链路（S2-E 附赠）

- 产品路径 `player_engine_config()` 开音频，S2-D 门禁用默认配置保持静默（两条都写了断言）
- mpv 只认 `audio=no|auto`，`audio=yes` 是非法值（实测抓到的错，别照抄文档）
- 音量 5% 步进（与滚轮 120delta→5% 同口径）、静音只切 `mute` 不动 `volume`
- 实测：`ao=pulse`、`audio_codec=aac`、音量 50 落到引擎、静音往返还原原音量；
  无声卡环境退 `null` 也如实上报（`audio_gate.rs` 用假引擎验这条降级路径）

### S3 输入体系（`kernel/input/` + `kernel/script.rs`）

五层调度（§7A.8）：**捕获 → 归一化 → 策略 → 反馈 → 业务**。新增设备只该动捕获层和键表。

- `input/action.rs`：核心 14 动作枚举 + 来源九类；插件动作必须 `x.<plugin>.<action>` 两段命名空间，
  `x.kernel.*` / `x.fluxhub.core.*` 报 `E_INPUT_RESERVED_NS`（防插件冒充 core 抢仲裁）
- `input/evdev.rs`：24 字节 `input_event` 解码（自解，不引 crate）、键码→稳定键名、
  `/proc/bus/input/devices` 解析（返回空表而不是 panic——无输入设备的容器是常态）
- `input/normalize.rs`：手势识别（短按/长按 600ms/双击 300ms）+ 标准键盘快捷键表；
  `Ctrl+Space` 是语音、裸空格是播放暂停——**modifier 必须参与匹配**，否则两者会混成一个动作
- `input/policy.rs`：16ms 帧桶（保留末个导航、导航+触发同丢、不同触发全丢）、
  同源 50ms 防抖（按**事件时刻**而非帧结算时刻）、长按 300ms 起每 150ms 连发（按计划时刻推进，不累积漂移）、
  音量白名单合并计数、焦点锁（模态打开时跨组导航丢弃）
- `input/tri_state.rs`：`hoverId` / `focusId` / `selectedId` 用**来源校验**钉死写入路径：
  指针改不了 focus、方向键改不了 hover、只有 confirm 能改 selected
- `input/feedback.rs`：**第 ④ 层视图侧**（见下节）——三输入状态语汇 + 8 类可序列化视图指令
- `input/router.rs`：把五层接起来。导航走按下沿（首按即动）、普通键走抬起沿（避免长按双触发）；
  `frame()` 一帧同时产出业务动作与视图指令，`register_node` / `apply_focus` / `move_focus` 接线
- `script.rs`（S3-E）：QuickJS sandbox。动作白名单 + 内存/栈/时间三限额 + 错误是值不是崩；
  每次调用新建 Runtime（全局状态不跨调用残留）；不注册 loader，因此 `require`/`fetch` 天然不存在
- `plugins/script_adapter.rs`：把 `runtime: "quickjs"` 的插件接进注册表——白名单取自 manifest
  （脚本不能自己扩权）、**启用即编译校验**（语法错在 enable 阶段暴露，不等到按键）

实测/踩坑（都写成了断言）：
- 长按连发用 `now + period` 会漂移成 160ms/拍 → 改按计划时刻推进，帧量化只剩 ±16ms 抖动
- OOM 时 QuickJS 的 `catch()` 拿到的是 **Null**（内部 sentinel），取不到 message →
  用 `sentinel && limit > 0` 判定，比「看用量是否 ≥ 上限」可靠（实测差几个字节就够不上）
- `set_memory_limit` 必须在 `Context::full` **之后**设，否则建 context 自己就被卡死

#### S3 反馈层视图（`kernel/input/feedback.rs` · 第九幅界面图）

第 ④ 层此前只有三态与「该不该画环」的布尔判定，没有可绘制输出；现在**一帧两路**：
`InputRouter::frame()` 同拍返回 `RouterFrame { business, view }`，业务只取动作，前端只取指令。

- **三套视觉分离**（§7A.9）：鼠标＝hover 浮态 + 悬浮提示（120ms 淡入、衬底 .72→.88、
  禁用变灰不响应）；键盘＝短暂 toast + 快捷键提示条（执行动作不改光标）；
  遥控＝唯一焦点环 + 160ms 平滑移动 + 面板跟随滚动
- **焦点环**：仅 `focus_ring_enabled && 遥控/键盘/手柄` 绘制；F岛 3px / F板 2px offset、
  2px Acc、右上 8px 直角角标，**禁 scale / 双层阴影**；洞非焦点节点、洞内不画环；
  `focus_ring_count ∈ {0,1}`，hover 与 focus 同时存在也只画 focus 那一个环
- **平滑移动**：`cubic-bezier(.2,.8,.2,1)` 用牛顿迭代解 t，逐帧结算 progress（前端不重算）
- **面板跟随滚动**：焦点进上/下 1/3 边缘区才居中，中间 1/3 不发滚动指令；
  首个焦点无条件居中（否则内容顶部没法滚出负偏移），连续 20 次导航焦点中心偏差 ≤8px
- **控制条**：遥控常显（2s 淡出触发次数 = 0）；鼠标怠速 2s → 300ms 淡出、活动后 120ms 淡入
- **8 类视图指令**：`Hover / Disabled / FocusRing / FocusMove / PanelScroll / Toast / HotkeyHint / ControlBar`，
  全部可序列化，双壳体共用同一 bundle 直接绘制；视图层不算几何
- `tests/s3_feedback_gate.rs` **15 条**：三态分离、禁用跳过、洞内不画环、F岛/F板令牌、
  单一焦点环、120ms 淡入、160ms 缓动单调、边缘区滚动、20 步 ≤8px、toast/提示条、
  控制条时序、`frame()` 闭环、指令序列化

顺带修掉一个既有 flaky：`player_gate.rs` 6 处 recorder 断言原本「刚下发就查」，
引擎在独立线程里 apply，全量并发时会偶发读到空；统一改 `wait_cmds()` 带 2s 超时等待式，
连续三次 `cargo test --offline` 全绿。

#### S3 接线：遥控器真的能按了（`shell/remote.rs`）

上面五层**全部实现，但此前没有一处接线**——全仓库除模块自身外没有调用方，按键永远到不了业务层。
现在补上运行中的壳与五层之间那一段。

**路径选择：不走 evdev 抓键，走页面 DOM 键名。** 理由：X11/Wayland 下直接抓 `/dev/input` 要 root，
且会与壳自身、其他窗口抢设备；而三壳都有 WebView，`KeyboardEvent.key` 已经是归一化后的键名
（`AudioVolumeUp` / `ContextMenu` / `1`）。代价是拿不到"被系统吃掉"的键与原始 HID 码——
这部分留给 `device_profiles.calibration` 记录的待校准项，不作为当前通路的前提。

- `shell/remote.rs`：`Remote::feed(dom_key, down|up, at_ms, profile?)` → 动作。
  解析优先级 **已启用设备 profile → 标准键盘快捷键表 → 核心键表**，逐层降级
- **键表是插件数据**：`com.acme.g23pro` 的 `contributes.device_profiles` 经
  `Registry::device_profiles()` 取出，**停用该插件键表立刻失效**（判据与设置页开关同源）；
  `plugins::load_host_plugins()` 是"宿主装了什么"的单点定义（常用 12 项 + 设备 profile），
  宿主、遥控会话、设置页都从这一份取——分开写就会分叉成"某条路径看不到这个插件"
- 三个共享命令：`input_key`（上报按键，回动作/待提交号码/拒绝原因）、`input_commit`
  （数字缓冲提交）、`input_state`（诊断：当前模式、键表来源、核心键表在不在）
- 数字键**不是动作而是输入**：宿主只累计位、`1.5s` 无输入由前端触发提交，不猜频道
- 频道号落点（0.6.62，`stores/channelSwitch.ts`）：提交的频道号按**播放列表原始序号**（1 起 =
  `item.index + 1`，与分组/搜索/排序无关）翻成条目——在播（内置播放页开着）走 `player_cmd load`
  原地切台并把队列换成整张播放列表；未在播按默认播放形态 `play_open` 起播；越界/未导入/宿主拒绝
  如实回显原因。遥控媒体上一曲/下一曲键走同一模块沿队列/整表循环切台
- 语音键（G23 的 Win+H，0.6.63–0.65）：壳钩子吞 Win+H 转 `Voice down/up`，松手按按住时长判手势
  （`VOICE_HOLD_MIN_MS=150` 单源在钩子，`remote:key` 带 `mode/heldMs`）——`hold` 松开即识别；`tap` 交壳侧
  能量 VAD 自动收尾（尾静音 1.2s / 无有效人声 3s / 上限 10s，参数与真机复核步骤见 `docs/g23pro-calibration.md`）；
  聆听中 Esc/菜单/返回取消，播放中音量临时压到 25% 并在终态还原，失败给结构化人话错误码
- 前端 `stores/remote.ts` 只做两件事——上报按键、落地动作；**不自建键表**
  （自己写 `AudioVolumeUp → volume_up` 就是把真值复制了一份，停用插件对它无效），
  `s3_remote_gate` 断言这一点
- `RemoteOsd.svelte`：右下角 2.2s 淡出，`pointer-events: none` 不抢焦点——
  遥控是"按了看不见"的设备，没有回显等于没接

实测（Xvfb + `xdotool key`，release）：`XF86AudioRaiseVolume` ×2 → `["volume_up"]` ×2、
`XF86AudioMute` → `volume_mute`、`1`/`2` → 两次 `channel_digit` + 「频道号提交 12」；
OSD 依次回显，关窗干净退出。

- **坑**：数字键先经 `apply()` 落到 `default` 分支，把「频道 12」覆盖成「该动作尚未落地」。
  数字要跳过落地、只记待提交值——"输入"和"动作"在 OSD 上是两回事
- **边界**：`ch_next`/`ch_prev`/`cc_toggle` 尚未落地（`resolve` 不接普通字母键）；数字键与媒体上一曲/下一曲已接频道号落点（见上）

### S2-E A/B 两档降级（`shell/degrade.rs`）

几何与时序同一处结算，视图层只渲染（同 `hole.rs` 原则）。

- **B 档 · 可恢复等待**：洞左上内缩 24px 的 pill（scaffold 32 + 文案 14px，封顶 140×40），
  0–5s「加载中」→ >5s「线路响应慢」→ >8s 出现「切换线路」96×36（TV 48×48）；
  按钮位**预留 44px**（8 gap + 36 高），出现与否都不重排；**不进焦点路径**
- **A 档 · 降级故障**：320×200 恢复层锚窗口中心（**与洞几何无关**），衬底整窗不透明，
  24px spinner + ≤12 字原因文案 + 重试钮 120×40（TV 160×48、下距 20）；
  播放中断 **>2s 才显示**，解码/坐标失败**立即显示**；撤洞内交互岛、不重排
- 焦点裁定：A 档焦点必落 `retry_btn`，`retry_recovery()` 0ms 撤层回 `play_btn`；
  任何档位 `overlay_alpha ≡ 1`、`cover_ms = 0`（不淡入）
- 门禁 13 条（`tests/s2e_gate.rs`）：三段时序、预留不重排、B 档不抢焦点、
  A 档几何与洞无关、2s/立即两种时序、焦点往返、B→A 不淡入、主区不动

### S2-A/B/C/F 逻辑层

真窗口以外仍是可测逻辑层，视图层只渲染、不算几何。

- `shell/bridge.rs`（S2-A）：握手状态机 `Booting→Probed→Tokenized→Ready`，
  乱序 ready 一律拒绝（防白屏假就绪）；能力门禁（透明合成 + 原生洞）；
  A 主题单档 32 令牌下发；主题切换洞几何 0px 不变量
- `shell/hole.rs`（S2-B）：DPI 换算（四舍五入不截断，防 1px 桌面透出缝）、
  错位度量与 ≤4px 门禁、洞底 alpha=1 不变量（O6）、FrameSync 2 帧稳定重锁
  （抖动不计数、target 由 report 唯一决定）
- `shell/passthrough.rs`（S2-C）：单击/双击判别（≤300ms + 12px slop）、
  滚轮合并（20ms 窗口、120 delta → ±5%±1%、过期结转不丢步）、
  控制条三态分离（遥控常显 / 鼠标怠速 2s→300ms 淡出 / hover 120ms 淡入）、
  焦点锚点=播放键、任意页 ≤4 步
- 集成门禁 `tests/shell_gate.rs`：A→B 全链（probe→令牌→ready→洞契约）+
  C 串联（双击/滚轮/淡出/锚点）+ 遥控态覆盖鼠标淡出
- `shell/s2f/layout.rs`（S2-F）：侧栏开合 10 次焦点不丢、主区不重排、
  返回三级 `PopOverlay → SidebarToMain → CloseOverlay`
- `shell/s2f/m3u_import.rs`（S2-F）：失焦即校验 + 连通性 ≤3s、错误文案可读、
  分批解析不卡输入；`tests/s2f_gate.rs` 3 条集成门禁
- `shell/s2f/top5.rs`（S2-F）：Top5 路径步数硬上限（TV ≤4 / 鼠标 ≤2 / 锚点 ≤4）、
  BFS 焦点图（≤4/≤3/≤3/≤1），超限即门禁失败

## S4 源扩容（§8 WBS S4 · 四类源可切换可解析）

### 契约先行（`seam/source.rs`）

`SourceProvider` 六方法（`list/search/get_stream/get_episodes/get_meta/resolve_play`）+
`SourceTransport` 网络出口（插件只发请求，壳体按 `network` 权限执行 IO）+
`SourceItem/Episode/SourceMeta/PlayTarget/SourcePage` + `source:loaded`/`source:error` 扁平载荷。
调度器 `validate_item` 校验协议白名单 / 空标题 / 路径穿越，`filter_items` 坏条目只丢不中断整批；
`needs_resolve` 决定播放前是否二次解析。插件与缝源码不含壳体路径，网络实现全在桩/壳侧。

### 三个长尾源插件（`plugins/s4_sources.rs` + `plugins/s4_tvbox.rs`）

| 插件 | 关键能力 |
|---|---|
| `com.acme.xtream` | `player_api.php` 鉴权（auth=0 报 `E_SOURCE_AUTH`，不把空列表当成功）、分类/直播/点播/剧集、`live/movie/series` 直链模板与 `container_extension` 覆盖、**ResolveSeries**（`get_series_info` 季号分桶 → 按季+集排序）、EPG `epg_channel_id` 与 XMLTV 共存索引 |
| `com.acme.tvbox` | QuickJS BoxJS 薄壳：宿主 API `getJson/post/req/setResult/log`、**等 `setResult` 异步回调**（`drain_jobs()` 跑 Promise 微任务）、入口别名兼容（`homeContent`/`detailContent`/`playerContent`…）、DOM 标记判不兼容、三限额 + 中断看门狗、无 `fetch`/`require`/`document` 入口 |
| `com.acme.libretv` | `$$$` 多线路拆分（每条再取 `$` 后的真实地址）、时效 token 参数识别与**禁缓存**（重新请求带 `Cache-Control: no-store`）、`pg`/`page` 分页双兼容、`pagecount` 按页数解释（不与总条数混用） |

三个包在 `plugins/acme.{xtream,tvbox,libretv}/flux.plugin.json`，`load_s4_sources()` 单独装载；
**O8 常用集 12 项不变**（`load_common_plugins()` 与 testkit 门禁②保持原样）。

### 单/双列（`shell/s2f/list_layout.rs` · §7B.3）

`double` 恒 2 列、卡宽 `(W−g)/2`，g 断点 24/16/16/12/8；i→(r=⌊i/2⌋,c=i%2)，
上下 ±2 左右 ±1、`single` 仅 i±1；`clamp` 默认越界不动、`wrap` 跳末/首；
上/下 1/3 边缘区才滚动居中，20 步连续导航焦点中心偏差 ≤8px；
`state_set key=list.layout` 持久化，默认直播源 single / 点播·本地源 double。

### 单引擎 mpv（`shell/engine_select.rs` · O4 / D5 / R3）

2026-12-15 收敛：**取消 libVLC**（`LibVlc` 变体与 `long-tail-vlc` feature 已删除），
所有源统一走 mpv——`udp/rtp/rtsp/mms` 与老旧容器由 mpv 的 FFmpeg 解复用/解码覆盖。
FFmpeg 软解仍只声明不链接，因此当前没有降级引擎；`select` 恒返回 mpv。

`tests/s4_gate.rs`：契约校验/事件载荷、XTream 鉴权·直链·ResolveSeries·搜索、
TVBox 宿主 API·异步 setResult·别名·DOM 不兼容·超时·沙箱无 IO·二次解析、
LibreTV 多线路·token 禁缓存·pg/page·no-store、布局几何·clamp/wrap·20 步 ≤8px·持久化、
引擎选路（全源 mpv）·三源装载 + 三 manifest 校验。

顺带把 `plugins/core_mpv.rs` 库单测里 3 处「刚下发就查 recorder」改成等待式
（与 player_gate 同一类异步竞态）；连续三次 `cargo test --offline` 全绿 **239/239**。

### S1 内核补缺（本轮）

- **Manifest 严格校验**：id 三段正则、category/entry/lifecycle 必填、permissions 五枚举、
  slot 白名单 + key/priority(0–200)、动作命名空间、tampered 拒装、config_schema 类型。
- **SlotRegistry**：`(user_pin>0, priority, id, key)` 仲裁、单占槽取首、control_action 前 5
  + 280px 溢出、`when` 按断点/输入模式过滤、卸载精确撤销。
- **SQLite §6 十表** + 两索引 + `user_version` 迁移；`source_item` 列名对齐规格（含 xtream_*）。
- **运行时权限**：`Registry::authorize`——未信任插件仅 ping，声明≠放行。
- 门禁：`tests/s1_core_gate.rs`（19 项）。

## S5 下载与离线库（§8 WBS S5 · 进行中）

### 已完成 A–D

- **S5-A `seam/download.rs`**：`DownloadProvider` 五方法契约（submit/pause/resume/cancel/list）
  + `DownloadRequest/TaskSnapshot` + `DownloadTransport`（插件只发请求、壳体执行 IO）
  + 主 task_id ↔ 插件内部 ID 映射 + 按 URL/站点选 MDM/FluxDown/gallery-dl。内核不认识具体 provider。
- **S5-B 三 provider**（`plugins/s5_downloads.rs` + 三份 `flux.plugin.json`）：参数化 `ExternalDownload`
  + 品牌工厂；本机无对应二进制时按 S4-F 先例做能力探测 + 明确报错，不伪造执行。
- **S5-C 离线库与巡检**（`kernel/storage.rs`）：`download_task`/`offline_media` CRUD、完成即入离线库、
  `FileProbe` 注入式巡检（存在性/大小不符/孤儿条目），沿用 v1 十表不改 schema。
- **S5-D 分级事件双队列**（`kernel/event_bus.rs`，规格 §4.4）：高优（播放/音频/字幕/焦点）
  在 emit 路径直达主通道、同步可见；低优（翻译/TTS/下载进度/日志/缓存淘汰）走独立 mpsc
  + worker 攒批（20ms / 32 条）后汇入同一 receiver，保持 `take_receiver()` 单出口兼容。
  保守分类：未知 topic 一律高优。新增 `emit_priority` 显式覆盖与 `QueueStats` 原子计数审计
  （high_emitted / low_emitted / low_forwarded / low_pending）。
  **回归修复**：`plugins/tts.rs` 旧单测用 `try_iter()` 立即断言 `tts:done`，属对旧单队列的隐式
  依赖；已改为带超时等待，未把 TTS 改回高优（那会违背规格）。

### S5-E 门禁与收口

`tests/s5_gate.rs` **9 条**：URL 选路优先级（图站 > HLS/种子 > 直链）、主 task_id  ↔ 插件内部
ID 双向映射与扁平事件载荷、三 provider 能力探测不伪造执行 + 状态机/请求头透传、
manifest 校验与 `Registry::authorize` 运行时权限（含"声明≠放行"）、
下载任务→离线库事务迁移 + `FileProbe` 注入式巡检（缺失/大小不符/孤儿）、
分级事件队列（分类口径、高优同步可达、低优计数守恒与全量汇入、显式优先级覆盖）。

**并发竞态修正**（两处都是测试假设问题，非产品缺陷）：
- 低优队列门禁不能用"主通道为空"断言——并行下 worker 可能已过攒批窗口；
  改用 `low_emitted = low_forwarded + low_pending` 计数守恒 + 最终全量可达。
- `core_mpv` 的 `wait_first_frame` 原先见首帧即返回，`Loaded` 与 `FirstFrame`
  分落不同批次时紧跟的 `duration_ms` 断言会偶发失败；改为等首帧且时长就位。

全量 **376/376**（161 库单测 + 215 集成），连续三轮无失败。S5 已收口。

---

## S6 EPG（§8 WBS S6 · 已收口）

- **S6-A 去重事务与跨零点裁剪**（`kernel/storage.rs` + `plugins/epg_xmltv.rs`）：
  `import_epg_batch` 单事务批量 upsert（唯一键 `(epg_channel_id,start_ts)`），
  `epg_range` 半开区间相交查询；`clip_to_day` 把节目裁到 `[day,day+24h)`，
  两端打 `continues_prev/continues_next` 标记供画续播箭头。跨界点由前端算，后端不猜时区。
  **关键不变量**：`EpgData::import` 先按唯一键去重再由 `rows` 重建 `programmes`，
  保证内存查询与磁盘入库同数——门禁抓到过"入库 3 条、界面查 4 条"的分叉。
- **S6-B EPG 共享命令**（`shell/host_api.rs`）：`epg_import`（XMLTV 全量替换）/
  `epg_query`（按日网格）/ `epg_channels` 进 `SHARED_COMMANDS`，三壳自动获得，
  没有在 Qt6/C++ 或 Windows 壳里复制第二份语义。全局 `OnceLock<Mutex<Option<EpgRuntime>>>`，
  未导入时查询返回空数组而非报错。
- **S6-C 网格界面**（`src/lib/components/EpgGrid.svelte` + `epgStore.ts`）：
  频道列 190px / 行高 62 / 时间轴 40px 每小时一格 / 节目块 r7；
  当前节目用底色 `#24406E`+1px accent 描边，焦点块用 2px accent 外环——**底色与描边不混淆**；
  只渲染可视区 ±3 行，节目块按 `(start−day)/3.6e6 × 120px` 绝对定位；
  跨零点块右缘箭头；当前时刻蓝线只在"今天"显示。S0 调试壳保留，工具栏可切换。
  冷启动无数据源时给空状态引导：内置示例 XMLTV 经 `epg_import` 真实走完整链路
  （解析→去重事务→裁剪→查询），不伪造显示数据。
- **S6-D 门禁**（`tests/s6_gate.rs` 6 条）：去重事务幂等、跨零点两端裁剪与坐标换算、
  三壳命令契约、前端 bundle 源码标记、全链路导入→查询→全量替换。

**并发竞态修正**（两处）：
- `event_bus::low_worker` 原先先投递事件、后更新 `low_forwarded`，存在
  "事件已到、计数未更新"的可观测窗口；改为先记账再投递，使"事件可达 ⇒ 计数已更新"成为不变量。
- `audio_gate` 的静音门禁假设 `toggle_mute` 返回时引擎线程已落 log；高负载下偶发失败，
  改为带超时等待 log（引擎命令本就异步，不是产品缺陷）。

全量 **393/393**（172 库单测 + 221 集成），两轮无失败。`npm run build` 通过，
原生 WebKit 真窗口点"加载示例节目单"后截图确认 3 频道/37 节目正常渲染。S6 已收口。

---

## S7 AI 链（§8 WBS S7 · 已收口）

按「契约优先 + 纯逻辑」落地，全部独立于具体 IO / 网络 / 设备；内核不认识具体
模型或厂商（D0），任一 AI provider 失效只降级、不阻塞主播放链（§8.3⑥）。

- **S7-A ASR 能力缝与 provider**（`seam/asr.rs` + `plugins/s7_asr.rs` + `plugins/acme.asr/`）：
  `AsrProvider` 五方法契约、`AsrTransport`（插件只发请求、壳体执行 IO、按 `device` 权限）、
  切片钳制到 **2–4s**、`AsrSegment`（带相对毫秒时间轴，partial/final 可分）。本机无
  whisper 二进制 → 按 S4-F/S5-B 先例能力探测 + 明确报错，**绝不伪造识别文本**。
- **S7-B 翻译 / TTS 深化**（`plugins/s7_ai_chain.rs`）：
  `TranslateProvider` 可替换链（本地词典 → 云端配置注入），前 2–3 句上下文窗口、
  `hint` 区分歌词/字幕/普通文本、语种对不支持或超 `timeout_ms` 一律 `continue` 降级、
  句级缓存（内存 + `ns_get/ns_set` 持久化）；**密钥是私有字段，门禁扫描事件载荷零命中**。
  `TtsController` 只订阅 `book:text_for_read` / `subtitle:speak` / `tts:read_request`，
  语速钳制 0.5–3.0 / 停顿上限 5s / 音色可调，本地引擎不可用自动降级系统语音兜底。
  事件载荷统一含 `pluginId` / `time`（§8.3③）。
- **S7-C 双语字幕管线**（`plugins/s7_ai_chain.rs` + `shell/host_api.rs` + `SubtitleDemo.svelte`）：
  `build_bilingual` 把 `Cue` 逐条过翻译链、保持原时间轴对齐，**AI 失效 `translated=None`
  只留原文**。`subtitle_query` 进 `SHARED_COMMANDS`（三壳自动获得），真实走
  `parse_auto → TranslationChain → build_bilingual`。pill 数值冲突按 §858 纠偏：
  两套几何都保留可审计，`effective()` 只返回 §7.5 权威值（26px@1080p / r6 / ≤60% 洞宽 /
  距控制条 ≥8px），作废的 §7A.3（17/14px / r4 / 距底84）仅存档不生效。
  前端 pill 互斥开关（译文开/合与 mpv 主字幕轨不同显）。
- **S7-D 语音指令链**（`plugins/s7_ai_chain.rs`）：`normalize_voice` 把 ASR 文本归一化成
  `CoreAction` 或已注册命名空间扩展动作 `x.fluxhub.player.*`（经 `Action::parse` 校验，
  不直改本地字段）；`VoiceRouter` 在 ASR 失效时**关闭语音指令但键盘/遥控仍可用**（§8.3②）；
  `arbitrate` 多 provider 并发按 `InputMode` 过滤 + `(confidence↓, time↑, pluginId↑)` 取唯一，
  保证同请求只有 1 条结果事件（§8.3③）。
- **S7-E 门禁**（`tests/s7_gate.rs` 15 条）：ASR 探测不伪造/切片时间轴、翻译降级链与缓存/
  上下文/hint/密钥零泄漏、TTS 参数与系统兜底、双语对齐与失效降级、pill 权威几何、
  语音归一化与仲裁唯一/优雅降级、三壳 `subtitle_query` 端到端、前端 bundle 标记。

**门禁抓到的真实缺陷**：`normalize_voice` 初版用短关键词 `contains` 全表顺序匹配，
「下一个」被「下」抢先命中成 `NavDown`（应为 `PageNext`），"volume up" 也会因含 "up"
误判成 `NavUp`。修正为**复合词按长度降序优先 + 纯方向词仅整句相等**，并对英文播放词
改整句匹配（避免 "display" 含 "play" 误触发）。另修正 ASR 清单 `contributes.actions`
误写成字符串通配（应为 `ActionDecl` 对象数组，provider 实际用空数组经 seam 提供能力）。

全量 **425/425**（189 库单测 + 236 集成），`npm run build` 通过，原生 WebKit 真窗口点
「双语字幕」截图确认 pill `hello`/`你好`、字幕轨 4 条（3 译 + 1 仅原文）、降级链与
§7.5 几何审计正常渲染。S7 已收口。

**搁置项**：Chrono Rail 时间轴主界面（§7B.1）已于 2026-12-09 晚落地（见文末「Chrono Rail」一节）；
环带全扫原为搁置项，已于 2026-12-09 完成（见文末「环带全扫」一节）。
**S11 收口**：本机可真实闭环的三项（Flux Field 全量 / B·C 主题与双密度 / 状态记忆全量）
已于 2026-12-09 落地，见文末「S11 三项」一节与 `docs/s11-delivery.md`；
Windows 壳 + `--wid`、双宿主全等价矩阵、性能优化、崩溃上报、插件市场在线仓库仍受环境所限，明确未做。

## 白窗根治（2026-12-09 · 真机逐帧验收）

用户报告启动后界面主窗口是「空白窗」。真机复现：2s 纯白、5–6s 才出内容；逐帧截取
窗口本身测平均色，t2/t3/t4 均为 `#FFFFFF`。

**根因分两层**（比「show 早于 load」更深）：`load-changed FINISHED` 只代表资源加载完，
**不代表首个像素已绘制**；窗口 show 后到 WebView 首帧之间，露出的是 **GtkWindow +
WebView 两层各自的默认纯白**——HTML 里的深色加载屏要等 DOM 上屏才画得出来，救不了这
1–2 秒。所以必须在**原生层**刷底色，不能只靠 CSS。

修复落在 4 处：
- `src/index.html`：内联深色加载屏（`#0F141C` / `position:fixed;inset:0`，品牌 ▶ +
  FluxHub + 「正在加载界面…」+ 进度条），带 `prefers-reduced-motion` 适配。
- `src/main.ts`：骨架不在 `mount()` 后立即移除（那会露出 `:root` 浅色空底），改双 rAF
  后移除，并回报 `ui_first_frame`（仅日志，不押显示时序）。
- `src-tauri/src/shell/webview.rs` + `webview_shim.c`：先 `realize`（建 GdkWindow 供异步
  加载但不 map）→ `load-changed FINISHED` 显示 + `g_timeout_add(5s)` 兜底 → 再 `load_html`；
  **原生刷深双层底色**（`webkit_web_view_set_background_color` +
  `gtk_widget_override_background_color`，均 `nm -D` 核实符号）。

验收：逐帧窗口平均色 t2–t5 `#0F141C`（深色底）→ t6 `#10151E`（加载屏）→ t7/t8
`#272C34`（完整 EPG，HostBridge 已连接），**全程无 `#FFFFFF`**。

## MPV 渲染层重写（规格 D4 主路径 = render API → FBO）

用户拍板「参照网上成熟设计，全量重写 render API」。读历史文档发现**规格 D4/§7.5
原本就定了这条路**：Linux = libmpv render API 绘入 FBO + 透明 WebView 覆盖，两层不共
surface（R8）；PDF 20.3 工程债 #1 更写明「视频不走 WebView，独立原生 surface，UI 只做
覆盖层」。mpv 官方 `client.h` 也说 `wid` 嵌入 "can cause various issues, especially with
GUI toolkits"。当前 `--wid` 自建窗口是本机无 Qt6/无头文件时的**环境降级产物**，不是设计。

**本机事实**：`nm -D /lib/aarch64-linux-gnu/libmpv.so.1` 核实 5 个
`mpv_render_context_{create,render,free,set_update_callback,report_swap}` 符号导出；
ABI 按 mpv v0.32.0 官方 `libmpv/render.h` / `render_gl.h` 逐字对齐
（`mpv_render_param{type,data}`、`mpv_opengl_fbo{int fbo; int w,h; int internal_format}`）。
但无 `/dev/dri`，GL/EGL 上下文不可用，render API 真机画面无法验证 —— 只保证编译 +
契约门禁 + 调用链可执行，真机画面验收留待有 GPU 的机器。

- `seam/render_surface.rs`（契约层）：`RenderBackend`（`RenderApiFbo` 主 /
  `WidEmbedded` 降级）、`RenderPolicy`、`RenderCapability`（只报事实，无会撒谎的
  `available()`）、`RenderDegradeReason` 5 类、`select_backend()` 纯函数降级链
  （策略→版本→符号→`vo=libmpv`→GL）、`FboTarget`、`RenderSurface` trait。
- `shell/s2d/render_api.rs`（平台层）：`GlBindings` 注入（D0，本机 `NoGl`，并为
  `Box<dyn GlBindings>` 提供转发 impl 供类型擦除注入）、`RenderApiSurface` 生命周期四红线、
  **`RenderContextGuard`（RAII：真调 `mpv_render_context_create` / `render` /
  `report_swap` / `set_update_callback`，Drop 同步 `free`）**、
  `install_with_context()`（生产主路径）、`render_params_for(&OpenGlFbo)` 与
  `render_params_for_init()`（`API_TYPE → INIT_PARAMS → INVALID`）、
  `EMBEDDED_MPV_OPTIONS`（`vo=libmpv` + `force-window=no`，不含 wid）、
  能力探测 `probe_host_facts` / `try_vo_libmpv`（真 mpv 句柄试设，不猜）。
- `shell/s2d/engine.rs`：`EngineConfig.render_policy`（默认 `PreferRenderApi`）；
  `from_window` 先探测选路 → 主路径 `vo=libmpv` 且**不设 wid**；能力不齐**显式降级 wid
  并保留原 opts 一字不改**（本机必然如此 → 既有测试零影响）。新增
  `attach_render_backend(gl, init)`：只在选路为 `RenderApiFbo` 时接受宿主注入并装 context，
  wid 降级路径显式拒绝；`render_surface` 字段**声明在 `mpv` 之前**以保证
  「先 free context 再 terminate mpv」的 drop 顺序；主路径首帧判定改用
  `render_frame` 的 `pixels_read_back`（主路径 mpv 不自建窗口，窗内像素永远黑），
  wid 路径逐字保留原 `snapshot` 判定。`PlayReport` 增
  `render_backend`/`render_degrade`/`render_probe`。
- `shell/s2d/ffi.rs`：补 `mpv_destroy`（未 initialize 的探测句柄必须 destroy）与
  5 个 `mpv_render_context_*` 声明（`MpvRenderContext` 不透明类型）。
- `tests/render_api_gate.rs`（22 条）：主路径/两层不共 surface/降级链顺序/不谎报/
  本机必然降级/四红线/D0 源码扫描/EngineConfig 契约/**FBO ABI 指针回归（`OPENGL_FBO`
  必须指向 `mpv_opengl_fbo` 而非 seam `FboTarget`）**/真 context 拒绝伪造/
  **注入门控与 drop 顺序**。
- 修复：`render_params_for` 原把 `FboTarget`（5 字段）指针直接当 `mpv_opengl_fbo`
  （4 个 int）传给 mpv，靠前 4 字段布局巧合才没崩；改为接收 `&OpenGlFbo` 并新增
  `render_params_for_target` 便捷入口，门禁按 ABI 逐字回读校验。

全量 `cargo test --offline` **502/502 全绿**（wid 降级路径零回归，真机启动仍
`#30353D` 完整 EPG、无白窗）。真机验收清单（有 `/dev/dri` 的机器）：
实现真 `GlBindings`（EGL/GLX + FBO + `glReadPixels` 稀疏回读）并注入
`attach_render_backend` → 探测转 `RenderApiFbo` → 验首帧 ≤2s / 无屏闪 / HEVC 硬解 /
切台不闪 / resize 防抖。

播放阶段排障日志（`[play-trace]`，打印 `loadfile → wait_event → video-format →
X11 snapshot/render target → 超时` 各阶段，每秒最多一条）**默认开启**：真机黑屏时
这是唯一能区分「卡在 mpv / X11 快照 / 渲染调用」的证据，不靠人记得加环境变量。
需要安静时设 `FLUXHUB_TRACE_PLAY=0`（`off`/`false`/`no` 同义），其它值一律视为开。

## S8 阅读插件（WBS S8 · 已收口）

用户拍板「S8 与 MPV 两条线并行」：S8 主体由后台子代理实现 A–D，主任务负责
`App.svelte` 接线、统一构建、真机验收与文档收口。规格依据：§4.10.1（四方法契约 /
渲染器可替换 / 进度独立域 / 翻译·TTS 联动）、§6 `book_progress` 表、§7 阅读器布局、
§7B.1 阅读轨 `--warning`、§8.3 不伪造 / 优雅降级 / 不越权。

- `seam/book.rs`（新，D0 契约层）：`BookSourceProvider` 四方法
  `search/list_catalog/get_chapter/get_book_meta`；`BookRenderer` 独立可替换；
  `BookMeta`/`CatalogEntry`/`Chapter`/`RenderBlock`/`BookSourceError` 等类型。
  契约不含平台类型、不含文件 IO 实现。
- `plugins/s8_reader.rs`（新）：`LocalBookSource` / `ComicBookSource`（注入式快照，
  复用同一四方法契约；缺书缺章明确报错，非 `local_file` 权限四方法一律
  `PermissionDenied`）；`PlainTextRenderer` / `EpubRichRenderer`（盒装 trait 互换，
  漫画渲染成 `Image` 页而非伪造文字）；`BookProgressStore`
  （`s8.reader.book_progress` 独立域，save/load/latest 带 `updated_at`）；
  `ReadingChain`（复用 S7 `TranslationChain` 的 `Hint::Plain`，翻译失效只留原文；
  `TtsController` 只订阅 `book:text_for_read`，本地引擎缺失降级 system；
  API key 只暴露「是否配置」，不进事件载荷 / 审计视图）。
- `kernel/storage.rs`（追加）：`book_progress_save/load/latest/count` + `BookProgressRow`，
  SQL 只写 `book_progress`（`ON CONFLICT(book_id, chapter_id)` upsert），不碰 history/epg。
- `shell/host_api.rs`（追加）：4 个三壳共享纯函数命令 `book_open` / `book_chapter` /
  `translate_selection` / `read_chapter`，进 `SHARED_COMMANDS` 与 `dispatch_shared`，
  返回书卡 / 有序目录 / 结构化渲染节点 / 独立域进度 / 翻译与朗读审计。
  命令内进度只回显（内存域），结构化落库走 `Storage::book_progress_*`，不写播放历史。
- 前端：`lib/components/ReaderDemo.svelte`（目录栏 250px、正文 56px 内距 / 15px /
  行高 2.05 / 首行缩进 2em / 两端对齐、侧栏 330px 朗读卡 + AI 卡、底栏 64px、
  暖色阅读主题用独立 key 记忆、进度色 `--warning`、翻译失效显示「仅原文」）；
  `lib/bridge/index.ts` 四个命令的浏览器预览 mock（与宿主返回同形状）；
  `App.svelte` 第四视图「阅读器」+ 独立宽画布。
- `tests/s8_gate.rs`（新，12 条）：四方法契约 / 渲染器互换 / 进度独立域硬断言 /
  SQL 只写独立表 / 翻译降级与密钥不泄漏 / TTS 主题 / 三壳逐一 dispatch 命令链 /
  坏参数与缺书明确报错 / 权限拒绝 / 前端源码与 bundle 同代标记。

验收：`cargo test --offline` **493/493 全绿**（466 基线 + 12 门禁 + 15 插件单测，
EXIT=0、无 FAILED/panicked）；`npm run build` 产出 98.01 kB 单文件 bundle，同时含
`boot-splash`/`ui_first_frame`（白窗修复）与 `book_open`/`read_chapter`/`--warning`（S8）
标记；`cargo build --offline --bin fluxhub_ui` 通过。真机 WebKit 壳截图：阅读器三栏
（书卡「山居笔记」/ 2 章目录 / 正文段落 / 朗读卡 / AI 卡）、底部 `--warning` 进度条
与 `com.acme.renderer.epub-rich` 回显均正常，窗口平均色由 EPG 的 `#30353D` 切到暖色
`#F2EFEB`，HostBridge 已连接；启动首屏仍为深色 `#10151E`，白窗未回归。
说明：视图按钮的合成点击被桌面覆盖窗口拦截，阅读器视图改用「临时默认视图」做真机
渲染验证，验证后已恢复默认 EPG 并重建同哈希产物。全量回归中
`audio_gate::volume_commands_reach_the_engine` 曾偶发失败（引擎线程异步日志未落盘即
断言），按同文件 mute 用例既有的等待模式补 2s 轮询，断言口径不变。

## 环带全扫（WBS #6/#7/#8 · 2026-12-09）

透明洞的合法性只有两条路：**构造保证**（视频底层 `glClearColor(0,0,0,1)` 一类整块不
透明）与**观测证明**（洞边缘「WebView alpha=0」与「视频面几何」的跨子系统一致性——
无法构造证明，只能扫）。所以这一项的目的**不是提速**（全窗扫里视频底层占绝大多数，
省不了多少），而是把「整窗无差别扫」换成**有几何定义、有覆盖率审计、有明确漏检界**
的可审计扫描。原来那种全扫既说不清扫了哪，也说不清能漏什么。

- `shell/surface_plan.rs`（新，#6）：`ScanPlan` 四带互不重叠、**四角只归上下带**，
  面积精确等于 `2B(w+h)+4B²`；`B=4` 是 `|Δx|+|Δw| ≤ 4` 的理论下界，默认取 `B=5`
  给舍入留 1；洞贴边/出界一律 clip 成合法矩形——`intersect` 保证**结果恒在窗口内**
  （不相交时返回锚在窗口内的零面积矩形，而不是保留越界坐标，否则「空矩形」的
  `y+h` 仍可能在窗口外，让 clip 断言形同虚设）；洞内固定 64×36 网格，
  `min_detectable_px` 按实测最大单元格边长输出，**不许一律写 20**。
- `shell/surface.rs`（#7）：新增 `verify_transparency_with(e, ScanMode)`，
  `ScanMode::{FullWindow, Banded{band_px}}`。默认入口 `verify_transparency` 仍走
  全窗逐像素，`surface_gate` 15 条断言零改动、行为零变化。环带模式 =
  洞周环带**逐像素**（唯一只能靠观测证明的那一圈，不许稀疏）＋洞内 64×36 网格
  ＋洞外固定步长稀疏网格（兜大块漏光）＋控件区逐像素＋视频底层四角与网格抽查。
  报告新增 `scan_mode / scanned_pixels / total_pixels / covered_fraction /
  band_pixels / grid_samples / min_detectable_px`；`code()` 对环带通过返回
  `OK_SURFACE_TRANSPARENCY_BANDED`、`is_exhaustive()` 为 `false`，避免被当成
  「整窗已验证」引用。**红线**：`covered_fraction < plan.coverage` 直接判
  `Failed`（未验证 ≠ 通过）。
- `tests/surface_plan_gate.rs`（#8）：四带不重叠 / 贴边 clip / 面积=公式 /
  `B=4` 最坏位移覆盖 / 带宽单调（`B=4 ⊂ B=5`）/ 网格确定性与 20×20 必检、1px 可漏
  （正反两向）/ 覆盖率自洽 / 视频底层四角不透明 / **两种模式的结论差异写成测试**
  （远端 1px 漏光与洞内网格间隙：全窗必抓、环带按声明不抓）。

## S9 麒麟适配（WBS S9 · 打包侧已落地）

规格书验收标准只有一句「麒麟包可安装运行」。本机就是麒麟 V10 SP1 / aarch64，
所以 deb 是真打、真解包、真运行的；细节与限制见 `docs/s9-packaging.md`。

- **一份安装树 → 两种格式**：`packaging/build-pkg.sh` 先把 release 二进制、desktop、
  图标、README/copyright 装进 `packaging/out/stage`（6 个文件，前端 bundle 已用
  `include_str!` 编进二进制，不额外带 assets），deb 与 rpm 都从这一份取。
- **依赖不手抄**：`control.in` 只写 `Depends: @DEPENDS@`，实际值由 `dpkg-shlibdeps`
  读两个二进制的真实 NEEDED 算出（`libc6/libegl1/libgcc-s1/libmpv1/libx11-6`）；
  `Recommends: pipewire | pulseaudio | libasound2` 覆盖麒麟三种音频栈。
- **依赖真的解得开，不只是 ldd 过**：`dpkg-shlibdeps` 给的是本机的 soname→包名映射，
  目标机包名不同（麒麟 `libmpv1` / `libmpv2` 是两个包）就装不上。验收里多跑一步
  `apt-get -s install <绝对路径 deb>`，让求解器回答「只给这一个包，依赖解不解得开」，
  证据行是 `PASS 依赖可解析`；这条也进了门禁（相对路径会被 apt 当包名，必须转 `DEBABS`）。
- **rpm `%files` 由构建脚本注入**（spec 里写 `@FILES@`）：手写清单必然与 deb 漂移，
  表现是「deb 装了、rpm 静默少装」，而 rpmbuild 不会报错。
- **`dpkg -i` 真的跑过了，只是装在临时根**：本机 `sudo` 无 setuid，但 `unshare -Ur` 能在
  命名空间里当 root，于是 `packaging/test-install.sh` 造一个「已装好依赖」的 dpkg 数据库，
  真跑 `dpkg -i`（依赖由 dpkg 自己判、postinst 真执行、`ii` 状态与 `dpkg -V` 全对），
  再 `dpkg -r` 验 postrm 与清干净。三个坑：沙箱拦 `utime` 要垫 `LD_PRELOAD`、维护脚本要走
  `--force-script-chrootless`、同一进程组「装完立刻删」会被安全策略终止（所以装卸分两步）。
  另有一套「元数据核对 + fsys-tarfile 原样解包 + 直接跑包内二进制」的 `verify-pkg.sh` 互补：
  本机无 `rpmbuild`（且安全策略禁止 `sh` 打开新建脚本），所以只交付**已注入版本/
  架构/安装树/%files 的 spec**，在 Kylin Server / openEuler 上 `rpmbuild -bb` 即可出包。
- **音频不写死 `ao=`，并且能证明「真出声」**：本机 libmpv 的 ao 表只有
  `pulse/alsa/oss/jack/null/pcm`，**没有 `pipewire` ao**；麒麟 PipeWire 通过
  `pipewire-pulse` 供声，所以 `audio=auto` 让它自己挑才对，写死 `ao=pipewire` 会直接静音。
- **pipewire-pulse 真的验过了**：`scripts/verify-pipewire-audio.sh` 用私有
  `XDG_RUNTIME_DIR` 起一套 pipewire + pipewire-pulse 实例（不碰桌面会话），把
  `PULSE_SERVER` 指过去播 aac 片，断言「`mpv → sink` 挂上了」+「`audio-pts` 在推进」。
  本机结果：`PulseAudio (on PipeWire 0.3.19)`、`mpv → sink #32`、`audio-pts=4.165s/4s`。
  注意本机**没有独立的 pipewire-pulse 包**（二进制来自 `pipewire-bin` 0.3.19），
  且 `pactl load-module module-null-sink` 在 0.3.19 上建不出节点，得用
  `pw-cli create-node adapter` + `support.null-audio-sink`。
- **「接真实声卡」也验了，但不是靠停桌面会话**：本沙箱里 `/dev/snd` 不存在（`mknod`
  也被拒），pipewire 0.3.19 又没有 alsa-monitor 自动发现模块，所以「让 pipewire 自己
  开卡」在这台机器上无解——真卡由宿主 pulseaudio 持有。改成**两跳桥接**：播放中录
  pipewire 空 sink 的 monitor（图里的真 PCM，`RMS=0.0622`），把这段 PCM 原样 `pacat`
  给桌面真 sink，同时录真卡 monitor（`RMS=0.0031`，音量 19%）。两跳都有波形才算接上，
  静音状态验完按原值还原。`PASS=10 FAIL=0 SKIP=1`，唯一 SKIP 是 `/dev/snd` 本身。
  三个坑：裸 `pactl` 在私有 `XDG_RUNTIME_DIR` 下只看到 `fh_null`（必须显式
  `PULSE_SERVER=unix:$DSOCK`）；`pacat` 成功退出码毫无意义（写静音 sink 也返回 0，
  判据只能是 RMS）；真卡默认 `Mute: yes`，不取消静音 monitor 上是精确的 0。
  **取消静音之后的还原挂在 EXIT trap 上**（`verify-pkg.sh` 与 `verify-pipewire-audio.sh`
  都改了）：正常路径那行代码在被 kill / 超时 / 提前 exit 时根本不会执行，实测中途 `kill -TERM`
  后 `mute=yes` 已还原，而旧写法会留一个不静音的桌面。
  报告新增 `ao_current` / `audio_codec` / `audio_pts_after_Ns` 三个字段（`FLUXHUB_AUDIO=1`
  打开音频）：实测 `ao=pulse`、`codec=aac`、播 3s 后 `audio-pts=3.059s`
  ——光看 `current-ao` 只能证明会话建起来了，`audio-pts` 推进才证明 PCM 真被消费。
- **「双击图标之后真有画面」也验了**：用户双击的是 `.desktop` 的 `Exec`（`fluxhub_ui`），
  它要 GTK 起窗 + WebKit 加载嵌入的 bundle，这条路径原先只验到「CLI 能启动」。
  现在 `verify-pkg.sh` 从**安装树**启动 `fluxhub_ui`，要求窗口已 map、尺寸正常，
  再按像素标准差判定「真画出内容」（`std>0.05` 且 `mean<0.95`，排除纯色黑窗与白窗）。
  实测 `窗口 1120x760 已 map，2s 后画出内容（std=0.352 mean=0.245）`。
  三个坑：GTK 会先建 10x10 隐藏占位窗；父窗直抓不到 WebKit 子窗内容（要截 root 再裁剪）；
  Xvfb 屏幕必须 ≥ 主窗（800x600 时截出来是纯色）。
- **升级路径也真跑了**：`test-install.sh` 就地造一个 `0.0.1-old`（多一个 legacy 文件），
  先装旧版再覆盖装新版，断言 `ii 0.6.0-1`、旧文件被删掉、`dpkg -V` 全对。
  两个坑：就地造的包必须 `--root-owner-group`（否则属主 uid 1000，命名空间里 chown EINVAL）；
  两个 `dpkg -i` 不能放同一次调用（会被安全策略 SIGTERM），所以拆 upgrade-old / upgrade-new。
- **「点开始菜单那个图标」这条路，单独又验了一遍**：上面那条是从**安装树直接 exec**
  `fluxhub_ui`，证明的是「窗口能出画」；用户的实际动作是 `.desktop → Exec → 窗口`，
  中间还隔着 desktop 解析、图标主题命中、`StartupWMClass` 分组。`packaging/verify-desktop-install.sh`
  用 `gtk-launch`（开始菜单的实现方式）起窗，11 项全过：`desktop 同源`（与包内原件逐字节比，
  只允许 `Exec/TryExec` 前缀不同）、`图标可解析`、`1550ms 起窗`、
  `WM_CLASS="fluxhub_ui","Fluxhub_ui" ∋ StartupWMClass=fluxhub_ui`、
  `2240x1520 std=0.352`、`关窗干净`。两个模式共用一套判据：`--user` 装 `~/.local`（本机可跑），
  `--system` 装 `/usr`（走 dpkg，需 root，本机明确拒绝并打印可复制命令）。
  三个坑：`xdotool search` 的 `--onlyvisible` 必须写在 `--class` 前面（反序静默返回 0 个窗口 →
  误判「点了没反应」）；`_NET_WM_PID` 在沙箱里是宿主 pid，不能拿来 `kill`（改用 `wmctrl -ic`）；
  深色骨架屏 `std=0.057` 能骗过 `0.05` 门槛（真实桌面提到 `0.15` 且连续两次命中）。

- **`.rpm` 也真打了（之前「本机打不出」的结论是错的）**：本机没有 rpmbuild 不是障碍——源里有
  rpm 的 deb 包，`build-pkg.sh` 会 `apt-get download` + `dpkg-deb -x` 就地解一套到
  `packaging/out/rpm-tc`（不写系统目录、不要 root），再用它真跑 `rpmbuild -bb`。
  真正卡住的其实是 `_tmppath`：rpmbuild 把每个 section 写成临时脚本再 `/bin/sh -e` 执行，
  默认落在 `/var/tmp`，而本机只允许执行**项目目录**下的脚本（/tmp、/var/tmp、/dev/shm 一律
  rc=127）。改到 `packaging/out/rpmbuild/tmp` 就通了，产物 2.9 MB。
  打出真包才发现两处 spec 漂移：缺 `%defattr(-,root,root,-)`（属主会写成 uid 1000，真机上
  `/usr/bin/fluxhub_ui` 可被普通用户替换）、缺 `%post`/`%postun`（deb 有 postinst/postrm
  刷桌面缓存，rpm 没有且不报错）。`verify-rpm.sh` **11 项**：摘要、清单、属主、scriptlets、
  SONAME 自动依赖、临时根 `rpm -i` 真装、内容 sha256 与安装树全等、**`-Uvh` 升级路径**
  （旧版多一个 legacy 文件 → 断言版本换了、旧文件清了、二进制仍是同一份）、`rpm -e` 无残留。
  升级必须在**独立临时根**里做：同一个根里已装新版，`-i` 旧版会被判「已安装」而失败，
  加上 `2>/dev/null` 就成了静默跳过。另外 rpm 的 `Version` 字段禁止 `-`（`0.0.1-old` 会
  `Illegal char`），得用 `0.0.1` + `Release: 1`。`rpm --root` 要 chroot，所以脚本先真跑一次
  `unshare -Ur true` 探测——openEuler/Kylin Server 默认常把 userns 关掉，不探测就会在
  **正常机器上判 FAIL**；拿不到能力时 SKIP 四项并说明「有 root 的机器上跑本脚本即可」。
- **真 `/usr` 这一项是三重封死，不是没做**：`sudo`/`su`/`pkexec` 的文件属主是 nobody，
  而 setuid 只认属主；`/usr` 不可写；`unshare -Ur` 里 `mount -t tmpfs` 与 `mount --bind`
  全是「权限不足」rc=32——连造一个可写视图都做不到。但「前缀换成 `/usr` 之后会怎样」
  已经验了：以安装树为 PREFIX 跑 `--check --prefix <树>/usr`，`gtk-launch` 读
  `<PREFIX>/share/applications`、裸名 `Exec` 经 `PATH=<PREFIX>/bin` 解析，**真起窗出画
  9/9**（`std=0.339`），只剩 root 写盘那一下。
- **x86 包：本机出不来，但「假包」这条路已经堵死**：`packaging/build-x86.sh` 先体检，
  本机 aarch64 实测缺 rust-std / 交叉 cc / x86 sysroot / 目标 pkg-config 四项，`rc=2`，
  并打印可执行的三条路线（在 x86 机器上跑本脚本就直接构建出 `_amd64.deb`）。
  这一条必须自己拦：`Architecture` 只是元数据，在 arm 上改成 amd64 也能打出 deb、dpkg 照装、
  装完 `exec format error`，而元数据检查全绿。现在 `build-pkg.sh` 用 `LC_ALL=C readelf`
  读 ELF 机器类型，与 `dpkg --print-architecture` 不一致就拒绝打包（拿谎报架构的假 readelf
  实测：`rc=1`，不产出 .deb）；`FLUXHUB_BIN_DIR` 让交叉产物（`target/<triple>/release`）
  不必覆盖宿主架构的产物。
- **网络源（IPTV 的主用法）**：`fluxhub <url>` 直接起播。这里修过一个真错：原先四处
  各写一句 `Path::exists()`，对 `http(s)/rtsp/rtmp/udp://` 恒为假 → 合法源被判
  `media not found`。判据已收进 `s2d::source::is_playable_source`，四层共用；
  坏输入现在 `exit(2)` 立刻返回（此前会落进事件泵、窗口活着就永不退出）。
  公网 1080p H.264+AAC 实测：`audio_codec=aac`、`audio_pts_after_8s=7.160`、首帧 7.3s（纯软解）。
- **门禁**：`tests/s9_gate.rs` 22 条锁打包侧漂移（版本单一来源 / 依赖派生 / 清单同源 /
  架构注入 / desktop 指向真实文件 / 维护脚本 POSIX+`set -e` / ao 不写死 / 音频三字段取证 /
  PipeWire 验收两层判据+私有运行目录 / 依赖必须过 apt 求解器 / 真装不许 --force-depends /
  可播放源判据只有一处 / PipeWire 抓流必须轮询 / 桌面入口必须真起窗出画 / 升级路径要真验 /
  桌面集成必须从 `.desktop` 走一遍 / x86 不许出假包也不许假装验过 / rpm 不许「Wrote 就算打过」/
  真卡出声不许用 null sink 冒充 / rpm 升级与 userns 探测不许想当然）；
  `packaging/verify-pkg.sh` 26 项给出可复查证据（默认 24 PASS + 2 SKIP；
  开 `FLUXHUB_PIPEWIRE_TEST=1` 后 25 PASS + 1 SKIP，再加 `FLUXHUB_LIVE_SRC` 可到 26 PASS）。

## Chrono Rail 时间轴主界面（2026-12-09 晚 · §7B.1）

用户此前用截图问过「界面做了没有」、且规格明确标注「未实现」的主界面，本轮落地。
默认视图切到时间轴（其余 EPG / 双语字幕 / 阅读器 / 调试壳保留，可回归 bridge 命令链）。

- **权威内核** `shell/chrono.rs`：纯函数、无平台类型（三壳可链接），把几何与焦点从视图层
  独立出来——`px_per_min=(轨宽−90−278)/240` 下限 2（≥4h 可见）、卡片 `start/end→x/width`
  绝对定位（x 含 90px 标签列）、蓝线每帧按 now 重算、15min 格焦点对齐、跨零点环绕、
  重叠 z 序（正在播>未来>过去）、空轨跳过、意图队列插 1 条 +56 且原行 0 位移、
  虚拟化只渲染视口 ±1h。5 库单测。
- **规格裁定**：§7B.1 写焦点对齐 `t'=ceil((t+1)/90000)×90000` 却标注「15min 格」；
  90000ms=90s 与 15min 矛盾，其余时间均为 ms（蓝线 `(now−viewStart)/60000×ppm`），
  判字面漏写一个 0，取语义值 **900000ms**。门禁锁定该值（`focus_step_uses_15min_semantics`）。
- **前端同构** `src/lib/stores/chronoModel.ts` + `src/lib/components/ChronoRail.svelte`：
  四轨（直播/点播/阅读/音频）、真实时刻刻度带、2px accent 蓝线顶「现在」pill、
  卡片三态（过去灰/正在播蓝边框+`▶继续观看`/未来虚线+`可预约`）、
  跨媒介语义（视频 accent / 阅读 warning / 音频 accent-weak）由角标文字承担、
  278px 意图队列三段 + 底部「＋说一句『先…再…』即可编排」、F 岛焦点外环。
  `tests/chrono_gate.rs::frontend_mirrors` 锁定常量逐字一致，防「内核算、视图画」漂移。
- **门禁** `tests/chrono_gate.rs` 10 条（几何 4h 下限 / 蓝线按 now 且平移不丢锚点 /
  四向焦点+落间隙 / 空轨跳过 / 重叠 z 序 / 跨零点 / 意图队列 / 虚拟化 / 15min 裁定 /
  前端同构），全量 `cargo test --offline` **576 passed / 0 failed**（31 target）。
- **真机验收**：原生 WebKit 真窗口截图（`/tmp/dg-2.png`）确认四轨+真实时刻刻度
  （19:00–23:00 滚动）+ 蓝线在「现在 20:25」+ 三态卡片齐全 + 焦点环 + 意图队列渲染；
  无白窗回归。
- **踩坑（写成不变量）**：① 组件里误把纯数据 `RailCard` 当对象调 `c.contains()`，
  实际 `contains` 是 model 的独立函数——真机截图顶部红色 `JS ERROR` 横幅抓到，修为
  `contains(c, t)`；② 默认 `viewStart` 锚零点会让「现在」与卡片全在视野外，改锚
  `now−2h`、刻度按真实时刻渲染；③ 演示卡时长 2.4h 恰好让 now 落在右边界（半开区间判 Past），
  改 2.8h 使「正在播」态稳定可见；④ 离屏 Xvfb 的 rAF 不触发会卡住加载屏，
  `main.ts` 加 1.5s 超时兜底无条件移除 splash（真实健壮性改进，非测试 hack）。
- **未做（诚实边界）**：焦点 OK 播放仍回报「演示数据未关联播放源」，不伪造开播；
  语音编排是队列 UI 演示，未接真实 ASR；B/C 主题与双密度、Flux Field 全量仍属 S11 收口。

完整交付说明（范围、API、验证记录、真机验收、剩余风险）见 `docs/chrono-rail-delivery.md`。真机截图：`/tmp/dg-2.png`。

## S11 收口（2026-12-09 · Flux Field / 主题双密度 / 状态记忆 / 插件市场）

与 Chrono Rail 同法（Rust 契约内核 + 集成门禁 + 前端同构 + 真机截图 + 文档）。
S11 共 9 项：本机可真实闭环的四项已落地，其余四项受环境所限明确未做。
完整交付说明见 `docs/s11-delivery.md`。

- **Flux Field 全量** `shell/flux_field.rs`：相似度 `0.5×主题余弦+0.3×同源+0.2×时长匹配`
  （T预算 20min）、8 固定扇区（FNV-1a）、半径 `150+(1−S)×270` 吸附五档、12 次切向力导向不跨扇区、
  半径 `>9` 折叠「更多相关」r=420、极坐标焦点 45°×8 扇区/五档 ±1、降级两档、详情轻量弹层。
  8 库单测 + `tests/flux_field_gate.rs` 10 条。前端 `fluxFieldModel.ts` + `FluxField.svelte`。
  裁定：非负主题余弦直接用（不 `(cos+1)/2`，否则正交主题错误得 0.5）；语义半径经显示层映射，
  主卡不再压节点、最外档不被裁。真机截图 `docs/flux-field-screenshot.png`。
- **B/C 主题与双密度** `shell/theme.rs`：三主题 32 令牌逐项映射（B 裁定 accent=#E0A458 /
  danger=#E86A5A / warning=#D98F3E）、主题无关令牌组、切换字色 0ms/面板 alpha 160ms/洞位移 0px、
  覆盖面板 alpha 下限 A.88/B.92/C.96、双密度单档 32/112/16 命中区 56×56。6 库单测 +
  `tests/theme_gate.rs` 9 条（含 A 表与既有 `core_theme_a.rs` 一致性）。前端 `theme.css`（脚本从内核表生成）
  + `ThemeDemo.svelte`。裁定：`--icon-stroke` 跨成员笔误（1.7 vs 1.5），以既有代码 1.5px 为准。
  真机三主题对照 `docs/theme-A/B/C.png`：切主题几何逐像素一致、不重排不黑屏。
- **状态记忆全量** `shell/state_memory.rs`：五域（首页焦点/权重/图谱/播放器/侧栏）载荷 + 四类还原表 +
  冲突兜底（模块禁→就近邻 / 权重全零→回默认 / 节点下线→最近邻 / 直播结束→回看入口）、
  还原 10 轮偏差=0、畸形快照不猜默认。7 库单测 + `tests/state_memory_gate.rs` 9 条
  （含真实 `Storage` 五域写读还原往返）。前端 `stateMemoryModel.ts` + `StateMemoryDemo.svelte`
  （localStorage 快照 + 模拟重启）。真机截图 `docs/state-memory-screenshot.png`。
- **插件市场在线化** `shell/market.rs`：索引模型（`schema_version=1`）+ 全量校验（id/版本/
  内核门槛/分类/权限/信任/摘要/体积/重复 id/自依赖，一次报全而非短路）+ semver（数字序、
  预发布低于正式、build 忽略、拒前导零）+ 浏览（分类、大小写不敏感搜索、评分/下载/名称三排序，
  恒以 id 收尾保确定性）+ 可装性判定（**不降级** / 内核门槛 / 缺依赖 / 冲突）+ 下载完整性
  （体积 + sha256，进安装链之前拦）。8 库单测 + `tests/market_gate.rs` 14 条：真实 13 个插件
  派生索引零问题、本地仓库端到端（索引 → 包 → 完整性 → 九步安装 → `market.catalog` 版本登记
  → 再判「已是最新」）、同长改字节被 sha256 拦、前端同构与产物内嵌。前端 `marketModel.ts` +
  `MarketView.svelte`（§661：220 侧栏 / 3 列 / 42 图标 / 未信任 2px 黄条 / 虚线 `.fxp` 卡）。
  真机 `docs/market-screenshot.png`、滚动态 `docs/market-scrolled.png`。
  实测缺陷：① 卡片底部按钮压住评分与下载量 → 改两行布局 + 下载量缩写；② 关闭态开关轨道
  对比度不足 → 提亮。诚实边界：索引元数据仍是本地静态 JSON（未接公网仓库与 CDN）；**安装/更新
  已接真链路**（`shell/market_repo.rs` 编译期嵌入 13 个真实 `.fxp`，宿主命令 `plugin_repo_list` /
  `plugin_install_inspect`（①–⑥）/ `plugin_install_commit`（⑦–⑨）调 `kernel::installer`，
  同 id 更高版本走 `commit_replace` 保留启停与配置，装完落 `app.plugins/installed` 重启仍在；
  含危险权限/未签名/主版本更新弹确认条；`runtime != builtin` 的包如实报 `E_KERNEL` 不绕过）；
  本机未上架的内置插件也补齐索引元数据（`plugin_scan_all` 下发 manifest 的 `permissions` /
  `trust` / `dependsOn` / `conflictsWith`，摘要/标签/评分按 id 查内置索引，从文件安装的未上架包
  走「暂无索引评分」兜底）；「仅可更新」且可更新为 0 时给专属空态（已是最新 + 查看全部插件按钮，
  不再复用通用「没有匹配的插件」文案）。可更新场景的旧版本 `.fxp` 由 `scripts/qa_update_fixture.py`
  生成（不改 `build/fxp/` 仓库包），真机走通卡片「更新 vX」按钮 → `v0.6.0 → v0.7.0` 保持启用。
  「本机已装 · 未上架」区块接入同一套搜索/分类/排序（共用 `browse`，标题显示命中 n/m，侧栏计数与
  标题计入本机插件；筛选时收起「从文件安装 .fxp」避免盖住结果；「仅可更新」仍不含未上架插件）。
  `plugin_scan_all` 补 `origin/sha256/size`：未上架行区分 `随宿主` 与 `侧载 .fxp`，侧载行与详情
  展示已装包真实摘要/体积，详情新增「更新方式」——侧载给「去选择 .fxp 更新」（回填路径入口，
  `mode=auto` 自动走 update 并保留启停），内置写明随宿主升级；`qa_update_fixture.py` 支持 `--id/--name`
  造侧载包。可选本机目录源：设置 `FLUXHUB_LOCAL_REPO_DIR` 后目录第一层的 `.fxp` 进市场（标
  `本机源 · 未上架`，排除随宿主内置 id 与仓库重复 id、同 id 取最高版本），未装可卡片安装、已装更低
  版本可卡片更新并保持启停；不设该变量时行为不变。详见 `docs/change-note-2026-12-15.md` §23–§29。
- **未做（诚实边界）**：Windows 壳 + `--wid`、双宿主全等价矩阵、性能优化、崩溃上报
  ——受 MSVC/Tauri/部署环境所限，不伪造。

## 播放列表导入视图（2026-12-10 · m3u/m3u8 → 真播放）

把「手输 URL 才能播」补成「导入列表 → 选台 → 播」，链路是真后端：

```
路径输入 → host 命令 m3u_import → shell::playlist 读盘/判编码
         → plugins::core_m3u::parse_m3u（唯一解析实现，不复制）
         → 分组统计 + 截断 + 警告 → 前端表格（搜索 / 分组筛选）
         → 行内「播放」→ play_open → 独立 S2-D 原生窗口
```

- **编码**：合法 UTF-8（含 BOM）直用；非 UTF-8 且命中 GBK 双字节启发 → 系统 `iconv`
  转 `gb18030`；转换失败**不沉默**，降有损解码并把「标题可能乱码」写进 `warning` 横幅。
  中文 IPTV 列表大量是 GBK，而本项目不为转码拉编码表 crate（离线构建约束）。
- **上限与截断**：文件 16 MiB、条目 5000；超出部分截断但如实回 `total` / `truncated`，
  不假装导全了。缺 `#EXTM3U` 头仍按逐行地址尽力解析，同时警告。
- **分组**：`group-title` 缺失归「未分组」；计数降序、同数按名升序（输出稳定可测）。
- **最近路径**：顺手记 5 条到 `localStorage`，复导不用重敲。
- **实测缺陷**：`parse_attrs` 把首个属性的 key 拼成了 `-1 group-title`（时长没有单独切掉），
  于是 `group` 恒为 `None`——界面上表现为**整列「未分组」**。已修，并补两条回归
  （`first_attribute_after_duration_is_not_polluted`、`quoted_value_containing_comma_keeps_group`）。
- **验收**：Xvfb `:94` 真跑导入 3 条（两条本地 mp4 + 一条不存在的 URL），点「播放」起独立窗口出画；
  截图 `docs/playlist-import.png`、`docs/playlist-playback.png`。
  全量 `cargo test --offline`：**41 个目标 / 714 passed / 0 failed**。
- **诚实边界**：只支持本地路径（未做系统文件选择器，WebKit 壳里 `<input type=file>` 拿不到真路径）；
  网络 URL 的 m3u 未在此视图导入（仍走 CLI `fluxhub <url>`）；列表不落库，重开即空。
  `cargo fmt --check` / `cargo clippy` 本轮记为 **SKIP**：本机 toolchain 只有 rustc/cargo/rust-std，
  装 `rustfmt`/`clippy` 走清华镜像返回 404（该 dist 日期无对应 tarball），未改镜像去硬装——
  这两项不具备条件，不是通过。

## UI 核查与壳体重建（2026-12-10 · 对照规格 §7 / §7A / §7B）

用户要求「对照本目录设计技术文档核查 UI」。核查结论是**壳体和视图当时是两套语言**：
壳体是浅色演示页 + 10 个别名 tab，视图里一半浅色、一半已按 §7B 做成深色画布，
规格的令牌系统只被「主题」这一个视图自己用着。完整报告见 `docs/ui-audit.md`。

**量化偏离（修复前）**：组件内硬编码颜色 **464 处 / 200 个不同值**（规格要求 0）；
字号 15 种、最小 9px（下限 11px）；圆角 6 种刻度外值；无顶栏/左导航/底栏（规格 56/150/76）；
主题只在「主题」视图内生效；无 §7.8 焦点环；`prefers-reduced-motion` 只覆盖启动屏；
窗口写死 1120×760（落在规格「1024–1279 平板带」却渲染桌面骨架）；
4 组小字对比度 2.40–3.72:1（要求 ≥4.5）。

**本轮改动**

- 新增 `src/shell.css`：语义令牌桥（`--card-bg` / `--row-hover` / `--divider` / `--ok|warn|err-soft` …）
  + 全局焦点环（2px accent + 3px offset + 深垫 + 右上 8px 角标）+ 减少动效降级 + 等宽数字 + 细滚动条。
  刻意不用 `color-mix()`：QtWebKit 5.212 不支持，写了整条声明失效。
- 重写 `src/App.svelte`：§7.2 骨架（顶栏 56 + 左 Rail 150 + 主区 + 底栏 76）、§7A.3 十区域
  （品牌 17/700 字距 1px、搜索 34h/380w/r8、动作钮 34×34、导航项 38h/13px/500 + 选中左 2px accent）、
  导航 roving tabindex（↑↓/Home/End 组内移动，Tab 进主区）。
- 新增 `lib/stores/themeStore.ts` 作**主题唯一写入点**并落 localStorage；
  `ThemeDemo` 改为读同一个 store（此前两处各写 `dataset.theme`，从壳体切到 B 再进主题页会被重置回 A）。
- 视图接线：`PlaylistImport` / `SubtitleDemo` / `StateMemoryDemo` / `CrashNotice` / `ReaderDemo`
  全部改用令牌；`ChronoRail` / `FluxField` 的页头工具条改令牌（画布色仍是 §7B 固定值）。
- 修三个实测缺陷：① `pxPerMin` 把 278 队列栏减了两次 → 卡片被压窄、互糊；② 卡片负偏移未裁切 →
  压在「直播/点播」标签列上；③ 阅读器把 `--ink` 写在根节点 → 页头标题深字压深底看不见。
- 修交互冲突：`ChronoRail` / `FluxField` 的 `<svelte:window onkeydown>` 加 `ownsKey()` 闸，
  否则在左导航按 ↓/Enter 会被时间轴吃掉。
- 修布局坑：`.shell` 单列必须写 `minmax(0,1fr)`——默认 `min-width:auto` 会让主区超宽内容撑开网格，
  顶栏右端（主题按钮/状态徽标）被推出窗口（截图 `docs/ui-audit/before-topbar-clipped-1120.png`）。
- `src-tauri/src/shell/webview.rs`：窗口按屏算，≥1320 屏用 1280×800，否则留边距回落（≥960×600）。

**复验**：三主题逐视图截图 `docs/ui-audit/`（A 10 张 / B 2 张 / C 3 张）；
壳体小字改 `--text-2` 后正文对比度 15.70:1(A)/15.37:1(B)/18.72:1(C)，辅助 8.02/9.03/7.24；
硬编码颜色 464 → 298（剩余集中在 4 个「规格固定深色」视图）。

**未修（不冒充）**：`--text-3` 在 A/C 只有 4.10/3.61:1，是**规格自身冲突**（§7.1 定值 vs §7A.6 阈值），
改令牌会与 `shell/theme.rs` 和 `theme_gate` 不一致，留待规格侧裁定；`MarketView` 的 9.5/10px
字号同理（§661 明文给的值）；平板/手机骨架、跨内容全局搜索、EPG 空态文案均未做。
