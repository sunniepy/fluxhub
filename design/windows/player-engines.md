# FluxHub · Windows 播放引擎层（单引擎 mpv）

> 范围：`windows-shell/src/engine.rs`（命令归一化、后端契约、共享快照、mpv 路径探测）、
> `windows-shell/src/player.rs`（`MpvEngine` 后端 + 窗口/指针/全屏）。
> 窗口/DPI/打包见 [`README.md`](README.md)，视频区输入见 [`player-interaction.md`](player-interaction.md)。

## 1. 结论：取消 libVLC，收敛为单引擎 mpv

**2026-12-15 决定**：删除 libVLC 后端（`vlc.rs`）、壳侧双引擎选路和 `tools/vlc/`（约 138 MiB），
Windows 壳只保留随包的 mpv 作为唯一播放引擎。

理由：

- **能力重叠**：mpv 底层是 FFmpeg，`udp/rtp/rtsp/mms`、`avi/wmv/mpg/vob/rmvb/asf/3gp` 这类
  「长尾源」本来就能解复用/解码；libVLC 只在个别不规范流上表现不同，收益远小于代价；
- **代价高**：libVLC 便携版约 138 MiB（是整包 MSI 的 2.5 倍），随包会让安装包翻倍；不随包则
  大多数用户机器上没有，选路永远走回退分支，等于没有被真实验证的机会；
- **稳定性**：libVLC 通过 `LoadLibrary` 进宿主进程，崩溃会连带宿主；mpv 是独立子进程，隔离更好；
- **维护**：一套状态来源、一种首帧判定、一种轨道模型，不再为两个引擎的 `hwdec` / track id /
  seek 精度差异在 UI 与文档里分叉。

**保留适配层的形状**：`EngineCommand`（归一化命令）+ `EngineBackend`（后端契约）+
`Snapshot`（共享实况 + 10Hz 快照泵）仍在 `engine.rs`。以后若要接新引擎，实现
`EngineBackend`（3 个方法）并在 `player::play_open` 处加选路即可，页面契约不用动。

## 2. 引擎请求

请求来源：`play_open { engine }` > 环境变量 `FLUXHUB_ENGINE` > 默认 `auto`。

| 取值 | 结果 |
| --- | --- |
| 空串 / `auto` / `mpv` | 使用 mpv；事件与 `player_state` 里 `engine = "mpv"` |
| `vlc` / `libvlc` | **明确报错**：`不支持 vlc：已取消 libVLC 引擎，当前仅支持 mpv` |
| 其它值 | **明确报错**：`unknown player engine: …（当前仅支持 mpv）` |

mpv 路径探测（只查文件，不起进程）：`FLUXHUB_MPV` → `<exe dir>/mpv/mpv.exe`、
`<exe dir>/tools/mpv/mpv.exe` → 逐级向上 6 层 `tools/mpv/mpv.exe`（开发构建）。

## 3. 适配层契约（`engine.rs`）

```rust
enum EngineCommand {              // 页面 player_cmd 归一化后的指令
    TogglePause, Pause(bool),
    SeekAbs(i64), SeekRel(i64),
    Volume(i32), Mute(bool),
    Track { kind: TrackKind /* Audio | Sub */, id: i64 },   // id <= 0 = 关闭该轨
}

trait EngineBackend: Send {
    fn name(&self) -> &'static str;
    fn command(&self, cmd: &EngineCommand) -> Result<(), String>;
    fn close(&mut self);
}
```

- 全屏是窗口级动作（`WebviewWindow::set_fullscreen`），不属于引擎命令，留在 `player::command`；
- 后端启动返回 `(Box<dyn EngineBackend>, Arc<Mutex<Snapshot>>, Arc<AtomicBool>)`，
  快照泵 `spawn_snapshot_pump` 由 `player.rs` 统一启动（100ms 一次 `player:state`）；
- 一次性事件（`first_frame` / `eof` / `error` / `video`）由后端读线程自行 `emit`。

mpv 命令映射（JSON IPC）：

| `EngineCommand` | mpv |
| --- | --- |
| `TogglePause` | `["cycle","pause"]` |
| `Pause(on)` | `["set_property","pause",on]` |
| `SeekAbs(ms)` | `["seek", ms/1000, "absolute"]` |
| `SeekRel(ms)` | `["seek", ms/1000, "relative+exact"]`（`relative` 在暂停态会误判 EOF，已实测） |
| `Volume(v)` | `["set_property","volume",v]`（0–130） |
| `Mute(on)` | `["set_property","mute",on]` |
| `Track{audio,id}` | `["set_property","aid", id 或 "no"]` |
| `Track{sub,id}` | `["set_property","sid", id 或 "no"]` |

## 4. mpv 后端（`player.rs`）

- 子进程 `mpv.exe --wid=<STATIC 子窗口 HWND> --input-ipc-server=\\.\pipe\fluxhub-mpv-<pid>`，
  JSON IPC 读线程用 `PeekNamedPipe` 轮询（同步管道阻塞读会卡住写端，见 `windows-shell/README.md`）；
- 首帧 = `playback-restart` 事件；**不做像素回读**，`non_black_ratio` / `misalignment_px` 如实为 `null`；
- `hwdec` 取 `hwdec-current`，`vo` 取 `current-vo`，轨道取 `track-list`（含 video/audio/sub）；
- 外置播放（`embedded=false`）走独立 mpv 窗口，进程由壳托管，自然播完发 `player:closed { embedded:false, pid }`。

## 5. 历史记录：libVLC 接入与取消

libVLC 3.0.21 曾作为第二个引擎接入并真机验证（AUTOSEQ/AUTOPTR 均通过，首帧 326ms）。
当时踩到的 ABI 坑留作记录（3.0 头文件为准）：`libvlc_track_description_t` 是 `{ i_id, psz_name, p_next }`
（4.x 才反序）；`libvlc_audio_set_mute` 返回 `void`；无字幕时 `libvlc_video_set_spu(-1)` 返回 -1
（关闭操作应按幂等成功）。这些代码已随 `vlc.rs` 一并删除；内核 `engine_select.rs` 也同步取消
`LibVlc` 变体与 `long-tail-vlc` feature（长尾源统一走 mpv）。

## 6. 未接的引擎与后续取舍

- FFmpeg（`ffmpeg.exe` / `ffplay.exe`）：`ffplay` 不支持 HWND 嵌入，只能外置或自绘帧；内核里
  `Ffmpeg` 仍是「只声明不链接」；
- Windows Media Foundation（`IMFMediaEngine`）：系统内置，但 mkv/rmvb 等容器覆盖弱，收益低于 mpv；
- WebView2 `<video>`（HTML5）：与「原生子窗口压在 WebView2 之上」的架构互斥，且不支持 mkv/rtsp；
- GStreamer：安装基数与体积都不如 VLC（已取消）。
  若要接新引擎：实现 `EngineBackend` 并在 `play_open` 处加选路，其余链路（指针透传、
  `player_area`、事件契约）无需改动。
