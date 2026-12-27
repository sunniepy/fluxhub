# 0.6.67 — 修复 Win+H 周期性重装漏键

## 问题

真机回归中，FluxHub 在前台时偶尔仍弹出 Windows 自带听写框。原始键盘抓包显示 LWin/H 的 down/up 均到达系统，但 FluxHub 未生成 `voice_gesture`，说明低级键盘钩子在组合键首键到达时未拦截。

已证实的竞态之一是：钩子线程每 60 秒在空闲时执行 `UnhookWindowsHookEx` → `SetWindowsHookExW`。重装存在无钩子窗口；若 LWin down 恰好落在窗口内，后续 H down 因缺少 `win_down/pending_tap` 状态而放行，Windows 听写热键接管。0.6.66 的一次长按抓包与该机制完全吻合。但 0.6.67 真机仍出现 Windows 听写，后续原始监听又出现 0 个键盘事件，因此周期重装不是唯一根因，语音键问题尚未完成真机闭环。

## 修改

- 移除运行中每 60 秒卸载重装逻辑及其状态/常量。
- 保留首次安装失败每 2 秒重试。
- 保留 100ms 手势状态自愈、Voice up 补发、Win/组合键抬起补发与 20 秒上限。
- 更新模块注释，明确不为“防系统静默摘钩”牺牲按键完整性。

## 验证

- `cargo test --offline remote_keys::tests`：8 passed / 0 failed。
- `release.ps1 -Bump patch -SkipInstall`：前端检查、probe:win 102/0、probe:playlist、MSI 构建通过。
- 当前用户安装至 `%LOCALAPPDATA%\Programs\FluxHub`，安装文件哈希与 MSI payload 一致。
- Explorer 启动 PID 86968，boot.log 确认钩子安装成功。
- 跨 60 秒真机长按复测：未通过/未完成。0.6.67 仍出现 Windows 听写；后续两轮 key_spy 均捕获 0 个键盘事件（含音量键测试），用户随后要求停止，不再继续真机操作。

## 取舍与未决项

周期性重装原本用于应对系统静默摘钩，但当前没有可靠的摘钩检测手段。相比罕见摘钩，重装窗口会直接造成可复现的 Win+H 漏键并触发系统听写，因此移除周期重装。该修改解决的是已证实的重装窗口漏键，不代表语音键问题已全部解决；后续需先确认为何原始监听会完全收不到遥控器事件，再判断是否为钩子被系统静默摘除、遥控器输入路径或系统热键优先级问题。
