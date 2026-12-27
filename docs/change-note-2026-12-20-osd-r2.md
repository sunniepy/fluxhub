# 变更说明：OSD 第二轮优化 D17–D19（2026-12-20 23:08，0.6.61 同版本重建）

基线：**0.6.61（0.6.61 同版本重建，`-Bump none`）**｜ 改动仅前端 3 文件：`src/lib/stores/remote.ts`、`src/lib/components/RemoteOsd.svelte`、`src/lib/components/PlayerView.svelte`；无新增宿主命令 / crate / mpv 参数 / Rust 改动。

对应设计：`docs/design-osd-2026-12-20.md` §10（D17–D19）。用户指令：「osd优化」。

---

## 1. 改了什么（三项）

| 决策 | 问题（改前） | 改动 | 落点 |
|---|---|---|---|
| **D17 sticky 注册表** | 「持久状态」被抢占即永久丢失：`critical` 到来直接 `setCurrent` 顶掉正在显示的 sticky（如「正在聆听…」/「语音识别 已连接」），4s 后不恢复；sticky 遇 sticky 直接 `return` 丢弃（asr.state 与 mt.state 只能看到一个，清了最新的另一个也不回来） | `remote.ts` 增 `stickies: Map<key, OsdDraft>`：sticky 按 key 登记（同 key 覆盖并移到末尾=最新优先）；`critical` 抢占时 sticky 留在表里，过期后 `drain()` 自动恢复；sticky-vs-sticky 展示最新，`clearOsd(最新 key)` 后旧的回浮；`clearOsd('sticky')` 清空表；模态打开时 sticky 留在表里不重复入队；`osdStatus()` 新增 `stickies` 计数（不计入 `queue`/cap） | `remote.ts` D17；`osdStatus` 增 `stickies` 字段 |
| **D18 等级视觉 + 倒计时细条** | 三级 OSD 长得一模一样：critical 错误提示与「音量 45」同色同底，靠 4s 后自动消失才看出区别；无倒计时，用户不知道还剩多久 | 左侧 3px 等级色条（transient 中性 `--card-border-strong` / sticky `--accent` / critical `--danger`）；底部 2px 倒计时细条（`--osd-ms` 驱动 `scaleX(1→0)`，sticky 不显示、`prefers-reduced-motion` 隐藏）；`{#key seqNo}` 重建节点让每次新文案/合并/恢复都重起动画；`aria-atomic="true"` | `RemoteOsd.svelte` |
| **D19 字号自适应几何**（修旧缺陷） | 写死 `max-height: 52px` + content-box：100% 时视觉盒 53.5px 已比 52px 槽高 1.5px（盒顶溢出槽 7.5px 压进视频子窗）；120% 溢出 15px；150% 内容被裁 6.25px（副行被切）、溢出 20px；1920 断点叠加 150% 裁 14.69px——即「三档 `--fs-ks` 复核」遗留项的实际缺陷 | 限高/槽高/宽度全部改随 `--fs-k`/`--fs-ks` 伸缩：`.osd { box-sizing:border-box; max-height: calc(16px + 1.5*var(--fs-14) + 1.5*var(--fs-11)); max-width: calc(320px * var(--fs-k)); }`；`.banner-slot { min-height: calc(22px + 1.5*var(--fs-14) + 1.5*var(--fs-11)); }`；`.banner { margin: 0 calc(16px + 320px*var(--fs-k)) 8px 12px; }`；移动端断点覆盖不变 | `RemoteOsd.svelte` / `PlayerView.svelte` |

### 几何对照（`osd_geo_check.py` 实测公式，px）

| 刻度 | fs-k/ks | 两行行高 | 新 OSD 限高 | 新槽高 | 新宽/让位 | 旧版裁切 | 旧版溢出槽顶 |
|---|---|---|---|---|---|---|---|
| 100% @1280 | 1.00 | 37.50 | 53.50 | 59.50 | 320/336 | 0 | 7.50 |
| 100% @1920 | 1.15 | 43.12 | 59.12 | 65.12 | 368/384 | 0 | 13.12 |
| 120% @1280 | 1.20 | 45.00 | 61.00 | 67.00 | 384/400 | 0 | 15.00 |
| 120% @1920 | 1.38 | 51.75 | 67.75 | 73.75 | 442/458 | 1.75 | 20.00 |
| 150% @1280 | 1.50 | 56.25 | 72.25 | 78.25 | 480/496 | 6.25 | 20.00 |
| 150% @1920 | 1.725 | 64.69 | 80.69 | 86.69 | 552/568 | 14.69 | 20.00 |
| 100% @900 | 0.95/1.00 | 36.45 | 52.45 | 58.45 | 304/320 | 0 | 6.45 |

新公式满足「槽高 − 底部 6 − OSD 限高 = 0」：零裁切、零溢出；全屏/断点变化随 `player_area` 与 CSS 变量自动适配，无 JS 几何。

## 2. 验证结果（全量）

| 项目 | 结果 |
|---|---|
| `npm run check`（tsc + vite build） | 通过，**191 modules**，0 类型错误；`index.html` 599.50 kB（gzip 189.68） |
| `npm run probe:win` | **102 passed / 0 failed** |
| `npm run probe:playlist` | **ALL PASS** |
| 真实 store 语义机检（`.workbuddy/tmp/osd-check/osd_verify.mjs`，esbuild 打包新 `remote.ts`） | **21 passed / 0 failed**：原 D9/D12/D13/D16 13 项 + D17 8 项（sticky-vs-sticky 最新优先、清最新后旧的回浮、critical 抢占 sticky、critical 过期恢复 sticky、sticky 期间 transient 入队、清 sticky 后 transient 出队、同 key sticky 更新不新增槽、clearOsd('sticky') 清空）；D12 模态断言更新为 `queue=2 + stickies=1`（sticky 不再占队列） |
| CSS/契约静态机检（`osd_static_check.py`） | **23 passed / 0 failed**：新增 D17 响应式几何三项、D18 等级色条/倒计时/`{#key}`/`aria-atomic` 四项；z 19<20<21、挂载点、白名单、焦点边界等原项保持 |
| 几何机检（`osd_geo_check.py`） | **PASS**（7 档刻度：新公式零溢出零裁切，旧版确有裁切/溢出） |
| Rust / windows-shell | 未改 Rust，未重跑；基线 215 passed / 0 failed / 11 ignored 不变 |
| 发版构建 | `release.ps1 -Bump none -SkipInstall` 通过（版本不变 0.6.61） |
| MSI | `windows-shell/target/release/bundle/msi/FluxHub_0.6.61_x64_en-US.msi` 99,667,968 B（95.05 MiB），mtime 2026-12-20 23:08:14，sha256 `8826D00203BA55D366ADA012B4D2F7DCAE2ED5F7F17A4360353C54A2455A3720` |
| 用户级安装 | `user-install.ps1 -Msi …` 通过（overwrite install）；已装 exe sha256 `6306AA9514F2219C096F4496444320BAD278AB0104C429A28A57208B73D76BDD`（29,733,821 B，file version 0.6.61） |
| 真机启动 | Explorer 启动 PID **36004**，左下角 `v0.6.61`，宿主已连接；截图 `docs/ui-audit-0.6.41/verify-0.6.61/boot-0.6.61-osd-r2.png` |

## 3. 取舍与残留

- **sticky 仍不设自动过期**（沿用 D9）：必须由 `clearOsd(key)` 显式结束；`drain()` 现在在 critical 过期/当前清空时会自动把它送回屏。
- **transient 被 sticky/critical 抢占仍不保留**（沿用上一轮）：音量真值在 `player:state`，不入注册表，避免旧数值 2s 后回弹误导。
- **`pointer-events: none` 未动**：组件仍不吃点击、不抢焦点；`title` 的悬停全量提示在 `pointer-events:none` 下真机不可触发（既有行为，完整文案仍在 DOM title / 可被读屏读到），本轮不改交互边界。
- **真机三档目视复核未做**：120%/150% 与 ≥1920 的几何由公式 + 静态断言覆盖（`osd_geo_check.py`），未在真机切换字号目视截图；需要时可补。
- 离线原型 `round10/round11` 的「52px 槽高」表述被 D17 的响应式槽高取代（基准 100% 为 59.5px）；`banner-slot` 空槽比旧版高 7.5px，视频区相应少 7.5px，无其他布局改动。
- 本轮未触碰：`App.svelte`、白名单消费、FSM 计时、`audio/asr/tts` 链路。

## 4. 文档同步

- `docs/design-osd-2026-12-20.md`：头部状态加第二轮；新增 §10（D17–D19、几何对照、验收）。
- `docs/bilingual-scenario-design-2026-12-19.md`：头部 OSD 指针补 §10；§11 新增条目；§12 23:12 行。
- `.workbuddy/memory/MEMORY.md`、`2026-12-20.md` 同步。
