# FluxHub 0.6.37 变更说明

日期：2026-12-18

## 本版改动

- 完成直播中断恢复：网络直播连续 10 秒无进度、EOF 或播放错误时，先重连当前线路一次，再按播放队列顺序切换同名频道备用线路。
- 备用线路按 URL 去重；全部失败后显示明确提示；手动关闭播放器会取消恢复；本地点播不触发直播恢复。
- Windows 播放器在每次重新加载线路后都发送新的首帧事件，供前端确认恢复成功。
- 修复恢复提示计数变量漏声明、导致真机触发恢复时状态机可能中断的问题。
- 保留 0.6.36 的窗口初始化诊断日志。

## 验证结果

- `npm run check`：通过。
- `npm run probe:playlist`：全部通过，包含直播识别、同名线路排序、URL 去重、10 秒卡死阈值、暂停与恢复中去重规则。
- `npm run probe:win`：56 项通过，0 失败。
- Rust 定向测试：`source_probe_dedup` 27 项、`host_contract_gate` 22 项，共 49 项通过。
- 用户级安装校验：8 项通过，MSI payload 与已安装 exe 哈希一致。
- 真机恢复链路：本地测试列表第一条线路返回 404，应用先请求当前线路重连，再自动切到同名第二条本地 HLS 直播流；界面显示队列 `2/2`、正常出画并持续播放。
- 重启稳定性：0.6.37 连续两次强制重启后均正常显示主界面，未再复现 0.6.35/0.6.36 的 WebView2 白屏。

## 真机证据

- `docs/verify-recovery-0.6.37-result.png`：失效线路重连后切换到备用线路，队列显示 `2/2`，画面正常。
- `docs/verify-recovery-0.6.37-restart1.png`：第一次重启后主界面正常。
- `docs/verify-recovery-0.6.37-restart2.png`：第二次重启后主界面正常。

## 产物

- MSI：`windows-shell/target/release/bundle/msi/FluxHub_0.6.37_x64_en-US.msi`（55.96 MiB）。
- 当前用户级安装：`C:\Users\Guoguo\AppData\Local\Programs\FluxHub\fluxhub.exe`，版本 0.6.37。
- 安装报告：`user-install-report.json`。

## 数据状态

验证未修改源管理配置：`allowPrivate=false`、无已配置直播源、无频道编辑项、启动刷新关闭。EPG 数据保留：278 频道 / 15951 节目。
