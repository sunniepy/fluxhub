# FluxHub · R5 语音检索「事件注入」真机验证报告

> 日期：2026-12-25 11:52–11:56　｜　对象：已安装 **0.6.90**（用户级，`%LOCALAPPDATA%\Programs\FluxHub\fluxhub.exe`）
> 目标：补上 `docs/p3-verify-2026-12-25.md` §4-3 的欠账 —— R5（P3c / D11 语音直接检索时间轴）全链端到端，且不用手按遥控器 / 不对麦克风说话。
> 结论：**20 / 20 断言 PASS**（R0 基线、R1 hold 正向、R2 hold 零命中、R3 tap+VAD 正向、R4 取消、R5 取消后重试/重复检索、R6 语义兜底事件注入空关键词防御、R7 收尾恢复）。
> 脚本：`E:\AI\.workbuddy\tmp\voice-inject\r5_voice_inject_verify.py`；代理：`ffwrap.rs` / `ffwrap.exe`（测试用，不进产品）；夹具：`*.pcm`（16k mono s16le，TTS 合成）
> 证据：`docs/ui-audit-0.6.41/verify-0.6.90/`（`r5-hold-doc-hit.png`、`r5-news-zero.png`、`r5-tap-audio-hit.png`、`r5-repeat-doc-hit.png`、`r6-empty-keyword.png`、`r5-voice-inject-result.json`）

---

## 1. 方法：事件注入 + 虚拟麦克风（除「拾音」外全是真实链路）

**① 按键 / 事件注入（走真实 Tauri 事件通道）**
CDP `Runtime.evaluate` → `window.__TAURI_INTERNALS__.invoke('plugin:event|emit', {event:'fluxhub://native-event', payload})`：

| 注入事件 | 载荷 | 进入的真实路径 |
| --- | --- | --- |
| `remote:key`（按住说话） | `{key:'Voice', state:'down'/'up', mode:'hold'}` | `TauriBridge.onNativeEvent` → `remote.ts installRemote` → `handleVoice` |
| `remote:key`（短按 + 壳侧 VAD） | `{key:'Voice', state:'down'/'up', mode:'tap'}` | `handleVoice` → `handleVoiceTapUp` → 壳 `voice_auto_end` → `voice.ended` → `onVoiceEnded` → `asr_voice_stop` 取结果 |
| `remote:key`（聆听中取消） | `{key:'Escape', state:'down'/'up'}` | `cancelVoice` → `finalizeVoice('cancel')` → `asr_voice_cancel` |
| `voice.intent`（语义兜底回包） | `{actionId:'x.fluxhub.chrono.search', text:'搜索', confidence:0.9, voiceId, voiceEpoch}` | `consumeVoiceIntent`（仅 `awaiting-intent` 且令牌相符才采纳） |

**② 语音输入：测试用「虚拟麦克风」代理（只替换拾音，不替换识别）**
- `FLUXHUB_FFMPEG`（产品既有覆盖位）指向 `ffwrap.exe`；壳 `asr_voice_start` 照常 `ffmpeg -f dshow -i audio=<dev>` 起录、`asr_voice_stop` 照常 kill 子进程并识别。
- 代理仅在 `-f dshow`（非 `-list_devices`）时工作：把 `fixture.txt` 指向的裸 PCM 以 20 ms/640 字节实时写入输出文件（前导 160 ms 静音 + 句 + 无限尾静音直到被宿主 kill）；`-list_devices` 等其它调用原样转发真实 FFmpeg（`D:\Program Files\ffmpeg\bin\ffmpeg.exe`）。
- 夹具来源：页面 `speechSynthesis`（Microsoft Huihui，zh-CN，离线）念出目标句 → WASAPI loopback 抓数字音频 → 去静音/归一化 → FFmpeg 转 16k mono s16le。夹具先用 `asr_recognize_file` 校验过识别文本（`搜索纪录片。`、`搜索新闻。`、`查找有声书。`、`纪录片。`）。
- 为什么不用声学回放（页面朗读 → 扬声器 → USB 麦）：本机 `麦克风 (USBAudio2.0)` 对扬声器拾音仅 −45 dBFS RMS（同条件 Realtek 麦阵 −25.6 dBFS），真实录到的句子被 SenseVoice 误识为「丽水的。」「그.」等，不可复现；代理喂的是同一段 TTS 音频的裸 PCM，壳侧录音/能量 VAD/识别/规则完全按生产路径执行。

**③ 真实经过的生产环节**
前端 `remote.ts`（OSD/状态机/token） → 壳 `asr.rs`（`voice_start/stop/cancel`、`voice_autoend_armed`、TapVad `voice_auto_end reason=vad`、`voice.ended`） → FFmpeg 采集（代理喂 PCM） → `recognize_arbitrated`（FunASR SenseVoice，`D:\FunASR`，`engine=funasr-sensevoice`） → `normalize_voice`（命中 `x.fluxhub.chrono.search`） → 前端 `apply` → `chronoSearchKeyword` → `requestChronoSearch` → `ChronoRail`（写 query、`cardList` 过滤、命中 OSD/notice、不抢 DOM 焦点） → `produceAnnouncement('voice_result')`。

## 2. 断言与实测读数（20/20）

| 编号 | 断言 | 实测（日志/OSD/DOM） | 结果 |
| --- | --- | --- | --- |
| R0 | 基线：query 空、`显示 426 / 426`、焦点 BODY、播放器未开 | `q=''`、`显示 426 / 426`、`active=BODY`、`player_state {open:false}` | PASS |
| R1-1 | 注入 `Voice down(hold)` → 聆听 OSD + 壳侧起录 | OSD `正在聆听… / 松开结束`（sticky）；`[asr] voice_start id=15 epoch=4` | PASS |
| R1-2 | 聆听 → 识别 → 指令回显 OSD | OSD 序列：`正在聆听…` → `正在识别…` → `搜索纪录片。/ 指令：x.fluxhub.chrono.search` | PASS |
| R1-3 | 命中 OSD + 截图 | `时间轴命中 6 条：纪录片 / 语音检索`；`r5-hold-doc-hit.png`（query=`纪录片`、页头 `显示 6 / 426 张`、卡片「纪录片·地球」、notice 同步） | PASS |
| R1-4 | 主页 query / 过滤 / notice | `q='纪录片'`、`显示 6 / 426`、notice `时间轴命中 6 条：纪录片` | PASS |
| R1-5 | 不改 DOM 焦点 | `active=BODY` | PASS |
| R1-6 | 真实 ASR 文本 + 结果播报 + 无起播 | `[asr] voice_stop id=15 engine=funasr-sensevoice … durationMs=1393 recognized=true text=搜索纪录片。`；`action=Produce kind=voice_result source=voice … chars=5`；无 `[player] 起播`/`sessionSwitch`，`player_state open=false` | PASS |
| R2-1 | 零命中句：识别 → 指令 OSD | OSD `正在聆听…` → `正在识别…` → `搜索新闻。/ 指令：x.fluxhub.chrono.search` | PASS |
| R2-2 | 零命中 OSD / query / 过滤 / notice | OSD `没有匹配 / 新闻`；`q='新闻'`、`显示 0 / 426`、notice `没有匹配：新闻`；截图 `r5-news-zero.png` | PASS |
| R2-3 | 真实 ASR + 已播结果播报 + 无起播 | `text=搜索新闻。`（durationMs=1410）；`Produce kind=voice_result`；`open=false` | PASS |
| R3-1 | tap 短按 → 壳侧自动收尾态 | 注入 down/up(mode=tap) → OSD `正在聆听… / 说完自动结束`（sticky） | PASS |
| R3-2 | 自动收尾后回取结果全链 | OSD：`正在聆听…(松开)` → `正在聆听…(说完自动结束)` → `正在识别…` → `查找有声书，。/ 指令：x.fluxhub.chrono.search` | PASS |
| R3-3 | 命中 OSD / query / 过滤 / 焦点 | `时间轴命中 6 条：有声书 / 语音检索`；`q='有声书'`、`显示 6 / 426`、`active=BODY`；截图 `r5-tap-audio-hit.png` | PASS |
| R3-4 | 壳侧 VAD 收尾日志 + 真实 ASR | `[asr] voice_autoend_armed id=17 epoch=4 maxMs=10000`、`[asr] voice_auto_end id=17 epoch=4 reason=vad durMs=2044`、`voice_stop id=17 … text=查找有声书，。` | PASS |
| R4-1 | 聆听中按 Escape（注入）→ 取消、query 不变、无检索 OSD | OSD `正在聆听…` → `已取消`；`q` 与 `显示` 前后一致（`有声书`、`显示 6 / 426`）；无 `时间轴命中/没有匹配/指令` OSD | PASS |
| R4-2 | 壳侧 `voice_cancel` 留痕、无 `voice_stop` | `[asr] voice_cancel id=18 epoch=5 durMs=2 ended=none`；本段无 `voice_stop` | PASS |
| R5-1 | 取消后状态机恢复 + 同关键词再次落地 | 再注入 hold 说话 → `时间轴命中 6 条：纪录片 / 语音检索`（新 seq）、`q='纪录片'`、`显示 6 / 426`、`active=BODY`；截图 `r5-repeat-doc-hit.png` | PASS |
| R5-2 | 第二轮真实 ASR 再次命中 | `[asr] voice_stop id=19 … text=搜索纪录片。` | PASS |
| R6-1 | 语义兜底事件注入（空关键词防御分支） | 夹具「纪录片」→ ASR `纪录片。`（规则不命中 → `语义解析中…`，语义兜底 WinHTTP 12029 降级、停在 `awaiting-intent`）；注入 `voice.intent{actionId:x.fluxhub.chrono.search,text:'搜索',voiceId:20,voiceEpoch:5}` → `consumeVoiceIntent` 采纳 → `apply` 抽词为空 → OSD `时间轴检索 / 没有可用的检索关键词`；`q='纪录片'`、`显示 6 / 426` 不变，无命中/无匹配 OSD；截图 `r6-empty-keyword.png` | PASS |
| R7 | 收尾恢复 | 清空 query → `q=''`、`显示 426 / 426`、`active=BODY`、`player_state open=false` | PASS |

## 3. 说明与边界

1. **R6 属语义兜底分支（非规则命中）**：`normalize_voice` 规则对「搜索时间轴」这类无关键词会落到 `voice_trigger`，前端空关键词分支正常不可由规则到达；R6 用注入 `voice.intent`（带真实会话令牌）验证的是 `consumeVoiceIntent → apply → chronoSearchKeyword` 的防御：空关键词只出 OSD、不写 query、不播「已执行」。`show(text,'语义指令：…')` 与随后的 `show('时间轴检索',…)` 同 tick 连发，OSD 观察器只看到后者（前者未上屏，属正常覆盖）。
2. **ASR 标点差异**：`查找有声书` 经语音链路识别为 `查找有声书，。`（文件路径为 `查找有声书。`），前端 `chronoSearchKeyword` 把标点替换为空格后仍抽到 `有声书`，不影响命中；`搜索纪录片。` 末字未丢依赖「完整句 + 尾静音」（注入 up 需等壳侧 `voice_start` 落地后再留 ≥1.1 s，与真人持键说话节奏一致）。
3. **只替换了拾音**：`FluxHub` 主程序、安装版前端 bundle、壳 ASR/规则、SenseVoice 引擎均为 0.6.90 安装产物；`FLUXHUB_FFMPEG` 代理仅测试期间设置。未新增/修改产品代码与版本号。
4. **测试后环境已清理**：清除 User 级 `FLUXHUB_FFMPEG` 与 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`，`ffwrap.exe` 无残留，Explorer 重启后正常启动 `fluxhub.exe`（PID 29160）与 `fluxhub-pet.exe`（PID 6848），9222 关闭，启动段 ERROR/panic 0；query 已恢复为空（`显示 426 / 426`），未写数据库。
5. **仍未覆盖**：真实遥控器原始输入（语音键硬件手势）与嘈杂环境下 ASR 准确率——前者是既有的语音键暂停项，后者是识别引擎声学问题，均不在 R5（检索链路）范围内。
