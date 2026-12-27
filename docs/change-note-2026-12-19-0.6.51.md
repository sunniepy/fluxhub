# FluxHub 0.6.51 变更说明：G23 Pro 接入（媒体/语音键/飞鼠）+ FunASR 语音键听写

日期：2026-12-19 ｜ 版本：0.6.51（相对 0.6.50 升 patch）

## 背景

G23 Pro 全键位校准闭环（`docs/g23pro-calibration.md`，r1–r11 抓包）后，按既定方案落地：

- **完整方案**：键盘钩子统一拦媒体/音量/浏览器键 + Win+H 语音键；Raw Input 只认 G23 飞鼠；
- **C′ 语音键**：FluxHub 前台时拦 Win+H → OSD → FunASR 听写（SenseVoice Small 主引擎，Fun-ASR-Nano 托底），
  FluxHub 不在前台时 Win+H 仍归 Windows 自带语音输入。

## 改动

### 1. 壳键盘钩子 `remote_keys.rs`（WH_KEYBOARD_LL）

- 媒体/音量/浏览器键：`0xAF/0xAE/0xAD` → 音量±/静音、`0xB3/0xB0/0xB1` → 播放暂停/下一曲/上一曲
  （r11 复核：上一曲=`0xB1`、播放/暂停=`0xB3`、下一曲=`0xB0`，已更正校准表旧记录）、
  `0xA6/0xAC` → BrowserBack/BrowserHome；前台吞掉并按 `remote:key` 发前端（不再弹系统音量浮层）。
- 语音键 Win+H：抓包显示 G23 发「LWin 点按 + 孤立 H」，且 H 的 down 会被 Windows Win+H 热键吃掉
  （Raw Input 只见 H up），因此改为在钩子里接管：
  - 前台时物理 LWin 按下先吞掉；140ms 内等来 H → 整组吞掉发 `Voice down`，H 抬起发 `Voice up`；
  - 没有 H 跟进（普通 Win 点按 / Win+Tab/D/E/X）→ `SendInput` 补发 Win 按下/点按；组合键的伴随键
    整组吞掉后与 Win 一起按顺序注入，避免乱序导致组合失效；Win 长按 500ms 无伴随键直接补发；
  - 本进程注入的事件按 `LLKHF_INJECTED` + `dwExtraInfo` 标记过滤，不二次拦截。
- 非前台一律放行，外部软件 Win+H / 媒体键行为不变。

### 2. G23 飞鼠 Raw Input `raw_mouse.rs`

- 注册只收鼠标 usage（0x01/0x02）的隐藏窗口（`RIDEV_INPUTSINK`），`WM_INPUT` 按设备路径过滤：
  `VID_4842`（2.4G 接收器）或 `VID&011D…C081`（BLE）才处理，罗技等物理鼠标直接忽略；
- 前台时：滚轮 ±120 → `AudioVolumeUp/Down`，右键按下/抬起 → `ContextMenu down/up`；中键设备级不转发；
  光标位移仍由系统处理，不重复注入。

### 3. 遥控翻译层 `shell/remote.rs`

- 新增 `Key::Voice`（profile `voice` + `hold` 手势 → `voice_trigger`；无 profile 时走核心键表兜底）、
  `Key::Back`（BrowserBack → `back_key` → `back`）；`BrowserHome` 已映射 `home_key` → `home`。
- `g23pro` 清单（内核 + 插件 json 同步，版本 0.6.0 → 0.7.0）：补全实测 VK 备注（媒体/音量/返回/主页/语音），
  connection 改为 `BLE+2.4G+红外学习`；47 键覆盖率/裁定/校准 2 项门禁不变。

### 4. 本地 ASR `asr.rs`：FunASR 引擎 + 语音键录音

- 引擎优先级：**FunASR SenseVoice**（`llama-funasr-sensevoice.exe -m sensevoice-small-q8.gguf --vad fsmn-vad.gguf -a wav`，
  文本走 stdout UTF-8，清洗 `<|...|>` 标签）→ **Fun-ASR-Nano 托底**（`llama-funasr-cli.exe --enc funasr-encoder-f16.gguf
  -m qwen3-0.6b-q8_0.gguf --vad ... -a wav`；SenseVoice 运行失败时同一次请求内自动接棒）→ whisper-cli → SAPI。
- 路径自动探测：插件配置 `funasr_bin/funasr_model/funasr_vad/nano_bin/nano_enc/nano_llm` 留空时按
  `PATH → %FUNDASR_HOME% → D:\FunASR → C:\FunASR → %LOCALAPPDATA%\FunASR → exe 同级 tools\funasr`
  找可执行文件，再在同级 `models/` 找 `sensevoice-small-q8.gguf` / `funasr-encoder-f16.gguf` / `qwen3-0.6b-q8_0.gguf` / `fsmn-vad.gguf`。
- 新命令 `asr_voice_start` / `asr_voice_stop`（按住说话）：start 起 FFmpeg dshow 录 16k 单声道裸 PCM（dshow 首块
  音频设备=「麦克风 (USBAudio2.0)」即接收器麦克风），stop 杀进程→补 44 字节 WAV 头→识别→返回文本/口令归一化结果；
  <0.15s 直接回「说话时间太短」；退出时 `shutdown` 收尾在录会话。
- `asr_probe` 增报 `funasrVad / fallback / voiceHold`，`binary/model/version/reason` 反映真实引擎。
- 插件清单 `plugins/acme.asr/flux.plugin.json`（0.7.0 → 0.8.0）新增 6 个 FunASR 配置字段。

### 5. 前端 `stores/remote.ts`

- `remote:key` 支持 `state: down|up`：`Voice` 按下 → OSD「正在聆听…（松开结束）」+ `asr_voice_start`；
  抬起 → 等 start 完成 → `asr_voice_stop` → OSD 显示识别文本（带口令 id 时落到已有动作，如「音量 50」）；
  失败/空结果如实提示；`ContextMenu` 抬起照旧走 `input_key up` 结算短按/长按。

### 6. 运行时与模型（本机 `D:\FunASR\`，不进仓库）

- `bin/`：FunASR llamacpp v1.4.29 Windows x64 AVX2 预编译（6 个 exe）；
- `models/`：`sensevoice-small-q8.gguf`(254 MB) + `fsmn-vad.gguf` + 托底 `funasr-encoder-f16.gguf`(469 MB) + `qwen3-0.6b-q8_0.gguf`(805 MB)；
- 实测 `sample-zh.wav`：SenseVoice 0.30s 出文本；Fun-ASR-Nano 2.58s 输出「欢迎大家来体验达摩院推出的语音识别模型。」

## 验证

- 前端 `npm run check` 通过；`probe:win` 102 passed / 0 failed；`probe:playlist`、`probe:sync` ALL PASS。
- `windows-shell` GNU 工具链 `cargo test --offline`：**69 passed / 0 failed / 2 ignored**（0.6.50 为 65）：
  新增 FunASR 文本清洗、16k WAV 头、键盘钩子 VK 映射、Raw Input 设备名过滤单测。
- 内核 `--no-default-features`：`g23pro_gate` 9、`market_gate` 23、`s3_remote_gate` 14、`host_contract_gate` 3、
  `s1_core_gate` 23、`s7_gate` 15、`s8_gate` 12、`theme_gate` 12 全过；`--lib shell::remote` 9 passed（含 Voice/Back 新用例）。
- 发布：`release.ps1 -Bump patch -SkipInstall` 产出 `FluxHub_0.6.51_x64_en-US.msi`（94.73 MiB），
  `user-install.ps1` 用户级覆盖 0.6.50 → 0.6.51 全项 PASS。
- 启动：Explorer 启动 PID 42288，`boot.log` 出现
  `[remote-keys] 键盘钩子已安装（仅前台生效：媒体/音量/浏览器键 + Win+H 语音）`、
  `[raw-mouse] G23 飞鼠 Raw Input 已安装`，并记录到物理罗技鼠标 `g23=false` 被正确忽略。
- 真实麦克风采集：FFmpeg dshow 从「麦克风 (USBAudio2.0)」持续写出 PCM 正常（手动实测后进程已清理）。

## 待真机按键复核（安装 0.6.51 后由用户操作遥控器）

- 语音键：按住说话 → OSD 聆听/识别 → 文本（`boot.log` `[asr] voice_start/voice_stop`）；
- 媒体三键、音量±/静音、返回/主页、飞鼠滚轮/右键（仅 2.4G 有返回/主页/音量±/静音；BLE 缺这 5 键）；
- Win 点按 / Win+Tab/D/E/X 在 FluxHub 前台不被吞掉。

---

## 7. 补丁 · 语音朗读（com.acme.tts）音色列表与朗读文本（同版本 0.6.51 重建）

真机验证 `com.acme.tts` 现有链路时发现两处断点（配置/启用正常，`tts_speak` 能出声）：

1. **音色下拉为空（`windows-shell/src/tts.rs`）**：`tts_voices` 原脚本用 `Write-Output` 指望 stdout 回传，
   但 PowerShell `-EncodedCommand` 下脚本虽正常执行、stdout 恒为空（实测：写临时文件可成功读回），
   导致 `parse_voices("")` 永远空列表。改为脚本 `Set-Content` 写临时文件、Rust 读回（剥 UTF-8 BOM）后解析。
   asr.rs 的 SAPI 结果原本就走临时文件回传，本次两者一致。
   顺带把 `sapi_renders_wave_smoke` 烟测改为检查 wav 文件本身（不再看 stdout），并新增
   `voices_lists_installed_sapi_voices` 真机自检（本机列出 Microsoft Huihui/Zira/David Desktop 三项）。
2. **「朗读本章」只念章节标题（`src/lib/components/ReaderDemo.svelte`）**：朗读文本原按
   `blocks.filter(kind === 'paragraph')` 拼接，而文库默认 `epub-rich` 渲染器把纯文本行输出为 `rich` 块，
   过滤结果为空 → 回退到 `chapterTitle`（8 字）。改为按 `blockText()` 汇总全部有文字的块（跳过图片块与
   与标题重复的 heading），实测 `[tts] speak chars=82`。

验证：`windows-shell` 单测 **70 passed / 0 failed / 2 ignored**（新增 voices 自检；烟测真渲染出 RIFF WAV）。
同版本重建 MSI（94.73 MiB）→ `user-install.ps1` 覆盖安装 PASS → Explorer 启动 PID 53164：
音色下拉列出 4 项（系统默认 + Huihui/Zira/David）、「朗读本章」→「正在朗读 · 系统语音 SAPI · 82 字 · 语速 1×」、
朗读结束自动回「朗读结束」且子进程与临时文件清空、「停止朗读」→ `[tts] stop`、选 Huihui →
`[tts] speak chars=82 ... voice=Microsoft Huihui Desktop`。证据：`docs/ui-audit-0.6.41/verify-0.6.51/tts-*.png`。
