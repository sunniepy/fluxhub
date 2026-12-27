# FluxHub · 时间轴主页 P2（真实数据 + 意图闭环）真机验收 · 截图与用例清单

> 日期：2026-12-25　｜　验收对象：P2——`§5.2 真实数据接入与降级`、`§5.4 activate() 三态`、`§5.5 意图队列增强`
> 依据：`design/windows/chrono-home.md` v0.2 §3、§5.2、§5.4、§5.5、§7、§9、§10；D1 / D3 / D4 / D6 决策；`docs/p1b-verify-2026-12-25.md` 的实测口径
> 取证口径：Explorer 启动链（User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222 --remote-allow-origins=*`、重启 explorer、由 explorer 启动 fluxhub.exe）；**截图用原生窗口尺寸 + `ImageGrab`，按键用 `keybd_event` 真实按键**；物理像素 = CSS × 1.25，断点一律按 CSS 口径记

---

## 0. 前置条件

当前装机 **0.6.86**（P1b 验收版），Tauri 把 `src-tauri/assets/index.html` 编进 exe；本轮只重建了 bundle（659.95 kB / gzip 207.72 kB）、**未升版 / 未打包 / 未安装**，直接启动看到的仍是 P1b 版时间轴。真机取证须按既有 5 gates 升版 **0.6.87** 并 `user-install.ps1 -Msi …` 用户级覆盖安装。

**数据前置（本轮新增，决定 B 组能否测成功态）**：
- 宿主持久库已有 EPG（P1a 实测 71 频道 · 354 节目），`homeFeed` 会自动产出 live 轨真实卡；阅读 / 音频固定演示兜底（D6）。
- `activate()` 的真实源来自 EPG 频道名 ↔ 播放列表条目的匹配。若 `playlistSession` 为空，所有真实 EPG 卡都没有可起播 URL，只能测「演示 / 无源」态；**要测成功态须先经播放列表视图导入一份临时 m3u**，验完清掉会话（`playlistSession` 不落盘，`lastPlayed` 退出即失）。
- `player:opened` 成功会触发 `App.svelte` 整屏切到内置播放页；截图后须停播回到主页（不得留 mpv/ffmpeg 残留）。

---

## 1. 截图清单（6 组 / 20 张 PNG + 2 项非视觉证据）

### A 组 · 真实数据首屏与降级可见（5 张）
| ID | 窗口(CSS) | 检查点 |
| --- | --- | --- |
| A1 `p2-home-real-1440.png` | 1440×900 | 直播轨显示 EPG 真实节目（页头「部分内容为演示数据」仍在，因为 reading/audio 兜底）；轨标签副标题 `EPG · M/D · 71 频道`，阅读 / 音频轨有「演示」角标 |
| A2 `p2-home-real-1280.png` | 1280×900 | 真实节目名 `频道名 · 节目标题` 不溢出卡片，`显示 N / M 张` 为真实总数（不再是 96） |
| A3 `p2-demo-badges.png` | 1440×900 | 页头 `.demo-hint`、四轨 `.demo-tag`、详情条 `.d-src` 三处降级标记一致；颜色不单独承载状态 |
| A4 `p2-source-label.png` | 1440×900 | 选中一张真实 EPG 卡，详情条来源显示「播放列表 · 频道名」或「暂无播放源」；演示卡显示「演示数据」 |
| A5 `p2-home-1120.png` | 1120×900 | 1120 下限不横向溢出，几何常量与 `chronoModel` 不受真实卡数量影响（§3-1） |

### B 组 · 动作链三态（4 张）
| ID | 操作 | 检查点 |
| --- | --- | --- |
| B1 `p2-activate-demo.png` | 选中演示卡按真实 Enter / 点「打开」 | `notice` 为「未关联播放源」，**不出现「已打开」**，不发 `play_open`，`activateState` 回 idle |
| B2 `p2-activate-pending.png` | 选中已关联 URL 的真实卡点「打开」 | 详情条出现「正在打开…」；CDP/日志可见一次 `play_open`（既有命令，无新命令 / 新 topic） |
| B3 `p2-activate-ok.png` | 等 `player:opened` | 回报「✓ … 已打开」，`activateState=ok`；整屏切内置播放页属预期，拍后停播回主页 |
| B4 `p2-activate-fail.png` | 用不可达 URL 或等待 5s 超时 | 回报「✕ … 播放失败 / 打开超时（5 秒未收到 player:opened）」或「起播命令失败」，**不宣称成功** |

### C 组 · 搜索与筛选对真实数据的回归（3 张）
| ID | 操作 | 检查点 |
| --- | --- | --- |
| C1 `p2-search-channel.png` | 输入真实频道名 | `cardList` 命中真实节目，页头「正在播 / 可预约」仍基于未筛选 `cards` |
| C2 `p2-search-source.png` | 输入「播放列表」或「最近播放」 | 来源标签参与匹配（§5.3 标题/频道/来源），`显示 N/M` 与命中一致 |
| C3 `p2-track-off-real.png` | 关掉直播轨 | 真实轨被隐藏、只留演示轨，`focusVertical` 传 `cardList` 不进关闭轨；至少保留一轨 |

### D 组 · 意图临期 / 已到期 / 忽略 / 去重（5 张）
| ID | 操作 | 检查点 |
| --- | --- | --- |
| D1 `p2-intent-soon.png` | 注入一条 `time_ms = now + 5min` 的意图 | 行高亮 + 「临期」角标；`time_ms − 15min` 边缘已入 edges，无新增时钟 |
| D2 `p2-intent-due.png` | 注入一条 `time_ms = now − 1min` | 行标「已到期」、出现「现在执行」「忽略」按钮；图例提示「N 条意图已到期 · 只标记，不自动播」 |
| D3 `p2-intent-run.png` | 点「现在执行」 | 焦点跳到该时刻并复用 `activate()` 同一动作链；行变「已执行」置灰排到队尾，**不自动删** |
| D4 `p2-intent-ignore.png` | 点「忽略」 | 行变「已忽略」、置灰排队尾；`notice` 说明仅本次会话标记，localStorage 队列条数不变 |
| D5 `p2-intent-dedup.png` | 同一焦点连按两次 I | 第一次只提示「已有相同安排…再按一次可覆盖」、不静默插队首；第二次覆盖后队列条数不增 |

### E 组 · 断点与高度账（2 张）
| ID | 窗口(CSS) | 检查点 |
| --- | --- | --- |
| E1 `p2-stacked-760.png` | 740×900 | 堆叠态演示角标与来源标签不折行错乱，490px 轨区不变 |
| E2 `p2-combo-700h-820w.png` | 820×700 | 700 高 + 820 宽组合态：详情条默认折叠、316px 预算值不变、无 `clamp()` |

### F 组 · 回归（1 张 + 2 项非视觉证据）
| ID | 检查点 |
| --- | --- |
| F1 `p2-keys-regression.png` | body 焦点下 ←→ / I / T / Enter / `/` / Esc / Home / End / PgUp / PgDn 原键位不受 P2 影响；输入态不吞键 |
| F2 `p2-cdp-state.json` | CDP 状态、`window.__` 探针读数、`显示 N/M`、edges 构造与单 timer 判定 |
| F3 `boot-p2.txt` | boot 日志（`setup ready`）、`play_open` / `player:opened` / `player:error` 结构化记录、无新命令 / 新 topic |

---

## 2. 判定与收尾

- **通过条件**：A–F 全部取证且检查点无失败；B1 不出现「已打开」、B3 成功只认 `player:opened`、B4 不宣称成功；D2 不自动播 / 不自动删、D5 不静默插队首；F1 键位不回归。
- **失败即回退口径**：B 组失败 → 回 §5.4 三态表与 D3；D 组失败 → 回 §5.5 与 §3-4 edges；A 组降级标记缺失 → 回 §5.2 / D1 / D6。
- **收尾**：清诊断变量、正常重启 Explorer / FluxHub、关 9222、恢复意图队列与播放列表会话到验收前状态、停播并确认无 mpv/ffmpeg 残留。

## 3. 执行结果（2026-12-25 已执行）

- **0.6.87 真机 24 / 24 PASS**，证据 `docs/ui-audit-0.6.41/verify-p2/`，报告 `docs/p2-verify-2026-12-25.md`。
- 脚本实际用例 24 条：A1–A5、B-PREP / B-PREP-FEED / B1–B4、C1–C3、D1–D5、E1–E2、F1–F3；B-PREP（临时 m3u 3 条导入 `命中 3/3`）与 B-PREP-FEED 为 B 组前置。
- 口径调整（详见报告 §4）：① 当日 EPG 仅 12 频道 340 节目，B/C 组用 `FR - Africa 24` / `SE - Discovery Channel` / `SE - Discovery Science`；② `127.0.0.1:9` 会被直播入口预解析拒绝后回退原地址仍起播，B2 改验「正在打开…」+ `sessionSwitch`，B4 改用缺失本地文件 `p2-missing.mp4` 得 `起播命令失败：media not found`；③ B1 按 `.demo-tag` 选演示卡，D5 连按 `I` 前先置前台。
- 收尾：环境、队列、临时素材、进程均已清理；重启后补拍 `p2-after-restart-home.png`。

## 4. 未纳入本轮

P3：阅读 / 音频会话数据源契约评审、跨模块聚合的宿主 `home_feed` 命令、意图到期 OSD / 桌宠提醒（接 `announcement:visual`）、语音直接检索时间轴；起播命令确切名与超时阈值已在本轮核为 `play_open` + 5s，不再属未决项。
