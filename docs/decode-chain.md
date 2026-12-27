# 播放解码链 · 验收记录

> 一句话：**链路是通的，而且真机（麒麟 `:0`）上也通了**。插件下命令 → 真 libmpv →
> 真解码 → 窗口里真的出像素：真桌面 release 首帧 **358–479ms**、`hwdec-current=vaapi-copy`
> （真硬解，不是请求值）、`audio-pts` 4s 走到 **4.13–4.15s**（与墙钟同步）、4s 内 **0–1 丢帧**；
> Xvfb 上 1080p H.264/HEVC 首帧 430–492ms、0 丢帧。
> 本轮新增两条真机结论：**多显示器按「鼠标所在那块屏」摆放**（虚拟双屏实测）、
> 以及**整机休眠唤醒需要真挂起**（本机 DPMS/输出重配都被 X server 拒绝，脚本已备好待跑）。

## 1. 链路与判据

```
插件 core.mpv        PlayerSession（唯一知道 EngineCmd 的地方，不认识 X11/libmpv）
  ↓ seam/play.rs     EngineCmd / EngineSnapshot / FrameView（纯数据契约）
壳体 s2d/playback    真 libmpv 实例（产品 vo=gpu,x11；wid 兜底路径收敛为 vo=x11）
  ↓
窗口像素            首帧判据 = 抓到非黑像素（不信 file-loaded）
```

四层各有一类证据，缺一层就会出现「测试全绿但播不出来」或「播得出来但降级没人知道」：

| 层 | 判据 | 为什么不能用更省事的判据 |
|---|---|---|
| 插件层 | 假引擎记录的 `EngineCmd` + 快照回传 | 真引擎会掩盖「命令根本没下发」 |
| 真窗口 | 窗口像素非黑比 + 洞错位 | `file-loaded` 事件在解码失败时也会来 |
| 产品二进制 | `REPORT` 的首帧 ms / 丢帧 / `audio-pts` / `hwdec-current` | 只看到 `ao=pulse` 不足以证明「真出声」 |
| 硬解 | `hwdec-current` 实况 | 请求值 `auto-safe`/`yes` 不是已生效后端 |

## 2. 一条命令

```bash
bash < scripts/decode-chain.sh              # 全跑；首次会在 build/media/ 现生成 1080p 素材
bash < scripts/decode-chain.sh --secs 10    # 播够 10s 再采样丢帧
bash < scripts/decode-chain.sh --skip-hwdec # 只验链路
bash < scripts/suspend-wake-check.sh        # 休眠唤醒（会真挂起整机，见 §7）
```

退出码口径：`0` 全过 / `1` 有 FAIL / **`3` 没验完（有 SKIP，不等于通过）**。
证据落在 `/tmp/fluxhub-decode/`（日志 + 截图 + `s2d_frame.ppm`）。

## 3. Xvfb 实测（无 WM / 无 `/dev/dri` 的隔离显示）

`bash < scripts/decode-chain.sh`（2026-12-10 12:19，当前源码）：

```
✓ 插件层链路 player_gate      test result: ok. 11 passed
✓ 真窗口出画 s2d             444ms fmt=h264 hwdec=no non_black=0.876 misalign=0.00px
✓ 切台复用+HEVC              648ms（首帧 605ms）fmt=hevc
✓ 音频链路 ao/codec          ao=pulse codec=aac volume=50 muted_round_trip=ok
✓ release 1080p H264         首帧 492ms 1920x1080 非黑=1.0000 0 丢帧 hwdec=no ao=pulse audio_pts=8.070s
✓ release 1080p HEVC         首帧 430ms 1920x1080 非黑=1.0000 0 丢帧 hwdec=no
- 硬解矩阵                   根因: PASS=5 FAIL=0 SKIP=6 未验完（沙箱内无 /dev/vcodec_vdec 节点、CapEff=0）
PASS=6 FAIL=0 SKIP=1 → verdict=INCOMPLETE，exit=3
```

> 这一层的 `hwdec=no` 是**沙箱**的实况（没有设备节点，VAAPI 初始化必然失败），
> 不是产品缺陷——真机 `:0` 上同一份二进制回读的是 `vaapi-copy`，见 §4。

解码余量（`ffmpeg -benchmark` 纯解码，`vo=null`；25fps 的预算是 40ms/帧）：

| 素材 | CPU 时间/帧（utime÷帧数） | 占 25fps 预算 |
|---|---|---|
| 1080p H.264 | 1.533s ÷ 250 帧 = **6.1ms** | 15% |
| 1080p HEVC | 3.852s ÷ 150 帧 = **25.7ms** | 64% |

即：软解 1080p 在这台机器上跑 25fps 是够的（与「0 丢帧」互相印证），HEVC 余量明显更薄。

## 4. 真机 `:0` 实测（真桌面 / 真 `/dev` / 真硬解）

跑法：`systemd-run --user --pipe --wait /bin/bash <脚本>`，脚本里 `export DISPLAY=:0`。
**必须走会话作用域**：Bash 沙箱把 `/dev/shm` 换成私有 tmpfs、IPC 命名空间也隔离，
mpv 的 x11 vo 走 MIT-SHM，在沙箱里贴不上屏（裸 mpv 同样复现），那是工具限制。

> 会话环境（只记事实）：`loginctl` 报 `Type=wayland`，而 `DISPLAY=:0` 又能连上、
> 且有 WM 在做 reparent——大概率是 Wayland 会话里的 Xwayland。旁证：这个 X server
> **没有 DPMS 扩展**、`RRSetScreenSize` 一律 `BadMatch`（固定单模、不许改 screen 尺寸），
> 都是 Xwayland 的典型表现。是不是 Xwayland 没直接确认（沙箱 PID 命名空间里看不到
> `Xwayland` 进程），所以只写「X server `:0`」。

连续 5 次（1080p H.264 + AAC，`FLUXHUB_REPORT_SECS=4`），最终二进制又跑了 3 次：

| 指标 | 值 | 说明 |
|---|---|---|
| `first_frame_ms` | **322 / 352 / 405 / 409 / 416**，最终三连跑 **358 / 367 / 412** | 8 次全过，无超时 |
| `hwdec_current` / `_after_4s` | **vaapi-copy** | 真硬解（copy-back），不是 `auto-safe` 请求值 |
| `vo_current` | x11 | wid 兜底路径把 `gpu,x11` 收敛为 `x11`（见 §5.1） |
| `video_size` | 1920x1080 | |
| `dropped_frames_after_4s` | **0 / 0 / 1** | 1 帧是起播瞬间的抖动，不是持续掉帧 |
| `ao_current` / `audio_pts_after_4s` | pulse / **4.139 / 4.132 / 4.153** | 音频时钟与墙钟同步推进（4s 采样 ≈4.13s） |
| `misalignment_px` | **0.00** | 修前恒为 818.35（§5.3） |

**一条被自己推翻的旧结论**：更早那批数据里 `audio_pts_after_4s=0.086`，当时写成了
「音频时钟几乎没推进，可能没声」。真相是那批运行里播放器**被 `alive()` 判死提前退出**
（§5.2），音频会话刚起就被拆掉，采样自然只有 0.086s。`alive()` 修好后同一命令稳定给
4.13–4.15s——**先把「播放器到底活没活过 4 秒」验清楚，音频时钟的数字才有意义**。
「能不能听见」仍未验（需要 §S9 的两跳 RMS 口径，`docs/s9-packaging.md` §6.11）。

## 5. 真桌面暴露的三个缺陷（本轮定位并修复）

这三条在 Xvfb/CI 上**一条都照不出来**——没有 WM、没有装饰、没有 reparent 竞态。

### 5.1 `vo=gpu` 不认 `--wid`，画面进了 mpv 自己的窗口

`vo=gpu` 在宿主窗口上建 EGL surface，帧留在 GPU 后台缓冲；同时 mpv 会用 `--wid`
再建自己的顶层窗口。表现是「FluxHub 窗口黑着，旁边多一个 mpv 窗口在放」。
修法：wid 兜底路径把**任何带 gpu 的 vo 收敛成 `x11`**（`wid_embedded_vo`，纯函数 + 门禁
`wid_embedded_vo_never_keeps_gpu_output`）。产品主路径仍走 render API（`vo=libmpv` + FBO），
wid 只是无 GL 环境的兜底。

### 5.2 WM 一收进 frame，`alive()` 就判「窗口已关闭」→ 播放器 0.3s 自行退出

`alive()` 原来的判据是「还在 `parent`（root）的直接子窗口里」。有 WM 的桌面上窗口会被
reparent 进 frame，那一刻它就不再是 root 的直接子窗口——**窗口活得好好的，代码认为它没了**，
主循环退出 ⇒ mpv 被拆掉。修法：改判 `get_window_attributes(win).map_state != UNMAPPED`，
查询失败才退回旧的「直接子窗口」判据。

### 5.3 位置提示缺失 + 错位判据两个 bug，`misalignment_px` 报 818.35

| 现象 | 根因 | 修法 |
|---|---|---|
| 窗口被 WM 摆到别处，`misalignment_px=818.35` | 没写 `WM_NORMAL_HINTS`，ICCCM 下就是「没指定位置」，WM 随便摆 | map 之前写 `USPosition\|PPosition`（+ `WM_CLASS`、`_NET_WM_PID`） |
| 有了提示仍读成 (0,0) | `screen_geometry()` 在非 attached 时直接返回 `get_geometry` 的 x/y，那是**相对父窗口**的，reparent 后恒为 (0,0) | 一律用 `translate_coordinates` 换算绝对坐标 |
| 换算对了仍差 76px | 客户区被标题栏顶下去（`_NET_FRAME_EXTENTS = 0,0,76,0`），且解析时把 **left,right,top,bottom** 误当成 left,top | 期望值 = 请求位置 + extents 的 left/top；顺序改正 |
| 首帧瞬间偶发 `BadMatch`（连跑 3 次栽 1 次） | WM 的 reparent 中间态窗口短暂不可视图，`GetImage` 要求窗口必须 viewable | `capture()` 对 `BadMatch` 等回 viewable 再重试（上限 20 次 ≈1.1s），其它 X 错误立即失败 |
| 修完后仍偶发读到中间位置 | 首帧采样早于 WM 摆位完成 | `play()` 里先 `wait_settled(800ms)` 再取 pre-frame 快照 |

修完的真机实测（`xwininfo` 与 `REPORT` 对齐）：

```
REPORT window_requested=1600x900+640+510
REPORT window_absolute=1600x900+640+586      # 586 = 510 + 标题栏 76
REPORT misalignment_px=0.00                  # 修前 818.35
xwininfo: Absolute 640,586  1600x900  Map State: IsViewable
```

顺带新增两个验收字段：`REPORT window_id=0x…`（真机上按名字/pid 都搜不到窗口，
只能靠 XID 去 `xwininfo`）、`REPORT window_requested/absolute`（错位的分子分母）。

## 6. 多显示器

**硬件事实**：本机只有一块输出 `DP-1 2880x1920@59.96`（`xrandr --listmonitors` 只有 1 项），
真两物理屏没法验。用 RandR 1.5 的 `xrandr --setmonitor` 造两块虚拟屏（左右各 1440 宽），
Xinerama 头也变成 3 个——**摆放逻辑与坐标空间是真的分成两半了**，这条足以验「窗口落在哪块屏」。

| 场景 | 修前 | 修后 |
|---|---|---|
| 指针在右屏（2000,900） | 1600x900 @ (640,510) ← **正好劈在 x=1440 接缝上** | 1152x648 @ **(1584,636)**，整块落在右屏 |
| 指针在左屏（200,900） | 同上（不区分指针） | 1152x648 @ **(144,636)**，整块落在左屏 |
| 单屏（1000,600） | 1600x900 @ (640,510) | 1600x900 @ (640,510)（不变） |

三种场景 `misalignment_px=0.00`、`hwdec_current_after=vaapi-copy`、`dropped_frames=0`。

修法：新增 `shell/s2d/monitor.rs`——查 RandR 1.5 的 monitor 列表 + 指针位置，取
**包含指针且面积最小**的那块（`--setmonitor` 造的虚拟屏会和「整屏 monitor」重叠，
小的是更具体的那块），没有指针信息才退回 primary；再 `center_in()` 居中并夹到该屏内。
纯函数部分 6 条单测（`centers_inside_one_monitor`、`second_monitor_uses_its_own_origin`、
`oversized_window_is_clamped_to_the_monitor`、`picks_the_monitor_under_the_pointer`、
`overlapping_virtual_monitor_prefers_the_smallest`、`falls_back_to_primary_then_first_when_pointer_is_outside`）。

**没验的**：真两块物理屏、混合 DPI（一块 2x 一块 1x）、热插拔（拔线后窗口要不要跟着搬）。
本机只有一块 96dpi 物理屏，这三项只能标 UNSUPPORTED。

## 7. 休眠唤醒

先探能力（都失败了，如实记录）：

| 手段 | 结果 | 含义 |
|---|---|---|
| DPMS（`xset dpms force off`） | `Server does not have the DPMS Extension` | 显示器休眠这条路在本 X server 上不存在 |
| `xrandr --output DP-1 --off` | `BadMatch (RRSetScreenSize)` | 单输出虚拟屏不允许把唯一输出关掉 |
| `xrandr --fb 2560x1920` | `BadMatch` | framebuffer 也改不了，没法模拟 CRTC 重配 |
| `logind CanSuspend` | `s: "yes"`（9 个 inhibitor 全是 `delay` 模式） | 整机 S3 技术上可行 |

所以「显示器休眠唤醒」这一层在本机**验不了**（不是没做，是硬件/服务器不支持）。
「整机休眠唤醒」需要真挂起——那会掐断当前会话，不能由 agent 单方面触发，因此做成脚本：

```bash
bash < scripts/suspend-wake-check.sh            # 起播 10s 后真挂起，醒来继续验
bash < scripts/suspend-wake-check.sh --dry-run  # 只跑挂起前阶段（不挂起）
```

脚本判据（都要求「有证据」而不是「看起来没事」）：

1. **挂起真的发生过**：墙钟增量 － 单调钟增量 ≥ 3s（`CLOCK_MONOTONIC` 在挂起期间停走），
   否则记 SKIP（不把「没挂起」当通过）；
2. **进程存活**、**窗口存活**（按 `REPORT window_id` 的 XID 查，不靠窗口名/pid）；
3. **唤醒后仍在出画**：抓**窗口自身**像素（`import -window <wid>`）两次、间隔 2s，
   要求两帧都非黑 **且** 有像素差。只截 root 会量到桌面（实测播放器全黑时 root 亮度仍有 0.68），
   只看像素差会把「彩条 → 黑屏」判成「在动」，两个坑都踩过；
4. **唤醒后仍硬解**：读 `hwdec_current_after_<secs>`，值为字面量 `none` 时记 SKIP 而不是通过；
5. **唤醒后仍有声**：`audio-pts > 0`（`current-ao` 只证明会话建起来了，证明不了 PCM 被消费）；
6. **没有新增崩溃记录**：`~/.local/state/fluxhub/crash/history` 前后比较（多一条就是下次启动的黄条）。

脚本还会自己修掉两个会让判据失真的前提，并在输出里明写：

- **采样窗口必须落在播放期内**：仓库自带素材只有 6–10s，采样 60s 时唤醒后的采样点落在 EOF 之后，
  mpv 的 `current-ao` / `audio-pts` / `hwdec-current` 全读成空值，门禁会把「已经播完停了」判成「仍正常」。
  有 ffmpeg 时用 `-stream_loop` + `-c copy` 合成一段 `预热+采样+5s` 的等价素材（只复制码流，不改内容）；
  没有才退化成压缩窗口。注意 ffmpeg 必须带 `-nostdin`——本脚本常以 `bash < file` 从 stdin 读入，
  ffmpeg 默认也读 stdin，会把脚本剩余内容当按键吃掉。
- **无 `/dev/dri` 时**（aarch64 麒麟整机）：默认渲染路由拿不到首帧（卡在 `X11 snapshot`），
  脚本自动置 `FLUXHUB_ALLOW_SOFTWARE_GL=1` 走 llvmpipe，并在输出里声明
  「这是链路验收，不是 GPU 或硬解验收」。

### 7.1 本机实测（2026-12-10，aarch64 麒麟整机，真挂起）

用修好的门禁跑了三次（前两次暴露了判据缺陷，见上一节），最终一次 `run3.log`：

```
✓ 起播                 首帧 913ms wid=0x4000000
✓ 真挂起+唤醒        墙钟 89s / 单调 11s（差值 78s ⇒ 真挂起过）
✓ 进程存活            pid=23
✓ 窗口存活            IsViewable
✓ 唤醒后仍在出画      两帧亮度 0.50235/0.502081，2s 像素差 186899px
✓ 唤醒后仍硬解        hwdec-current=no
✓ 唤醒后仍有声        audio-pts=51.150s
✓ 无新增崩溃记录      history 0 → 0
verdict=PASS   PASS=8 FAIL=0 SKIP=0
```

口径限制（必须和结论一起读）：

- 本机**无 `/dev/dri`、无 `/dev/vcodec_vdec`**，全程 llvmpipe 软渲 + 软解，所以 `hwdec-current=no`
  是**正确值**，不是失败；「唤醒后仍硬解」这一格在本机只证明「属性读得到」，硬解能力本身无从验。
- 「仍有声」的判据是音频时钟在走（`audio-pts=51.150s`），**不是**「能听见」；后者仍需 S9 两跳 RMS 口径。

**新增发现（未修，登记在 backlog）**：唤醒后播放**不是无缝续播**。OSD 证据 —
挂起前 ~10.0s → 唤醒后 2s 时 **4.566s**（回跳约 5.5s）→ 再 2s 后 7.120s（2 秒推进 2.55 秒，在追赶），
期间 `dropped_frames=613`，60s 采样点音频时钟只有 51.150s（未挂起的对照是 60.218s）。
即：画面回跳 + 追赶 + 音频时钟落后，用户观感会是「跳回几秒」。

## 8. 未验 / 剩余风险

| 项 | 状态 | 说明 |
|---|---|---|
| 整机休眠唤醒（S3） | **已验（软渲口径）** | 真挂起 78s，唤醒后进程/窗口/出画/音频时钟/崩溃记录全绿（`docs/suspend-wake/run.log`）；但**不是无缝续播**：位置回跳 ~5.5s + 613 丢帧 + 音频落后 ~9s，见 §7.1 |
| 唤醒后 A/V 连续性（不跳回、不追赶） | **未修** | 需在播放器侧处理 ao 重开后的时钟重基；门禁暂不判此条，只记证据 |
| 显示器休眠（DPMS） | **不可验** | 本 X server 无 DPMS 扩展 |
| 真两块物理屏 / 混合 DPI / 热插拔 | **未验** | 本机只有一块 96dpi 屏；虚拟双屏只覆盖坐标与摆放，不覆盖 DPI 差异 |
| 出声（可听见） | **未验** | `audio_pts` 已与墙钟同步（4s ≈4.13s），只能断言「音频时钟在走」；要断言「能听见」需 S9 两跳 RMS 口径 |
| 4K / 多路并发 | 未验 | 软解余量已薄（HEVC 64% 预算），4K 需硬解且要单独压测 |
| 长时间稳定性（>1h） | 未验 | 本轮最长 10s 采样（另有一次公网 m3u8 8s，见 `docs/s9-packaging.md` §6.4） |
| 字幕/多音轨切换 | 未验 | 不在本轮范围 |

## 9. 证据文件

- `scripts/decode-chain.sh`（四层一条命令）、`scripts/suspend-wake-check.sh`（休眠唤醒）
- `src-tauri/src/shell/s2d/monitor.rs`（多屏摆放 + 6 条单测）
- `docs/decode-1080p-h264.png` / `docs/decode-1080p-hevc.png`（Xvfb 真窗口截图）
- `/tmp/fluxhub-decode/*.log`（四层日志）、`/tmp/fh-rep3/run*.log`（真机 5 连跑）、
  `/tmp/fh-mm2/{right,left,single}.txt`（虚拟双屏三场景）
- `docs/perf-baseline.md` §6.9（整机启动复验）、`docs/s9-packaging.md` §6.4 / §6.11 / §6.12
