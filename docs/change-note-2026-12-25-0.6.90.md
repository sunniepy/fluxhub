# 0.6.90 变更说明（2026-12-25）桌宠语音 + 造型重设计

## 一、需求

- 「桌宠的暂停项也一起修了.让桌宠也说话」→ 选择「桌宠 TTS 发声（推荐）」：桌宠收到播报/提示时用自己的进程把文案念出来（系统语音），解除设计稿「未点击不发声」的静默约束；口型/气泡保留。
- 随后追加：「重新设计桌宠，立体点，可爱点，表情丰富点，声音声情并茂，有感情」。

## 二、桌宠语音（`src/pet/PetApp.svelte` + `pet-shell/`）

- **引擎**：桌宠页内 WebView2 `window.speechSynthesis`（本机系统音色、离线、不经网络、不依赖主壳 `com.acme.tts` / SAPI 进程）。主壳 SAPI 已朗读的 `announce.speak.start` 桌宠**不重复念**（只做口型/气泡，并先 `cancel()` 自己正在念的短句让位），避免双声；此前完全无声的 `intent.due` / `task.done` / `playback.failed` / `live.error` 由桌宠念出。
- **声情并茂**：`VOICE_STYLES` 按事件给语速/音高/音量 + 一句短尾，正文与短尾分两句排队（短尾略慢、音高略高，像换了口气）：
  - `intent.due`：1.05 / 1.30，「到时间啦，快去看看吧～」
  - `task.done`：1.12 / 1.38，「真棒呀～」
  - `playback.failed`：0.94 / 0.86 / 0.95，「呜…别着急，再试一次吧。」
  - `live.error`：0.94 / 0.86 / 0.95，「唔…线路好像有点不稳，稍后再试试吧。」
- **健壮性**：`speakSeq` 令牌丢弃旧句回调；说话中先 `cancel()` 再隔 50 ms `speak()`（规避 Chromium cancel 后同步 speak 丢句）；`pickVoice` 按是否含 CJK 选 zh-CN/en-US、优先本地音色（Huihui/Xiaoxiao/Yaoyao/Kangkang…），`getVoices()` 首次为空靠 `voiceschanged` 预热；引擎不可用静默降级（表情/气泡照旧）；`talking` 驱动嘴边三圈声波；`prefers-reduced-motion` 关闭动画。
- **静音**：右键菜单新增「关闭语音提示 / 开启语音提示」，写 `pet.json` 的 `voice`（默认 `true`），立即 `cancel()`。
- **日志桥**：新增 `pet_log` 命令把前端语音开始/结尾/失败写入 `pet.log`：`page voice start|tail|end|error tag=… chars=… rate=… pitch=…`，可真机核对实际语气参数。
- **`pet-shell/src/main.rs`**：`default_config()` 增 `voice: true`（单测 `default_config_enables_pet_voice`，GNU `cargo test --offline` 2 passed）；新增 `pet_set_voice` / `pet_log` 命令并注册。
- **权限清单**：`pet-shell/permissions/pet.toml` 的 `pet-commands` 补 `pet_set_voice`、`pet_log`。首版 MSI（11:32）真机发现语音本身有声但 `page voice` 日志与开关不落盘——原因是 Tauri 2 ACL 未授权这两个命令、invoke 被拒后被 `catch` 吞掉；同版本重建（11:38）修复。
- **`windows-shell/release.ps1`**：`[1c/5]` 增 `npm run build:pet` 子步骤与 `pet-frontend` 门禁（此前只编 pet-shell 的 Rust，不重建桌宠页，前端改动不会进 exe）。

## 三、造型重设计

- `viewBox 0 0 160 176`，分层体积渲染：身体径向渐变（`#b6fff6 → #5fe0d2 → #2aa9a3 → #0f5f73`）+ 深青描边 + 左上高光弧 + 右下暖色反光弧 + 肚皮柔光 + 双颊渐隐腮红 + 渐变眼球双高光 + 小圆手/小脚渐变 + 软影渐隐 + 天线暖黄发光球（光晕 + 两侧 4 道信号弧）。
- 表情更丰富：
  - `idle` 亮面大眼 + 微笑 + 眨眼；`listening` 更大星点高光眼 + 期待笑；`thinking` 上视小圆眼 + 小圆嘴 + 天线旋转；
  - `speaking` 眯眼弯弯 + 开合口型带小舌头；`happy` `^ ^` 笑眼 + 张嘴吐舌 + 两侧闪星；`error` `> <` + 波浪委屈嘴 + 右额汗滴 + 天线耷拉；`sleeping` 闭眼弧 + 小圆嘴 + 三个上飘 `z`；
  - 任意状态下念提示时嘴边出现三圈白色声波（`talking`）。
- 气泡改 14 px 圆角并加小尾巴指向桌宠；右键菜单 5 项（含语音开关）。
- 设计预览（headless Edge CDP 渲染 15 张：8 态 + 明暗主题 + 菜单）：`docs/ui-audit-0.6.41/verify-0.6.90/design/`（`idle/idle-dark/listening/thinking/speaking/speaking-dark/happy/due/due-dark/error/error-dark/visual/sleeping/sleeping-dark/menu.png`）。

## 四、验证

- 门禁：`probe:win` **191/0**（+4：语音朗读与让位、`VOICE_STYLES` 声情并茂 + talking 声波、造型重设计分层与 8 态、静音开关 + `pet.json` + 权限清单 + release `build:pet`）、`probe:playlist` ALL PASS、`npm run check`、pet-shell `cargo test --offline` 2/2。
- 预览 harness 行为断言 **9/9**（`E:\AI\.workbuddy\tmp\pet-preview\pet_assert.py`，假 speechSynthesis + 桩 `__TAURI_INTERNALS__`）：语气参数与短尾、talking 声波出现/收起、`announce.speak.start` 不新增语音且立刻收声、`speak.end` 回 idle、静音写 `pet_set_voice:false` 后仅表情/气泡、再开启恢复并发声更低语气。
- **真机验收 7/7**（已安装 0.6.90，Explorer 启动；事件经 `\\.\pipe\fluxhub-pet-<suffix>` 注入，与主程序 `pet_ipc::notify` 同一通道；真实 `fluxhub-pet.exe` 的 WebView2 发声）：
  - `intent.due`：`voice start tag=intent.due chars=15 rate=1.05 pitch=1.30` → `voice tail … chars=11 rate=1.01 pitch=1.37` → `voice end`；
  - 系统回路（WASAPI loopback）基线 **−180.0 dBFS → 语音 −32.0 dBFS，峰值 0.259**（真实可闻；录音 `verify-0.6.90/pet-voice-intent-due-loopback.wav`）；
  - `task.done`：1.12/1.38 + 短尾 1.08/1.45；`playback.failed`：0.94/0.86 + 短尾 0.90/0.90；
  - `announce.speak.start`：`page voice` 行数 0（只口型/气泡，不重复）；
  - 全程无 `page voice error`。
  - 真机截图：`verify-0.6.90/pet-real-idle.png`、`pet-real-intent-due.png`（到期笑眼 + 闪星 + 声波 + 气泡）、`pet-real-task-done.png`、`pet-real-error.png`（委屈 + 汗滴）、`pet-real-speaking.png`（播报口型带舌）。
- 产物：同版本重建 2 次（11:32 首建、11:38 补权限后终版）。MSI `FluxHub_0.6.90_x64_en-US.msi` 101.73 MiB SHA-256 `23A53FA34A7CC615DB14715352372F23DFFD272F380D618EC4E7A8D136721FFC`；安装 `fluxhub.exe` `7E5BBA7583A60BE37B1598CB7A6A159546643F3F8F4CA25811C83FAEB3388031`；`fluxhub-pet.exe` `C0277D11F1F9E83B147CB98F61D0791B81C13AC299913C55E5002424A260A967`；`user-install.ps1` 全部 PASS、HKCU 卸载项 0.6.90。
- 收尾：清除 User 环境变量 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`、重启 Explorer 后经 Explorer 正常启动（`fluxhub` PID 22996 / `fluxhub-pet` PID 25532），`setup ready`、`[pet] spawned`、9222 已关闭、启动段 ERROR/panic 0。
- 环境备注：本轮 `~/.cargo/registry` 缓存为空导致离线构建解析失败，已 `cargo fetch` 补回；`release.ps1` 在 PowerShell 工具里需 `powershell.exe -ExecutionPolicy Bypass -File` 启动。

## 五、未做 / 说明

- `announce.speak.start` 仍由主壳 SAPI 负责（带 ducking 的整链）；桌宠不重读。若以后想让桌宠接管主壳播报（主壳静音），需改调度器的音量租约与结束确认，列为待定。
- 桌宠自身的显隐（托盘/设置页开关）、全屏避让、`probe:pet` 仍属 P2；当前隐藏只能「退出桌宠」（右键/托盘），重开主程序会重新拉起。
- `docs/ui-audit-0.6.41/verify-0.6.90/design/` 为预览 harness 渲染图（非安装版窗口）；安装版真机证据为 `pet-real-*.png` 与 `pet.log` 行。
