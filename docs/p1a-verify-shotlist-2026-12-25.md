# FluxHub · 时间轴主页 P1a 真机验收 · 截图与用例清单

> 日期：2026-12-25　｜　验收对象：`docs/change-note-2026-12-25-chrono-home-p1a.md` 的 P1a 改动
> 依据：`design/windows/chrono-home.md` v0.2 §9 真机矩阵、§4.2 高度预算表、`design/windows/chrono-home-recheck.md` R1/R2
> 取证口径：真机沿用 Explorer 启动链（`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222`、User 级变量、重启 explorer、由 explorer 启动 fluxhub.exe），截图走 `.tmp-verify/shot.py` / `win.py`，结构化状态走 CDP `Runtime.evaluate`

---

## 0. 前置条件（必须先解决，否则真机看不到 P1a）

当前安装的是 **0.6.83**（`%LOCALAPPDATA%\Programs\FluxHub\fluxhub.exe`，06:31 安装），Tauri 把 `src-tauri/assets/index.html` 编进 exe；P1a 只重建了 bundle、**未升版未打包未安装**，所以直接启动真机看到的仍是旧版时间轴。二选一：

| 路径 | 做法 | 能覆盖 | 代价 |
| --- | --- | --- | --- |
| **A 真机（设计 §9 口径）** | 按既有 5 gates `release.ps1 -Bump patch` → 0.6.84 → `user-install.ps1 -Msi …` 覆盖安装 → Explorer 启动链 → 验收 | 全部 A–F 组，含宿主 bridge 与真实 store | 升版 + 打包 + 安装，耗时最长；需用户授权 |
| **B 界面预览** | Edge 打开 `src-tauri/assets/index.html`（CDP），必要时注入 localStorage 演示态 | A / D / E 组视觉，C 组可用 `Input.dispatchKeyEvent` 派发 | 不升版不安装，几分钟；**不属宿主真机**，`window.__TAURI_INTERNALS__` 不可用 |

---

## 1. 截图清单（6 组 / 16 张，按 P1a 改动点对齐）

### A 组 · 主页首屏与宽度矩阵（对应 G1 / §5.1 页头）
| ID | 窗口 | 检查点 |
| --- | --- | --- |
| A1 `p1a-home-1440.png` | 1440×900 | 独立「主页」导航组、`v-eyebrow`「主页 · HOME」、页头「今天 · 12月25日 · 正在播 N · 可预约 M」、5 个快捷入口、四轨 + 278 右栏、图例、无溢出 |
| A2 `p1a-home-1280.png` | 1280×900 | 入口不折行错乱，右栏 278 不变 |
| A3 `p1a-home-1120.png` | 1120×900 | 1120 下限不横向溢出，`ppm` 与卡片几何无糊 |
| A4 `p1a-home-700h.png` | 1280×700 | §4.2 预算：轨区 `min-height: 468px` 不被页头/入口挤出，图例仍可见 |

### B 组 · 快捷入口真实计数与跳转（对应 G5 / §5.1 / `onNavigate` 接线）
| ID | 前置状态 | 检查点 |
| --- | --- | --- |
| B1 `p1a-entries-stores.png` | 导入播放列表 + XMLTV、源健康置告警态、播报开关开启（或分别置位） | 5 个入口副文案取自真实 store：频道数 / 频道·节目数 / `badgeFromConfig`+`alertText` / 阅读器固定「暂无阅读记录」不伪造进度 / 播报开关状态；警示态只用描边+文字 |
| B2 `p1a-entry-jump.png` | 点击「节目单」入口 | 经 `onNavigate → goFromRail → go` 切到 EPG 视图，证明不是装饰链接 |
| B3 `p1a-back-home.png` | 顶栏品牌 / 导航「主页」 | 回到主页首屏，视图切换不改 `ViewId` 联合、不回顶错位 |

### C 组 · 键盘闸门回归（复评 R2，本轮最高风险）
| ID | 操作 | 检查点 |
| --- | --- | --- |
| C1 `p1a-key-entry-enter.png` | Tab 聚焦快捷入口按钮后按 Enter | 触发按钮导航；**不得**出现 `activate()` 的 `notice`「OK → …」或焦点异常 |
| C2 `p1a-key-entry-arrow.png` | 入口按钮聚焦时按 ←→↑↓ | 交互控件优先，时间轴不吞键、不误移动焦点 |
| C3 `p1a-key-body-arrows.png` | 焦点回 body，按 ←→↑↓ / Enter / I / T | 原有时间轴键位链路完好（闸门没改坏）：焦点移动、加入意图、回到现在、OK 提示 |

### D 组 · 文案同步（对应 G9 / §5.7 / §5.8）
| ID | 检查点 |
| --- | --- |
| D1 `p1a-help-panel.png` | 说明面板：主页职责、快捷入口条目、Enter / Space 键位、「当前卡片为演示数据，不会自动播放」 |
| D2 `p1a-meta-ops.png` | 右栏 / 说明浮层 `META.chrono.ops` 四项真实键位（移动焦点 / 打开 / 加入意图队列 / 回到现在），无 `＋` / `D` |
| D3 `p1a-legend.png` | 图例键位「←→↑↓ 移动焦点 · Enter / Space 打开 · I 加入意图队列 · T 回到现在」（可并入 A1 局部裁剪） |

### E 组 · 响应式两档断点（复评 R1 / §3-6）
| ID | 窗口 | 检查点 |
| --- | --- | --- |
| E1 `p1a-stacked-820.png` | 800×900 | JS `stacked = viewW < 820` 生效：四轨 + 队列上下叠，快捷入口折行/横向滚动 |
| E2 `p1a-stacked-760.png` | 740×900 | CSS `@media (max-width: 760px)` 固定 490、入口横向滚动不换行、图例仍可见 |
| E3 `p1a-combo-700h-820w.png` | 820×700 | §9 要求的「700 高 + 820 宽」组合态，页面可滚动但轨区不压缩 |

### F 组 · 回归与证据（非视觉项为日志）
| ID | 检查点 |
| --- | --- |
| F1 `p1a-intent-queue.png` | 意图队列插入 / 定位 / 删除仍是既有语义，右栏 278px 职责未变 |
| F2 `boot-p1a.txt` + `p1a-cdp-state.json` | `setup ready`、CDP page 有 url/title、无 mpv/ffmpeg 残留、播报默认关闭不新增发声、`probe:win` 165/0 记录 |

---

## 2. 判定与收尾

- **通过条件**：A–E 全部取证且检查点无失败；C1/C2 不出现吞键；D2 键位与真实 `onKey` map 一致；E 组两档断点各自留证（不混用 820/760 口径）。
- **失败即回退口径**：若 C 组失败 → `ownsKey` 最小修正未按复评 R2 生效，回 P1a 源码；若 A4/E3 溢出 → 记入 v0.2 §4.2 高度实测值（316px 最终口径属 P1b，不在本轮改）。
- **收尾**：清 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` User 级变量、`taskkill /f /im explorer.exe` + 正常重启 Explorer 与 FluxHub、关闭 9222、恢复注入的 localStorage 演示态、确认无 mpv/ffmpeg 残留；截图落 `docs/ui-audit-0.6.41/verify-p1a/`，说明追加到本文件。

---

## 3. 未纳入本轮（不要顺手做）

P1b 的搜索/筛选/详情条/新增键位表/edges 改造、P2 的 `homeFeed.ts` 与 `activate()` 三态、P3 阅读音频真实化；316px 最终值与 700 高详情条折叠判定留 P1b 实测。
