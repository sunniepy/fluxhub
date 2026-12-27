# FluxHub 0.6.61 OSD 第五轮变更说明（D22 sticky 常驻底图：长时 sticky 不再吞掉 transient）

日期：2026-12-20 23:38｜版本：0.6.61（再次同版本重建，`-Bump none`）｜改动面：前端 2 文件 `src/lib/stores/remote.ts` / `src/lib/components/RemoteOsd.svelte`（无 Rust / 宿主命令 / mpv / 几何变化）

## 1. 问题

- D21 残留：`sticky` 长时间占据单槽（如 `asr.state`「语音识别 已连接」在识别会话期间常驻、`voice`「正在聆听…」按住期间常驻）时，被抢占/排在其后的 `transient`（音量、静音、频道、识别回显）入队后按 `RESUME_MAX_MS=6000` 陈旧上限直接丢弃——用户在此期间按遥控器看不到任何反馈。
- 另一面：`transient` 在屏时若 `sticky` 到达，D21 仍会抢占并把 `transient` 冻结入队，同样可能因 sticky 长期不清除而丢。

根因是 `sticky` 与 `transient` 共用同一"抢占单槽"模型：持久状态本应是可以暂时被瞬时回显盖住、盖完自动回来的**常驻底图**，不该挡住瞬时反馈或让其在队列里等到过期。

## 2. 改动（D22，纯前端 `remote.ts` + `RemoteOsd.svelte` 注释）

| 项 | 内容 |
|---|---|
| sticky 作为底图 | `showOsdLevel(sticky)` 只登记/更新 `stickies` 注册表：当前是 `critical` 或 `transient` 时直接返回（不抢屏、不 `parkCurrent`）；仅当空槽或当前已是 sticky 时才 `setCurrent`。 |
| transient 盖底图 | `showOsdLevel(transient)`：只有 `current.level === 'critical'` 才入队；`current` 是 `sticky` 时直接 `setCurrent` 显示整段 2200ms（计 `overlaid`），sticky 留在注册表，到期后 `drain()` 自动回显最新 sticky。 |
| drain 顺序 | 由 `critical → sticky → transient` 改为 **`critical → transient → sticky`**：sticky 放最后，排队中的冻结 transient 不会因 sticky 常驻被饿死或陈旧丢弃；sticky 清除后照旧回显。 |
| 仍保留 | D21 的冻结剩余保留（`critical`、模态打开两处 `parkCurrent()`；`RESUME_MAX_MS=6000` / `MIN_RESUME_MS=400` 只作用于 critical/模态排队路径）、D20 悬停暂停与 `osdHold` 同步口径、同 key transient 合并、不同 key transient 直接替换、sticky 最新优先与 `clearOsd` 语义、D12 模态静默均不变。 |
| 诊断 | `osdStatus()` 增 `overlaid`（transient 盖在 sticky 底图上显示次数）；`parked` / `resumed` 仅统计 critical/模态抢占路径。 |
| 组件 | `RemoteOsd.svelte` 无需逻辑改动（时序仍由 store `seqNo` / `ttlMs` 驱动），仅补 D22 注释说明。 |

### 语义对照

| 场景 | D21 | D22 |
|---|---|---|
| sticky 常驻 17s 后按音量 | 入队，6s 后丢弃；sticky 清掉才可能看到 | 音量立即盖上显示 2.2s，到期 sticky 自动回显（不丢、不陈旧） |
| 音量回显中收到 `asr.state` sticky | sticky 抢占，音量冻结；sticky 长占则音量丢 | 音量继续走完剩余时长，随后 sticky 回显（状态不丢） |
| sticky 在屏 → `critical` 抢占 → 期间按音量 | 音量入队，critical 过期后先 sticky 再音量（可能等 sticky 清除） | 音量入队；critical 过期后先恢复音量，再回显 sticky |
| sticky 在屏 → 清 `asr.state` | 清掉后按队列顺序出 | 清掉后底图移除；在屏 transient 不受影响，到期即空 |
| transient 被另一不同 key transient 顶替 | 替换不保留 | 替换不保留（不变） |

## 3. 回归

- OSD store 语义机检 **42/0**（原 35 + D22 7 项：sticky 到达不打断在屏 transient、long-lived sticky 17s 后 transient 立即可见、transient 到期 sticky 回显（含长占）、清底图后不阻断在屏 transient/到期即空、critical 排队先恢复 transient 再回显 sticky 底图；原 D21 sticky 抢占 2 项与陈旧上限 1 项改为模态路径）；静态契约 **28/0**（原 27 + 1 项 D22）；几何 7 档 PASS。
- `npm run check`：191 modules、0 错（`index.html` 600.94 kB / gzip 190.16 kB）
- `probe:win` 102 passed / 0 failed；`probe:playlist` ALL PASS

## 4. 产物与安装

- 构建：`windows-shell/release.ps1 -Bump none -SkipInstall` → `FluxHub_0.6.61_x64_en-US.msi` 99,672,064 B（95.05 MiB），sha256 `D133D919DCE009694F108E8BA586E0FD46FFA218ED667BA7BF3C825707032967`
- 安装：`windows-shell/user-install.ps1 -Msi <MSI>` 用户级覆盖成功；已装 `%LOCALAPPDATA%\Programs\FluxHub\fluxhub.exe` 29,734,250 B、file version 0.6.61、sha256 `A7431CE57B8DBA2203B9304307EA1F500666948C903539B188FD68A2C2964954`
- 启动：Explorer 启动，PID 45256（`verify-0.6.61/boot-0.6.61-d22.png`）；基础 OSD 冒烟 `osd-d22-smoke.png`

## 5. 残留

- D22 无真机可控「long-lived sticky + transient」事件源（`asr.state`/`mt.state` 需真实后端会话状态、`voice` 需语音键按下），以真实 store 事件序列机检覆盖（42/0）。
- 可见 OSD 盒不穿透点击（D20 取舍）不变；真机 120%/150% 目视仍以 D21 轮 `osd-scale-*.png` 为准（样式与几何本轮未改）。
