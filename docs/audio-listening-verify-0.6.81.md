# FluxHub 0.6.81 听感修复复验（同套 WAV）

- 日期：2026-12-24 23:25–23:45
- 版本：0.6.81（重标增益后重建的安装态，Explorer 启动 PID 4316，诊断端口）
- 对照：`docs/audio-listening-verify-2026-12-24.md`（0.6.78 同套场景基线）
- 证据目录：`docs/ui-audit-0.6.41/verify-0.6.81/audio/`（WAV 可回放）
- 测前/测后环境：系统输出原状态 **50% + 静音**，测试时临时 30% 取消静音，测后已恢复；诊断环境变量 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` 已清除，FluxHub 正常重启（PID 42116，`setup ready`，9222 已关闭）；无 mpv/ffmpeg/临时文本残留。
- 采集链路与 0.6.78 相同：comtypes 直调 `IAudioClient`（WASAPI loopback，48 kHz / 32-bit float）录制送往默认扬声器的数字信号。无法替代人耳主观评价，以下为实际输出信号量测。

## 1. 复标 mpv 音量曲线（决定 duck 档位）

方法：连续回环采集（全程不间断读取，样本锚定），每档稳定 0.7 s 后取 1.5 s RMS；440 Hz 测试视频（`duck-test-81.mp4`，音频 `volume=0.3`）两轮（`calib-b.wav` / `calib-c.wav`）。0.6.78 旧标的的问题：采集只覆盖测量段、跳过了 settle 段，音频时间轴相对墙钟漂移，低档位被估浅。

| mpv volume | calib-b RMS | calib-c RMS | 相对 80 档（均值） | 0.6.78 旧表（相对 100） |
| --- | --- | --- | --- | --- |
| 100 | −16.86 dBFS | −15.96 dBFS | +8.11 dB | 0.00 |
| 90 | −21.67 | −21.72 | +2.83 | — |
| 80 | −24.57 | −24.47 | 0.00 | −8.45 |
| 70 | −28.96 | −27.79 | −3.86 | — |
| 60 | −34.89 | −34.15 | −10.00 | — |
| 50 | −40.18 | −41.63 | −16.39 | −19.60 |
| 45 | −46.90 | −46.56 | −22.21 | — |
| 40 | −52.96 | −51.88 | −27.90 | — |
| 30 | −67.65 | −67.21 | −42.91 | — |
| 25 | −74.88 | −73.41 | −49.63 | −41.46 |

- 复测单点噪声约 ±1 dB（57/58 档各一次受过渡段影响偏浅，未纳入锚点）。
- 结论：**80→50 实测约 −16.4 dB（旧表 −11.15 dB），80→25 约 −49.6 dB（旧表 −33.0 dB）**。按新表反算 25% 目标 −12.04 dB：`duck_target(80,25) = 56`（增益差 12.42 dB）；旧表落点 48 实测会到 −17.8 dB。
- 新 `MPV_GAIN_TABLE` 锚点（dB 相对 100）：(25,−57.74) (30,−51.02) (40,−36.01) (50,−24.50) (60,−18.11) (70,−11.97) (80,−8.11) (90,−5.28) (100,0)。

## 2. 播放中播报：duck / 淡出淡入 / 恢复

`lb-D-duck.wav`（18.5 s；播报 43 字；播放器音量 80；播报前 `volume_status` 为 `current=80, ducks=1, restores=1`）：

日志顺序（boot.log，PID 4316）：

```
[announce] Enqueue requestId=ann-…-2 source=settings priority=P0 scene=test outcome=accepted reason=idle
[volume] acquire owner=settings version=4 saved=80 target=56 pct=25 outcome=held
[announce] action=Duck … outcome=acquired reason=held
[tts] speak chars=43 rate=1.00 sapiRate=0 volume=80 runId=4 voice=default
[volume] duck owner=settings version=4 from=80 to=56 attenDb=12.42 fadeMs=120 outcome=applied
[announce] action=Duck … outcome=applied reason=applied
[announce] action=Speak … outcome=started reason=ok
[tts] outcome=completed exitCode=0 runId=4 failures=0
[volume] release owner=settings version=4 from=56 to=80 attenDb=-12.42 fadeMs=120 outcome=restored
[announce] action=Restore … outcome=restored reason=restored
```

音频实测（440 Hz 幅度用 Hann 窗 DFT 跟踪，避开语音干扰用 1 s 相干窗 + 437–443 Hz 峰值）：

| 阶段 | 440 Hz 幅度 | 相对基线 |
| --- | --- | --- |
| 播放稳定后基线（2.0–3.2 s） | −22.0 dBFS（RMS −25.0） | 0.00 dB |
| 淡出起点 | 3.24 s 开始下降，3.30 s 已落至 −50.4 dBFS 附近（过渡 ≈100–120 ms，无削波尖峰，全段 peak −17.01 dBFS / 削波 0） | — |
| duck 稳态（6–14 s，语音叠加期间窄带峰值） | −36.5 dBFS | **−14.4 dB**（标称 −12.42 dB，差约 2 dB） |
| 语音收尾（约 14.55 s） | 恢复立即开始（release 紧随 `[tts] outcome=completed`） | — |
| 恢复后尾部（17.4–18.4 s） | −22.3 dBFS | +0.3 dB（与基线差 ≤0.4 dB，无漂移） |

- 空窗对比：0.6.78 duck 起始→语音起音 **0.67 s** → 0.6.81 **0.41 s**（淡出 3.24 s 起，3.65 s 语音可闻）；语音结束→恢复起始 **0.86 s** → **≈0 s**。
- `volume_status` 收尾：`current=80, ducks=1, restores=1, guarded=0, failures=0, conflicts=0, lastReason=restored, fadeMs=120`。
- 说明（系统/引擎特性，非本实现引入）：播报启动/结束瞬间的过渡不是阶跃到位，而是「先略深/略浅、再约 2–3 s 回落到稳态」。单独直接写 mpv volume（不经 FluxHub 淡变）复核：单次 80→56 在 +0.15 s 约 −41 dBFS、约 2 s 回到稳态；4 步 ×33 ms 与 8 步 ×15 ms 淡变轨迹几乎一致（约 −49～−50 dBFS 瞬态后回落，稳态 −36.9 dBFS）。Realtek/Windows 端点处理与 mpv 重采样使电平变化存在建立过程，故淡变时长以写入侧（120 ms）+ 起落完成点计，稳态衰减以 6 s 以后为准。

## 3. 默认试听与连播（同套场景重录）

`lb-t2-trial-repeat.wav`（文本「语音播报测试」，`announcement_test{force:true}` 直调）：

| 指标 | 0.6.78 | 0.6.81 |
| --- | --- | --- |
| 有效语音 | 1.27 s | 1.27 s（2.08–3.35 s） |
| 峰值 / 削波 | −10.66 dBFS / 0（当时系统 30% 下） | −18.48 dBFS / 0 |
| 触发→起音 | 按钮 0.94–0.95 s，CDP 约 0.74 s | 0.88 s（press 时间戳 +1.203 s → 2.08 s） |

`lb-E-queue2.wav`（两条 P1，7 字 ×2，间隔 0.45 s 入队）：

| 指标 | 0.6.78 | 0.6.81 |
| --- | --- | --- |
| 第一条 | 2.01–3.58 s（1.57 s） | 1.99–3.56 s（1.57 s） |
| 第二条 | 5.15–6.73 s（1.58 s） | 5.29–6.85 s（1.56 s） |
| 两条间隔 | 1.57 s | **1.73 s**（未改善） |
| 叠音/削波 | 无 / 0 | 无 / 0 |

> 第二条间隔未缩短：每条播报仍冷启一次 PowerShell + SAPI（握手只把「duck 时机」延后到 SAPI 就绪之后，减少静音空窗，不减少冷启总时长）。「常驻/预热 SAPI 进程」属后续优化项，本轮未做。

## 4. 对照总表

| 验收项 | 0.6.78 | 0.6.81 | 判定 |
| --- | --- | --- | --- |
| duck 深度（基 80，25%） | 目标 20，实测 −52.9 dB（近似静音） | 目标 56（标称 −12.42 dB），实测稳态 −14.4 dB | 通过 |
| 淡出/淡入 | 约 40 ms 硬切 | 120 ms 分 8 档 dB 渐变（`fadeMs=120`），端点精确、单调 | 通过 |
| duck 切入→起音空窗 | 0.67 s | 0.41 s | 改善（剩余为 SAPI 起音固有） |
| 语音结束→恢复空窗 | 0.86 s | ≈0 s | 通过 |
| 恢复偏差 | +0.45 dB | +0.3 dB | 通过 |
| 连续播报音量漂移 | 未涉及 | 修复（`effective_volume`）；收尾 current=80 | 通过 |
| 连播间隔 | 1.57 s | 1.73 s | 未改善（后续：常驻 SAPI） |
| 默认试听 | 1.27 s / 0 削波 | 1.27 s / 0 削波 | 通过 |

## 5. 保留素材

`docs/ui-audit-0.6.41/verify-0.6.81/audio/`：

- `lb-t2-trial-repeat.wav`：默认试听（6 字）
- `lb-E-queue2.wav`：两条 P1 连发
- `lb-D-baseline.wav`：440 Hz 播放基线（音量 80）
- `lb-D-duck.wav`：播放中 43 字播报（duck/淡出/恢复实录）
- `calib-b.wav`、`calib-c.wav`：mpv 0–100 档连续扫描原始录音（曲线复标依据）

> 注：`verify-0.6.78/audio/` 的 `lb-t2-trial-repeat.wav`、`lb-E-queue2.wav` 曾被 0.6.81 中间构建录音覆盖（23:18），该目录其余 12 个文件未受影响；0.6.78 数值以 `docs/audio-listening-verify-2026-12-24.md` 为准。
