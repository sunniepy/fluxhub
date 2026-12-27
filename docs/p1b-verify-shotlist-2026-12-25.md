# FluxHub · 时间轴主页 P1b（筛选 + 详情条）真机验收 · 截图与用例清单

> 日期：2026-12-25　｜　验收对象：P1b 前半——`§5.3 搜索 / 筛选 / 空态` 与 `§5.4 焦点详情条（D2 方案 A）`，含硬约束 §3-2 / §3-4 的连带改造
> 依据：`design/windows/chrono-home.md` v0.2 §3、§5.3、§5.4、§8、§9、§10；`design/windows/chrono-home-recheck.md`；`docs/p1a-verify-2026-12-25.md` 的实测口径
> 取证口径：真机沿用 Explorer 启动链（User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222 --remote-allow-origins=*`、重启 explorer、由 explorer 启动 fluxhub.exe）；**截图用原生窗口尺寸 + `ImageGrab`，按键用 `keybd_event` 真实按键**（P1a 实测发现 CDP `Emulation.setDeviceMetricsOverride` 会挂起 WebView2 合成器、合成 Enter 不触发 button click）；物理像素 = CSS × 1.25，断点一律按 CSS 口径记

---

## 0. 前置条件（必须先解决，否则真机看不到本轮改动）

清单交付时装机是 **0.6.84**（P1a 验收版），Tauri 把 `src-tauri/assets/index.html` 编进 exe，未升版打包前直接启动看到的仍是 P1a 版时间轴。可选路径：

| 路径 | 做法 | 能覆盖 | 代价 |
| --- | --- | --- | --- |
| **A 真机（设计 §9 口径，本轮采用）** | 5 gates `release.ps1` → 0.6.85（首建暴露折叠阈值缺陷）→ 修正后 0.6.86 → `user-install.ps1 -Msi …` 覆盖安装 → Explorer 启动链 → 按 A–G 组 + H1 取证 | 全部 7 组，含宿主 bridge、真实 store、真实按键与窗口断点 | 升版 + 打包 + 安装 |
| **B 界面预览** | Edge 打开重建的 `src-tauri/assets/index.html`（CDP），必要时注入 localStorage | A / C / D / E 组视觉与派生判定 | 不升版不安装；**不属宿主真机** |

**本轮状态（已更新）**：按路径 A 完成，**30/30 用例、28 张 PNG**，证据 `docs/ui-audit-0.6.41/verify-p1b/`，报告 `docs/p1b-verify-2026-12-25.md`；0.6.85 首建 24/29 的失败已定位并修复（见报告 §4）。

---

## 1. 截图清单（7 组 / 28 张 PNG + 2 项非视觉证据）

### A 组 · 首屏基线与宽度矩阵（4 张）
| ID | 窗口(CSS) | 检查点 |
| --- | --- | --- |
| A1 `p1b-home-1440.png` | 1440×900 | 筛选条（搜索框 + 4 轨 chip + 4 阶段 chip + 显示 N/M + 清除按钮条件显示）、详情条展开态、状态条五项、四轨 + 278 右栏、图例键位含「/ 搜索 · Esc 清除 · Home/End 首末段 · PgUp/PgDn 翻屏」，无溢出 |
| A2 `p1b-home-1280.png` | 1280×900 | 筛选条与详情条不折行错乱，`aria-pressed` 选中态只用描边+底色，不靠色相单独表意 |
| A3 `p1b-home-1120.png` | 1120×900 | 1120 下限不横向溢出，`ppm` 与卡片几何不受筛选条影响（§3-1 几何冻结） |
| A4 `p1b-filters-empty-query.png` | 1440×900 | 空搜索 / 全部阶段 / 四轨全开为默认态，显示 `96 / 96 张`（`buildDemo()` 四轨 × 24 场），页头统计仍基于未筛选 `cards` |

### B 组 · 搜索与 `/` / `Esc` 键位（4 张）
| ID | 操作 | 检查点 |
| --- | --- | --- |
| B1 `p1b-slash-focus.png` | body 焦点按真实 `/` | 搜索框聚焦并全选；`/` 先于 `ownsKey` 处理，输入框可正常输入 `/` 字符（输入态不抢） |
| B2 `p1b-query-news.png` | 输入「新闻」 | 只留标题命中的卡，`cardList` 计数变为 N/M；页头「正在播 / 可预约」**不变**（基于未筛选 cards，§5.6） |
| B3 `p1b-query-arrows.png` | 搜索框聚焦时按 ←→↑↓ / Enter | `ownsKey` 排除 input，不移动焦点、不触发 `activate()` 的 `OK →` notice（P1a R2 回归） |
| B4 `p1b-esc-clear-search.png` | 按真实 Esc | 搜索焦点下先清搜索并给 notice「已清除搜索」；无筛选时 Esc 放行壳体，不吞上一层 |

### C 组 · 轨道 / 阶段 chip 与空态（5 张）
| ID | 操作 | 检查点 |
| --- | --- | --- |
| C1 `p1b-track-only-live.png` | 关闭 vod / reading / audio 三轨 | 只剩直播轨有卡，`aria-pressed` 同步，计数 N/M 变化；`focusVertical` 传 `cardList` 后跳过被关闭的轨（§3-2 / P0-3） |
| C2 `p1b-track-last-resort.png` | 再点最后一轨 chip 试图全关 | 自动恢复当前焦点所在轨，notice「至少保留一条轨道，已恢复「…」」，不出现四轨空白 |
| C3 `p1b-phase-playing.png` | 阶段选「正在播」 | 只显示 `phaseOf(c, now)==='playing'` 的卡，`aria-pressed` 在阶段组生效；相位随 `nextWakeMs` 唤醒自然升级，不新增定时器 |
| C4 `p1b-empty-state.png` | 关键词填不存在的值（或阶段组合出空集） | 轨区叠「没有匹配的卡片」+「清除筛选」按钮；**不卸载 .rail**，`.tracks` 的 `bind:clientWidth` 不归零；图例「显示 0 / M 张」 |
| C5 `p1b-clear-filters.png` | 点「清除筛选」或详情条同名按钮 | 四轨全开、阶段全部、空搜索，焦点回当前 15min 格，notice「已清除筛选，焦点回到当前时刻」；视口锚点不跳 |

### D 组 · 详情条方案 A / D2（5 张，本轮另一重点）
| ID | 操作 | 检查点 |
| --- | --- | --- |
| D1 `p1b-detail-expanded.png` | 点击一张卡（或方向键移焦点） | 轨区下方、图例上方独立条：标题、`轨道 · 起–止`、`BADGE[phase]` 文字角标、`演示数据` 标记、动作组；右栏 278px 职责不变 |
| D2 `p1b-detail-playing.png` | 选中正在播的卡 | 进度条按 `progressPct` 显示（`aria-valuenow`），与卡片内进度条同值；角标为「正在播」 |
| D3 `p1b-detail-collapsed.png` | 点「焦点详情 ▾」折叠 | 折叠态只留一行开关 + 摘要（`d-mini`），**不占内容高度**；图例仍可见（§4.2 高度账 / D2） |
| D4 `p1b-detail-actions.png` | 依次点「打开」「加入意图队列」「定位到此刻」 | 「打开」演示态只给 `notice`「演示数据未关联播放源」，**不发命令、不伪造成功**（D3 三态的演示态）；加入意图写共享队列；定位走 `goNow()` 回当前 15min 格 |
| D5 `p1b-detail-700h.png` | 1280×700 首屏 | 矮窗口默认折叠（`window.innerHeight < 760` 初始化），展开后允许页面滚动、不压缩轨区 `min-height: 468px`（§4.2 决策项） |

### E 组 · 响应式断点与高度账（3 张）
| ID | 窗口(CSS) | 检查点 |
| --- | --- | --- |
| E1 `p1b-stacked-820.png` | 800×900 | JS `stacked = viewW < 820` 生效；筛选条折行、详情条折行、四轨与队列上下叠 |
| E2 `p1b-stacked-760.png` | 740×900 | CSS `@media (max-width: 760px)`：轨区固定 490、入口横向滚动、搜索框占满一行、动作组换行，图例仍可见 |
| E3 `p1b-combo-700h-820w.png` | 820×700 | §9 要求的「700 高 + 820 宽」组合态，记录详情条折叠/展开两种高度账与图例可见性（316px 最终实测值） |

### F 组 · 回归与证据（非视觉项为日志 / JSON）
| ID | 检查点 |
| --- | --- |
| F1 `p1b-intent-queue.png` | 意图队列插入 / 定位 / 删除语义不变；`$intents` 的 `time_ms−15min` / `time_ms` 进 edges 后不产生第二个时钟（可用 CDP 检查 `setTimeout` 只有一个 timer 的源码断言 + 运行无异常） |
| F2 `boot-p1b.txt` + `p1b-cdp-state.json` | `setup ready`、CDP page 有 url/title、无 mpv/ffmpeg 残留、播报默认关闭不新增发声、`probe:win` **169/0**（基线 165 + 4）、`chrono_gate` 11/11、`npm run check` 通过 |

### G 组 · 统计条与全键位（P1b 后半，6 张）
| ID | 操作 | 检查点 |
| --- | --- | --- |
| G1 `p1b-status-bar.png` | 1440×900 首屏 | 状态条五项「现在 / 焦点 / 意图 K / 正在播 N / 可预约 M」与页头统计一致（均基于**未筛选** `cards`），`aria-live` 不报错 |
| G2 `p1b-status-filtered.png` | 打开任一筛选 | 追加「筛选中 · N/4 轨 · 已播 X」（`trackOnCount` / `pastCount`），「正在播 / 可预约」**不随筛选变**（§5.6 总览不被局部化） |
| G3 `p1b-key-pgup-pgdn.png` | body 焦点按 PgDn / PgUp | 前后翻一屏，`notice` 视口时段变化，夹取口径与 `shiftView` 相同 |
| G4 `p1b-key-home-end.png` | 按 Home / End | 跳到当日首段 / 末段，`notice` 报「视口 → …」或到端点提示；焦点平移同样 delta |
| G5 `p1b-key-input-guard.png` | 搜索框聚焦按 Home / End / PgUp / PgDn | 输入态不拦、视口不跳（冲突矩阵），与 B3 同口径 |
| G6 `p1b-help-keys.png` | 点「说明」打开帮助面板 | 新增「翻页键位」「键位优先级」条目；`META.chrono.ops` 仍四项真实键位（不被新增键位撑开） |

---

## 2. 判定与收尾

- **通过条件**：A–G 全部取证且检查点无失败；B3/G5 不出现吞键、C2 不出现四轨全关、C4 不出现 `.rail` 卸载导致的几何错乱、D4 不出现「已打开 …」类伪造回执、E3 有明确高度账记录、G2 总览数字不随筛选变。
- **失败即回退口径**：若 B1/B4 失败 → `/`、`Esc` 未先于 `ownsKey`（回 §5.7）；若 C1 的换轨仍进关闭轨 → `cardList` 未传给 `focusVertical`（回 §3-2）；若 G3/G4 视口跳位不符 → `jumpViewEdge` 夹取口径偏离 `shiftView`；若 D5/E3 溢出 → 记入 v0.2 §4.2 的 316px 最终实测值与 D5 变更记录，不得用 `clamp()` 修。
- **收尾**：清 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` User 级变量、正常重启 Explorer 与 FluxHub、关闭 9222、恢复注入的 localStorage（意图队列保持原有 1 条）、确认无 mpv/ffmpeg 残留；截图落 `docs/ui-audit-0.6.41/verify-p1b/`，验收报告追加到 `docs/p1b-verify-2026-12-25.md`。

---

## 3. 未纳入本轮（不要顺手做）

§5.5 意图临期/到期/忽略/去重 UI（本轮只把临期/到期边缘接入 edges）；P2 的 `homeFeed.ts`、`activate()` 三态成功/失败链路与 `player:opened` 回执；P3 阅读/音频真实化与到期 OSD 提醒。起播命令确切名与超时阈值仍留实施时核。
