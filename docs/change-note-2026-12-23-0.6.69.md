# FluxHub 0.6.69

- 版本：0.6.68 → 0.6.69（patch，build-only）。
- 包含：P1 `ai_derived` 接入统一 Router/熔断，aux 在线优先→本地兜底；策略拒绝不兜底、Busy 零计数、语音候选 C 强制回环、缓存按实际后端隔离；云开关翻转 cfg-only 刷新且不复位熔断。
- 同时包含此前 0.6.68 发布后完成的发布探针 P0 清零重构（开发门禁，不进入运行产物）。
- 构建门禁：5/5 PASS（frontend、probe-win 102/0、probe-playlist ALL PASS、MSI build、旧 MSI 清理），failed=0。
- MSI：`windows-shell/target/release/bundle/msi/FluxHub_0.6.69_x64_en-US.msi`，95.07 MiB。
- MSI SHA-256：`B1B8C129713CB7032398B493EEB79180882B8F0AA202F21DDF57AB2DC15927B2`。
- 本轮未安装、未启动、未改动用户数据库/WebView2/备份。安装版仍为 0.6.68，直至另行执行用户级安装。
- 兼容口径：云关时 EPG 看点/实时摘要不跑本机模型，语音候选 C 例外。
