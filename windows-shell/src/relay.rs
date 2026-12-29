//! FFmpeg 本地中继：把「源端 PTS 跳变 / TS 损坏 / 切片节奏不稳」的直播源
//! 先用 ffmpeg 重封装（`+genpts` + stream copy，不重编码）成固定切片的本地 HLS，
//! 再交给 mpv 播放。mpv 的 HLS demuxer 会周期性 reload 本地滚动列表，
//! 因此**不需要本地 HTTP server**——整条链路只有一个 ffmpeg 子进程 + 一个临时目录。
//!
//! 为什么可行（2026-12-19 PoC）：
//! - 坏分片 `broken.ts` 原 start_time=591.4、有 PTS 跳变；`-fflags +genpts -c copy
//!   -avoid_negative_ts make_zero` 重封装后 start_time=1.4、468 个包全保留、0 跳变。
//! - ffmpeg 拉真实 CCTV-6 源 → 本地固定切片（10/10/10s）无错误；
//!   mpv 播该中继流 30 秒：0 缓冲 / 0 欠载 / 0 PTS 错误（对照直连源 47 秒 6 次缓冲）。
//!
//! Windows 滚动窗口修正（2026-12-19 · 0.6.47，真实公网源重放发现）：
//! - mpv 打开本地播放列表后持有句柄（CRT `_wopen`，不带 `FILE_SHARE_DELETE`），
//!   ffmpeg HLS muxer 的 `live.m3u8.tmp -> live.m3u8` 原子改名在 Windows 上会一直失败
//!   （muxer 不检查改名返回值，`-loglevel error` 下无任何日志），`live.m3u8` 冻在首窗口；
//!   首窗口播完后 mpv 没有新分片可拉而停住，页头看门狗判「直播画面长时间无进度」，
//!   于是每 ~15 秒重连/换线一次。30 秒的 PoC 正好没越过首窗口，所以此前没暴露。
//! - 处置：ffmpeg 只写没人打开的 `src.m3u8`（`src.m3u8.tmp -> src.m3u8` 改名畅通），
//!   本模块的中继线程把内容**原地覆写**进 mpv 读的 `live.m3u8`（打开写 + seek 0 + write +
//!   按需 set_len，不经改名，mpv 持有的读句柄不阻挡）。mpv 每次 reload 都能读到新序号与
//!   新分片，滚动窗口得以持续。
//!
//! 边界（不伪造）：
//! - 只对 http(s) 直播源生效；本地文件/点播不中继。
//! - ffmpeg 找不到 / 中继起不来 / 首片超时 → 明确回退原 URL，不破坏本来就正常的源。
//! - 以 `timeout` 回退的源进 120s 同源冷却（0.6.48）：恢复看门狗每轮重发 `load` 时不再
//!   重付 12 秒首片等待；用户显式重新起播（`play_open`）会清空冷却，行为与手动重试一致。
//! - 中继进程随播放会话存活，停止 / 切台 / 退出应用时收掉并清理临时目录。

use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::util::now_ms;

/// 中继会话：一个 ffmpeg 子进程 + 它的输出目录 + 交给 mpv 的播放列表路径。
struct RelaySession {
    child: Child,
    out_dir: PathBuf,
    playlist: PathBuf,
    source: String,
    /// R3：起这次中继时透传的请求头（同 source 但请求头不同也不能复用旧会话）。
    headers: Vec<(String, String)>,
    pid: u32,
    /// 播放列表同步线程的停止信号与句柄（drop_session 先停线程再删目录，否则 Windows 删不掉）。
    stop_pub: Arc<AtomicBool>,
    publisher: Option<JoinHandle<()>>,
}

/// 进程级单例。同一时刻只有一个播放会话，中继也只有一个。
static RELAY: Mutex<Option<RelaySession>> = Mutex::new(None);
static SEQ: AtomicU64 = AtomicU64::new(0);

/// 最近一次中继失败：给 `relay_status.last_error*` 与 `player:opened/track.relay_error` 用。
/// 进程级单例，只代表当前/最近一次播放会话的中继尝试；成功起中继、stop 或未请求中继时清空。
#[derive(Clone)]
struct RelayFailure {
    kind: &'static str,
    message: String,
    source: String,
    at_ms: u64,
}
static LAST_FAILURE: Mutex<Option<RelayFailure>> = Mutex::new(None);

/// 同源中继冷却（2026-12-19 · 0.6.48）：刚以 `timeout` 失败的源在 TTL 内不再重起中继。
///
/// 为什么需要：直播断流恢复看门狗每 ~10 秒重发一次 `load`，若慢源/不回源地址每轮都先
/// 起一次中继并白等 12 秒首片超时，恢复提示（「正在重连 (n/3)」）与回退直连都会被拖慢。
/// 同一次恢复轮里这个源已经证明「12 秒内产不出首片」，短期内重试结果不会不同。
/// 只记 `timeout`（真的等了 12 秒的那类失败）；`no_ffmpeg` / `spawn_failed` 等是瞬时环境
/// 问题，立即重试没有额外等待成本。用户手动重新起播（`play_open`）会清空冷却，保证
/// 「我再点一次」的行为不变。
const COOLDOWN_TTL_MS: u64 = 120_000;
/// 冷却表上限：进程内同一时刻只播一个源，只保留最近若干条防泄漏。
const COOLDOWN_MAX: usize = 16;

#[derive(Clone)]
struct RelayCooldown {
    source: String,
    kind: &'static str,
    message: String,
    until_ms: u64,
}

static COOLDOWNS: Mutex<Vec<RelayCooldown>> = Mutex::new(Vec::new());

fn record_failure(kind: &'static str, message: impl Into<String>, source: &str) {
    if let Ok(mut g) = LAST_FAILURE.lock() {
        *g = Some(RelayFailure {
            kind,
            message: message.into(),
            source: source.to_string(),
            at_ms: now_ms(),
        });
    }
}

fn clear_failure() {
    if let Ok(mut g) = LAST_FAILURE.lock() {
        *g = None;
    }
}

/// 查冷却：顺带清掉已过期的条目；命中返回当初的失败类别与原文。
fn cooldown_lookup(source: &str, now: u64) -> Option<(&'static str, String)> {
    let mut g = COOLDOWNS.lock().ok()?;
    g.retain(|c| c.until_ms > now);
    g.iter()
        .find(|c| c.source == source)
        .map(|c| (c.kind, c.message.clone()))
}

/// 记冷却：同源覆盖旧条目，按到期时间清理后限量。
fn cooldown_record(source: &str, kind: &'static str, message: &str, now: u64) {
    if let Ok(mut g) = COOLDOWNS.lock() {
        g.retain(|c| c.until_ms > now && c.source != source);
        if g.len() >= COOLDOWN_MAX {
            g.remove(0);
        }
        g.push(RelayCooldown {
            source: source.to_string(),
            kind,
            message: message.to_string(),
            until_ms: now + COOLDOWN_TTL_MS,
        });
    }
}

fn cooldown_forget(source: &str) {
    if let Ok(mut g) = COOLDOWNS.lock() {
        g.retain(|c| c.source != source);
    }
}

/// 清空全部冷却（用户显式重新起播时调用，让「再点一次」仍然重试中继）。
pub fn clear_cooldowns() {
    if let Ok(mut g) = COOLDOWNS.lock() {
        g.clear();
    }
}

/// 最近一次中继失败类别（`no_ffmpeg` / `dir_failed` / `spawn_failed` / `timeout`）。
/// 事件只需要稳定类别（界面文案由前端映射）；完整描述在 `relay_status.last_error`。
pub fn last_error_kind() -> Option<&'static str> {
    LAST_FAILURE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|f| f.kind))
}

fn failure_fields(last: Option<&RelayFailure>) -> Value {
    match last {
        Some(f) => json!({
            "last_error": f.message,
            "last_error_kind": f.kind,
            "last_source": f.source,
            "last_at": f.at_ms,
        }),
        None => json!({
            "last_error": Value::Null,
            "last_error_kind": Value::Null,
            "last_source": Value::Null,
            "last_at": Value::Null,
        }),
    }
}

/// `start` 的失败：带稳定类别，供回传原因；消息只进日志与 `relay_status.last_error`。
struct RelayErr {
    kind: &'static str,
    message: String,
}

impl std::fmt::Display for RelayErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

fn relay_err(kind: &'static str, message: impl Into<String>) -> RelayErr {
    RelayErr {
        kind,
        message: message.into(),
    }
}

/// 首片等待上限：源可能要几秒才返回第一个分片。超过就判中继失败、回退原 URL。
const READY_TIMEOUT: Duration = Duration::from_secs(12);
/// 等待轮询间隔。
const READY_POLL: Duration = Duration::from_millis(150);

/// ffmpeg 查找顺序：
/// 1. 环境变量 `FLUXHUB_FFMPEG`（用户显式指定，必须是文件）；
/// 2. 系统 PATH（优先，用户选的分发策略：本机多已装 ffmpeg）；
/// 3. 打包/开发布局 `tools/ffmpeg/ffmpeg.exe`（兜底）。
pub fn find_ffmpeg() -> Option<PathBuf> {
    if let Ok(raw) = std::env::var("FLUXHUB_FFMPEG") {
        let p = PathBuf::from(&raw);
        if p.is_file() {
            return Some(p);
        }
        fluxhub::elog!("[relay] FLUXHUB_FFMPEG={raw} 不存在，继续查找");
    }
    // 系统 PATH：用 `where.exe` 解析真实路径（Windows 下 which/Command::new 的语义差异
    // 用 where 统一；取第一行）。语音每次起录都会走到这里：不隐藏控制台会闪黑框。
    let mut where_cmd = Command::new("where.exe");
    where_cmd.arg("ffmpeg");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        where_cmd.creation_flags(crate::util::CREATE_NO_WINDOW);
    }
    if let Ok(out) = where_cmd.output() {
        if out.status.success() {
            if let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next() {
                let p = PathBuf::from(line.trim());
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    // 打包布局：从 exe 目录逐级向上找 tools/ffmpeg/ffmpeg.exe。
    let exe = std::env::current_exe().ok()?;
    let mut dir = exe.parent()?.to_path_buf();
    for _ in 0..6 {
        let cand = dir.join("tools").join("ffmpeg").join("ffmpeg.exe");
        if cand.is_file() {
            return Some(cand);
        }
        if !dir.pop() {
            break;
        }
    }
    None
}

/// 组装 ffmpeg 中继命令行（纯函数，可离线单测）。
///
/// 参数解读：
/// - `-fflags +genpts`：为缺失/损坏时间戳重新生成 PTS（修复 `Invalid audio PTS`）；
/// - `-c copy` + `-avoid_negative_ts make_zero`：stream copy 不重编码（画质无损、
///   CPU 极低），把时间戳归一到 0；
/// - `-f hls -hls_time 4 -hls_list_size 6 -hls_flags delete_segments`：固定切片、
///   滚动窗口、自动删旧片，避免源端 EXTINF 1.5~9s 忽长忽短导致的跳段。
#[cfg(test)]
pub fn relay_ffmpeg_args(source: &str, playlist: &Path, seg_pattern: &Path) -> Vec<String> {
    relay_ffmpeg_args_with_headers(source, playlist, seg_pattern, &[])
}

/// R3：请求头 → ffmpeg 输入参数（放在 `-i` 之前）：
/// - `User-Agent` 走 `-user_agent <v>` 覆盖 ffmpeg 默认 UA（塞进 `-headers` 会与默认 UA 重复）；
/// - 其余合并成单个 `-headers`（`K: V\r\n…`，按 ffmpeg 要求以 CRLF 分隔并以 CRLF 结尾）；
/// - 空列表返回空 Vec（不加任何参数，行为与改造前一致）。
pub fn relay_header_args(headers: &[(String, String)]) -> Vec<String> {
    if headers.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("user-agent") {
            out.push("-user_agent".into());
            out.push(v.clone());
        } else {
            lines.push(format!("{k}: {v}"));
        }
    }
    if !lines.is_empty() {
        out.push("-headers".into());
        out.push(format!("{}\r\n", lines.join("\r\n")));
    }
    out
}

/// 同 [`relay_ffmpeg_args`]，并在 `-i` 之前插入 R3 的请求头参数（由调用方保证已校验，不含 CR/LF/逗号/NUL）。
pub fn relay_ffmpeg_args_with_headers(
    source: &str,
    playlist: &Path,
    seg_pattern: &Path,
    headers: &[(String, String)],
) -> Vec<String> {
    let pl = playlist.to_string_lossy().to_string();
    let seg = seg_pattern.to_string_lossy().to_string();
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
        "-fflags".into(),
        "+genpts".into(),
    ];
    args.extend(relay_header_args(headers));
    args.extend([
        "-i".into(),
        source.to_string(),
        "-c".into(),
        "copy".into(),
        "-avoid_negative_ts".into(),
        "make_zero".into(),
        "-f".into(),
        "hls".into(),
        "-hls_time".into(),
        "4".into(),
        "-hls_list_size".into(),
        "6".into(),
        "-hls_flags".into(),
        "delete_segments".into(),
        "-hls_segment_filename".into(),
        seg,
        pl,
        "-y".into(),
    ]);
    args
}

/// 是否应该对该地址启用中继：只处理 http(s) 直播源。
pub fn should_relay(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// 播放列表同步线程轮询 ffmpeg 产物 `src.m3u8` 的间隔（新分片约每 4 秒落地一次，200ms 足够跟手）。
const PUBLISH_POLL: Duration = Duration::from_millis(200);

/// 原地覆写播放列表：先 seek 0 覆盖、再按新长度截尾，**不经过临时文件改名**。
/// 不能先 truncate 再写：mpv 的重载可能恰好落在截断与写入之间读到空文件而解析失败。
/// 内容长度在本中继里基本不变（固定 6 片、同宽文件名），覆盖写 + 必要时 set_len 即可。
#[allow(clippy::suspicious_open_options)] // 故意不 truncate：写完再按长度截尾（见上方注释）
fn write_playlist_in_place(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::{Seek, SeekFrom, Write};
    let mut f = fs::OpenOptions::new().write(true).create(true).open(path)?;
    f.seek(SeekFrom::Start(0))?;
    f.write_all(bytes)?;
    if f.metadata()?.len() > bytes.len() as u64 {
        f.set_len(bytes.len() as u64)?;
    }
    f.flush()
}

/// 播放列表同步线程：ffmpeg 写 `src.m3u8`（改名只发生在没人打开的 src 上，Windows 也畅通），
/// 这里把内容原地同步到 mpv 读取的 `live.m3u8`。内容未变不写，停止信号置位后退出。
fn spawn_playlist_publisher(
    src: PathBuf,
    live: PathBuf,
    stop: Arc<AtomicBool>,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("fluxhub-relay-publish".into())
        .spawn(move || {
            let mut last: Option<Vec<u8>> = None;
            while !stop.load(Ordering::Relaxed) {
                if let Ok(bytes) = fs::read(&src) {
                    if !bytes.is_empty()
                        && bytes.starts_with(b"#EXTM3U")
                        && last.as_deref() != Some(bytes.as_slice())
                        && write_playlist_in_place(&live, &bytes).is_ok()
                    {
                        last = Some(bytes);
                    }
                }
                std::thread::sleep(PUBLISH_POLL);
            }
        })
}

/// 等待播放列表出现且至少有一个非空分片（滚动 HLS 真正可用的信号）。
/// ffmpeg 提前退出（有限测试源 / 源立刻断开）时，给同步线程最多 `EXIT_SYNC_GRACE`
/// 把最后一份列表落到 `live.m3u8` 再判失败——否则「ffmpeg 刚好写完就退出」会被误判超时。
const EXIT_SYNC_GRACE: Duration = Duration::from_secs(1);

fn wait_ready(playlist: &Path, child: &mut Child) -> bool {
    let started = Instant::now();
    let dir = playlist.parent().unwrap_or(Path::new("."));
    let mut exited_at: Option<Instant> = None;
    loop {
        // 起播被取消（`play_cancel` / 被更新的起播顶替）：不再等满 12 秒，立即收手。
        if crate::player::play_cancelled() {
            return false;
        }
        // 产物优先：即便 ffmpeg 已退出（例如有限的测试源播完），只要产出了
        // 有效 HLS 列表 + 非空分片，就算中继就绪——这才是「mpv 能否播放」的判据。
        if playlist.is_file() {
            let has_segment = fs::read_dir(dir)
                .ok()
                .map(|rd| {
                    rd.filter_map(Result::ok).any(|e| {
                        e.file_name().to_string_lossy().ends_with(".ts")
                            && e.metadata().map(|m| m.len() > 0).unwrap_or(false)
                    })
                })
                .unwrap_or(false);
            if has_segment {
                return true;
            }
        }
        if exited_at.is_none() {
            if let Ok(Some(_)) = child.try_wait() {
                exited_at = Some(Instant::now());
            }
        }
        if let Some(t) = exited_at {
            if t.elapsed() >= EXIT_SYNC_GRACE {
                return false; // ffmpeg 退出且宽限后仍没产出有效内容
            }
        }
        if started.elapsed() >= READY_TIMEOUT {
            return false;
        }
        std::thread::sleep(READY_POLL);
    }
}

/// 启动中继：拉 `source` → 本地固定切片 HLS。成功返回交给 mpv 的播放列表路径。
/// `headers` 由调用方（`player::play_open`）校验后传入，经 `-user_agent` / `-headers` 透传给 ffmpeg。
fn start(source: &str, headers: &[(String, String)]) -> Result<PathBuf, RelayErr> {
    let ffmpeg = find_ffmpeg().ok_or_else(|| relay_err("no_ffmpeg", "未检测到 FFmpeg"))?;
    let seq = SEQ.fetch_add(1, Ordering::SeqCst);
    let out_dir = std::env::temp_dir().join(format!("fluxhub-relay-{}-{seq}", std::process::id()));
    fs::create_dir_all(&out_dir)
        .map_err(|e| relay_err("dir_failed", format!("无法创建中继临时目录：{e}")))?;
    let playlist = out_dir.join("live.m3u8");
    // ffmpeg 只写没人持有的 src.m3u8；live.m3u8 由同步线程原地覆写后交给 mpv。
    // 直接把 src 交给 ffmpeg muxer 写、让它在 Windows 上对 live.m3u8 做 tmp→final 改名，
    // 会因 mpv 持句柄而持续失败（详见模块头注释）。
    let src_playlist = out_dir.join("src.m3u8");
    let seg_pattern = out_dir.join("seg%d.ts");
    let args = relay_ffmpeg_args_with_headers(source, &src_playlist, &seg_pattern, headers);

    fluxhub::elog!(
        "[relay] 起中继 {source} -> {}（ffmpeg={}）",
        playlist.display(),
        ffmpeg.display()
    );
    let mut cmd = Command::new(&ffmpeg);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::util::CREATE_NO_WINDOW);
    }
    let child = cmd
        .spawn()
        .map_err(|e| relay_err("spawn_failed", format!("无法启动 FFmpeg：{e}")))?;
    let mut child = child;
    let stop_pub = Arc::new(AtomicBool::new(false));
    let publisher = match spawn_playlist_publisher(src_playlist, playlist.clone(), stop_pub.clone())
    {
        Ok(h) => h,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_dir_all(&out_dir);
            return Err(relay_err(
                "spawn_failed",
                format!("无法启动播放列表同步线程：{e}"),
            ));
        }
    };
    if !wait_ready(&playlist, &mut child) {
        stop_pub.store(true, Ordering::Relaxed);
        let _ = publisher.join();
        let _ = child.kill();
        let _ = child.wait();
        let _ = fs::remove_dir_all(&out_dir);
        let reason = if crate::player::play_cancelled() {
            relay_err("cancelled", "起播已取消")
        } else {
            relay_err("timeout", "中继首片超时（源无响应或 FFmpeg 提前退出）")
        };
        return Err(reason);
    }
    // 首片刚就绪的瞬间被取消/顶替：别把会话留下来（否则成了没人消费的孤儿 ffmpeg）。
    if crate::player::play_cancelled() {
        stop_pub.store(true, Ordering::Relaxed);
        let _ = publisher.join();
        let _ = child.kill();
        let _ = child.wait();
        let _ = fs::remove_dir_all(&out_dir);
        return Err(relay_err("cancelled", "起播已取消"));
    }
    let pid = child.id();
    let session = RelaySession {
        child,
        out_dir,
        playlist: playlist.clone(),
        source: source.to_string(),
        headers: headers.to_vec(),
        pid,
        stop_pub,
        publisher: Some(publisher),
    };
    let mut guard = RELAY
        .lock()
        .map_err(|_| relay_err("failed", "relay 锁已污染"))?;
    if let Some(old) = guard.take() {
        drop_session(old);
    }
    *guard = Some(session);
    drop(guard);
    // 成功建起新会话：上一次失败不再代表本播放会话，清掉避免事件/诊断报旧原因。
    clear_failure();
    fluxhub::elog!("[relay] 中继就绪 pid={pid} -> {}", playlist.display());
    Ok(playlist)
}

/// 停掉一个会话：先停播放列表同步线程，再 kill ffmpeg、删临时目录。
fn drop_session(mut s: RelaySession) {
    s.stop_pub.store(true, Ordering::Relaxed);
    if let Some(h) = s.publisher.take() {
        let _ = h.join();
    }
    let _ = s.child.kill();
    let _ = s.child.wait();
    if let Err(e) = fs::remove_dir_all(&s.out_dir) {
        fluxhub::elog!("[relay] 清理目录失败 {}：{e}", s.out_dir.display());
    }
    fluxhub::elog!("[relay] 已停止 pid={} source={}", s.pid, s.source);
}

/// 对源地址按需建立/复用中继，返回交给 mpv 的地址。
///
/// - `enable=false` 或非 http(s)：走原地址（由调用方决定预解析）；返回 None。
/// - 同一 source 的会话已存活：复用，不重启。
/// - 不同 source：停掉旧会话、起新的。
/// - 起不来（无 ffmpeg / 超时）：记录日志并返回 None，调用方回退原 URL。
#[cfg(test)]
pub fn relay_url_for(source: &str, enable: bool) -> Option<String> {
    relay_url_for_with_headers(source, enable, &[])
}

/// R3：带请求头的中继入口（`player::play_open` 的 http 源走这里）。
/// `headers` 会透传给 ffmpeg（`-user_agent` / `-headers`）；同 source 但请求头不同不复用旧会话。
pub fn relay_url_for_with_headers(
    source: &str,
    enable: bool,
    headers: &[(String, String)],
) -> Option<String> {
    if !enable || !should_relay(source) {
        // 本次不走中继：上一会话的失败原因不再代表当前状态，清掉避免假报。
        clear_failure();
        return None;
    }
    // 已存在同 source（且请求头一致）的会话：确认进程仍活着就复用。
    if let Ok(mut guard) = RELAY.lock() {
        if let Some(s) = guard.as_mut() {
            if s.source == source
                && s.headers == headers
                && matches!(s.child.try_wait(), Ok(None))
            {
                return Some(s.playlist.to_string_lossy().to_string());
            }
        }
        // 新 source / 请求头变了 / 旧进程已退出：先收掉旧会话，锁内直接 drop（不递归加锁）。
        if let Some(old) = guard.take() {
            drop_session(old);
        }
    }
    // 同源冷却命中：上次已等了完整 12 秒产不出首片，恢复轮内不再重付这份等待；
    // 仍把当初的失败类别写回，前端「直连」pill 的解释文案不变。
    if let Some((kind, message)) = cooldown_lookup(source, now_ms()) {
        record_failure(kind, message.clone(), source);
        fluxhub::elog!("[relay] 同源中继冷却中，跳过重试直接回退：{source}");
        return None;
    }
    match start(source, headers) {
        Ok(p) => {
            // 成功：该源之前的超时记录不再适用（新会话已建立或覆盖了它）。
            cooldown_forget(source);
            Some(p.to_string_lossy().to_string())
        }
        Err(err) => {
            if err.kind == "cancelled" || crate::player::play_cancelled() {
                fluxhub::elog!("[relay] 起播已取消，停止启动中继");
                return None;
            }
            // 只有「真的失败」才回传原因；取消不算失败。
            record_failure(err.kind, err.message.clone(), source);
            if err.kind == "timeout" {
                cooldown_record(source, err.kind, &err.message, now_ms());
            }
            fluxhub::elog!(
                "[relay] 中继不可用（{}），回退原地址：{}",
                err.kind,
                err.message
            );
            None
        }
    }
}

/// 停止当前中继（停止播放 / 切台 / 退出时调用），并清掉上一次失败原因。
pub fn stop() {
    if let Ok(mut guard) = RELAY.lock() {
        if let Some(s) = guard.take() {
            drop_session(s);
        }
    }
    clear_failure();
}

/// 当前是否有存活的中继会话。给壳层事件（`player:opened` / `player:track` 的
/// `relay` 字段）与诊断用：前端据此显示「中继」或「直连」，不靠前端自己猜
/// 「开关开着就一定在走中继」（找不到 ffmpeg / 起不来会回退直连）。
pub fn is_active() -> bool {
    match RELAY.lock() {
        Ok(mut guard) => match guard.as_mut() {
            Some(s) => matches!(s.child.try_wait(), Ok(None)),
            None => false,
        },
        Err(_) => false,
    }
}

/// 诊断：`relay_status` 命令回包。`ffmpeg` 是查找结果（null = 未找到），
/// `last_error` / `last_error_kind` / `last_source` / `last_at` 是最近一次真实失败
/// （成功起中继、stop、未请求中继后为 null），即使当前没有会话也如实返回。
pub fn status() -> Value {
    let ffmpeg = find_ffmpeg().map(|p| p.to_string_lossy().to_string());
    let failure = LAST_FAILURE.lock().ok().and_then(|g| g.clone());
    let last = failure_fields(failure.as_ref());
    let mut out = match RELAY.lock() {
        Ok(mut guard) => match guard.as_mut() {
            Some(s) => json!({
                "active": true,
                "source": s.source,
                "playlist": s.playlist.to_string_lossy(),
                "pid": s.pid,
                "alive": matches!(s.child.try_wait(), Ok(None)),
                "ffmpeg": ffmpeg,
            }),
            None => json!({ "active": false, "ffmpeg": ffmpeg }),
        },
        Err(_) => json!({ "active": false, "error": "relay 锁已污染", "ffmpeg": ffmpeg }),
    };
    if let (Some(obj), Some(extra)) = (out.as_object_mut(), last.as_object()) {
        for (k, v) in extra {
            obj.insert(k.clone(), v.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// 进程级单例（`RELAY` / `LAST_FAILURE` / `COOLDOWNS`）相关用例互斥执行：
    /// cargo test 默认并行，一条在跑真实 ffmpeg 会话时另一条切源会把会话顶掉。
    static GLOBAL_STATE: Mutex<()> = Mutex::new(());
    fn serial() -> std::sync::MutexGuard<'static, ()> {
        GLOBAL_STATE.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn should_relay_only_http_sources() {
        assert!(should_relay("http://example.com/live.m3u8"));
        assert!(should_relay("HTTPS://example.com/live.m3u8"));
        assert!(!should_relay("C:\\media\\movie.mp4"));
        assert!(!should_relay("file:///tmp/x.m3u8"));
        assert!(!should_relay(""));
    }

    #[test]
    fn relay_args_repair_pts_and_fix_slice_rhythm() {
        let pl = PathBuf::from("D:\\tmp\\relay\\live.m3u8");
        let seg = PathBuf::from("D:\\tmp\\relay\\seg%d.ts");
        let args = relay_ffmpeg_args("http://src/live.m3u8", &pl, &seg);
        let joined = args.join(" ");
        assert!(joined.contains("-fflags +genpts"), "args={joined}");
        assert!(joined.contains("-c copy"), "不重编码: {joined}");
        assert!(
            joined.contains("-avoid_negative_ts make_zero"),
            "args={joined}"
        );
        assert!(joined.contains("-f hls"), "args={joined}");
        assert!(joined.contains("-hls_time 4"), "args={joined}");
        assert!(
            joined.contains("-hls_flags delete_segments"),
            "args={joined}"
        );
        assert!(joined.contains("http://src/live.m3u8"), "args={joined}");
        assert!(joined.contains("live.m3u8"), "args={joined}");
    }

    #[test]
    fn relay_args_put_source_after_input_flag() {
        let args = relay_ffmpeg_args(
            "http://src/live.m3u8",
            Path::new("out/live.m3u8"),
            Path::new("out/seg%d.ts"),
        );
        let i = args.iter().position(|a| a == "-i").expect("-i");
        assert_eq!(args[i + 1], "http://src/live.m3u8", "源必须紧跟 -i");
    }

    /// R3（点播 P2a）：请求头经 `-user_agent` / `-headers` 透传给 ffmpeg，位于 `-i` 之前、
    /// 源仍紧跟 `-i`；空请求头不追加任何参数（argv 与改造前一致）。
    #[test]
    fn relay_header_args_override_ua_and_join_crlf_before_input() {
        assert!(relay_header_args(&[]).is_empty(), "无请求头时不加参数");
        let headers = vec![
            ("User-Agent".to_string(), "FluxHubVod/1.0".to_string()),
            (
                "Referer".to_string(),
                "https://tracker.example/".to_string(),
            ),
            ("X-Token".to_string(), "abc".to_string()),
        ];
        let h = relay_header_args(&headers);
        assert_eq!(h.len(), 4, "UA 两条 + 其余合并一个 -headers：{h:?}");
        assert_eq!(h[0], "-user_agent");
        assert_eq!(h[1], "FluxHubVod/1.0", "UA 走 -user_agent 覆盖 ffmpeg 默认 UA");
        assert_eq!(h[2], "-headers");
        assert_eq!(h[3], "Referer: https://tracker.example/\r\nX-Token: abc\r\n");

        let args = relay_ffmpeg_args_with_headers(
            "http://src/v.mp4",
            Path::new("out/live.m3u8"),
            Path::new("out/seg%d.ts"),
            &headers,
        );
        let i = args.iter().position(|a| a == "-i").expect("-i");
        let ua = args.iter().position(|a| a == "-user_agent").expect("-user_agent");
        let hd = args.iter().position(|a| a == "-headers").expect("-headers");
        assert!(ua < i && hd < i, "请求头是输入选项，必须放在 -i 之前：{args:?}");
        assert_eq!(args[i + 1], "http://src/v.mp4", "源仍紧跟 -i");
        assert!(
            !args.iter().any(|a| a.to_ascii_lowercase().contains("user-agent:")),
            "UA 不进 -headers，避免与 -user_agent 重复：{args:?}"
        );
        let plain = relay_ffmpeg_args(
            "http://src/v.mp4",
            Path::new("out/live.m3u8"),
            Path::new("out/seg%d.ts"),
        );
        assert!(
            !plain.iter().any(|a| a == "-headers" || a == "-user_agent"),
            "无请求头时参数列表与旧行为一致：{plain:?}"
        );
    }

    /// 诊断回包不碰全局会话：无论有没有中继在跑，status 都带 `active`、`ffmpeg`
    /// 探测字段与最近失败字段（设置页/诊断据此解释「为什么没生效」）。
    #[test]
    fn status_always_reports_ffmpeg_probe() {
        let st = status();
        assert!(st.get("active").is_some(), "status 应含 active：{st}");
        assert!(
            st.get("ffmpeg").is_some(),
            "status 应含 ffmpeg 探测字段：{st}"
        );
        for field in ["last_error", "last_error_kind", "last_source", "last_at"] {
            assert!(st.get(field).is_some(), "status 应含 {field}：{st}");
        }
    }

    /// 失败原因字段：有失败时带类别/原文/来源/时间，清空后为 null（不伪造空串）。
    #[test]
    fn failure_fields_carry_reason_and_clear_to_null() {
        let f = RelayFailure {
            kind: "timeout",
            message: "中继首片超时（源无响应或 FFmpeg 提前退出）".into(),
            source: "http://src/live.m3u8".into(),
            at_ms: 123,
        };
        let v = failure_fields(Some(&f));
        assert_eq!(
            v["last_error"],
            "中继首片超时（源无响应或 FFmpeg 提前退出）"
        );
        assert_eq!(v["last_error_kind"], "timeout");
        assert_eq!(v["last_source"], "http://src/live.m3u8");
        assert_eq!(v["last_at"], 123);
        let none = failure_fields(None);
        assert!(none["last_error"].is_null());
        assert!(none["last_error_kind"].is_null());
        assert!(none["last_source"].is_null());
        assert!(none["last_at"].is_null());
    }

    /// 同源冷却：timeout 后命中、过期失效、不串源；成功或显式清空后放行。
    #[test]
    fn timeout_source_cools_down_until_ttl_expires() {
        clear_cooldowns();
        let src = "http://slow.example.invalid/live.m3u8";
        let t0 = now_ms();
        assert!(cooldown_lookup(src, t0).is_none(), "未失败过不应命中冷却");
        cooldown_record(src, "timeout", "中继首片超时", t0);
        let (kind, msg) = cooldown_lookup(src, t0 + 10).expect("冷却期内应命中");
        assert_eq!(kind, "timeout");
        assert!(msg.contains("超时"));
        assert!(
            cooldown_lookup("http://other.example/live.m3u8", t0 + 10).is_none(),
            "冷却按源隔离"
        );
        assert!(
            cooldown_lookup(src, t0 + COOLDOWN_TTL_MS + 1).is_none(),
            "过期后自动失效"
        );
        clear_cooldowns();
    }

    /// 冷却命中的源不再进入 `start()`：`relay_url_for` 必须立即回退（否则测试会白等 12 秒）。
    #[test]
    fn cooled_source_skips_relay_start_immediately() {
        let _serial = serial();
        clear_cooldowns();
        let src = "http://slow.example.invalid/live.m3u8";
        cooldown_record(
            src,
            "timeout",
            "中继首片超时（源无响应或 FFmpeg 提前退出）",
            now_ms(),
        );
        let started = Instant::now();
        let got = relay_url_for(src, true);
        let elapsed = started.elapsed();
        assert!(got.is_none(), "冷却中的源应直接回退原地址");
        assert!(
            elapsed < Duration::from_millis(500),
            "冷却必须短路，不能再等首片超时：{elapsed:?}"
        );
        assert_eq!(last_error_kind(), Some("timeout"), "仍能解释为何回退直连");
        clear_cooldowns();
        stop();
    }

    /// 播放列表原地覆写：不靠改名（Windows 上 mpv 持句柄时 tmp→final 改名会失败）。
    /// 覆盖变长 / 变短（必须按新长度截尾，不能留旧尾巴）/ 文件不存在时创建，三种都要正确。
    #[test]
    fn playlist_rewrite_in_place_handles_grow_shrink_and_create() {
        let dir = std::env::temp_dir().join(format!("fluxhub-relay-pub-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let live = dir.join("live.m3u8");
        let short = b"#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:0\nseg0.ts\n";
        let long = b"#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:1\nseg1.ts\nseg2-longer-name.ts\n";
        write_playlist_in_place(&live, short).unwrap();
        assert_eq!(fs::read(&live).unwrap(), short, "创建并写入");
        write_playlist_in_place(&live, long).unwrap();
        assert_eq!(fs::read(&live).unwrap(), long, "覆盖变长");
        write_playlist_in_place(&live, short).unwrap();
        assert_eq!(fs::read(&live).unwrap(), short, "覆盖变短必须截尾");
        let fresh = dir.join("fresh.m3u8");
        write_playlist_in_place(&fresh, long).unwrap();
        assert_eq!(fs::read(&fresh).unwrap(), long, "不存在的文件直接创建");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 真机集成：用**真实 ffmpeg** 跑完整中继（`start()`：拉源 → genpts 重封装 →
    /// 固定切片 → 首片就绪检测），断言产出本地滚动列表且至少有一个非空分片。
    /// 源用 ffmpeg 自造的本地 3 片 HLS（彩条+sine），不依赖网络时序和仓库临时文件；
    /// 没有 ffmpeg 的机器跳过。
    #[test]
    fn relay_real_ffmpeg_produces_local_hls() {
        let _serial = serial();
        let Some(ffmpeg) = find_ffmpeg() else {
            eprintln!("[relay] 本机无 ffmpeg，跳过真机中继测试");
            return;
        };

        // ffmpeg 自造本地 3 片 HLS 源（确定性、不依赖网络）。
        let fixture_dir =
            std::env::temp_dir().join(format!("fluxhub-relay-fixture-{}", std::process::id()));
        let src_dir = fixture_dir.join("src");
        fs::create_dir_all(&src_dir).unwrap();
        let src_playlist = src_dir.join("live.m3u8");
        let src_seg = src_dir.join("seg%d.ts");
        let gen = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=25:duration=12",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=12",
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
                "-f",
                "hls",
                "-hls_time",
                "3",
                "-hls_list_size",
                "0",
            ])
            .arg("-hls_segment_filename")
            .arg(&src_seg)
            .arg(&src_playlist)
            .arg("-y")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(
            gen.success() && src_playlist.is_file(),
            "ffmpeg 造本地 HLS 源失败"
        );

        // 用真实 ffmpeg 跑 start()：源是本地 m3u8（start 不检查 should_relay，那层在 relay_url_for）。
        let playlist = start(&src_playlist.to_string_lossy(), &[])
            .unwrap_or_else(|e| panic!("真实 ffmpeg 中继应成功：{e}"));
        assert!(
            playlist.is_file(),
            "中继应产出本地播放列表：{}",
            playlist.display()
        );
        let text = fs::read_to_string(&playlist).unwrap_or_default();
        assert!(text.contains("#EXTM3U"), "播放列表应是 HLS：{text}");
        assert!(text.contains(".ts"), "列表应引用分片：{text}");
        stop(); // 清理会话与临时目录
        let _ = fs::remove_dir_all(&fixture_dir);
    }
}
