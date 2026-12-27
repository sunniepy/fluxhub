//! 崩溃上报的**装钩子**部分（S11 收口项 C）。
//!
//! 这里只做三件契约内核（`crash.rs`）做不了的事：装 panic hook、装致命信号处理器、
//! 维护心跳快照。所有格式化/脱敏/轮转都在 `crash.rs` 里，本文件不含业务逻辑。
//!
//! **信号处理器里只有 async-signal-safe 调用**：`open` / `write` / `close` /
//! `signal` / `raise` / `_exit`。JSON 在 `install()` 时按信号预生成好，处理器
//! 只把那段字节原样吐出去——崩溃时堆可能已经烂了，任何分配都可能二次崩溃。
//!
//! 于是信号记录必然是**残缺**的（没有主题、没有最近命令）。补齐发生在下次启动：
//! `session/current.json` 是心跳写下的最后已知状态，`crash::boot_notice` 会把
//! 两者合并。这也解释了为什么 pending 记录里 `occurred_at_ms` 可能是 0——
//! 处理器里不读时钟，启动时用文件 mtime 回填。

use serde_json::{json, Value};
use std::ffi::CString;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering};
use std::sync::Mutex;

use super::crash::{
    self, CommandRing, CrashKind, CrashRecord, SessionSnap, SCHEMA_VERSION, SIGNALS,
};
use crate::kernel::now_ms;

const VERSION: &str = env!("FLUXHUB_VERSION");

/// 心跳节流：命令是人工速率，但滚动/焦点连发时也不该每次写盘。
const FLUSH_INTERVAL_MS: u64 = 250;

static INSTALLED: AtomicBool = AtomicBool::new(false);
static RING: Mutex<Option<CommandRing>> = Mutex::new(None);
static THEME: Mutex<Option<String>> = Mutex::new(None);
static STARTED_MS: AtomicU64 = AtomicU64::new(0);
static LAST_FLUSH_MS: AtomicU64 = AtomicU64::new(0);

fn lock<T>(m: &'static Mutex<T>) -> std::sync::MutexGuard<'static, T> {
    // 崩溃路径不能因为别的线程 panic 时持有锁就跟着卡死。
    m.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// 预处理成 C 字符串。只可能因内嵌 NUL 失败——那时退化成空串，
/// 宁可少一条记录也不能在崩溃路径里 panic。
fn cstring(text: String) -> CString {
    CString::new(text).unwrap_or_else(|_| CString::new(String::new()).expect("空 CString"))
}

/// 装钩子 + 算上次是否崩过。返回给前端的 `crash.notice` 事件（没有则 `None`）。
///
/// 顺序不能换：先 `boot_notice`（它要读**上一次**的 session 心跳），再写本次心跳。
pub fn install() -> Option<Value> {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return None;
    }
    let state = crash::state_dir();
    let now = now_ms();
    STARTED_MS.store(now, Ordering::SeqCst);

    let notice = match crash::boot_notice(&state, now) {
        Some((record, report, similar)) => {
            crate::elog!(
                "[crash] 上次异常退出：{}（{} 条命令，同类 {} 次）",
                record.headline(),
                record.last_commands.len(),
                similar
            );
            Some(crash::notice_payload(&record, &report, similar, now))
        }
        None => None,
    };

    // 本次启动：清掉上次的「正常退出」标记，写下自己的心跳。
    crash::clear_clean_exit(&state);
    *lock(&RING) = Some(CommandRing::default());
    let _ = crash::write_session(&state, &session_snapshot(now));

    install_panic_hook(&state);
    install_signal_handlers(&state);
    install_graceful_handlers(&state);
    notice
}

/// 正常退出：打标记，下次启动才不会把这次当成 unclean exit。
pub fn mark_clean_exit() {
    let state = crash::state_dir();
    let _ = crash::write_session(&state, &session_snapshot(now_ms()));
    crash::mark_clean_exit(&state);
}

/// 记一条宿主命令。标签只留命令名 + 前 3 个参数名——参数值可能带路径/账号。
pub fn note_command(name: &str, args: &Value) {
    // 遥测类命令不算「用户动作」，记进来只会把真正的操作挤掉。
    if name.starts_with("perf.") || name.starts_with("boot.") {
        return;
    }
    let label = match args.as_object() {
        Some(map) if !map.is_empty() => {
            let keys: Vec<&str> = map.keys().take(3).map(|s| s.as_str()).collect();
            format!("{name}({})", keys.join(","))
        }
        _ => name.to_string(),
    };
    if let Some(ring) = lock(&RING).as_mut() {
        ring.push(&label);
    }
    if let Some(theme) = args.get("theme").and_then(Value::as_str) {
        *lock(&THEME) = Some(crash::redact(theme));
    }
    flush_session(false);
}

/// 当前主题（前端切主题时调）。主题进报告是为了复现「某个主题下才崩」。
pub fn note_theme(theme: &str) {
    *lock(&THEME) = Some(crash::redact(theme));
    flush_session(false);
}

fn session_snapshot(now: u64) -> SessionSnap {
    let started = STARTED_MS.load(Ordering::SeqCst);
    SessionSnap {
        pid: std::process::id(),
        version: VERSION.to_string(),
        theme: lock(&THEME).clone().unwrap_or_default(),
        started_at_ms: if started == 0 { now } else { started },
        last_commands: lock(&RING)
            .as_ref()
            .map(|r| r.snapshot())
            .unwrap_or_default(),
    }
}

fn flush_session(force: bool) {
    let now = now_ms();
    let last = LAST_FLUSH_MS.load(Ordering::SeqCst);
    if !force && now.saturating_sub(last) < FLUSH_INTERVAL_MS {
        return;
    }
    LAST_FLUSH_MS.store(now, Ordering::SeqCst);
    let _ = crash::write_session(&crash::state_dir(), &session_snapshot(now));
}

/// 把能拿到的上下文一次性填满（版本/平台/主题/最近命令）。
fn fill_context(record: &mut CrashRecord) {
    if record.version.is_empty() {
        record.version = VERSION.to_string();
    }
    if record.os.is_empty() {
        record.os = std::env::consts::OS.to_string();
    }
    if record.arch.is_empty() {
        record.arch = std::env::consts::ARCH.to_string();
    }
    if record.theme.is_empty() {
        record.theme = lock(&THEME).clone().unwrap_or_default();
    }
    if record.last_commands.is_empty() {
        record.last_commands = lock(&RING)
            .as_ref()
            .map(|r| r.snapshot())
            .unwrap_or_default();
    }
    let started = STARTED_MS.load(Ordering::SeqCst);
    if record.uptime_ms == 0 && started > 0 {
        record.uptime_ms = record.occurred_at_ms.saturating_sub(started);
    }
}

// ── panic hook ──────────────────────────────────────────────────────────

fn install_panic_hook(state: &std::path::Path) {
    let state = state.to_path_buf();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = panic_message(info);
        // 日志写失败不是应用崩溃。`eprintln!`/`println!` 在 stderr/stdout 断开时
        // panic（"failed printing to stderr: ... (os error 32)"），典型触发是把输出
        // 接给 `head`、或启动器提前关掉管道。把它记成一次崩溃，用户下次启动就会
        // 看到「上次没有正常退出 · 内部断言失败」——纯属自我制造的假告警
        // （2026-12-10 真机截图里就这么弹过）。这里跳过记录，但仍走原 hook 打栈。
        if is_logging_panic(&message) {
            crate::elog!("[crash] 忽略日志写失败引起的 panic：{message}");
            previous(info);
            return;
        }
        let now = now_ms();
        let mut record = CrashRecord::new(CrashKind::Panic, now, std::process::id());
        record.message = crash::redact(&message);
        record.location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_default();
        record.thread = std::thread::current()
            .name()
            .map(|s| s.to_string())
            .unwrap_or_else(|| "unnamed".into());
        fill_context(&mut record);
        match crash::write_pending(&state, &record) {
            Ok(path) => crate::elog!(
                "[crash] panic 已记录：{} → {}",
                record.headline(),
                path.display()
            ),
            Err(error) => crate::elog!("[crash] panic 记录写盘失败：{error}"),
        }
        // 原来的 hook 负责把栈打到 stderr，必须继续调用，否则排查体验退化。
        previous(info);
    }));
}

/// 这条 panic 消息是不是「日志写不出去」造成的（不是应用逻辑崩溃）。
///
/// std 的 `print_to` 在写失败时 panic，文案固定为
/// `failed printing to {stderr|stdout}: {err}`。
pub fn is_logging_panic(message: &str) -> bool {
    message.contains("failed printing to stderr") || message.contains("failed printing to stdout")
}

fn panic_message(info: &std::panic::PanicHookInfo<'_>) -> String {
    if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

// ── 信号处理器 ──────────────────────────────────────────────────────────

/// 一个信号对应的「崩溃瞬间要吐出去的字节」+ 落到哪个文件。
struct SignalPayload {
    sig: i32,
    path: CString,
    body: CString,
}

/// 指向 `Box<[SignalPayload; 4]>` 的首元素。只在 `install` 里写一次，
/// 之后处理器只读——用 `AtomicPtr` 而不是 `static mut`，读侧无数据竞争。
static PAYLOADS: AtomicPtr<SignalPayload> = AtomicPtr::new(std::ptr::null_mut());

fn install_signal_handlers(state: &std::path::Path) {
    let dir = crash::pending_dir(state);
    let _ = std::fs::create_dir_all(&dir);
    let pid = std::process::id();

    let mut payloads: Vec<SignalPayload> = Vec::with_capacity(SIGNALS.len());
    for (sig, name) in SIGNALS {
        // occurred_at_ms 留 0：处理器里不读时钟，启动时用文件 mtime 回填（见模块注释）。
        let body = json!({
            "schema_version": SCHEMA_VERSION,
            "kind": CrashKind::Signal.as_str(),
            "occurred_at_ms": 0,
            "pid": pid,
            "signal": sig,
            "signal_name": name,
            "message": format!("进程收到 {name} 信号终止（该记录只含最小信息，上下文在下次启动合并）"),
            "version": VERSION,
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
        })
        .to_string();
        // 文件名的时间位是 0，启动时按 mtime 回填；13 位定长保证字典序仍是时间序。
        let target = dir.join(crash::file_name(0, pid));
        payloads.push(SignalPayload {
            sig,
            path: cstring(target.to_string_lossy().into_owned()),
            body: cstring(body),
        });
    }
    let boxed: Box<[SignalPayload; 4]> = match payloads.try_into() {
        Ok(b) => Box::new(b),
        Err(_) => return,
    };
    PAYLOADS.store(Box::into_raw(boxed) as *mut SignalPayload, Ordering::SeqCst);

    for (sig, _) in SIGNALS {
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_fatal_signal as *const () as usize;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(sig, &action, std::ptr::null_mut());
        }
    }
}

/// 致命信号处理器。只用 async-signal-safe 调用：读原子指针 → open → write → raise。
extern "C" fn on_fatal_signal(sig: libc::c_int) {
    unsafe {
        let base = PAYLOADS.load(Ordering::SeqCst);
        if !base.is_null() {
            let mut index: Option<usize> = None;
            for i in 0..SIGNALS.len() {
                if (*base.add(i)).sig == sig {
                    index = Some(i);
                    break;
                }
            }
            if let Some(i) = index {
                let payload = &*base.add(i);
                let fd = libc::open(
                    payload.path.as_ptr(),
                    libc::O_CREAT | libc::O_WRONLY | libc::O_TRUNC,
                    0o600,
                );
                if fd >= 0 {
                    let bytes = payload.body.as_bytes();
                    libc::write(fd, bytes.as_ptr() as *const libc::c_void, bytes.len());
                    libc::close(fd);
                }
            }
        }
        // 恢复默认处置再重发：保留 core dump 与「128+信号」的退出码，
        // 调试器/parent 看到的行为与没装钩子时完全一致。
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
        libc::_exit(128 + sig);
    }
}

// ── 正常终止信号 ────────────────────────────────────────────────────────

/// 正常终止请求：不是崩溃。桌面会话注销、`systemctl stop`、`pkill` 都走这几个。
/// 不处理的话它们会落进「无记录的不正常退出」，用户每次被系统关掉都会看到
/// 一条假的「上次没有正常退出」——这是误报，比不报更伤信任。
const GRACEFUL_SIGNALS: [(i32, &str); 3] = [(15, "SIGTERM"), (2, "SIGINT"), (1, "SIGHUP")];

/// 预生成的「正常退出」标记路径，处理器里只读。
static CLEAN_EXIT_PATH: AtomicPtr<libc::c_char> = AtomicPtr::new(std::ptr::null_mut());

fn install_graceful_handlers(state: &std::path::Path) {
    let dir = crash::session_dir(state);
    let _ = std::fs::create_dir_all(&dir);
    let raw = CString::into_raw(cstring(
        crash::clean_exit_path(state).to_string_lossy().into_owned(),
    ));
    CLEAN_EXIT_PATH.store(raw as *mut libc::c_char, Ordering::SeqCst);

    for (sig, _) in GRACEFUL_SIGNALS {
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_graceful_signal as *const () as usize;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(sig, &action, std::ptr::null_mut());
        }
    }
}

/// 正常终止信号处理器：写「正常退出」标记 → 恢复默认处置 → 重发。
/// 只做 async-signal-safe 调用，且不写任何崩溃记录。
extern "C" fn on_graceful_signal(sig: libc::c_int) {
    unsafe {
        let p = CLEAN_EXIT_PATH.load(Ordering::SeqCst);
        if !p.is_null() {
            let fd = libc::open(p, libc::O_CREAT | libc::O_WRONLY | libc::O_TRUNC, 0o600);
            if fd >= 0 {
                let body = b"ok\n";
                libc::write(fd, body.as_ptr() as *const libc::c_void, body.len());
                libc::close(fd);
            }
        }
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
        libc::_exit(128 + sig);
    }
}

/// 给诊断与门禁用：本进程里真正装上的正常终止信号。
pub fn graceful_signals() -> Vec<i32> {
    GRACEFUL_SIGNALS.iter().map(|(sig, _)| *sig).collect()
}

/// 给诊断与门禁用：本进程里真正装上的信号集合。
pub fn installed_signals() -> Vec<i32> {
    SIGNALS.iter().map(|(sig, _)| *sig).collect()
}

/// 给门禁用：`install()` 是否已生效。
pub fn is_installed() -> bool {
    INSTALLED.load(Ordering::SeqCst)
}

/// 一次性把「上次崩溃」清空（诊断/测试用，正常路径不需要）。
pub fn reset_state() {
    let state = crash::state_dir();
    for dir in [
        crash::pending_dir(&state),
        crash::history_dir(&state),
        crash::session_dir(&state),
    ] {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}
