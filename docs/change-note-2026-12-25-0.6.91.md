# 0.6.91 变更说明（2026-12-25）桌宠一键显隐（托盘菜单 + 设置页开关 + 记住上次状态）

## 一、需求

「桌宠真正的一键显隐（托盘菜单 + 设置页开关 + 记住上次状态）」。

之前桌宠没有显隐开关：隐藏只能右键/托盘「退出桌宠」，重开主程序又会重新拉起；0.6.90 验收时已把它列为 P2 未做项。本轮把显隐做成独立于 `enabled`/`voice` 的状态：**只收窗口、不杀进程**，托盘图标常驻，四处入口同一实现，并记住上次状态。

## 二、桌宠壳（`pet-shell/src/main.rs` + `ipc.rs` + `permissions/pet.toml` + `tauri.conf.json`）

- **`visible` 状态**：`default_config()` 增 `"visible": true`（单测 `default_config_enables_pet_voice` 断言默认显示）；`pet.json` 即「上次状态」落点（与 `passThrough`/`voice`/`autoStart`/`x`,`y` 同文件）。
- **唯一实现 `apply_visible(app, visible, source)`**：
  1. `VISIBLE` 原子镜像 + 窗口 `show()` / `hide()`（恢复显示时按现有 `HITS`/`PASS_THROUGH` 重新 `SetWindowRgn` 裁命中区域）；
  2. 同步托盘 `CheckMenuItem` 勾选态（`TRAY_SHOW.set_checked`）；
  3. 写 `pet.json` 的 `visible`（`set_config_bool`）；
  4. 向页面发 `pet://event` `sys.visibility`（页面收到后收声/收气泡/回 `idle`）；
  5. 日志 `visible=<bool> source=<tray|tray-dblclick|menu|host>`。
- **托盘菜单**：首项改为勾选式 `CheckMenuItem`「显示桌宠」（id `toggle_pet`，勾选 = 当前显示）；点击 → `apply_visible(app, !is_visible(), "tray")`。另加 `.on_tray_icon_event`：托盘图标**左键双击** = 一键切换（左键单击仍不出菜单，右键出菜单）。隐藏时托盘图标保留（Tauri 托盘独立于窗口）。
- **右键菜单隐藏**：新命令 `pet_set_visible(app, visible)`（`source=menu`）→ `permissions/pet.toml` 的 `pet-commands.commands.allow` 补 `pet_set_visible`（0.6.90 踩过 ACL 坑，这次同步加）；`PetApp.svelte` 右键菜单新增「隐藏桌宠」，菜单 6 项，`.menu bottom` 156 → 126 px（预览 300×340 实测不裁切）。
- **主程序管道切显隐**：`ipc.rs::dispatch` 识别 `pet.visibility {visible}` → 直接 `crate::apply_visible(app, visible, "host")`，不经页面（隐藏时页面可能被节流）。
- **隐藏期间不再表演**：`dispatch` 对除 `pet.visibility` 外的事件在 `!is_visible()` 时丢弃并记 `event skipped (hidden) name=<name>` —— 不弹泡、不朗读。
- **启动按上次状态**：`setup_window` 读 `visible`，仅 `true` 才 `show()`；`tauri.conf.json` 窗口默认改 `"visible": false`（原为 true），隐藏启动不闪窗。`pet.json` 缺字段/坏文件按显示。

## 三、宿主（`windows-shell/src/pet_ipc.rs` + `main.rs`）

- `pet_config_path()` 与桌宠同落点 `%LOCALAPPDATA%\fluxhub\pet.json`；纯函数 `visible_from_text`（缺字段/坏 JSON → true）、`merge_visible_text`（读改写，保留 `voice/x/y/passThrough/autoStart` 等键）。
- `read_visible()` / `write_visible()` / `pet_installed()`（按 `exe_candidates()` 是否存在）。
- `send_now(name, data) -> bool`：同步 `CreateFileW` 写桌宠管道，失败（桌宠未运行）返回 false；只给显隐这类需要立刻决定「要不要拉起」的命令用，普通事件仍走非阻塞 `notify`。
- `visibility()` → `{ visible, installed }`；`set_visibility(args)` → 写 `pet.json` → `send_now("pet.visibility", {visible})` → 若 `visible && !delivered` 则 `spawn_pet()`（离线下设置页开也能拉起）。
- `host_command` 增两个分支：`pet_visibility_get` / `pet_visibility_set`（不进 `host_api` 共享层，属 Windows 专属能力）。
- 单测 `visible_state_roundtrips_and_preserves_other_fields`。

## 四、设置页（`src/lib/components/SettingsView.svelte`）

- 语音播报卡之后新增「桌宠」卡（`#grp-pet`，`.field` 无 `data-key` → 不参与「只看已改 / 恢复本组默认」，但搜索可命中、计入总项数）：
  - 标题行 badge「独立进程 · pet.json」；
  - 开关「显示桌面宠物「小流」」，`onMount` 时 `pet_visibility_get` 取真值（`petVisible`/`petInstalled`），点击 `pet_visibility_set {visible:!petVisible}` 并以回包回显，附状态说明（已隐藏 → 托盘图标仍在，右键「显示桌宠」可随时唤回；重启保持）；
  - 旧宿主 / 浏览器预览没有该命令（`sendCommand` reject）时 `petKnown=false`，整卡不显示。
  - 说明文案写明：独立进程主程序关着也在、关闭后托盘保留图标、右键或双击托盘唤回、状态记 `pet.json`。

## 五、验证

- 门禁：`probe:win` **192/0**（+1 显隐契约：壳 `visible`/`apply_visible`/勾选项/双击/`pet_set_visible`+权限/`sys.visibility`/`tauri.conf visible:false`；宿主 `read_visible`/`merge_visible_text`/`send_now`/`pet_visibility_get,set`；设置页卡开关）、`probe:playlist` ALL PASS、`npm run check`（tsc + vite，666.74 kB / gzip 210.42 kB）、windows-shell GNU 单线程 **335 passed / 11 ignored**、pet-shell **2/2**。
- **安装版 0.6.91 真机 29/29 PASS**（脚本 `.workbuddy/tmp/pet-visibility/verify.py`，结果 `docs/ui-audit-0.6.41/verify-0.6.91/pet-visibility-result.json`；CDP 驱动设置页真实开关，窗口可见性用 `EnumWindows + IsWindowVisible` 按标题 `FluxHubPet` 判定）：
  1. 设置页开 → 关：`pet.log` `host set visible=false` / `visible=false source=host`；`pet.json` `visible:false` 且 `voice/x/autoStart` 保留；`FluxHubPet` 顶层窗不再可见；卡内提示含「托盘」「隐藏」；
  2. 隐藏期间向管道投 `intent.due`：`event skipped (hidden) name=intent.due`，无 `page voice`、无 `event name=intent.due`；
  3. 关 → 开：`visible=true source=host`、`pet.json true`、窗口恢复可见；
  4. 关掉后结束 `fluxhub.exe`/`fluxhub-pet.exe` 再经 Explorer 重启：`pet.log` `window positioned … visible=false`（无 `visible=true source=` 行 → 不闪窗）、`FluxHubPet` 不可见、`pet.json` 仍 false、`pet_visibility_get` false、设置开关为关；
  5. 重启后设置页一键开 → 窗口出现；再经管道 `pet.visibility {visible:false}` → `host set visible=false`/`visible=false source=host`、窗口隐藏、`pet.json false`；`pet_visibility_set true` 恢复；收尾可见 + `pet.json true`。
- **托盘菜单真机 8/8 PASS**（`.workbuddy/tmp/pet-visibility/tray_verify.py`，结果 `pet-visibility-tray-result.json`；UIA 打开 Win11 托盘溢出 → 右键「FluxHub 桌宠」图标 → 原生菜单键盘首项激活）：隐藏 `visible=false source=tray` + 窗口消失 + `pet.json false`；隐藏后溢出里图标仍在；再点一次 `visible=true source=tray` + 窗口恢复 + `pet.json true`。
- 证据 `docs/ui-audit-0.6.41/verify-0.6.91/`：`settings-pet-card-on.png`、`settings-pet-card-off.png`、`settings-pet-card-restart-hidden.png`、`pet-menu-preview.png`（预览 harness 6 项菜单）、`pet-visibility-result.json`、`pet-visibility-tray-result.json`。
- 产物：MSI `FluxHub_0.6.91_x64_en-US.msi` 101.74 MiB SHA-256 `9B2D35F24BB2B9A6A80659D6D7BAC2245B943533D106C87A9163F1DC6CB2D21F`；安装 `fluxhub.exe` SHA-256 `65F98AF528603D0330A921F1CFE6F819E2E5BAFA46F2D3B9CA8BE48571A2E790`；`fluxhub-pet.exe` SHA-256 `16C8D0985274A84A8FCE2E4CA5252274A886B9786FCF5D81E6718AFBE3DFFCD6`；`user-install.ps1` 全部 PASS、HKCU 卸载项 0.6.91。
- 收尾：清 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` / `FLUXHUB_FFMPEG`，Explorer 重启后正常启动（`fluxhub` PID 6576 / `fluxhub-pet` PID 5892），启动段 `setup ready` + `[pet] spawned`、ERROR 0，9222 已关闭，`pet.json visible=true`。

## 六、未做 / 说明

- 托盘菜单项文字固定为「显示桌宠」+ 勾选态表示当前是否显示（不是随状态改字的「隐藏/显示」）；勾选态与 `apply_visible` 同步。
- 设置页目前只做了显隐开关；`size / bubble / followApp` 及位置/穿透在设置页的编辑仍属 P2。
- 隐藏 ≠ 退出：进程与托盘保留（所以能一键唤回）；要彻底退出用托盘/右键「退出桌宠」。
- 全屏避让、`probe:pet` 仍未做；隐藏后主程序新事件被丢弃（重新显示后只响应新事件，不补播隐藏期间的通知）。
