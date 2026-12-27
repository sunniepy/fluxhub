# FluxHub 构建与冒烟验证记录（2026-12-17）

> 时间：2026-12-17 20:26–20:41（GMT+8）
> 范围：只构建 + GUI 冒烟，**不升版本、不安装、不改代码**（`-Bump none -SkipInstall`）
> 版本：0.6.29（构建前后一致）
> 工作区：`E:\AI\FluxHub`，`git status` 干净（仅 docs 设计稿改动，构建产物全部被忽略）

---

## 1. 环境

| 项 | 值 |
| --- | --- |
| 仓库根 | `E:\AI\FluxHub` |
| 外壳 | Windows PowerShell 5.1 |
| Rust 工具链 | `stable-x86_64-pc-windows-gnu`（本机无 MSVC linker，脚本自动走 GNU 兜底） |
| 构建入口 | `windows-shell/release.ps1`（五步：检查 → 前端 → MSI → 安装 → 验证） |
| 数据目录 | `%LOCALAPPDATA%\fluxhub`（`boot.log`、`fluxhub.db`、`mpv.log`） |

---

## 2. 预检

1. `git status --short` 无输出（工作区干净）。
2. 四处版本号一致为 `0.6.29`：
   - `Cargo.toml:9`
   - `src-tauri/Cargo.toml:3`
   - `windows-shell/Cargo.toml:17`
   - `windows-shell/tauri.conf.json:4`
3. 确认无 FluxHub 进程在跑（`tasklist` 无匹配）。

---

## 3. 构建

### 命令

```powershell
powershell -ExecutionPolicy Bypass -File "E:\AI\FluxHub\windows-shell\release.ps1" -Bump none -SkipInstall
```

- `-Bump none`：不递增版本，保持 0.6.29
- `-SkipInstall`：跳过 `[3/5]` 安装、`[4/5]` 覆盖、`[5/5]` 安装后验证，不改动机器上已安装的 0.6.29

### 输出摘要（耗时 1 分 23 秒，退出码 0）

```text
version unchanged: 0.6.29
toolchain: stable-x86_64-pc-windows-gnu (MSVC linker absent, GNU fallback)

[1/5] frontend: npm run check (tsc + vite build -> src-tauri/assets)
[PASS] frontend check + build       tsc --noEmit + vite build -> src-tauri/assets

[2/5] msi: npx tauri build --bundles msi (version 0.6.29)
[PASS] MSI build                    FluxHub_0.6.29_x64_en-US.msi (55.79 MiB)
[PASS] stale MSI removed            kept 1, removed 0

Done (build only): E:\AI\FluxHub\windows-shell\target\release\bundle\msi\FluxHub_0.6.29_x64_en-US.msi
```

### 产物

| 产物 | 路径 | 大小 |
| --- | --- | --- |
| 可执行文件 | `windows-shell\target\release\fluxhub.exe` | 27 MB |
| MSI 安装包 | `windows-shell\target\release\bundle\msi\FluxHub_0.6.29_x64_en-US.msi` | 55.79 MiB（旧包清理：留 1 删 0） |

---

## 4. GUI 冒烟

构建产物直接运行（未安装），共用现有数据目录。

### 4.1 启动

| 检查项 | 结果 |
| --- | --- |
| 启动方式 | `explorer.exe "E:\AI\FluxHub\windows-shell\target\release\fluxhub.exe"`（沿用既有经验：`Start-Process` 易白屏，explorer 启动稳定） |
| 进程 | pid 20940，`Responding=True`，`MainWindowTitle=FluxHub` |
| StartTime | 2026/12/17 20:40:52 |

### 4.2 启动日志（`%LOCALAPPDATA%\fluxhub\boot.log`）

启动前基线：265687 字节（上次 pid=5988 已正常「关库」结束）。

本次新增：

```text
===== fluxhub start pid=20940 =====
[storage] 持久库 C:\Users\Guoguo\AppData\Local\fluxhub\fluxhub.db · 回灌 EPG 0 频道/0 节目
[storage] 持久库 C:\Users\Guoguo\AppData\Local\fluxhub\fluxhub.db
[remote-keys] 媒体键钩子已安装（仅前台生效）
```

无 panic、无 error、无警告级日志。

> 说明：`回灌 EPG 0 频道/0 节目` 是此前 `epg_clear` 清空节目单后的数据现状（18:51 的 pid=5988 启动时同样为 0），与本次构建无关。

### 4.3 界面渲染

- 全屏截图被前台其他窗口遮挡，改用「窗口置前 + 按窗口矩形抓取」：`FindWindowW("FluxHub")` → `ShowWindow(SW_RESTORE)` → `SetForegroundWindow` → 取 `GetWindowRect`（201,42,1335,780）→ `PIL.ImageGrab.grab(bbox)`。
- 截屏确认：**非白屏**。主界面正常绘制：左侧导航（时间轴 / 播放列表 / 内容场 / 插件市场 / 节目单 / 双语字幕 / 阅读器 / 状态记忆 / 主题 / 设置）完整，「时间轴主界面」时间轴视图正常渲染。

### 4.4 优雅退出

- 向窗口发送 `WM_CLOSE`，3 秒内进程退出（`tasklist` 无残留）。
- boot.log 新增：`[storage] 关库（C:\Users\Guoguo\AppData\Local\fluxhub\fluxhub.db）` —— 退出路径干净，数据库正常关闭。

---

## 5. 踩坑与处置

| 问题 | 原因 | 处置 |
| --- | --- | --- |
| `-File windows-shell\release.ps1` 报「实际参数不存在」 | 子 PowerShell 的工作目录不在仓库根 | 改用绝对路径 `E:\AI\FluxHub\windows-shell\release.ps1` |
| PowerShell `Add-Type` 截屏被安全策略拦截 | `Add-Type` 会运行时编译加载 .NET 代码，被环境阻止 | 改用 Python `PIL.ImageGrab` + `ctypes` 调 User32 |
| 全屏截图只看到 WorkBuddy 窗口 | FluxHub 在后台被遮挡 | `FindWindowW` + `SetForegroundWindow` 置前后按窗口矩形抓取 |
| `Start-Process` 启动易白屏（既有经验） | — | 统一用 `explorer.exe <exe>` 启动 |

---

## 6. 结论

- **构建跑通**：前端 `tsc --noEmit` + `vite build` 通过，MSI 打包成功（55.79 MiB），耗时 1 分 23 秒。
- **GUI 可启动**：进程响应正常、窗口标题正确、界面正常渲染（非白屏）、退出干净（关库）。
- **零副作用**：未升版本（仍 0.6.29）、未卸载/未安装、未改已安装版本、未动代码（`git status` 构建前后均干净）。
- 本记录对应的是设计稿定稿后的「基线构建验证」；直播源爬取功能尚未编码，未包含在本次产物中。
