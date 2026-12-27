# FluxHub 0.6.61 OSD 第三轮变更说明（D20 悬停提示 + 悬停暂停）

日期：2026-12-20 23:20｜版本：0.6.61（同版本重建，`-Bump none`）｜改动面：前端 1 文件 `src/lib/components/RemoteOsd.svelte`（无 Rust / 宿主命令 / mpv / 几何变化）

## 1. 问题

- `.osd { pointer-events: none }` 让截断文案上的 `title` 原生提示永远弹不出来（OSD 不参与命中测试，鼠标悬停到不了元素）。
- 即使能悬停，`transient` 只显示 2200ms，而原生提示约 0.7–1s 才弹出，读到一半就被定时器收走。

## 2. 改动（D20）

| 项 | 内容 |
|---|---|
| 可见盒接收悬停 | `.osd { pointer-events: auto; cursor: default; user-select: none; -webkit-user-select: none; }`；`.osd::after` 倒计时细条保持 `pointer-events: none`。不渲染时无 DOM；仍不进入 Tab 序、不抢焦点。`<strong title={text}>` / `<span title={detail}>` 原生提示随即可用。 |
| 悬停暂停倒计时 | `onmouseenter={pauseForHover}`：按已过时长扣减 `timeLeft` 并 `clearTimeout`；`onmouseleave={resumeAfterHover}`：按剩余时长重排 `setTimeout`（回调仍走 `osdExpired(seq)`）；`sticky` 无定时器不参与。`class:hovered` 同步 `.osd.hovered::after { animation-play-state: paused }`。 |
| 新条目重置 | `$effect` 重置 `hovered = false` 并重排定时器；`{#key seqNo}` 重建节点，不会卡在暂停态。 |

取舍：可见盒不再穿透点击。播放页 OSD 在 `.banner-slot` 右侧预留空区（banner 已让位 `16 + 320×fs-k`），底层无可点控件；非播放页固定浮层是可见卡片，短暂/显式显示期间只拦截自身矩形（1.25 缩放下实测约 160×67 物理像素）。

## 3. 真机验证（`.workbuddy/tmp/osd_hover_check.py <pid>`，0.6.61 安装版 PID 66452）

本机 WebView 缩放 1.25（CSS px × 1.25 = 截图像素）；触发方式：`VK_VOLUME_UP`（无播放器）→ `播放器未开启 / player not running` transient OSD；实测 OSD 盒 client 像素 `x1214..1374 / y692..759`，悬停点 `(1290,716)`。

| 截图（`docs/ui-audit-0.6.41/verify-0.6.61/`） | 时刻 | 结果 |
|---|---|---|
| `osd-hover-1-show.png` | 触发后 0.35s、鼠标远离 | OSD 显示，倒计时条满格 |
| `osd-hover-2-tooltip.png` | 悬停后 1.5s（自触发 2.07s） | 原生白色 `title` 提示「播放器未开启」弹出并伸出窗口右缘；OSD 仍在 |
| `osd-hover-2b-held.png` | 自触发 3.84s（已超 2200ms） | OSD 仍在；与 2-tooltip 的裁剪区逐像素相同 → 倒计时与动画已暂停 |
| `osd-hover-3-expired.png` | 移开鼠标 2.8s 后 | OSD 按剩余时长过期消失 |

> 注：全窗口截图右侧多抓 220px 以完整容纳伸出窗口外的原生提示；`*-crop.png` 为同目录裁剪留档。

## 4. 回归

- `npm run check`：191 modules、0 错（`index.html` 599.99 kB / gzip 189.86 kB）
- `probe:win` 102 passed / 0 failed；`probe:playlist` ALL PASS
- OSD 机检：store 语义 21/0；静态契约 **25/0**（+2 项：D20 可见盒 auto / 无 none 残留 / 不选中文本 / title 保留；悬停暂停+续跑+细条冻结）；几何 7 档 PASS
- 脚本：`.workbuddy/tmp/osd-check/osd_static_check.py`、`osd_verify.mjs`、`osd_geo_check.py`、`.workbuddy/tmp/osd_hover_check.py`

## 5. 产物与安装

- 构建：`windows-shell/release.ps1 -Bump none -SkipInstall` → `FluxHub_0.6.61_x64_en-US.msi` 99,667,968 B（95.05 MiB），sha256 `B3F300B980D9C25B6B774B1C221FB3FD200ABB4C800A13CD1DB87F81C48D5E0D`
- 安装：`windows-shell/user-install.ps1 -Msi <MSI>` 用户级覆盖成功；已装 `%LOCALAPPDATA%\Programs\FluxHub\fluxhub.exe` 29,734,333 B、file version 0.6.61、sha256 `BEB781BE032A7D5D13A6C1A0BD8E85C7C8AFC3AEB399429B698E8176DACCCA8B`
- 启动：Explorer 启动，PID 66452（真机验证期间临时置顶，结束已还原非置顶）

## 6. 残留

- 真机 120%/150% 目视截图仍未做（沿用 §10.4 ②）。
- 悬停暂停仅对 `transient`/`critical` 生效；`sticky` 无倒计时，悬停只触发 `title`。
- 非播放页固定浮层可见期间拦截自身矩形点击（见 §2 取舍）；如以后要求点击穿透，需改用非交互式自定义提示而非原生 `title`。
