//! com.acme.fluxdown 的真实下载实现（Windows 壳侧）。
//!
//! 内核 `plugins::s5_downloads::ExternalDownload::fluxdown()` 只描述「HLS / AES-128 /
//! 分片合并」的能力与任务状态机；真正把 m3u8 拉成单个本地文件属于平台能力，在这里完成：
//!
//! - **引擎选择**：插件配置 `binary` 指向可执行的 `fluxdown` 时优先用它；否则用本机
//!   FFmpeg（`FLUXHUB_FFMPEG` → PATH → 打包 `tools/ffmpeg/ffmpeg.exe`）直读 m3u8 并
//!   `-c copy` 封装成 mp4——AES-128 解密、分片合并、TS→MP4 全部由 FFmpeg 完成；
//! - **进度**：读 FFmpeg `-progress pipe:1` 的 `out_time_us` / `total_size`，用 stderr 的
//!   `Duration:` 算百分比，速度按两次采样的字节差现算，不伪造；
//! - **取消**：置取消位并 `taskkill /T /F` 结束进程树，清掉半截输出；
//! - **门禁**：未启用 `com.acme.fluxdown` 时 `start` 明确拒绝（与市场开关同一份真值）。
//!
//! 任务注册表、状态机、`cancel` / `list` / `remove`、`task_json` 与 `kill_pid` 在
//! [`crate::external_task`]（与 `gallery_dl` 共用）；本模块只留引擎解析、`probe` / `start` 与 worker。

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use crate::external_task::{self, task_json, Engine, Hub, State, Task};
use crate::util::{now_ms, where_exe, CREATE_NO_WINDOW};

pub const PLUGIN_ID: &str = "com.acme.fluxdown";

const ENGINE: Engine = Engine {
    engine: "fluxdown",
    json_engine: "fluxdown",
    plugin_id: PLUGIN_ID,
    id_prefix: "fx",
    command: "fluxdown",
};

static MGR: OnceLock<Mutex<Hub>> = OnceLock::new();

fn manager() -> &'static Mutex<Hub> {
    MGR.get_or_init(|| Mutex::new(Hub::new(crate::download::default_dir())))
}

#[derive(Debug, Clone, Default)]
struct Cfg {
    binary: String,
    prefer_hls: bool,
}

fn load_cfg() -> Cfg {
    let mut cfg = Cfg {
        binary: String::new(),
        prefer_hls: true,
    };
    let reply = fluxhub::shell::host_api::plugin_config_get(&json!({ "pluginId": PLUGIN_ID }));
    if !reply.ok {
        return cfg;
    }
    let Some(obj) = reply.result.get("config").and_then(Value::as_object) else {
        return cfg;
    };
    if let Some(b) = obj.get("binary").and_then(Value::as_str) {
        cfg.binary = b.trim().to_string();
    }
    if let Some(p) = obj.get("prefer_hls").and_then(Value::as_bool) {
        cfg.prefer_hls = p;
    }
    cfg
}

/// 配置里的 fluxdown 可执行文件：绝对/相对路径存在即用，否则按命令名走 PATH。
fn resolve_external(cfg_binary: &str) -> Option<PathBuf> {
    let raw = cfg_binary.trim().trim_matches('"');
    if raw.is_empty() {
        return None;
    }
    let p = PathBuf::from(raw);
    if p.is_file() {
        return Some(p);
    }
    where_exe(raw)
}

struct Engines {
    external: Option<PathBuf>,
    ffmpeg: Option<PathBuf>,
}

fn resolve_engines() -> (Cfg, Engines) {
    let cfg = load_cfg();
    let external = resolve_external(&cfg.binary);
    let ffmpeg = crate::relay::find_ffmpeg();
    (cfg, Engines { external, ffmpeg })
}

/// 把 m3u8 / 无扩展名的地址整理成 mp4 文件名；其它地址沿用直链的路径末段。
pub fn output_name_for_url(url: &str, id: &str) -> String {
    let raw = crate::download::file_name_from_url(url, id);
    let lower = raw.to_ascii_lowercase();
    if lower.ends_with(".m3u8") {
        let stem = raw[..raw.len() - 5].trim_end_matches('.');
        let stem = if stem.is_empty() { "hls" } else { stem };
        return format!("{stem}.mp4");
    }
    if !raw.contains('.') {
        return format!("{raw}.mp4");
    }
    raw
}

/// 仅诊断/测试用：解析 `Duration: 00:01:02.500` → 微秒。
pub fn parse_duration_us(line: &str) -> Option<u64> {
    let idx = line.find("Duration:")?;
    let rest = line[idx + "Duration:".len()..].trim_start();
    let token = rest.split(|c: char| c == ',' || c.is_whitespace()).next()?;
    let mut parts = token.split(':');
    let h: u64 = parts.next()?.parse().ok()?;
    let m: u64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next()?.parse().ok()?;
    Some(((h * 3600 + m * 60) as f64 * 1_000_000.0 + s * 1_000_000.0) as u64)
}

/// `ffmpeg -progress` 的一行 → 更新字段；返回是否收到一次进度块结束。
#[derive(Default)]
struct ProgressAcc {
    out_us: u64,
    total_size: u64,
}

fn apply_progress_line(line: &str, acc: &mut ProgressAcc) -> bool {
    let l = line.trim();
    if let Some(v) = l.strip_prefix("out_time_us=") {
        if let Ok(n) = v.trim().parse::<u64>() {
            acc.out_us = n;
        }
    } else if let Some(v) = l.strip_prefix("out_time_ms=") {
        if let Ok(n) = v.trim().parse::<u64>() {
            acc.out_us = acc.out_us.max(n);
        }
    } else if let Some(v) = l.strip_prefix("total_size=") {
        if let Ok(n) = v.trim().parse::<u64>() {
            acc.total_size = n;
        }
    } else if l == "progress=end" {
        return true;
    }
    false
}

fn set_failed(t: &Task, msg: String) {
    if let Ok(mut g) = t.inner.lock() {
        if t.cancel.load(Ordering::SeqCst) || g.state == State::Cancelled {
            g.state = State::Cancelled;
            return;
        }
        g.state = State::Failed;
        g.error = Some(msg);
        g.updated_ms = now_ms();
    }
}

fn finish_ok(t: &Task, bytes: u64) {
    let mut done = false;
    if let Ok(mut g) = t.inner.lock() {
        if t.cancel.load(Ordering::SeqCst) || g.state == State::Cancelled {
            g.state = State::Cancelled;
            let _ = std::fs::remove_file(&t.save_path);
            return;
        }
        g.state = State::Done;
        g.bytes_done = bytes;
        g.bytes_total = g.bytes_total.max(bytes);
        g.percent = 100.0;
        g.error = None;
        g.updated_ms = now_ms();
        done = true;
    }
    // 任务完成播报：锁外提交（生产者只做计数与后台结算，不阻塞任务收尾）。
    if done {
        crate::announce_producer::task_completed();
    }
}

/// FFmpeg 路径：直读 m3u8 → `-c copy` 封装输出；进度来自 `-progress pipe:1`。
fn run_ffmpeg(task: &Arc<Task>, ffmpeg: &Path) -> Result<u64, String> {
    if let Some(parent) = task.save_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建保存目录失败：{e}"))?;
    }
    let _ = std::fs::remove_file(&task.save_path);
    let mut cmd = Command::new(ffmpeg);
    cmd.args([
        "-hide_banner",
        "-nostats",
        "-loglevel",
        "warning",
        "-y",
        "-progress",
        "pipe:1",
    ])
    .arg("-i")
    .arg(&task.url)
    .args(["-c", "copy", "-movflags", "+faststart"])
    .arg(&task.save_path)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动 FFmpeg 失败（{}）：{e}", ffmpeg.display()))?;
    if let Ok(mut p) = task.pid.lock() {
        *p = Some(child.id());
    }
    // cancel 落在 spawn 之后、pid 落表之前：cancel 当时没 pid 可杀，这里补一刀。
    if task.cancel.load(Ordering::SeqCst) {
        external_task::kill_pid(child.id());
    }
    let duration_us = Arc::new(Mutex::new(0u64));
    let last_err: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
    let stderr = child.stderr.take().expect("piped stderr");
    let dur2 = duration_us.clone();
    let err2 = last_err.clone();
    let err_thread = std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if let Some(us) = parse_duration_us(&line) {
                if let Ok(mut g) = dur2.lock() {
                    if *g == 0 {
                        *g = us;
                    }
                }
            }
            let trimmed = line.trim().to_string();
            if !trimmed.is_empty() {
                if let Ok(mut q) = err2.lock() {
                    if q.len() >= 8 {
                        q.pop_front();
                    }
                    q.push_back(trimmed);
                }
            }
        }
    });

    let stdout = child.stdout.take().expect("piped stdout");
    let mut acc = ProgressAcc::default();
    let mut last_bytes = 0u64;
    let mut last_sample = Instant::now();
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        let block = apply_progress_line(&line, &mut acc);
        if block {
            let dur = duration_us.lock().map(|g| *g).unwrap_or(0);
            let now = Instant::now();
            let dt = now.duration_since(last_sample).as_secs_f64();
            let mut speed = 0u64;
            if dt >= 0.2 {
                if acc.total_size >= last_bytes {
                    speed = ((acc.total_size - last_bytes) as f64 / dt) as u64;
                }
                last_bytes = acc.total_size;
                last_sample = now;
            }
            if let Ok(mut g) = task.inner.lock() {
                if g.state == State::Cancelled || task.cancel.load(Ordering::SeqCst) {
                    break;
                }
                g.state = State::Running;
                g.bytes_done = acc.total_size;
                g.bytes_total = 0;
                g.percent = if dur > 0 {
                    ((acc.out_us as f64 / dur as f64) * 100.0).clamp(0.0, 99.5) as f32
                } else {
                    0.0
                };
                if speed > 0 {
                    g.speed_bps = speed;
                }
                g.updated_ms = now_ms();
            }
        }
    }
    let status = child.wait().map_err(|e| format!("等待 FFmpeg 失败：{e}"))?;
    let _ = err_thread.join();
    if let Ok(mut p) = task.pid.lock() {
        *p = None;
    }
    if task.cancel.load(Ordering::SeqCst) {
        let _ = std::fs::remove_file(&task.save_path);
        return Err("已取消".into());
    }
    let size = std::fs::metadata(&task.save_path)
        .map(|m| m.len())
        .unwrap_or(0);
    if status.success() && size > 0 {
        Ok(size)
    } else {
        let tail = last_err
            .lock()
            .map(|q| {
                q.iter()
                    .rev()
                    .take(2)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("；")
            })
            .unwrap_or_default();
        let _ = std::fs::remove_file(&task.save_path);
        Err(if tail.is_empty() {
            format!("FFmpeg 退出码异常（{:?}），没有产出文件", status.code())
        } else {
            format!("FFmpeg 失败：{tail}")
        })
    }
}

fn run_external(task: &Arc<Task>, bin: &Path) -> Result<u64, String> {
    if let Some(parent) = task.save_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建保存目录失败：{e}"))?;
    }
    let mut cmd = Command::new(bin);
    cmd.arg(&task.url)
        .arg("--output")
        .arg(&task.save_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动 fluxdown 失败（{}）：{e}", bin.display()))?;
    if let Ok(mut p) = task.pid.lock() {
        *p = Some(child.id());
    }
    if task.cancel.load(Ordering::SeqCst) {
        external_task::kill_pid(child.id());
    }
    let status = child
        .wait()
        .map_err(|e| format!("等待 fluxdown 失败：{e}"))?;
    if let Ok(mut p) = task.pid.lock() {
        *p = None;
    }
    if task.cancel.load(Ordering::SeqCst) {
        let _ = std::fs::remove_file(&task.save_path);
        return Err("已取消".into());
    }
    let size = std::fs::metadata(&task.save_path)
        .map(|m| m.len())
        .unwrap_or(0);
    if status.success() && size > 0 {
        Ok(size)
    } else {
        Err(format!(
            "fluxdown 退出码异常（{:?}），没有产出文件",
            status.code()
        ))
    }
}

fn run_task(task: Arc<Task>, external: Option<PathBuf>, ffmpeg: Option<PathBuf>) {
    // 线程起来前已取消：不再启动 FFmpeg / fluxdown 进程。
    if task.cancel.load(Ordering::SeqCst) || task.state() == State::Cancelled {
        if let Ok(mut g) = task.inner.lock() {
            g.state = State::Cancelled;
            g.updated_ms = now_ms();
        }
        let _ = std::fs::remove_file(&task.save_path);
        fluxhub::elog!("[fluxdown] cancelled id={}（启动前已取消）", task.id);
        return;
    }
    let result = if let Some(bin) = external {
        run_external(&task, &bin)
    } else if let Some(ff) = ffmpeg {
        run_ffmpeg(&task, &ff)
    } else {
        Err("没有可用的下载引擎（需要 FFmpeg 或 fluxdown 可执行文件）".into())
    };
    match result {
        Ok(bytes) => {
            finish_ok(&task, bytes);
            fluxhub::elog!(
                "[fluxdown] done id={} bytes={bytes} path={}",
                task.id,
                task.save_path.display()
            );
        }
        Err(e) => {
            if task.cancel.load(Ordering::SeqCst) {
                if let Ok(mut g) = task.inner.lock() {
                    g.state = State::Cancelled;
                    g.updated_ms = now_ms();
                }
                let _ = std::fs::remove_file(&task.save_path);
                fluxhub::elog!("[fluxdown] cancelled id={}", task.id);
            } else {
                set_failed(&task, e.clone());
                fluxhub::elog!("[fluxdown] failed id={} err={e}", task.id);
            }
        }
    }
}

/// `fluxdown_probe {}` → 引擎是否可用（FFmpeg 或外部 fluxdown）。
pub fn probe(_args: &Value) -> Result<Value, String> {
    let enabled = fluxhub::shell::host_api::plugin_enabled(PLUGIN_ID);
    let (cfg, eng) = resolve_engines();
    let (engine, available, bin) = if let Some(p) = &eng.external {
        ("fluxdown", true, Some(p.to_string_lossy().to_string()))
    } else if let Some(p) = &eng.ffmpeg {
        ("ffmpeg", true, Some(p.to_string_lossy().to_string()))
    } else {
        ("none", false, None)
    };
    Ok(json!({
        "pluginId": PLUGIN_ID,
        "enabled": enabled,
        "available": available,
        "engine": engine,
        "binary": bin,
        "preferHls": cfg.prefer_hls,
        "ffmpeg": eng.ffmpeg.as_ref().map(|p| p.to_string_lossy().to_string()),
        "reason": if available { Value::Null } else {
            json!("未检测到 FFmpeg：可安装系统 FFmpeg，或在插件配置 binary 里指定 fluxdown 可执行文件")
        },
    }))
}

/// `fluxdown_start { url, savePath?, fileName? }`：HLS/m3u8 交给 FFmpeg（或外部 fluxdown）落盘。
pub fn start(args: &Value) -> Result<Value, String> {
    if !fluxhub::shell::host_api::plugin_enabled(PLUGIN_ID) {
        return Err(
            "com.acme.fluxdown 未启用：请先到「插件市场 → FluxDown HLS/图集下载」启用".into(),
        );
    }
    let url = args
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .trim_matches('"');
    if url.is_empty() {
        return Err("fluxdown_start: 缺少下载地址（url）".into());
    }
    crate::net_transport::parse_http_url(url).map_err(|e| format!("fluxdown_start: {e}"))?;
    let (_cfg, engines) = resolve_engines();
    if engines.external.is_none() && engines.ffmpeg.is_none() {
        return Err("fluxdown_start: 未检测到可用引擎（需要系统 FFmpeg，或在插件配置 binary 指定 fluxdown 可执行文件）".into());
    }
    let mut mgr = manager()
        .lock()
        .map_err(|_| "fluxdown: 管理器锁已污染".to_string())?;
    let id = mgr.next_id(&ENGINE);
    let file_name = args
        .get("fileName")
        .and_then(Value::as_str)
        .map(crate::download::sanitize_name)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| output_name_for_url(url, &id));
    // savePath 语义：存在的目录 / 以分隔符结尾 / 不带扩展名 → 目录 + 文件名；否则当完整文件路径。
    let save_path = match args
        .get("savePath")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(|s| s.trim_matches('"'))
        .filter(|s| !s.is_empty())
    {
        None => mgr.dir.join(&file_name),
        Some(raw) => {
            let p = PathBuf::from(raw);
            let looks_dir =
                p.is_dir() || raw.ends_with('/') || raw.ends_with('\\') || p.extension().is_none();
            if looks_dir {
                p.join(&file_name)
            } else {
                p
            }
        }
    };
    let save_path = external_task::unique_save_path(save_path, &mgr.reserved_paths());
    let file_name = save_path
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_string)
        .unwrap_or(file_name);
    let task = Task::new(id.clone(), url.to_string(), file_name, save_path.clone());
    mgr.insert(task.clone());
    drop(mgr);
    fluxhub::elog!(
        "[fluxdown] start id={id} url={url} out={}",
        save_path.display()
    );
    let t = task.clone();
    if let Err(e) = external_task::spawn_worker(&ENGINE, &id, move || {
        run_task(t, engines.external, engines.ffmpeg)
    }) {
        if let Ok(mut g) = manager().lock() {
            g.tasks.retain(|x| x.id != id);
        }
        return Err(e);
    }
    Ok(task_json(&task, &ENGINE))
}

/// `fluxdown_cancel { id }`：取消在途任务并清理半截输出。
pub fn cancel(args: &Value) -> Result<Value, String> {
    external_task::cancel(manager(), args, &ENGINE)
}

/// `fluxdown_list {}` → `{ tasks, dir }`（与直链下载同形，多 engine/pluginId 字段）。
pub fn list(_args: &Value) -> Result<Value, String> {
    external_task::list(manager(), &ENGINE)
}

/// `fluxdown_remove { id }`：移除已结束任务记录（不删文件）。
pub fn remove(args: &Value) -> Result<Value, String> {
    external_task::remove(manager(), args, &ENGINE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn run_task_ignores_pre_cancelled_task() {
        let dir = std::env::temp_dir().join(format!("fluxhub-fx-precancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("live.mp4");
        std::fs::write(&out, b"half").unwrap();
        let task = Task::new(
            "fx-precancel".into(),
            "http://127.0.0.1:1/live.m3u8".into(),
            "live.mp4".into(),
            out.clone(),
        );
        task.set_state(State::Cancelled);
        run_task(task.clone(), None, None);
        assert_eq!(task.state(), State::Cancelled);
        assert!(!out.exists(), "启动前已取消应清理半截输出");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn duration_and_output_name_parsing() {
        assert_eq!(
            parse_duration_us("  Duration: 00:01:02.50, start: 0.000000, bitrate: 100 kb/s"),
            Some(62_500_000)
        );
        assert_eq!(parse_duration_us("Duration: N/A, bitrate: N/A"), None);
        assert_eq!(
            output_name_for_url("http://h/live/abc.m3u8?token=1", "fx-0001"),
            "abc.mp4"
        );
        assert_eq!(
            output_name_for_url("http://h/stream", "fx-0002"),
            "stream.mp4"
        );
        assert_eq!(output_name_for_url("http://h/a/b.mp4", "fx-0003"), "b.mp4");
    }

    struct TestServer {
        addr: std::net::SocketAddr,
        stop: Arc<AtomicBool>,
    }

    impl TestServer {
        fn start(dir: PathBuf) -> Self {
            let l = TcpListener::bind("127.0.0.1:0").expect("bind");
            l.set_nonblocking(true).ok();
            let addr = l.local_addr().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let stop2 = stop.clone();
            std::thread::spawn(move || {
                while !stop2.load(Ordering::SeqCst) {
                    match l.accept() {
                        Ok((mut s, _)) => {
                            // Windows 上 accept 出的 socket 会继承监听端的非阻塞模式，
                            // 不显式切回阻塞会导致 read 立刻返回 WouldBlock、回 404。
                            let _ = s.set_nonblocking(false);
                            let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                            let mut buf = [0u8; 2048];
                            let n = s.read(&mut buf).unwrap_or(0);
                            let req = String::from_utf8_lossy(&buf[..n]).to_string();
                            let path = req
                                .lines()
                                .next()
                                .and_then(|l| l.split_whitespace().nth(1))
                                .unwrap_or("/");
                            let rel = path.trim_start_matches('/').split('?').next().unwrap_or("");
                            let file = dir.join(rel);
                            if file.is_file() {
                                let body = std::fs::read(&file).unwrap_or_default();
                                let ct = if rel.ends_with(".m3u8") {
                                    "application/vnd.apple.mpegurl"
                                } else {
                                    "video/mp2t"
                                };
                                let head = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    body.len()
                                );
                                let _ = s.write_all(head.as_bytes());
                                let _ = s.write_all(&body);
                            } else {
                                let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                        Err(_) => break,
                    }
                }
            });
            TestServer { addr, stop }
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn real_hls_download_with_local_ffmpeg_completes() {
        let Some(ff) = crate::relay::find_ffmpeg() else {
            eprintln!("跳过：本机没有 FFmpeg");
            return;
        };
        let dir = std::env::temp_dir().join(format!("fluxhub-fx-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 用 FFmpeg 生成 2 秒测试 HLS（mpeg2video + mp2，TS 分片，不依赖 libx264）。
        let gen = Command::new(&ff)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=160x120:rate=15",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=44100",
                "-t",
                "2",
                "-c:v",
                "mpeg2video",
                "-c:a",
                "mp2",
                "-b:v",
                "300k",
                "-f",
                "hls",
                "-hls_time",
                "1",
                "-hls_list_size",
                "0",
                "-hls_segment_filename",
            ])
            .arg(dir.join("seg%03d.ts"))
            .arg(dir.join("live.m3u8"))
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .expect("spawn ffmpeg");
        if !gen.status.success() || !dir.join("live.m3u8").is_file() {
            eprintln!(
                "跳过：FFmpeg 生成 HLS 失败：{}",
                String::from_utf8_lossy(&gen.stderr)
            );
            return;
        }
        let srv = TestServer::start(dir.clone());
        let url = format!("http://{}/live.m3u8", srv.addr);
        let out_dir = dir.join("out");
        let task =
            start(&json!({ "url": url, "savePath": out_dir.to_string_lossy() })).expect("start");
        let id = task["id"].as_str().unwrap().to_string();
        let save_path = PathBuf::from(task["savePath"].as_str().unwrap());
        let mut state = "queued".to_string();
        for _ in 0..400 {
            let list = list(&json!({})).unwrap();
            let t = list["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["id"] == id)
                .cloned()
                .unwrap();
            state = t["state"].as_str().unwrap_or("").to_string();
            if state == "done" || state == "failed" || state == "cancelled" {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(state, "done", "HLS 下载应当完成");
        let meta = std::fs::metadata(&save_path).expect("output exists");
        assert!(meta.len() > 1000, "输出文件不应为空：{} 字节", meta.len());
        let _ = remove(&json!({ "id": id }));
        drop(srv);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
