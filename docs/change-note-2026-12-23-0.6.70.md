# FluxHub 0.6.70

- 版本：0.6.69 → 0.6.70（patch）。
- 主题：界面信息减层与技术说明收敛。

## 本版改动

- 插件市场页头只保留标题、一句功能摘要和说明入口；上架数量移出页头。
- 插件市场已装/可更新状态并入工具栏，移除独立状态行。
- 插件卡片保持两列大留白；取消悬停位移，清理重复样式。
- 插件详情配置前置，权限、签名、哈希、依赖、ID 等技术信息默认折叠；危险权限保持醒目提示。
- 时间轴页头只保留标题、摘要和说明入口；技术规格移入说明面板。
- 时间轴状态并入工具栏，简化空队列、图例与操作提示。
- 全局侧栏保留“观看 / 管理 / 系统”分组标题及底部版本号、平台信息。
- 平板导航抽屉保留分组标题；窄屏状态信息允许换行。

## 验证

- `npm run check`：TypeScript 检查与生产构建通过。
- 发布门禁：frontend、probe-win 102/0、probe-playlist、MSI build、旧 MSI 清理全部 PASS。
- MSI：`windows-shell/target/release/bundle/msi/FluxHub_0.6.70_x64_en-US.msi`，95.07 MiB。
- MSI SHA-256：`F75F1398664F95224635AD8A85C91854C7360AEC030AA80A4118FEDAF111CEAF`。
- 用户级安装：成功，目录 `%LOCALAPPDATA%\Programs\FluxHub`，安装记录为 0.6.70。
- 安装版真机：在诊断参数 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--no-sandbox` 下启动成功，日志进入 `[window] setup ready`，首页截图 `docs/ui-audit-0.6.41/verify-0.6.66/070-release-home.png`。

## 已知环境限制

- 当前 WorkBuddy 自动化环境注入的 `sbx.dll` 会触发 Windows 代码完整性拒绝，导致 WebView2 renderer 无法启动；正常参数启动仍会白屏。该问题与 0.6.70 界面改动无关。
- 产品未默认启用 `--no-sandbox`。用户从 WorkBuddy 外部资源管理器启动可避开自动化注入。
