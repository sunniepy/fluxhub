# FluxHub 0.6.61 OSD 第四轮变更说明（D21 被抢占 transient 保留 + 120%/150% 真机目视）

日期：2026-12-20 23:35｜版本：0.6.61（再同版本重建，`-Bump none`）｜改动面：前端 2 文件 `src/lib/stores/remote.ts` / `src/lib/components/RemoteOsd.svelte`（无 Rust / 宿主命令 / mpv / 几何变化）

## 1. 问题

- 上一轮残留 ③：正在显示的 `transient`（音量/静音/频道/识别回显）被 `critical`（直播错误）、`sticky`（翻译降级、语音识别状态）或模态抢占时直接丢弃；抢占者结束后不回来，用户看不到自己刚按的操作。
- 抢占期间新到的 `transient` 走 `enqueue` 时按墙钟 `now + 2200ms` 记过期——`critical` 占 4s 就必然过期，`sticky` 占据更久，等于大部分被抢占回显都留不下来。
- 上一轮残留 ②：真机 120%/150% 字号下 OSD 目视截图未做（只有公式与几何机检）。

## 2. 改动（D21）

| 项 | 内容 |
|---|---|
| 冻结剩余时长 | 队列项改为 `{ remaining, holdUntil, frozen }`：被抢占的在屏 `transient` 由 `parkCurrent()` 按**冻结时刻剩余**（`curTtl - (heldAt ?? now) - shownAt`）入队，不再按墙钟过期；`Osd` 增 `ttlMs`（transient=本次展示时长，恢复时=剩余；critical=4000；sticky=0）。 |
| 恢复 | `drain()` 出队 `transient` 时用 `q.remaining` 作本次 `ttlMs`（组件计时器与 `--osd-ms` 倒计时细条同步按剩余时长重跑），计 `resumed`；`drain` 顺序仍 `critical → sticky → transient`。 |
| 抢占点 | `critical` 抢占、`sticky` 抢占（`current` 为 transient 时）、模态打开（`setOsdModalOpen(true)`）三处调用 `parkCurrent()`；`sticky` 仍留注册表、`critical` 仍不 park。 |
| 抢占期间新到 | `enqueue` 对 transient 不再设墙钟过期，而冻结整段 2200ms 待恢复；同 key 清掉旧保留项（最新最新优先）；仍受 `QUEUE_CAP=8`。 |
| 陈旧上限 | `RESUME_MAX_MS = 6000`：入队起 6s 内未轮到恢复即丢弃并计 `expired`（避免很久以后弹出过时回显）；`MIN_RESUME_MS = 400`：冻结剩余不足 400ms 不再恢复（避免闪一下）。 |
| 悬停口径 | 新增 `osdHold(held)`：组件 `pauseForHover` / `resumeAfterHover` 同步调用，store 用 `heldAt` 定格时间预算；悬停中被抢占时冻结的剩余不含悬停时长（D20 暂停与 D21 冻结同一口径）。 |
| 诊断 | `osdStatus()` 增 `parked`（冻结入队次数）、`resumed`（恢复上屏次数）。 |
| 不做 | 被**另一条不同 key 的 transient** 顶替仍为「替换丢弃」（新操作即时覆盖旧回显，避免滞后弹出旧操作）；原样可复现；见语义表。 |

### 语义对照

| 场景 | 之前 | 现在（D21） |
|---|---|---|
| 音量回显中 → critical 4s | 音量丢弃 | critical 后按剩余时长恢复音量 |
| 音量回显中 → sticky 挂起 → sticky 清除 | 音量丢弃 | sticky 清除后按剩余时长恢复（若 >6s 陈旧上限则丢弃） |
| critical/sticky 期间按音量 | 入队但 2.2s 后按墙钟过期 | 入队冻结，轮到即整段 2.2s 展示（>6s 丢弃） |
| sticky 期间连按同 key 音量 | 多条同 key 排队 | 同 key 去重，恢复最新文案 |
| 模态打开 → 关闭 | 当前 transient 按墙钟过期 | 冻结；关闭后剩余时长恢复 |
| 音量回显中 → 按菜单（另一 transient） | 直接替换 | 仍直接替换（不保留，避免滞后回显） |
| 悬停暂停中被 critical 抢占 | 丢弃 | 按暂停时刻剩余冻结，恢复后继续 |

## 3. 真机 120%/150% 目视（`.workbuddy/tmp/osd_scale_shots.py`，设置页「字号」逐档切换）

已装 0.6.61（D20 构建，PID 66452）实测：设置页「字号」三档切换后触发 `VK_VOLUME_UP`（无播放器 → 两行 `播放器未开启 / player not running`），同屏可见选中态与右下角 OSD；本机 WebView 缩放 1.25。

| 截图（`docs/ui-audit-0.6.41/verify-0.6.61/`） | 字号档 | 结果 |
|---|---|---|
| `osd-scale-100.png` / `-crop.png` | 标准 100% | 两行完整、底部倒计时条可见（基准盒高约 67 物理像素 = 53.5 CSS × 1.25） |
| `osd-scale-120.png` / `-crop.png` | 放大 120% | 两行完整无裁切，盒体随 `--fs-k` 增高 `1.2×`，副行仍完整、倒计时条完整 |
| `osd-scale-150.png` / `-crop.png` | 超大 150% | 两行完整无裁切，盒体 `1.5×` 仍不溢出槽、不压底栏 |
| `osd-scale-restore-100.png` | 还原标准 100% | 字号回到标准、外观组无「已改」（设置还原） |

> 注：150% 档时设置页按钮位置随字号重排（原坐标点空），改用像素检测蓝底选中框 + 点选已选按钮后 `Home` 键回到第一档完成还原。
> D21 构建后复测：`osd-d21-smoke.png`（触发 OSD 正常显示，`--osd-ms` 按 `ttlMs` 起跑）；启动截图 `boot-0.6.61-d21.png`。

## 4. 回归

- `npm run check`：191 modules、0 错（`index.html` 600.89 kB / gzip 190.12 kB）
- `probe:win` 102 passed / 0 failed；`probe:playlist` ALL PASS
- OSD 机检：store 语义 **35/0**（原 21 + D21 14 项：critical/sticky/模态抢占冻结与按剩余恢复、6s 陈旧上限、<400ms 丢弃、抢占期间新 transient 入队与同 key 去重、按序恢复、悬停暂停冻结口径、不同 key transient 替换不保留、模态关后恢复）；静态契约 **27/0**（+2 项 D21）；几何 7 档 PASS
- 新增断言脚本改动：`.workbuddy/tmp/osd-check/osd_verify.mjs`（模拟器定时器改用 `ttlMs`）。

## 5. 产物与安装

- 构建：`windows-shell/release.ps1 -Bump none -SkipInstall` → `FluxHub_0.6.61_x64_en-US.msi` 99,676,160 B（95.06 MiB），sha256 `FE6499BE1138E12178A08A9DAD8D2EB45AE046D15A550AAEA74227CD235DF11D`
- 安装：`windows-shell/user-install.ps1 -Msi <MSI>` 用户级覆盖成功；已装 `%LOCALAPPDATA%\Programs\FluxHub\fluxhub.exe` 29,734,250 B、file version 0.6.61、sha256 `B0AE16A5ABD020F0819AD9B37253AF9D782F1193C91920025F9273AE0CB9E3F2`
- 启动：Explorer 启动，PID 49208（`verify-0.6.61/boot-0.6.61-d21.png`）

## 6. 残留

- 陈旧上限 6s 为经验值：`sticky` 长时间占据（>6s）时被抢占的 transient 不恢复（设计取舍，避免过时回显）。
- `sticky`/`critical` 自身的抢占语义未改（sticky 仍注册表最新优先、critical 仍抢占一切）。
- D21 无真机「抢占→恢复」的可控触发源（`live.error`/`asr.state` 需真实后端事件），以真实 store 事件序列机检（35/0）覆盖；真机只验基础 OSD 显示回归。
