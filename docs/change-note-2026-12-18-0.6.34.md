# FluxHub 0.6.34 变更说明

日期：2026-12-18

## 本版改动

- 源管理页新增「允许私网地址」开关，默认关闭。
- 开启后，发现源、订阅解析、线路探活和刷新发布共用同一 SSRF 放行配置；仅对本机/内网地址放行，公网地址的既有安全校验不变。
- 开关通过既有 `source_config_set` 保存，无新增宿主命令或 IPC。
- 顶部状态区在开关开启时显示「已允许私网地址」提示，避免用户忽略当前安全策略。

## 核查结论

- 前端构建与类型检查通过。
- Windows 前后端契约检查：51 项通过，0 项失败。
- 源探测/去重集成测试：27 项通过。
- 宿主契约集成测试：22 项通过。
- 用户级安装报告：8 项检查通过；安装程序哈希与安装目录程序哈希一致。
- 真机验证完成「开启私网放行 → 发现本机候选 → 刷新并发布 → 报告显示已发布」链路；证据截图见 `verify-allow-private-0.6.34.png`、`verify-allow-private-candidates-0.6.34.png`、`verify-allow-private-report-0.6.34.png`。
- 验证后当前配置已恢复 `allowPrivate=false`、无已配置直播源；本机 EPG 数据保留。

## 产物

- 版本：0.6.34，x64。
- MSI：`windows-shell/target/release/bundle/msi/FluxHub_0.6.34_x64_en-US.msi`，58,679,296 字节（55.96 MiB）。
- MSI SHA-256：`284f210d94e67ac42a3f42102755db6fed27232ee726b5e5f3ad6e35b08fd50a`。
- 程序：`windows-shell/target/release/fluxhub.exe`，28,347,870 字节（27.03 MiB）。
- 安装目录：`C:\Users\Guoguo\AppData\Local\Programs\FluxHub\fluxhub.exe`。
- 安装程序 SHA-256：`70d93e3c132b3494d0bd4a9dbf147afc4c8495bf37f5a407e5081c0a7e31247d`。

## 验证说明与限制

- 本版沿用项目的用户级覆盖安装流程，未安装机器级版本，不需要管理员权限。
- 私网放行属于高风险能力，默认关闭；仅建议在可信本机或局域网环境中临时开启，用完后关闭。
- 未删除验证期间生成的 `source-last-good.m3u` 快照；当前没有已配置直播源，正常刷新不会自动使用该快照。若需清理，应先确认其中内容仅为验证数据。
- 全量 `cargo test` 在 Windows GNU 工具链下会被平台相关集成测试阻断（默认 Linux 特性引用 `libc`，关闭特性后 Linux 专用测试仍被编译）。本版相关测试使用 `--no-default-features --test source_probe_dedup --test host_contract_gate` 定向执行并通过；该全量测试入口问题不是 0.6.34 引入的运行时故障。
