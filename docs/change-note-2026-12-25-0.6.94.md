# 0.6.94 变更说明（2026-12-25）点播 P2c：点播页 / 配置抽屉 / 浏览搜索 / 详情起播 / 观看记录分段 / D14 下一集

## 一、需求

按 `design/windows/vod.md` §7「P2c 点播页」落地 `VodHub.svelte`、`vodStore.ts`、`NAV`/`ViewId`/`WIDE_VIEWS`、观看记录管理分段，与 P1 观看记录（L1）打通；跑通真机「配置→探活→浏览→点播→vod 轨出现→续播→清空二次确认；已看完剧集出现『下一集』（D14）并以新 `episodeId` 起播」。本版 **Rust 侧零改动**（P2b 的 vodhub 内核与 7 条 `source_vod_*` 已在仓库中，未随本版修改），仅前端 + 探针 + 版本号；P2a/P2b/P2c 同随 0.6.94 首次进入安装版。

## 二、前端

- 新建 `src/lib/stores/vodStore.ts`：7 条壳侧命令封装（`source_vod_{discover,probe,commit,list,search,detail,resolve}`）+ 既有 `plugin_config_get/set`（`com.acme.vodhub`，本地校验 + ≤32 KiB）；配置默认/归一/校验镜像 `vodhub::validate_config`；片库/浏览/搜索/探针状态；`resolveVodTarget` 空 url 拒绝；纯函数 `fmtVodDuration`、`vodEpisodeLabel`、`vodNextEpisode`、`vodWatchForEpisode`、`vodWatchForMovie`、`vodWatchProgressText`。不引用 `sourceStore`、不调用 `source_config_*`。
- 新建 `src/lib/components/VodHub.svelte`：
  - 页头 + HUD（片库/已配置未入库/未配置）+ 分段「片库 / 观看记录(N)」+ 共享海报网格（logo 懒加载失败隐藏、首字占位、剧集角标、加载更多/已显示全部）+ 四类空态。
  - 配置抽屉：源列表、发现源、探活与入库（ok 项勾选 → 入库所选）、高级 JSON（≤32 KiB 计数/超限拒收/应用/刷新）；保存/探活前自动应用未应用的 JSON 并校验；**入库成功自动收起抽屉**。
  - 详情抽屉：海报/年份/组/集数/简介；电影观看记录进度；分集列表（`已看完`/`续播 mm:ss`）；主按钮 `继续播放（mm:ss）`/`从头重播`/`播放`/`继续播放：{label}（mm:ss）`/`从头重播：{label}`/`播放：{label}`/`下一集：{label}`（D14：已看完且有下一集 → 新 `episodeId`、`startMs: 0`、`watch:'vod'`）。
  - 起播链（R5）：`source_vod_resolve` → `setPlayerContext({watch:'vod', source:'vodhub', sourceId, seriesId, episodeId?, episodeLabel?, startMs})` → `play_open {path,title,embedded:true,relay:false, headers?, start_ms?}`（空 headers / 0 不传）→ 失败 `say + denyPlayback`；仅从观看记录续播允许 resolve 失败退回记录地址。
  - 观看记录分段：读 `watch_history_recent`、`续播/从头重播/播放`、`移除`（提示「已移除观看记录：…」）、`清空全部` 二次确认（取消复位、确认才清并提示「已清空观看记录」）。
  - 错误文案归一 `errText(code, message)`：壳侧 message 已带 `E_SOURCE_*: ` 前缀时不再重复拼码（修掉真机「E_SOURCE_NETWORK: E_SOURCE_NETWORK: …」）。
  - 样式仅令牌与 `--fs-*`，无裸 hex/回落/裸 px 字号/`clamp(`/`color-mix(in`，无 `setInterval`；抽屉 `role=dialog aria-modal="true"`，Esc 逐层关闭。
- 改 `src/App.svelte`：`ViewId` 增 `'vod'`；`NAV`「观看」组增「点播」（`film` 图标，`PHONE_TABS` 不含）；`META.vod`；`WIDE_VIEWS` 含 `'vod'`；主区渲染 `<VodHub />`。
- 探针 `scripts/probe-windows-contract.mjs`：新增 6 条 P2c 断言 → **207 passed / 0 failed**（原 201）。
- `src/lib/bridge/index.ts` 不变：预览仍对 `source_vod_*` 明确抛「预览环境无点播源：source_vod_* 只在桌面壳可用」。

## 三、真机验收（安装版 0.6.94，26 / 26 PASS）

- 报告 `docs/p2c-2026-12-25.md`；脚本 `.workbuddy/tmp/vod-p2c-verify/verify.py`；证据 `docs/ui-audit-0.6.41/verify-0.6.94/`（`p2c-result.json`、`p2c-run.log`、`01…24-*.png`、`99-final-state.png`、`pv01…pv05-*.png`）。
- 方法：探活先走**真壳**（本地 8781 Xtream mock，按固定 `allow_private=false` 返回 `E_SOURCE_NETWORK`，UI 如实呈现且片库不变）——验证路由臂端到端与错误路径；其余 `source_vod_*` 在 `window.chrome.webview.postMessage`（Windows WebView2 实际 IPC 出口）处回放与 P2b mock 同形响应，`play_open` 只观测转发，**真实 mpv 播放本地 p1-45s/24s/12s.mp4**、`watch_history`/`plugin_config` 真实落 SQLite、时间轴 vod 轨真实出现。7 条命令成功路径仍由 P2b 内核 + 真传输实测覆盖。
- 26 项覆盖：导航/空态、配置校验不落库、配置保存落库、真壳探活拒绝回环、模拟探活成功、入库与网格、剧集分类、搜索、电影详情、电影起播（resolve target/play_open headers/无 start_ms）、时间轴 vod 轨出现、电影续播（start_ms=记录位、2.4s 后位置前进）、剧集详情分集、剧集起播看完落库（episodeId/episodeLabel/finished/plays=1）、**D14 下一集**（主按钮文案、新 episodeId、start_ms 缺省、新记录不串集、旧记录不变）、D14 续播第 2 集（start_ms=记录位、分集标签 已看完/续播 00:06）、观看记录列表/续播/从头重播、移除记录、清空二次确认（首次不删/取消保留/确认清空/kv 空/时间轴回落演示）、真机 JSON 超限拒收。
- 预览冒烟（Chrome headless）：13/13 PASS。
- 验收中发现并修掉：① 探活错误码重复前缀（`errText`）；② 入库成功后配置抽屉未收起挡住片库与「已入库」提示（成功即 `configOpen=false`）。

## 四、门禁与产物

- 构建门禁（`release.ps1`，含两轮 `-Bump none` 同版本重建对应上述两处修复）：`npm run check` PASS（bundle 735.56 kB / gzip 231.47 kB）；`probe:win` **207 / 0**；`probe:playlist` ALL PASS；`build:pet` 60 KiB。
- 产物：MSI `FluxHub_0.6.94_x64_en-US.msi` 101.89 MiB（106,835,968 B）SHA-256 `EF405F83C70761F4658BA086541163689A5888CA4E2A70388402DB402CC60ADE`；安装 `fluxhub.exe` 30,601,501 B SHA-256 `76C7424A7D0855C2A52ED51D5C6F1AE9D52246A8D64F07D8E10C1344F6179DC9`（FileVersion 0.6.94）；`user-install.ps1` 通过。
- 收尾：`watch_history` kv 清为 `[]`、删除 `plugin_config(com.acme.vodhub)`、停 mock 服务、无 FluxHub 的 mpv/ffmpeg 残留；清 User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`，重启 Explorer 后经 Explorer 正常启动（fluxhub PID 34352 / pet PID 45648，`setup ready`，ERROR/panic 0，9222 无监听）。
