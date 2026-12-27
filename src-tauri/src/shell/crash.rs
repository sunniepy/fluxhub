//! 崩溃上报契约内核（S11 收口项 C）。
//!
//! 与 `chrono.rs`/`market.rs` 同构：**这里不装钩子、不碰信号、不碰全局状态**，
//! 只定义「一条崩溃记录长什么样、怎么脱敏、怎么去重、怎么轮转、怎么变成一句人话」。
//! 真正的 panic hook 与信号处理器在 `crash_hook.rs`——那段代码必须
//! async-signal-safe，什么都不能算，只能把**这里预先算好的 JSON 原样 write 出去**。
//!
//! 落盘布局（根目录见 [`state_dir`]）：
//!
//! ```text
//! crash/pending/crash-<13 位毫秒>-<pid>.json   还没告诉过用户的
//! crash/history/…                              已经弹过提示的（保留最近 10 条）
//! session/current.json                         心跳快照（版本 / 主题 / 最近命令）
//! session/clean-exit                           正常退出的标记（每次启动时删掉）
//! ```
//!
//! 为什么要有 pending/history 两档：崩溃瞬间写的那条记录必须是「最小可写」，
//! 里面没有版本以外的上下文；等下次启动再把 `session/current.json` 合并进来、
//! 变成一条完整记录，然后才进 history。合并只发生在启动路径，可以随便分配内存。

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};

/// 记录格式版本。读到不认识的版本一律当坏文件，不猜。
pub const SCHEMA_VERSION: u32 = 1;
/// 命令环形缓冲容量（记录「崩溃前最后 20 条」）。
pub const RING_CAP: usize = 20;
/// history 保留条数。
pub const KEEP_RECORDS: usize = 10;
/// 单条文本（消息 / 位置）上限，超出截断。崩溃信息里最容易被塞进长栈或整段
/// SQL，脱敏 + 截断是防止把用户数据写进报告的唯一保险。
pub const MAX_TEXT: usize = 240;
/// 同一条签名在这个窗口内视为「同一次故障」，只累加计数。
pub const DEDUPE_WINDOW_MS: u64 = 24 * 60 * 60 * 1000;

/// 会被接管的致命信号。顺序即 `crash_hook` 里处理器数组的顺序，两边必须一致
/// （`crash_gate` 有源码扫描锁这条）。
pub const SIGNALS: [(i32, &str); 4] = [
    (11, "SIGSEGV"),
    (6, "SIGABRT"),
    (7, "SIGBUS"),
    (4, "SIGILL"),
];

/// 信号名。未知信号回落成 `SIG<n>`，绝不 panic。
pub fn signal_name(sig: i32) -> String {
    match SIGNALS.iter().find(|(s, _)| *s == sig) {
        Some((_, name)) => (*name).to_string(),
        None => format!("SIG{sig}"),
    }
}

/// 崩溃种类。`as_str` 落盘用字符串而不是枚举序号——报告要能被人直接读。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashKind {
    /// Rust panic（可拿到 message / 位置 / 线程）。
    Panic,
    /// 致命信号（段错误、abort…）。
    Signal,
    /// 没留任何记录就没了（OOM kill、断电、`kill -9`）。
    UncleanExit,
}

impl CrashKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CrashKind::Panic => "panic",
            CrashKind::Signal => "signal",
            CrashKind::UncleanExit => "unclean_exit",
        }
    }

    pub fn parse(s: &str) -> Option<CrashKind> {
        match s {
            "panic" => Some(CrashKind::Panic),
            "signal" => Some(CrashKind::Signal),
            "unclean_exit" => Some(CrashKind::UncleanExit),
            _ => None,
        }
    }
}

/// 一条崩溃记录。字段全部可选（`#[serde(default)]`）——信号路径只能写出一小部分，
/// 合并前它就是残缺的；残缺不能等于解析失败。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CrashRecord {
    pub schema_version: u32,
    /// [`CrashKind`] 的字符串形式。
    pub kind: String,
    /// 崩溃发生时刻（毫秒）。信号路径用文件 mtime 回填。
    pub occurred_at_ms: u64,
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal_name: Option<String>,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub thread: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub theme: String,
    #[serde(default)]
    pub uptime_ms: u64,
    #[serde(default)]
    pub last_commands: Vec<String>,
}

impl CrashRecord {
    pub fn new(kind: CrashKind, occurred_at_ms: u64, pid: u32) -> CrashRecord {
        CrashRecord {
            schema_version: SCHEMA_VERSION,
            kind: kind.as_str().to_string(),
            occurred_at_ms,
            pid,
            ..CrashRecord::default()
        }
    }

    pub fn kind_enum(&self) -> Option<CrashKind> {
        CrashKind::parse(&self.kind)
    }

    /// 单行标题：`SIGSEGV · crash.rs:120 · 0.6.0`。给日志和报告头用。
    pub fn headline(&self) -> String {
        let mut parts = vec![self.kind.clone()];
        if let Some(name) = &self.signal_name {
            parts.push(name.clone());
        }
        if !self.location.is_empty() {
            parts.push(basename(&self.location));
        }
        if !self.version.is_empty() {
            parts.push(self.version.clone());
        }
        parts.join(" · ")
    }
}

/// 心跳快照：进程活着时不断覆盖写，崩溃后就是「最后已知状态」。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionSnap {
    pub pid: u32,
    pub version: String,
    pub theme: String,
    pub started_at_ms: u64,
    pub last_commands: Vec<String>,
}

// ── 脱敏 ────────────────────────────────────────────────────────────────

/// 把一段任意文本洗成「能进报告」的形状：
/// 路径只留文件名（不暴露 `/home/<用户名>` 与片库目录）、换行压平、超长截断。
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(MAX_TEXT));
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&strip_path(word));
        if out.len() >= MAX_TEXT {
            break;
        }
    }
    truncate(&out, MAX_TEXT)
}

/// 路径只保留最后一段：`/home/amy/Movies/a.mkv` → `a.mkv`，
/// `src-tauri/src/shell/crash.rs:42:9` → `crash.rs:42:9`。
fn strip_path(word: &str) -> String {
    if !word.contains('/') && !word.contains('\\') {
        return word.to_string();
    }
    match word.rsplit(['/', '\\']).find(|seg| !seg.is_empty()) {
        Some(seg) => seg.to_string(),
        None => word.to_string(),
    }
}

/// 取路径的文件名部分（不触碰文件系统，纯字符串）。
pub fn basename(path: &str) -> String {
    strip_path(path.trim())
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

// ── 命令环 ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
struct RingItem {
    label: String,
    count: u32,
}

/// 「崩溃前最后 N 条命令」的环形缓冲。连续重复折叠成 `label ×N`——
/// 用户按住方向键刷 200 次 `focus_move` 时，报告里应该是 1 行而不是 20 行。
#[derive(Debug, Clone)]
pub struct CommandRing {
    items: VecDeque<RingItem>,
    cap: usize,
}

impl Default for CommandRing {
    fn default() -> Self {
        CommandRing::with_cap(RING_CAP)
    }
}

impl CommandRing {
    pub fn with_cap(cap: usize) -> CommandRing {
        CommandRing {
            items: VecDeque::with_capacity(cap.max(1)),
            cap: cap.max(1),
        }
    }

    pub fn push(&mut self, label: &str) {
        let label = redact(label);
        if let Some(last) = self.items.back_mut() {
            if last.label == label {
                last.count = last.count.saturating_add(1);
                return;
            }
        }
        if self.items.len() == self.cap {
            self.items.pop_front();
        }
        self.items.push_back(RingItem { label, count: 1 });
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 旧 → 新的快照，可直接塞进 JSON。
    pub fn snapshot(&self) -> Vec<String> {
        self.items
            .iter()
            .map(|it| {
                if it.count > 1 {
                    format!("{} ×{}", it.label, it.count)
                } else {
                    it.label.clone()
                }
            })
            .collect()
    }
}

// ── 签名 / 去重 ─────────────────────────────────────────────────────────

/// 同一故障的指纹：种类 + 信号 + 位置 + 消息（脱敏后）。
pub fn signature(record: &CrashRecord) -> String {
    let core = format!(
        "{}|{}|{}|{}",
        record.kind,
        record.signal_name.as_deref().unwrap_or("-"),
        basename(&record.location),
        redact(&record.message)
    );
    format!("{core}#{:08x}", fnv1a(core.as_bytes()) as u32)
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// 在 `records` 里数「同签名且发生在窗口内」的条数（含自己）。
pub fn count_similar(records: &[CrashRecord], sig: &str, now_ms: u64, within_ms: u64) -> usize {
    records
        .iter()
        .filter(|r| signature(r) == sig)
        .filter(|r| now_ms.saturating_sub(r.occurred_at_ms) <= within_ms)
        .count()
}

// ── 文件名 / 轮转 ───────────────────────────────────────────────────────

/// `crash-<13 位毫秒>-<pid>.json`。毫秒**定长补零**，所以字典序 == 时间序，
/// `prune` 不需要再解析（这里仍然解析，是为了抓 3 位/10 位的坏名字）。
pub fn file_name(occurred_at_ms: u64, pid: u32) -> String {
    format!("crash-{occurred_at_ms:013}-{pid}.json")
}

pub fn parse_file_name(name: &str) -> Option<(u64, u32)> {
    let rest = name.strip_prefix("crash-")?.strip_suffix(".json")?;
    let (ms, pid) = rest.split_once('-')?;
    if ms.len() != 13 || !ms.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((ms.parse().ok()?, pid.parse().ok()?))
}

/// history 轮转：保留最新 `keep` 条，返回 `(保留, 删除)`，都按新→旧排序。
pub fn rotate(names: &[String], keep: usize) -> (Vec<String>, Vec<String>) {
    let mut dated: Vec<(u64, &String)> = names
        .iter()
        .filter_map(|n| parse_file_name(n).map(|(ms, _)| (ms, n)))
        .collect();
    // 认不出名字的文件（.corrupt、手工放的）一律排最后并优先删。
    let mut junk: Vec<&String> = names
        .iter()
        .filter(|n| parse_file_name(n).is_none())
        .collect();
    dated.sort_by(|a, b| b.0.cmp(&a.0));
    junk.sort();
    let mut kept: Vec<String> = Vec::new();
    let mut removed: Vec<String> = Vec::new();
    for (i, (_, name)) in dated.iter().enumerate() {
        if i < keep {
            kept.push((*name).clone());
        } else {
            removed.push((*name).clone());
        }
    }
    removed.extend(junk.into_iter().cloned());
    (kept, removed)
}

// ── 人话 ────────────────────────────────────────────────────────────────

/// 相对时间。故意用中文口语，因为这句话会原样出现在界面上。
pub fn age_text(now_ms: u64, then_ms: u64) -> String {
    let delta = now_ms.saturating_sub(then_ms);
    let minutes = delta / 60_000;
    if minutes == 0 {
        "刚刚".to_string()
    } else if minutes < 60 {
        format!("{minutes} 分钟前")
    } else if minutes < 60 * 24 {
        format!("{} 小时前", minutes / 60)
    } else {
        format!("{} 天前", minutes / (60 * 24))
    }
}

/// 一句话总结（界面横幅的正文）。标题固定是「上次没有正常退出」，
/// 所以这里只讲**为什么**，不重复标题；panic 的原始消息是定位问题最关键的一条，
/// 直接带上（已脱敏）。
pub fn summary(record: &CrashRecord, now_ms: u64) -> String {
    let what = match record.kind_enum() {
        Some(CrashKind::Signal) => format!(
            "收到 {} 信号",
            record.signal_name.as_deref().unwrap_or("未知")
        ),
        Some(CrashKind::Panic) => {
            if record.message.is_empty() {
                "内部断言失败".to_string()
            } else {
                format!("内部断言失败：{}", record.message)
            }
        }
        _ => "进程被强制结束或断电，没有留下崩溃记录".to_string(),
    };
    let mut tail = Vec::new();
    if !record.version.is_empty() {
        tail.push(format!("v{}", record.version));
    }
    tail.push(age_text(now_ms, record.occurred_at_ms));
    format!("{what}（{}）", tail.join(" · "))
}

/// 送给前端的原生事件。前端只认 `topic`，其余字段用于渲染。
pub fn notice_payload(record: &CrashRecord, report: &Path, similar: usize, now_ms: u64) -> Value {
    json!({
        "topic": "crash.notice",
        "payload": {
            "summary": summary(record, now_ms),
            "headline": record.headline(),
            "kind": record.kind,
            "signal": record.signal_name,
            "version": record.version,
            "age": age_text(now_ms, record.occurred_at_ms),
            "occurred_at_ms": record.occurred_at_ms,
            "commands": record.last_commands.len(),
            "similar": similar,
            "report": basename(&report.to_string_lossy()),
        }
    })
}

// ── 磁盘布局 ────────────────────────────────────────────────────────────

/// 状态根目录：`FLUXHUB_STATE_DIR` > `%LOCALAPPDATA%\fluxhub`（Windows）
/// > `XDG_STATE_HOME/fluxhub` > `~/.local/state/fluxhub` > `<tmp>/fluxhub-state`。
///
/// Windows 没有 `HOME`，早先只能落到 `%TEMP%`：多用户共享、磁盘清理会顺手删掉，
/// 崩溃记录和会话状态都会丢。`%LOCALAPPDATA%` 是用户级、卸载可清理的正确位置。
pub fn state_dir() -> PathBuf {
    if let Some(v) = std::env::var_os("FLUXHUB_STATE_DIR") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    #[cfg(windows)]
    if let Some(v) = std::env::var_os("LOCALAPPDATA") {
        if !v.is_empty() {
            return PathBuf::from(v).join("fluxhub");
        }
    }
    if let Some(v) = std::env::var_os("XDG_STATE_HOME") {
        if !v.is_empty() {
            return PathBuf::from(v).join("fluxhub");
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home).join(".local/state/fluxhub");
        }
    }
    std::env::temp_dir().join("fluxhub-state")
}

pub fn crash_dir(state: &Path) -> PathBuf {
    state.join("crash")
}
pub fn pending_dir(state: &Path) -> PathBuf {
    crash_dir(state).join("pending")
}
pub fn history_dir(state: &Path) -> PathBuf {
    crash_dir(state).join("history")
}
pub fn session_dir(state: &Path) -> PathBuf {
    state.join("session")
}
pub fn session_path(state: &Path) -> PathBuf {
    session_dir(state).join("current.json")
}
pub fn clean_exit_path(state: &Path) -> PathBuf {
    session_dir(state).join("clean-exit")
}

/// 写一条 pending 记录。返回落盘路径（信号路径不用它，走 C 风格 fd）。
pub fn write_pending(state: &Path, record: &CrashRecord) -> io::Result<PathBuf> {
    let dir = pending_dir(state);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(file_name(record.occurred_at_ms, record.pid));
    std::fs::write(&path, serde_json::to_vec(record)?)?;
    Ok(path)
}

/// 解析一条记录文件；坏文件返回 `None`，绝不 panic（半截 JSON 是崩溃场景的常态）。
///
/// 读出来**再脱敏一遍**：写盘侧已经洗过，但文件可能来自旧版本、手工构造或
/// 第三方拷贝，报告的唯一出口在这里，不能默认内容可信。
pub fn read_record(path: &Path) -> Option<CrashRecord> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut record: CrashRecord = serde_json::from_str(&text).ok()?;
    if record.schema_version != SCHEMA_VERSION {
        return None;
    }
    record.message = redact(&record.message);
    record.location = redact(&record.location);
    record.thread = redact(&record.thread);
    record.theme = redact(&record.theme);
    record.last_commands = record.last_commands.iter().map(|c| redact(c)).collect();
    Some(record)
}

/// 扫 pending 目录，按新→旧返回。解析不了的文件改名为 `.corrupt` 留在原地
/// （不删除——那可能是唯一线索），不参与后续逻辑。
///
/// 信号路径写出的记录 `occurred_at_ms == 0`（处理器里不读时钟），这里用文件
/// mtime 回填，并**顺手把文件名改成真实时间**——否则按名字排序时它会被当成
/// 最旧的一条，轮转第一步就被删掉。
pub fn scan_pending(state: &Path) -> Vec<(PathBuf, CrashRecord)> {
    let dir = pending_dir(state);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out: Vec<(PathBuf, CrashRecord)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.ends_with(".json") {
            continue;
        }
        let Some(mut record) = read_record(&path) else {
            let _ = std::fs::rename(&path, path.with_extension("json.corrupt"));
            continue;
        };
        let mut path = path;
        if record.occurred_at_ms == 0 {
            record.occurred_at_ms = mtime_ms(&path).unwrap_or(0);
            if record.occurred_at_ms > 0 {
                let target = path.with_file_name(file_name(record.occurred_at_ms, record.pid));
                if std::fs::rename(&path, &target).is_ok() {
                    path = target;
                }
                // 名字改了、内容也得跟上：否则用户打开报告看到的还是 0。
                if let Ok(bytes) = serde_json::to_vec(&record) {
                    let _ = std::fs::write(&path, bytes);
                }
            }
        }
        out.push((path, record));
    }
    out.sort_by(|a, b| b.1.occurred_at_ms.cmp(&a.1.occurred_at_ms));
    out
}

fn mtime_ms(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let since = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(since.as_millis() as u64)
}

/// 把 pending 全部搬进 history（保留最近 `keep` 条），返回最新那条及其**落定后的**
/// 路径。搬走 = 已经告诉过用户，下次启动不再重复弹。
pub fn promote_pending(state: &Path, keep: usize) -> Option<(CrashRecord, PathBuf)> {
    let pending = scan_pending(state);
    let (newest_record, newest_pending) = pending.first().map(|(p, r)| (r.clone(), p.clone()))?;
    let history = history_dir(state);
    let _ = std::fs::create_dir_all(&history);
    let mut newest_target = None;
    for (path, _) in &pending {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let target = unique_in(&history, &name);
        if *path == newest_pending {
            newest_target = Some(target.clone());
        }
        let _ = std::fs::rename(path, target);
    }
    prune_history(state, keep);
    let target = newest_target.filter(|p| p.exists()).unwrap_or_else(|| {
        history.join(file_name(newest_record.occurred_at_ms, newest_record.pid))
    });
    Some((newest_record, target))
}

/// 目标目录里重名时加 `-1`、`-2` 后缀（同一毫秒同 pid 理论上不会撞，但别信）。
fn unique_in(dir: &Path, name: &str) -> PathBuf {
    let mut target = dir.join(name);
    let mut n = 1;
    while target.exists() {
        let base = name.strip_suffix(".json").unwrap_or(name);
        target = dir.join(format!("{base}-{n}.json"));
        n += 1;
        if n > 99 {
            break;
        }
    }
    target
}

/// 写一条完整记录进 history（合并后回写用），返回落定路径。
pub fn write_history(state: &Path, record: &CrashRecord) -> PathBuf {
    let dir = history_dir(state);
    let _ = std::fs::create_dir_all(&dir);
    let path = unique_in(&dir, &file_name(record.occurred_at_ms, record.pid));
    let _ = std::fs::write(&path, serde_json::to_vec(record).unwrap_or_default());
    path
}

/// history 轮转，返回删掉的条数。
pub fn prune_history(state: &Path, keep: usize) -> usize {
    let dir = history_dir(state);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return 0;
    };
    let names: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".json") || n.ends_with(".corrupt"))
        .collect();
    let (_, removed) = rotate(&names, keep);
    for name in &removed {
        let _ = std::fs::remove_file(dir.join(name));
    }
    removed.len()
}

pub fn history_records(state: &Path) -> Vec<CrashRecord> {
    let dir = history_dir(state);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out: Vec<CrashRecord> = entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
        .filter_map(|e| read_record(&e.path()))
        .collect();
    out.sort_by(|a, b| b.occurred_at_ms.cmp(&a.occurred_at_ms));
    out
}

pub fn write_session(state: &Path, snap: &SessionSnap) -> io::Result<()> {
    let dir = session_dir(state);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(session_path(state), serde_json::to_vec(snap)?)
}

pub fn read_session(state: &Path) -> Option<SessionSnap> {
    let text = std::fs::read_to_string(session_path(state)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn mark_clean_exit(state: &Path) {
    let dir = session_dir(state);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(clean_exit_path(state), b"ok\n");
}

pub fn has_clean_exit(state: &Path) -> bool {
    clean_exit_path(state).exists()
}

pub fn clear_clean_exit(state: &Path) {
    let _ = std::fs::remove_file(clean_exit_path(state));
}

/// 启动时算「上次是不是崩了」。**必须在写本次 session 之前调用**——
/// 它要读的 `session/current.json` 还是上一次的。
///
/// 三种来源按优先级：
/// 1. pending 里有记录（panic / 信号都先落 pending）→ 合并上次 session 上下文；
/// 2. 没有 pending 但有 session 且没有 clean-exit → 连信号都没来得及（`kill -9`、OOM）；
/// 3. 其它 → 上次是正常退出的，返回 `None`。
pub fn boot_notice(state: &Path, now_ms: u64) -> Option<(CrashRecord, PathBuf, usize)> {
    let snap = read_session(state);
    let clean = has_clean_exit(state);

    if let Some((mut record, report)) = promote_pending(state, KEEP_RECORDS) {
        if let Some(snap) = &snap {
            merge_session(&mut record, snap);
        }
        // 现场已经认领：心跳快照用掉了就删掉。留着会让下一次启动把同一次死亡
        // 再当成一次「没留记录的不正常退出」重复上报。
        let _ = std::fs::remove_file(session_path(state));
        // 合并后的记录必须回写：报告文件本身要是完整的，用户/我们打开看到的
        // 不能还是一条缺上下文的最小记录。
        let _ = std::fs::remove_file(&report);
        let report = write_history(state, &record);
        prune_history(state, KEEP_RECORDS);
        let sig = signature(&record);
        let similar = count_similar(&history_records(state), &sig, now_ms, DEDUPE_WINDOW_MS);
        return Some((record, report, similar));
    }

    if let Some(snap) = snap {
        if !clean {
            // 没有更准的时间，就用「发现它的这一刻」。
            let mut record = CrashRecord::new(CrashKind::UncleanExit, now_ms, snap.pid);
            record.message = "进程未写出任何崩溃记录就结束（可能是被强杀或断电）".to_string();
            merge_session(&mut record, &snap);
            let name = file_name(record.occurred_at_ms, record.pid);
            let dir = history_dir(state);
            let _ = std::fs::create_dir_all(&dir);
            let path = unique_in(&dir, &name);
            let _ = std::fs::write(&path, serde_json::to_vec(&record).unwrap_or_default());
            // 认过账就清掉，否则每次启动都会重复报同一次。
            let _ = std::fs::remove_file(session_path(state));
            prune_history(state, KEEP_RECORDS);
            let sig = signature(&record);
            let similar = count_similar(&history_records(state), &sig, now_ms, DEDUPE_WINDOW_MS);
            return Some((record, path, similar));
        }
    }
    None
}

/// 信号/panic 路径写不出上下文，用上次心跳补齐。
fn merge_session(record: &mut CrashRecord, snap: &SessionSnap) {
    if record.version.is_empty() {
        record.version = snap.version.clone();
    }
    if record.theme.is_empty() {
        record.theme = snap.theme.clone();
    }
    if record.last_commands.is_empty() {
        record.last_commands = snap.last_commands.clone();
    }
    if record.uptime_ms == 0 && snap.started_at_ms > 0 && record.occurred_at_ms > snap.started_at_ms
    {
        record.uptime_ms = record.occurred_at_ms - snap.started_at_ms;
    }
    if record.pid == 0 {
        record.pid = snap.pid;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_sort_lexicographically_by_time() {
        let a = file_name(1_700_000_000_000, 7);
        let b = file_name(1_700_000_000_001, 7);
        assert!(a < b, "{a} 应排在 {b} 之前");
        assert_eq!(parse_file_name(&a), Some((1_700_000_000_000, 7)));
        assert_eq!(
            parse_file_name("crash-17000000000-7.json"),
            None,
            "位数不足要拒绝"
        );
        assert_eq!(parse_file_name("nope.json"), None);
    }

    #[test]
    fn redact_strips_directories_but_keeps_file_names() {
        let text = "failed to open /home/amy/Movies/private.mkv while probing";
        let out = redact(text);
        assert!(out.contains("private.mkv"));
        assert!(!out.contains("/home/amy"), "目录必须被剥掉：{out}");
        assert!(!out.contains('/'), "不能残留路径分隔符：{out}");
    }

    #[test]
    fn redact_truncates_and_flattens_newlines() {
        let long = format!("第一行\n第二行 {}", "x".repeat(400));
        let out = redact(&long);
        assert!(!out.contains('\n'));
        assert!(out.chars().count() <= MAX_TEXT + 1);
        assert!(out.ends_with('…'));
    }
}
