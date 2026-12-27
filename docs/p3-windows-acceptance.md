# P3 方案：Windows 壳与双宿主等价矩阵

> 一句话：**壳的代码已经写完，缺的是「在 Windows 上跑一次并把结论落成矩阵」**。
> 这份文件只解决两件事——你要给什么条件、我给出什么可执行命令和判据。
>
> **状态（2026-12-15 更新）**：Windows 侧已在本机**真机编译并出窗验收通过**。
> VS Build Tools 安装器在本机反复返回 66/1602/5003，改用 GNU/MinGW-w64 路径：
> `verify.ps1` 16 pass / 0 fail / 1 unsupported / 1 skipped，窗口出现、120 DPI 下
> client area 1400×950、关窗 5 秒内退出码 0。过程中还修了三个真机才会暴露的问题：
> rquickjs 只声明在 unix 却被无条件引用、GBK 播放列表依赖系统 iconv、
> 验收进程 DPI 未感知导致窗口尺寸误判。详见 `windows-shell/README.md`。
>
> **状态（2026-12-10）**：Windows 侧按当时决定搁置，先保麒麟跑通。Linux 侧能做的
> （selftest bin、diff 工具、verify.ps1 烟测、CI workflow）都已落地并验证，见 §3 与 §6。
> 恢复时从 §5 的一条命令版开始。

## 0. 需要你准备的条件

最低一套（本机或虚拟机都行）：

| 项 | 要求 | 怎么确认 |
| --- | --- | --- |
| 系统 | Windows 10 1809+ / Windows 11，x64 | `winver` |
| C++ 工具链 | MSVC（VS Build Tools「使用 C++ 的桌面开发」）**或** GNU/MinGW-w64（本机验证路径） | `vswhere` 有 VC 工具；或 `gcc.exe` 在 PATH |
| Rust | stable + `x86_64-pc-windows-msvc` 或 `x86_64-pc-windows-gnu` target | `rustup target list --installed` |
| WebView2 Runtime | Win10 1803+ 通常内置；精简版可能没有 | 注册表 `HKLM\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}` |
| 网络 | 首次要解析 Tauri 2 依赖树 | `cargo fetch` 不报错 |
| Node 18+ | **可选**，只有要重新构建前端才需要 | 仓库内 `src-tauri/assets` 已是构建产物，可直接用 |

如果不想找 Windows 机器，用 GitHub Actions 的 `windows-latest` 也可以——workflow 已写好：
`.github/workflows/windows-shell.yml`（编内核 + 跑 selftest + 编壳 + 上传 JSON）。
它只覆盖「非 GUI」部分，出窗/关闭这两项仍需真机（CI 里的窗口没有屏幕）。

## 1. 现状（已核）

| 项 | 状态 | 出处 |
| --- | --- | --- |
| Tauri2 入口 / 命令映射 | 已完成，四个 `#[tauri::command]`（新增 `native_event_probe`） | `windows-shell/src/main.rs` |
| Tauri2 IPC 权限 | 原缺 capability（真机 invoke 全被拒），2026-12-15 已补 | `windows-shell/capabilities/main.json`、`windows-shell/permissions/fluxhub.toml` |
| 窗口与 bundle | 1120×760、`frontendDist=../src-tauri/assets`（与 Linux 同一份） | `windows-shell/tauri.conf.json` |
| 依赖切分 | `fluxhub = { default-features = false }`；`cargo check --offline --lib --no-default-features` **本机实测通过（7.37s）** | `windows-shell/Cargo.toml` |
| 契约静态门禁 | 11 条，锁「三种壳共享同一份命令表、不许复制第二份」 | `src-tauri/tests/host_contract_gate.rs` |
| **图标** | **原缺 `icons/icon.ico`**，而 `bundle.icon` 引用了它 → 真机打包必失败 | 已于 2026-12-10 从 `packaging/fluxhub.svg` 生成 6 档尺寸 |
| 崩溃上报 | `crash_hook` 是 `#[cfg(unix)]`，Windows 侧**没有** | `src-tauri/src/shell/mod.rs:24` |
| 状态目录 | `state_dir()` 只认 `FLUXHUB_STATE_DIR` / `XDG_STATE_HOME` / `HOME`；Windows 没有 `HOME` → 落到 `%TEMP%` | `src-tauri/src/shell/crash.rs:395-412` |
| 播放面 | `play_open` 返回明确未实现，不伪造 | `windows-shell/README.md` |

## 2. A / A′ 是什么，建议选哪个

仓库和文档里没有正式定义，我按最合理的读法给两个方案：

- **A（已选定）**：现有 Tauri 2 + WebView2 壳，复用 `host_api`。
  代码已就绪、契约门禁已锁、`tauri.conf.json` 已有。工作量只剩「在真机跑通 + 补两处平台适配」。
- **A′（退路，不实施）**：不引 Tauri，直接用 Win32 `CreateWindowEx` + WebView2 COM 接口做一个最小宿主。
  只在 A 的目标机依赖解析失败（比如内网无 crates.io、Tauri 2 版本冲突）时才值得做——
  它会把「窗口 + 消息循环 + COM 初始化 + 事件转发」全部自己写一遍，约 600–900 行，
  而且**失去 Tauri 的安装器打包能力**。

> **2026-12-10 决定：按 A 推进。** A′ 保留在本文档里作为退路，不写代码。
> 若 A 在目标机失败，先看报错落在哪一类（依赖解析 / MSVC / WebView2 缺失），
> 三类都有明确处置办法，只有「内网无 crates.io 且无法镜像」才需要翻到 A′。

## 3. 矩阵的自动化载体：一个跨平台自测 bin

**问题**：现在要在 Windows 上验 `host_info`、`plugin_scan_all` 这些命令，只能靠 GUI 自动化（点界面看结果），
既不可靠也不可 diff。

**方案**：新增 `src-tauri/src/bin/fluxhub_selftest.rs`（不依赖 `platform-linux`），
调用 `host_api` 打一份固定 JSON 到 stdout，退出码 0/1：

```json
{
  "platform": "windows-tauri",
  "renderer": "WebView2",
  "version": "0.6.0",
  "plugin_scan_all": { "ok": true, "count": 12, "ids": ["..."] },
  "unknown_command": { "ok": false, "error": "unknown command: no_such_cmd" },
  "hit_regions": { "ok": true, "keys": ["accepted","applied","input_capture","ok"] },
  "play_open": { "ok": false, "error": "unsupported: play_open" },
  "state_dir": "/home/pyq/.local/state/fluxhub"
}
```

这样「双宿主等价」就变成**两份 JSON 的 diff**：Linux 侧跑一次、Windows 侧跑一次，
只允许 `scripts/selftest_diff.py` 里 `ALLOWED` 列出的六条不同，其余必须逐字段相同。
这比截图对比可靠得多，也能进 CI。

> 早先这一节写的是「除 `platform` / `renderer` / `state_dir` 三个字段外全同」——**那是错的**。
> 实际必然不同的有六项：`arch`、`os`、`platform`、`renderer`、`state_dir`、`capabilities.crash_report`。
> 按「三个字段」去比，第一台 Windows 机跑下来就是四条假差异，然后人就开始无视这个矩阵。
> 现在白名单只有一个事实来源：`scripts/selftest_diff.py` 的 `ALLOWED`，
> 门禁 `selftest_diff_whitelist_matches_the_bin_output` 会用一份伪造的 Windows JSON
> 走一遍 PASS 与 FAIL 两条路径，确保它没和 bin 的输出脱节。

**已落地（2026-12-10）**：`src-tauri/src/bin/fluxhub_selftest.rs`（无 `required-features`，
两个平台都能构建），门禁 `src-tauri/tests/selftest_gate.rs`（3 条：语义、形状冻结、字节级可重复）。

Linux 侧实跑（本机，`cargo run --offline --no-default-features --bin fluxhub_selftest`）：

```json
{
  "arch": "aarch64",
  "capabilities": { "crash_report": true, "hit_regions_apply": false, "play": false },
  "commands": ["host_info", "plugin_scan_all", "set_hit_regions", "ping", "epg_import",
               "epg_query", "epg_channels", "subtitle_query", "book_open", "book_chapter",
               "translate_selection", "read_chapter", "play_open"],
  "hit_regions": { "keys": ["accepted", "applied", "input_capture", "ok"], "ok": true },
  "os": "linux",
  "platform": "linux-webkit",
  "play_open": { "error": "play_open is not implemented by this shell", "ok": false },
  "plugin_scan_all": { "count": 12, "ids": ["com.acme.download-direct", "..."] },
  "renderer": "WebKitGTK",
  "state_dir": "/home/pyq/.local/state/fluxhub",
  "svelte": "5",
  "unknown_command": { "error": "unknown command: no_such_cmd", "ok": false, "probe": "no_such_cmd" },
  "version": "0.6.0"
}
```

Windows 侧应当只在这四个字段上不同：`platform`（`windows-tauri`）、`renderer`（`WebView2`）、
`state_dir`（`%LOCALAPPDATA%\fluxhub`）、`capabilities.crash_report`（`false`）。
其余字段**逐字节相同**才算通过——这正是矩阵第 3–7、11 项的判定方式。

## 4. 矩阵（11 项，三态判定）

| # | 项 | Linux 侧证据（本机已有） | Windows 侧命令 | 判据 |
| --- | --- | --- | --- | --- |
| 1 | 内核无平台 feature 可编译 | `cargo check --offline --lib --no-default-features`（**已通过**） | 同 | 0 error |
| 2 | 壳可构建 | `cargo build --release --bin fluxhub_ui` | `cargo build --release`（在 `windows-shell/`） | 产出 `fluxhub.exe` |
| 3 | `host_info.platform` | `linux-webkit` | `windows-tauri` | 精确匹配 |
| 4 | `host_info.renderer` | `WebKitGTK` | `WebView2` | 精确匹配（大小写敏感） |
| 5 | `plugin_scan_all` | 12 项 | 12 项 | 数量 + id 集合相同 |
| 6 | 未知命令语义 | `{ok:false,error:"unknown command: …"}` | 同 | 除命令名外文本一致 |
| 7 | `set_hit_regions` 形状 | 4 字段齐全 | 同 | 键集合相同 |
| 8 | 窗口几何 | 1120×760 逻辑，截图 `docs/desktop-dblclick-ok.png` | `GetWindowRect` 或截图 | 客户区 1120×760（DPI≠100% 时按缩放折算） |
| 9 | 关窗退出 | 进程退出、`event loop exited` | `Get-Process fluxhub` 为空 | 3s 内、无残留 |
| 10 | 崩溃上报 | 有（unix 信号 + panic hook） | **未实现** | 标「未实现」，**不许标通过** |
| 11 | `play_open` | 明确 unsupported | 同 | 两边都不是「假装成功」 |

`windows-shell/verify.ps1` 覆盖 1/2/3–7（调 selftest bin）/8/9/11；第 10 项只输出「UNSUPPORTED」并计入报告的计数。

**已实跑（2026-12-10，麒麟本机）**：装了 PowerShell 7.3.12（`~/.local/pwsh/7.3.12`，
符号链接 `~/.local/bin/pwsh`；7.4+ 要 OpenSSL 3.0，本机是 1.1.1f，所以锁 7.3.x），
用 `pwsh -NoProfile -File windows-shell/verify.ps1 -SkipShell -SkipBundle` 跑通全流程：
8 PASS / 5 FAIL / 5 SKIPPED，5 个 FAIL 全部是 Windows 专有项（msvc target、vswhere、WebView2、
`platform`、`renderer`），与预期一致；产出的两份 JSON 能被 `json.load` 直接读，
`selftest_diff.py` 与本机基准 diff 判 PASS。

**这轮烟测抓到两个真 bug，都已修**：
1. `${env:ProgramFiles(x86)}` 在非 Windows 上是 `$null`，`Join-Path` 遇到 null 父路径直接抛异常，
   整个脚本在第 3 步中断。改成 `[Environment]::GetEnvironmentVariable(...)` + 空值分支。
2. 二进制文件名写死 `.exe`，Linux 上不存在 → 改成按平台枚举候选路径（`.exe` / 无后缀 × 两个 target 目录）。

**仍未验证的**：`Add-Type` P/Invoke（`user32.dll` 的 `GetClientRect` / `GetDpiForWindow`）、
壳的构建与出窗、MSVC / WebView2 的真实取值——这些在 Linux 上无从执行，
第一次在 Windows 跑请从窗口那一段看起。

另：全文件纯 ASCII（PS 5.1 按 ANSI 读无 BOM 文件，中文会乱码）、报告用 `UTF8Encoding($false)` 写无 BOM
（`Set-Content -Encoding UTF8` 在 5.1 下带 BOM，`json.load` 会因 `\ufeff` 直接报错）。
这两条是本轮验证过的，不是猜的。

## 5. 到 Windows 上要跑的命令

**一条命令版**（推荐，先跑这个）：

```powershell
powershell -ExecutionPolicy Bypass -File windows-shell\verify.ps1
# 产出：verify-report.json（全量）+ verify-selftest.json（纯 selftest 输出，用来 diff）
```

**手工版**（脚本挂了或想逐步看）：

```powershell
# 0. 静态契约（不需要 Rust / MSVC，先跑这条）
cd ..
npm run probe:win
cd windows-shell

# 1. 环境自检
rustc --version; cargo --version
rustup target list --installed | Select-String msvc
where.exe link.exe
reg query "HKLM\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" /v pv

# 2. 内核（无平台 feature）
cd src-tauri
cargo build --release --no-default-features

# 3. 自测（矩阵 3–7、11）
cargo run --release --no-default-features --bin fluxhub_selftest

# 4. 壳
cd ..\windows-shell
cargo build --release

# 5. 真机跑壳：出窗、点几下、关窗
.\target\release\fluxhub.exe

# 6. 打包（可选，需要 NSIS/WiX 由 tauri 自动拉）
cargo tauri build
```

**回到 Linux 上做 diff**（这才是「双宿主等价」的判定动作）：

```bash
# 本机先生成基准
./target/release/fluxhub_selftest > /tmp/selftest-linux.json 2>/dev/null
# 把 Windows 的 verify-selftest.json 拷过来
python3 scripts/selftest_diff.py /tmp/selftest-linux.json verify-selftest.json
# 退出码 0 = 只有白名单六项不同；1 = 有真差异（会逐条打印）
```

## 6. 需要先改的代码（我这边做）

| 文件 | 改动 | 状态 |
| --- | --- | --- |
| `shell/crash.rs` `state_dir()` | 加 `%LOCALAPPDATA%\fluxhub` 分支（顺序：`FLUXHUB_STATE_DIR` > `LOCALAPPDATA` > `XDG_STATE_HOME` > `HOME` > `%TEMP%`） | **已改**（`cfg(windows)` 分支，Linux 行为不变） |
| `windows-shell/icons/` | 补 `icon.ico`（256/128/64/48/32/16）与 512 png | **已补**，否则 `cargo tauri build` 直接失败 |
| `shell/mod.rs` | `crash_hook` 保持 `cfg(unix)`，由 selftest 的 `capabilities.crash_report` 如实上报 | **已改**（矩阵第 10 项标「未实现」，不标通过） |
| 未知命令文案 | 三壳统一成 `unknown command: <name>`，与 `play_open is not implemented by this shell` 区分开 | **已改**，否则矩阵 diff 分不清「命令名拼错」和「壳缺能力」 |
| `scripts/selftest_diff.py` | 新增：按 `ALLOWED` 六项白名单 diff 两份 selftest JSON，退出码 0/1，`--json` 出机器可读结果 | **已加**，本机三种用例（只差白名单 / 插件数不同 / 缺字段）都验过 |
| `windows-shell/verify.ps1` | 新增：环境自检 + 编内核 + 跑 selftest + 编壳 + 出窗/几何/关闭 + 可选打包，产出 `verify-report.json` 与 `verify-selftest.json` | **已加，已在麒麟上用 pwsh 7.3.12 烟测**（修掉 null 路径与写死 `.exe` 两个 bug）；Windows 专有分支仍未执行 |
| `.github/workflows/windows-shell.yml` | 新增：`windows-latest` 上编内核 + 跑 selftest + 编壳 + 上传 JSON | **已加，未在真实 runner 跑过** |

## 7. 风险

| 风险 | 表现 | 处置 |
| --- | --- | --- |
| Tauri 版本漂移 | `tauri = { version = "2" }` 是浮动版本，某天 `cargo build` 拉到不兼容的 2.x | 首次成功构建后**提交 `windows-shell/Cargo.lock`**，并在 README 记录实测版本号 |
| 缺 MSVC C 编译 | `rusqlite bundled` 与 `rquickjs` 都要用 `cc` 编译 C | Build Tools 必须装 C++ 工作负载；报错关键词是 `link.exe not found` / `cl.exe not found` |
| WebView2 缺失（精简版系统） | 窗口起不来或白屏 | `verify.ps1` 先查注册表，缺失时直接报「装 WebView2 Runtime」而不是让壳静默失败 |
| 前端 assets 平台差异 | Windows 上白屏 | assets 是纯静态（无平台分支），但要确认 `index.html` 里没有硬编码 `/home/...` 路径；已 grep 过，无 |
| PowerShell 脚本编码 | 中文注释在 PS 5.1 下乱码（默认按 ANSI 读无 BOM 文件） | `verify.ps1` **全部注释用 ASCII 英文**，输出也用英文——这是踩过的坑，不重复 |
| 打包需要签名 | 用户下载会被 SmartScreen 拦 | 不在本轮范围；只验「能构建、能跑」，不验「能分发」 |

## 8. 不在范围

- Windows 上的视频播放面（`play_open` 仍是未实现，需要 Win32 建窗 + libmpv `wid=HWND`，是独立一项）。
- 透明洞（WebView2 `transparent: true` 与视频子窗口合成，与 Linux 同一待办）。
- 代码签名与商店分发。
- Qt6 壳的真机验证（它走 C ABI，属另一条宿主线；`cargo check --lib --no-default-features` 已覆盖编译性）。
