# HLS 音频采集源接入 asr_stream — 详细设计

日期：2026-12-20 ｜ 对应版本：0.6.61（基线）｜ 性质：**详细设计稿，未改源码、未构建、未发版**

## 0. 结论与范围

把 `asr_stream` 的直播采集源从"FFmpeg dshow 麦克风/系统声"扩展到"FFmpeg 直拉 HLS URL"，补上第 7 节 ASR 链路的最后一块拼图——无字幕直播源出 ASR 字幕。

**不改**：`WindowSource` trait、`run_stream` 编排、批窗口/mask-k/LSA-2/段事件协议、`LIVE_GEN` 单主、前端契约。
**只加**：一个 `HlsWindowSource` 实现 + `start` 一个 `url` 分支 + 时间轴锚点校准 + 换台生命周期钩子。

四项核心设计：① `HlsWindowSource` 接口（§2）；② 时间轴对齐（§3，硬骨头）；③ 换台生命周期（§4）；④ 验收口径（§5）。

## 1. 现状核实（逐行对代码）

| 接缝 | 真实实现 | 设计含义 |
|---|---|---|
| `WindowSource` trait | `asr_stream.rs:396` `fn next_window(&mut self) -> Result<WindowPoll, String>`；`WindowPoll{Window(PathBuf),Pending,Eof}`（390） | 新增实现只需填这个 trait，零改编排 |
| `PcmTailSource` | `asr_stream.rs:472-529`：`ffmpeg -f dshow -i audio=DEV -ar 16000 -ac 1 -f s16le` 追加裸 PCM，200ms 轮询 `next_window`，累计满窗切 WAV，子进程 `try_wait` 判 Eof，`Drop` kill+删文件 | `HlsWindowSource` 可**整体复用**尾部轮询/切窗/Drop 语义，只换 FFmpeg 输入参数 |
| `start` 源选择 | `asr_stream.rs:695-701`：`path` 空→`PcmTailSource`，非空→`FileWindowSource`；`status.source` 回 `"file"/"dshow"`（737） | 加 `url` 参数后三路分支；`status.source` 增 `"hls"` |
| 段事件时间轴 | `asr_stream.rs:567` `window_offset_ms` 从 0 起、每窗 `+= window_frames*1000/SAMPLE_RATE`；`ingest_srt(..., window_offset_ms)`（599）把段时间平移；单测 `a[0].start_ms=800 / b[0].start_ms=30800` 锁定"相对采集起点"（938-939） | 段时间是**相对采集起点**，非绝对播放位置——这是对齐要解决的根问题 |
| mpv `time-pos` | `player.rs:657` 已 `observe_property id=1 "time-pos"`；`1005-1009` 写入 `snapshot.position_ms`；`player::info()` 回包含 `position_ms`（`main.rs:326` 消费） | **无需新增 IPC 连接**，直接读 `player::info()["position_ms"]` 拿播放位置 |
| 换台/代次 | `live_bilingual.rs:503/561` `bump_live_gen()`；`asr_stream::start` 只读当前 gen（684）不自行 bump；`stop()` 只置 stop 标志（742） | 换台由 `play_open`/`live_bilingual` 统一 bump，HLS 源须遵循同一 gen 生命周期 |
| 起播代次 | `player.rs:445` 进程级 `PLAY_GEN` 每次 `play_open`/`play_cancel` 递增；`UnderrunEdge`（802-819）在 `file-loaded`/重连时 reset | 可作为 HLS 源重启的触发信号；underrun 上升沿可观测弱网 |

**决定性事实**：mpv IPC 只观察元数据属性、不吐 PCM。因此"从 mpv 取音频"不成立；可行路径只有 FFmpeg **独立直拉 HLS URL**（与 mpv 并行解码同一流），时间轴靠 `player::info().position_ms` 校准起点。

## 2. HlsWindowSource 接口设计

### 2.1 结构

```rust
/// 直播 HLS：FFmpeg 直拉 HLS URL → 16k 单声道 s16le 裸 PCM 追加文件，
/// 复用 PcmTailSource 的尾部轮询/切窗语义；不依赖 mpv 音频管道。
pub struct HlsWindowSource {
    pcm: PathBuf,
    child: Option<std::process::Child>,
    offset: u64,              // 字节
    frames_per_window: u64,   // 帧
    url: String,
    gen: u64,                 // 启动时代次，换台校验用
    anchor: Option<TimeAnchor>, // §3 时间轴锚点
}
```

### 2.2 构造（FFmpeg 命令行）

```rust
impl HlsWindowSource {
    pub fn start(window_ms: u64, url: &str, gen: u64) -> Result<Self, String> {
        let ff = asr::ffmpeg_path()?;
        let pcm = std::env::temp_dir().join(format!("fluxhub-asr-hls-{gen}.pcm"));
        let _ = std::fs::remove_file(&pcm);
        let mut cmd = Command::new(&ff);
        cmd.args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(["-reconnect", "1", "-reconnect_streamed", "1",
                  "-reconnect_delay_max", "5"])   // 弱网重连
            .arg("-i").arg(url)
            .args(["-map", "0:a:0"])               // 多音轨源取第一条
            .args(["-vn", "-ar", &SAMPLE_RATE.to_string(), "-ac", "1", "-f", "s16le"])
            .arg(&pcm)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)] cmd.creation_flags(CREATE_NO_WINDOW);
        let child = cmd.spawn().map_err(|e| format!("asr_stream: 启动 HLS 采集失败：{e}"))?;
        Ok(Self { pcm, child: Some(child), offset: 0,
                  frames_per_window: asr::ms_to_frames(window_ms.max(1000)),
                  url: url.to_string(), gen, anchor: None })
    }
}
```

### 2.3 `WindowSource` 实现

`next_window` 与 `PcmTailSource` 逐字同构（读 PCM 文件长度 → 满窗切 WAV → 子进程 `try_wait` 判 Eof → 否则 Pending），仅增加两处：

1. **首窗前建锚点**：第一次返回 `Window` 前调 `self.anchor.get_or_insert_with(|| TimeAnchor::capture(...))`（§3）。
2. **换台失效检查**：每次 `next_window` 开头比较 `live_state::current_gen() != self.gen` → 返回 `Err("stale")`（或新 `WindowPoll::Stale` 变体，见 §4 取舍）。

`Drop` 与 `PcmTailSource` 同：kill 子进程 + `wait` + 删 PCM 文件。

### 2.4 start 分支

`asr_stream::start` 的 `args` 增 `url`（字符串，校验 `starts_with("http")`，拒绝非 HLS/私网按 `download` 现有 allowPrivate 规则），三路：

| 参数 | 源 | status.source |
|---|---|---|
| 无 `path` 无 `url` | `PcmTailSource`（dshow，现状） | `"dshow"` |
| `path` 非空 | `FileWindowSource`（现状） | `"file"` |
| `url` 非空（`path` 空） | `HlsWindowSource`（新增） | `"hls"` |

`path` 与 `url` 同时给 → 拒错误（避免歧义）。

## 3. 时间轴对齐方案（核心）

### 3.1 问题

段事件时间是 `window_offset_ms + SRT 内时间`（相对**采集起点**），而 mpv 画面在 `time-pos`（绝对播放位置）。FFmpeg 独立拉流与 mpv 播放起点不同步，若不校准，字幕会比画面偏几秒。

### 3.2 锚点校准（启动时一次）

```rust
struct TimeAnchor {
    capture_start_ms: u64,  // 采集起点：第 0 帧对应的 mpv 播放位置
    wall_t0: Instant,        // 采集起点墙钟
}
```

构造时机：`HlsWindowSource` 首窗返回前，读 `player::info()["position_ms"]`（mpv 当前播放位置），作为 `capture_start_ms`。此后段事件的**绝对播放位置** =

```
abs_ms = capture_start_ms + (window_offset_ms + seg.start_ms)
```

（现有 `saturating_add(offset_ms)` 链路输出的是相对采集起点，HLS 源额外叠加 `capture_start_ms` 再 emit。）

### 3.3 漂移重校准（周期）

FFmpeg 与 mpv 独立解码会累积漂移（缓冲、重连、丢帧）。设计**每 N 窗**（默认 N=10，约 20–60s）重校一次：

- 读 `player::info().position_ms`（`P_mpv`）；
- 由采集帧数推算的当前播放位置 `P_cap = capture_start_ms + (总采集帧数 * 1000 / SAMPLE_RATE)`；
- 偏差 `drift = P_mpv - P_cap`，超过阈值（默认 ±250ms）则平移 `capture_start_ms += drift`，并对"已 emit 但未定稿"的草稿段做时间平移（final 段不改，避免回退）；
- 偏差持续扩大（连续 3 次 > 1s）→ emit `live.error code=E_HLS_DRIFT` 提示可能流不同步。

### 3.4 为什么不用 mpv 的 `time-pos` 做逐帧校准

`player::info()` 是快照轮询（snapshot pump），不是逐帧事件，精度约 100ms；逐帧校准需要新增 IPC 订阅并引入读线程阻塞风险（`player.rs:867` 明确读线程不做阻塞读）。启动锚点 + 周期重校在"直播听个大概"场景足够，且零改 player 读线程。

### 3.5 精确对齐的边界

若要逐帧精确（如硬字幕替换），需在采集侧用 mpv `time-pos` 事件做样本级时间戳——**本设计不做**，属后续增强。当前方案目标：稳态偏差 ≤ 250ms、不会随时间单调发散。

## 4. 换台生命周期

### 4.1 触发链

换台由 `play_open`（`player.rs:1263`，含 `PLAY_GEN` 递增 + `loadfile`）与 `live_bilingual`（`bump_live_gen`）统一驱动。`asr_stream` 只读 gen、不 bump（684）。HLS 源遵循同一 gen：

1. **启动**：`start` 记 `gen = live_state::current_gen()`，`HlsWindowSource` 持有该 gen。
2. **换台检测**：`next_window` 每次比较 `current_gen() != self.gen` → 立即返回失效（不切窗、不 emit 段）。
3. **清理**：`run_stream` 收到失效 → 线程退出 → `Drop` kill FFmpeg 子进程 + 删临时 PCM。
4. **重启**：前端/编排者在换台后重新调 `asr_stream_start`（带新 URL），`start` 取新 gen 建新 `HlsWindowSource`。旧 job 的 `JOB` 锁已被 `run_stream` 退出清理（719），不阻塞新启动。

### 4.2 子进程生命周期风险

- **FFmpeg 重连**：`-reconnect 1` 会保持子进程存活（不断流），此时 `try_wait` 不返回，符合预期。
- **HLS 真断流**：FFmpeg 在 `reconnect_delay_max=5` 后退出 → `try_wait` 返回 → `next_window` 返回 `Eof` → `run_stream` 正常收尾并 emit `asr.state stopped`。前端可据 `player` 的 underrun 上升沿决定是否重拉。
- **换台时旧流仍在途**：gen 校验在 `next_window` 入口，最迟一个窗口（2–4s）内丢弃；已 emit 的旧 gen 段由前端 `live_state` 的非递减丢弃机制过滤（`D2 SegmentBus`）。

### 4.3 与 dshow 源的差异

dshow 源启动不依赖 URL、无重连语义；HLS 源的 gen 失效检查是新增的（dshow 源靠 `stop()` 标志）。设计上把 gen 校验放在 `HlsWindowSource` 内部而非 `run_stream`，避免影响现有 dshow/file 路径。

## 5. 验收口径（可机检）

| 编号 | 场景 | 判据 | 方法 |
|---|---|---|---|
| H1 | 接口契约 | `HlsWindowSource` 实现 `WindowSource`，`next_window` 三态（Window/Pending/Eof）与 `PcmTailSource` 同构 | 单测：Fake FFmpeg 写 PCM → 断言满窗切 WAV、不足 Pending、子进程退出 Eof |
| H2 | FFmpeg 命令 | 命令行含 `-reconnect 1` / `-map 0:a:0` / `-ar 16000 -ac 1 -f s16le`；URL 非法（非 http）被拒 | 单测断言 argv；`start` 传 `ftp://` 返回 Err |
| H3 | 源选择 | `url` 空/非空、`path` 同时给时的三路分支与 `status.source` 正确 | 单测：`start` 各参数组合，断言 `source` 字段 |
| H4 | 时间锚点 | 首窗前读 `player::info().position_ms` 作为 `capture_start_ms`；段事件绝对位置 = 锚点 + 相对偏移 | 单测：mock `player::info()` 返回 30000ms，断言 emit 段起点 ≥ 30000 |
| H5 | 漂移重校 | 偏差 > 250ms 触发 `capture_start_ms` 平移；连续 3 次 > 1s emit `E_HLS_DRIFT` | 单测：注入偏差序列断言平移与错误码 |
| H6 | 换台失效 | `current_gen()` 变化后 `next_window` 返回失效、不 emit 段、子进程被 kill | 单测：bump gen 后断言无新段、子进程退出 |
| H7 | 真机 HLS 闭环（ignored） | 本地 `http.server` 提供 HLS 播放列表 + 已知语音切片，mpv 播放，ASR 出字幕且时间轴与画面偏差 ≤ 250ms（稳态） | 真机 ignored 用例；需构造测试 HLS 源 |
| H8 | 无回归 | 现有 `asr_stream` 单测（dshow/file 路径）全绿、`probe:win` 102/0、`npm run check` 0 错 | 全量验证 |

## 6. 风险与缓解

| 风险 | 缓解 |
|---|---|
| 时间轴对齐（最关键）：独立拉流起点与 mpv 不同步 | 启动锚点 + 周期重校（§3）；精确对齐列为后续增强 |
| 双份解码：mpv 在播、FFmpeg 再拉，弱网 HLS 加剧 underrun | 复用 `demuxer-cache-state.underrun` 上升沿观测；H1–H8 含弱网场景；必要时提示用户降级 |
| 换台/停播：mpv `loadfile` 时 FFmpeg 必须重启，否则采旧频道 | gen 校验 + Drop kill（§4）；最迟一窗丢弃 |
| 重连与音轨：HLS 断流、多音轨源 | `-reconnect` 参数族 + `-map 0:a:0`；真断流退出走 Eof 正常收尾 |
| 私网/鉴权 URL：HLS 源常带 token 或私网地址 | 复用 `download` 的 allowPrivate 规则；URL 只从宿主命令传入，不落日志 |

## 7. 改动量估计

| 文件 | 改动 | 量级 |
|---|---|---|
| `windows-shell/src/asr_stream.rs` | 新增 `HlsWindowSource` + `TimeAnchor` + `start` 的 url 分支 + status 字段 | ~150–200 行 |
| `windows-shell/src/main.rs` | `asr_stream_start` 参数透传 url（若命令层未自动透传 Value） | ~5 行 |
| 单测 | H1–H6 约 8–10 个常规用例 + H7 真机 ignored 1 个 | ~120 行 |
| 前端 | 无改动（宿主命令 `Value` 透传，设置页可后续加 URL 输入框） | 0 |

## 8. 未做 / 边界

- 逐帧精确对齐（需 mpv `time-pos` 事件级校准，改 player 读线程）——本设计只做启动锚点 + 周期重校。
- 多音轨跟随 mpv 当前 `aid`（当前固定 `0:a:0`）。
- HLS 源鉴权/私网策略的完整实现（复用 download 现有规则，不新做）。
- 电影/文件场景的 HLS 录制（属电影场景，仍暂缓）。
- 本轮只出设计稿，未改源码、未构建、未发版。
