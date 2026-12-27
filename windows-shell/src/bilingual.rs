//! 实时双语字幕（路线 1）：把当前视频的字幕轨取出来预翻译，生成「原文 + 译文」
//! 双语 ASS 注入 mpv（`sub-add … select`），每译完一批原子改写文件并 `sub-reload`，
//! 由 mpv/libass 原生渲染叠加在画面上（全屏/缩放/截屏天然跟随）。
//!
//! 取源两条路：
//! - 外挂字幕轨（同名自动加载或 `sub-add`）：`external-filename` 直接读磁盘文本；
//! - 内嵌文本字幕轨：用本机 FFmpeg 抽出第 N 条字幕流（`-map 0:s:N -f srt`）；
//!   图形字幕（PGS/VobSub）抽不出文本，如实报错不伪造。
//!
//! 时间轴来自内核 `subtitle_query`（`parse_auto` + 本地词典），在线翻译走
//! `translate_online`（com.acme.translate 的云端配置）。每批 12 句、首批 4 句，
//! 按播放位置优先译当前与即将出现的句子；批量回复失败先逐句兜底，网络确实不通
//! 才如实降级（`phase=degraded`，保留原文），绝不伪造译文。

use fluxhub::shell::host_api::{self, HostShell};
use serde_json::{json, Value};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::AppHandle;

use crate::engine::{emit, Snapshot, TrackInfo};
use crate::player;
use crate::util::CREATE_NO_WINDOW;

/// 双语字幕状态事件：`player:bilingual`，payload 是下面 [`status`] 同形对象。
pub const TOPIC: &str = "player:bilingual";
/// 注入轨标题（`sub-add` 第四参；`sub-reload` 后 mpv 会把它换成文件名，故识别一律走路径）。
pub const TRACK_TITLE: &str = "双语字幕";
const ASS_FILE_NAME: &str = "双语字幕.ass";
/// 首批只译 4 句：让正在看的那一句最快拿到译文；之后每批 12 句。
const CHUNK_FIRST: usize = 4;
const CHUNK: usize = 12;

#[derive(Debug, Clone)]
struct Cue {
    start_ms: i64,
    end_ms: i64,
    original: String,
    translated: Option<String>,
}

struct Job {
    #[allow(dead_code)]
    gen: u64,
    stop: Arc<AtomicBool>,
    ass: PathBuf,
    track_id: Arc<AtomicI64>,
    /// 开启双语前选中的字幕轨 id（0 = 当时字幕关）；关闭时恢复。
    prev_sid: i64,
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);
// D1：代次不再自建，统一读 `live_state::LIVE_GEN`（与 router / 未来 live_bilingual 同源）。
static STATUS: Mutex<Value> = Mutex::new(Value::Null);

fn off_status() -> Value {
    json!({ "on": false, "phase": "off", "total": 0, "translated": 0 })
}

/// 当前双语字幕状态（未开启时 `{on:false,...}`）。
pub fn status() -> Value {
    let cur = STATUS.lock().map(|v| v.clone()).unwrap_or(Value::Null);
    if cur.is_null() {
        off_status()
    } else {
        cur
    }
}

fn publish(app: Option<&AppHandle>, v: Value) {
    if let Ok(mut s) = STATUS.lock() {
        *s = v.clone();
    }
    if let Some(a) = app {
        emit(a, TOPIC, v);
    }
}

fn ass_dir() -> PathBuf {
    fluxhub::shell::crash::state_dir().join("bilingual")
}

pub(crate) fn send_ipc(pipe: &Arc<Mutex<File>>, cmd: Value) -> Result<(), String> {
    let mut guard = pipe.lock().map_err(|_| "mpv IPC 锁已污染".to_string())?;
    let line = format!("{cmd}\n");
    guard
        .write_all(line.as_bytes())
        .and_then(|_| guard.flush())
        .map_err(|e| format!("写 mpv IPC 失败：{e}"))
}

fn is_own_track(t: &TrackInfo) -> bool {
    Path::new(&t.external_filename)
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n == ASS_FILE_NAME)
        .unwrap_or(false)
}

fn eq_path(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/* ---------------- 文本解码（UTF-8 优先，非 UTF-8 按系统 ANSI 代码页兜底） ---------------- */

#[cfg(windows)]
fn decode_ansi(raw: &[u8]) -> Option<String> {
    use windows_sys::Win32::Globalization::{MultiByteToWideChar, CP_ACP};
    let len = i32::try_from(raw.len()).ok()?;
    if len == 0 {
        return Some(String::new());
    }
    let n = unsafe { MultiByteToWideChar(CP_ACP, 0, raw.as_ptr(), len, std::ptr::null_mut(), 0) };
    if n <= 0 {
        return None;
    }
    let mut buf = vec![0u16; n as usize];
    let m = unsafe { MultiByteToWideChar(CP_ACP, 0, raw.as_ptr(), len, buf.as_mut_ptr(), n) };
    if m <= 0 {
        return None;
    }
    buf.truncate(m as usize);
    Some(String::from_utf16_lossy(&buf))
}

/// 解码字幕字节：剥 UTF-8 BOM；UTF-8 失败时 Windows 下按 ANSI（中文系统即 GBK）再试，
/// 仍失败才 lossy——中文外挂字幕大量是 GBK，直接 lossy 会把原文与译文一起弄花。
fn decode_text(raw: &[u8]) -> String {
    let raw = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_string();
    }
    #[cfg(windows)]
    if let Some(s) = decode_ansi(raw) {
        return s;
    }
    String::from_utf8_lossy(raw).to_string()
}

/* ---------------- 语言判定 ---------------- */

/// 中日韩表意文字占比是否过半（只在字幕轨 lang 缺失时用于猜方向）。
fn cjk_heavy(text: &str) -> bool {
    let mut cjk = 0usize;
    let mut letters = 0usize;
    for ch in text.chars() {
        if ch.is_alphabetic() {
            letters += 1;
            if ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
                cjk += 1;
            }
        }
    }
    letters >= 8 && cjk * 2 >= letters
}

fn pick_lang(track_lang: &str, text: &str) -> (&'static str, &'static str) {
    let lang = track_lang.to_ascii_lowercase();
    if lang.starts_with("zh") {
        return ("zh", "en");
    }
    if !lang.is_empty() && lang != "und" {
        return ("en", "zh");
    }
    if cjk_heavy(text) {
        ("zh", "en")
    } else {
        ("en", "zh")
    }
}

/* ---------------- ASS 生成 ---------------- */

pub(crate) fn ass_time(ms: i64) -> String {
    let ms = ms.max(0);
    let cs = (ms / 10) % 100;
    let s = (ms / 1000) % 60;
    let m = (ms / 60_000) % 60;
    let h = ms / 3_600_000;
    format!("{h}:{m:02}:{s:02}.{cs:02}")
}

/// ASS 对白文本转义：换行 → `\N`；花括号是覆盖标签块、反斜杠是转义引导符，
/// 用全角字符替换（比依赖 libass 未文档化转义更稳），正常英文/中文不受影响。
pub(crate) fn ass_escape(text: &str) -> String {
    let cleaned = text.replace('\r', "");
    let mut out = String::new();
    for (i, line) in cleaned.split('\n').enumerate() {
        if i > 0 {
            out.push_str("\\N");
        }
        for ch in line.chars() {
            match ch {
                '{' => out.push('｛'),
                '}' => out.push('｝'),
                '\\' => out.push('＼'),
                _ => out.push(ch),
            }
        }
    }
    out.trim().to_string()
}

pub(crate) const ASS_HEADER: &str = "\
[Script Info]
Title: FluxHub Bilingual
ScriptType: v4.00+
PlayResX: 1920
PlayResY: 1080
WrapStyle: 0
ScaledBorderAndShadow: yes

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Bi,Microsoft YaHei,46,&H00FFFFFF,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,3,1,2,60,60,48,1
Style: Small,Microsoft YaHei,34,&H00D6D6D6,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,2,1,2,60,60,48,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
";

/// 生成整份双语 ASS：有译文的句子 = 小号灰原文（上）+ 大号白译文（下）；
/// 未译到的句子先按大号白原文显示（与原本单语无异），译到后再换成双语样式。
fn render_ass(cues: &[Cue]) -> String {
    let mut out = String::from(ASS_HEADER);
    for c in cues {
        let orig = ass_escape(&c.original);
        let tr = c.translated.as_deref().map(ass_escape).unwrap_or_default();
        let body = if tr.is_empty() || tr == orig {
            format!("{{\\rBi}}{orig}")
        } else {
            format!("{{\\rSmall}}{orig}{{\\rBi}}\\N{tr}")
        };
        out.push_str(&format!(
            "Dialogue: 0,{},{},Bi,,0,0,0,,{}\n",
            ass_time(c.start_ms),
            ass_time(c.end_ms),
            body
        ));
    }
    out
}

fn write_ass(path: &Path, cues: &[Cue]) -> std::io::Result<()> {
    // 原子替换：先写同目录临时文件再 rename，避免 libass 读到写了一半的文件。
    let tmp = path.with_extension("ass.tmp");
    std::fs::write(&tmp, render_ass(cues).as_bytes())?;
    std::fs::rename(&tmp, path)
}

/* ---------------- 翻译调度 ---------------- */

/// 选下一批要译的句子（按索引）：优先当前播放位置及其后未译的连续块；
/// 后面都译完了再回头补前面的。空原文（纯音效标记等）直接跳过。
fn pick_chunk(cues: &[Cue], pos_ms: i64, max: usize) -> Vec<usize> {
    let pending = |i: &usize| {
        cues.get(*i)
            .map(|c| c.translated.is_none())
            .unwrap_or(false)
    };
    let cur = cues
        .iter()
        .position(|c| c.end_ms > pos_ms)
        .unwrap_or(cues.len());
    let start = match (cur..cues.len()).find(|i| pending(i)) {
        Some(i) => i,
        None => match (0..cues.len()).find(|i| pending(i)) {
            Some(i) => i,
            None => return Vec::new(),
        },
    };
    let mut out = Vec::new();
    let mut i = start;
    while i < cues.len() && out.len() < max {
        if pending(&i) {
            out.push(i);
        }
        i += 1;
    }
    out
}

fn cues_from_reply(result: &Value) -> Option<Vec<Cue>> {
    let arr = result.get("cues")?.as_array()?;
    let mut cues = Vec::with_capacity(arr.len());
    for c in arr {
        let start_ms = c.get("start_ms")?.as_i64()?;
        let end_ms = c.get("end_ms")?.as_i64()?;
        let original = c
            .get("original")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let translated = c
            .get("translated")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        cues.push(Cue {
            start_ms,
            end_ms,
            original,
            translated,
        });
    }
    Some(cues)
}

/* ---------------- 取源 ---------------- */

/// 用本机 FFmpeg 把视频第 `ord` 条字幕流（0 起）抽成 SRT 文本。
fn extract_embedded(media: &Path, ord: usize, dst: &Path) -> Result<(), String> {
    let ff =
        crate::relay::find_ffmpeg().ok_or_else(|| "未找到 FFmpeg，无法提取内嵌字幕".to_string())?;
    let mut cmd = std::process::Command::new(&ff);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(media)
        .args(["-map", &format!("0:s:{ord}"), "-f", "srt"])
        .arg(dst)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().map_err(|e| format!("启动 FFmpeg 失败：{e}"))?;
    if !out.status.success() || !dst.is_file() {
        let _ = std::fs::remove_file(dst);
        let err = String::from_utf8_lossy(&out.stderr);
        let brief: String = err.trim().chars().take(160).collect();
        return Err(format!(
            "内嵌字幕提取失败（图形字幕 PGS/VobSub 不支持双语）：{brief}"
        ));
    }
    Ok(())
}

/* ---------------- 开关 ---------------- */

pub fn toggle(app: &AppHandle, args: &Value) -> Result<Value, String> {
    let on = args.get("value").and_then(Value::as_bool).unwrap_or(false);
    if on {
        enable(app)
    } else {
        disable(app, true);
        Ok(status())
    }
}

pub fn enable(app: &AppHandle) -> Result<Value, String> {
    if JOB.lock().map(|g| g.is_some()).unwrap_or(false) {
        return Ok(status());
    }
    let ctx = player::bilingual_ctx().ok_or_else(|| "player not running".to_string())?;
    let cfg = crate::translate_online::ready_cfg().ok_or_else(|| {
        "在线翻译未就绪：请先在插件市场启用「双语翻译」并配置接口地址".to_string()
    })?;

    let (tracks, prev_sid) = {
        let s = ctx
            .snapshot
            .lock()
            .map_err(|_| "player snapshot 锁已污染".to_string())?;
        let prev = s
            .tracks
            .iter()
            .find(|t| t.kind == "sub" && t.selected && !is_own_track(t))
            .map(|t| t.id)
            .unwrap_or(0);
        (s.tracks.clone(), prev)
    };
    let subs: Vec<&TrackInfo> = tracks
        .iter()
        .filter(|t| t.kind == "sub" && !is_own_track(t))
        .collect();
    if subs.is_empty() {
        return Err(
            "当前视频没有字幕轨：请给视频配同名外挂字幕（如 movie.srt）或内嵌字幕".to_string(),
        );
    }
    let track = tracks
        .iter()
        .find(|t| t.kind == "sub" && t.selected && !is_own_track(t))
        .or_else(|| subs.first().copied())
        .cloned()
        .ok_or_else(|| "当前视频没有可用字幕轨".to_string())?;

    let dir = ass_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建字幕缓存目录失败：{e}"))?;

    let (text, filename, source) = if track.external && !track.external_filename.is_empty() {
        let p = PathBuf::from(&track.external_filename);
        let raw =
            std::fs::read(&p).map_err(|e| format!("读取外挂字幕失败（{}）：{e}", p.display()))?;
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("subtitle.srt")
            .to_string();
        let src = format!("外挂字幕 {name}");
        (decode_text(&raw), name, src)
    } else {
        let media = PathBuf::from(&ctx.url);
        if !media.is_file() {
            return Err("内嵌字幕仅支持本地视频；网络流或直播请使用外挂字幕文件".to_string());
        }
        let ord = tracks
            .iter()
            .filter(|t| t.kind == "sub" && !t.external)
            .position(|t| t.id == track.id)
            .unwrap_or(0);
        let tmp = dir.join(format!("extract-{}.srt", std::process::id()));
        extract_embedded(&media, ord, &tmp)?;
        let raw = std::fs::read(&tmp).map_err(|e| format!("读取提取出的字幕失败：{e}"))?;
        let _ = std::fs::remove_file(&tmp);
        (
            decode_text(&raw),
            "embedded.srt".to_string(),
            format!("内嵌字幕轨 #{}", ord + 1),
        )
    };

    let (from, to) = pick_lang(&track.lang, &text);
    let parsed = host_api::dispatch_shared(
        HostShell::WindowsTauri,
        "subtitle_query",
        &json!({ "text": text, "filename": filename, "from": from, "to": to }),
    )
    .ok_or_else(|| "subtitle_query 不可用".to_string())?;
    if !parsed.ok {
        return Err(parsed.error.unwrap_or_else(|| "字幕解析失败".to_string()));
    }
    let cues = cues_from_reply(&parsed.result)
        .filter(|c| !c.is_empty())
        .ok_or_else(|| "字幕解析结果为空（不是 SRT/VTT/ASS 文本？）".to_string())?;
    let local_translated = cues.iter().filter(|c| c.translated.is_some()).count();

    // 清掉上一次会话可能残留的临时 ASS，再写初始稿（先只有原文/本地词典命中）。
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file() {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    let ass = dir.join(ASS_FILE_NAME);
    write_ass(&ass, &cues).map_err(|e| format!("写入双语字幕失败：{e}"))?;

    let gen = crate::live_state::bump_live_gen();
    let stop = Arc::new(AtomicBool::new(false));
    let track_id = Arc::new(AtomicI64::new(0));
    {
        let mut g = JOB
            .lock()
            .map_err(|_| "bilingual 状态锁已污染".to_string())?;
        if let Some(old) = g.take() {
            old.stop.store(true, Ordering::SeqCst);
        }
        *g = Some(Job {
            gen,
            stop: Arc::clone(&stop),
            ass: ass.clone(),
            track_id: Arc::clone(&track_id),
            prev_sid,
        });
    }
    if let Err(e) = send_ipc(
        &ctx.ipc,
        json!({ "command": ["sub-add", ass.to_string_lossy(), "select", TRACK_TITLE] }),
    ) {
        if let Ok(mut g) = JOB.lock() {
            if let Some(j) = g.take() {
                j.stop.store(true, Ordering::SeqCst);
            }
        }
        let _ = std::fs::remove_file(&ass);
        return Err(format!("注入双语字幕轨失败：{e}"));
    }

    let total = cues.len();
    let initial = json!({
        "on": true, "phase": "working", "total": total, "translated": local_translated,
        "source": source, "from": from, "to": to, "message": Value::Null,
    });
    publish(Some(app), initial.clone());
    fluxhub::elog!(
        "[bilingual] enable gen={gen} source={source} cues={total} local={local_translated} {from}->{to} prevSid={prev_sid}"
    );

    let worker = Worker {
        app: app.clone(),
        gen,
        cfg,
        cues,
        from: from.to_string(),
        to: to.to_string(),
        ipc: Arc::clone(&ctx.ipc),
        snapshot: Arc::clone(&ctx.snapshot),
        stop,
        ass,
        track_id,
        source,
        translated_count: local_translated,
        total,
    };
    std::thread::spawn(move || worker.run());
    Ok(initial)
}

/// 关闭双语模式：停 worker、移除注入轨、按 `restore` 恢复原来的字幕轨选择、删临时 ASS。
pub fn disable(app: &AppHandle, restore: bool) {
    match player::bilingual_ctx() {
        Some(ctx) => stop_job(Some(app), Some(&ctx.ipc), Some(&ctx.snapshot), restore),
        None => stop_job(Some(app), None, None, false),
    }
}

/// 用户手动换字幕轨（`player_cmd track`，含「字幕关」）时调用；调用方已持有 PLAYER 锁，
/// 所以 IPC/快照句柄由调用方传入。点的就是双语轨本身则保持现状。
pub fn stop_for_manual_track(
    app: &AppHandle,
    ipc: &Arc<Mutex<File>>,
    snapshot: &Arc<Mutex<Snapshot>>,
    selected_id: i64,
) {
    let cur = JOB.lock().ok().and_then(|g| {
        g.as_ref().map(|j| {
            let id = j.track_id.load(Ordering::SeqCst);
            if id > 0 {
                id
            } else {
                snapshot
                    .lock()
                    .ok()
                    .and_then(|s| {
                        s.tracks
                            .iter()
                            .find(|t| t.kind == "sub" && is_own_track(t))
                            .map(|t| t.id)
                    })
                    .unwrap_or(0)
            }
        })
    });
    match cur {
        Some(id) if id > 0 && id == selected_id => {}
        Some(_) => stop_job(Some(app), Some(ipc), Some(snapshot), false),
        None => {}
    }
}

/// 播放会话结束（停播/切集）：只停 worker、删临时 ASS，不碰 IPC（mpv 正在退出）。
/// 调用方可能持有 PLAYER 锁，所以这里绝不能反取。
pub fn shutdown_for_session(app: Option<&AppHandle>) {
    let Some(j) = JOB.lock().ok().and_then(|mut g| g.take()) else {
        return;
    };
    j.stop.store(true, Ordering::SeqCst);
    let _ = std::fs::remove_file(&j.ass);
    fluxhub::elog!("[bilingual] 会话结束，已停止双语字幕");
    publish(app, off_status());
}

fn stop_job(
    app: Option<&AppHandle>,
    ipc: Option<&Arc<Mutex<File>>>,
    snapshot: Option<&Arc<Mutex<Snapshot>>>,
    restore: bool,
) {
    // D1：停播/换轨同样是一次代次切换，在途 MT 响应必须丢弃（即使这次没有双语 job）。
    crate::live_state::bump_live_gen();
    let Some(j) = JOB.lock().ok().and_then(|mut g| g.take()) else {
        return;
    };
    j.stop.store(true, Ordering::SeqCst);
    let mut id = j.track_id.load(Ordering::SeqCst);
    if id <= 0 {
        if let Some(snap) = snapshot {
            if let Ok(s) = snap.lock() {
                if let Some(t) = s.tracks.iter().find(|t| t.kind == "sub" && is_own_track(t)) {
                    id = t.id;
                }
            }
        }
    }
    if let Some(p) = ipc {
        if id > 0 {
            if let Err(e) = send_ipc(p, json!({ "command": ["sub-remove", id] })) {
                fluxhub::elog!("[bilingual] sub-remove 失败：{e}");
            }
        }
        if restore {
            let cmd = if j.prev_sid > 0 {
                json!({ "command": ["set_property", "sid", j.prev_sid] })
            } else {
                json!({ "command": ["set_property", "sid", "no"] })
            };
            if let Err(e) = send_ipc(p, cmd) {
                fluxhub::elog!("[bilingual] 恢复字幕轨失败：{e}");
            }
        }
    }
    let _ = std::fs::remove_file(&j.ass);
    fluxhub::elog!("[bilingual] disable trackId={id} restore={restore}");
    publish(app, off_status());
}

/* ---------------- 翻译 worker ---------------- */

struct Worker {
    app: AppHandle,
    gen: u64,
    cfg: crate::translate_online::CloudCfg,
    cues: Vec<Cue>,
    from: String,
    to: String,
    ipc: Arc<Mutex<File>>,
    snapshot: Arc<Mutex<Snapshot>>,
    stop: Arc<AtomicBool>,
    ass: PathBuf,
    track_id: Arc<AtomicI64>,
    source: String,
    translated_count: usize,
    total: usize,
}

impl Worker {
    fn publish(&self, phase: &str, message: Option<String>) {
        publish(
            Some(&self.app),
            json!({
                "on": true, "phase": phase, "total": self.total, "translated": self.translated_count,
                "source": self.source, "from": self.from, "to": self.to, "message": message,
            }),
        );
    }

    fn run(mut self) {
        let started = Instant::now();
        let ass_str = self.ass.to_string_lossy().to_string();
        // 等 mpv 把注入轨登记进 track-list：记下 id，关闭时凭它 sub-remove。
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !self.stop.load(Ordering::SeqCst) {
            let found = self.snapshot.lock().ok().and_then(|s| {
                s.tracks
                    .iter()
                    .find(|t| {
                        t.kind == "sub" && t.external && eq_path(&t.external_filename, &ass_str)
                    })
                    .map(|t| t.id)
            });
            if let Some(id) = found {
                self.track_id.store(id, Ordering::SeqCst);
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }

        let mut first = true;
        loop {
            if self.stop.load(Ordering::SeqCst) {
                return;
            }
            let pos = self.snapshot.lock().map(|s| s.position_ms).unwrap_or(0);
            let chunk = pick_chunk(&self.cues, pos, if first { CHUNK_FIRST } else { CHUNK });
            if chunk.is_empty() {
                self.publish("done", None);
                fluxhub::elog!(
                    "[bilingual] done gen={} translated={}/{} elapsedMs={}",
                    self.gen,
                    self.translated_count,
                    self.total,
                    started.elapsed().as_millis()
                );
                return;
            }
            let mut texts: Vec<String> = Vec::new();
            let mut idxs: Vec<usize> = Vec::new();
            for i in &chunk {
                let orig = self.cues[*i].original.trim().to_string();
                if orig.is_empty() {
                    self.cues[*i].translated = Some(String::new());
                    self.translated_count += 1;
                    continue;
                }
                texts.push(orig);
                idxs.push(*i);
            }
            if texts.is_empty() {
                first = false;
                continue;
            }
            let req_started = Instant::now();
            let batch: Result<Vec<String>, String> =
                match crate::translate_online::translate_batch_auto(
                    &self.cfg, &texts, &self.from, &self.to,
                ) {
                    Ok(v) if v.len() == texts.len() => Ok(v),
                    Ok(_) => Err("批量译文条数不符".to_string()),
                    Err(e) => Err(e),
                };
            if self.stop.load(Ordering::SeqCst) {
                return;
            }
            match batch {
                Ok(trs) => {
                    for (i, tr) in idxs.iter().zip(trs) {
                        self.cues[*i].translated = Some(tr);
                        self.translated_count += 1;
                    }
                    fluxhub::elog!(
                        "[bilingual] chunk gen={} n={} elapsedMs={} total={}/{}",
                        self.gen,
                        idxs.len(),
                        req_started.elapsed().as_millis(),
                        self.translated_count,
                        self.total
                    );
                }
                Err(batch_err) => {
                    // 批量失败（回复格式不符/超限等）→ 逐句兜底；网络确实不通就如实降级。
                    fluxhub::elog!("[bilingual] batch miss → 单句兜底：{batch_err}");
                    let mut failed: Option<String> = None;
                    for (i, t) in idxs.iter().zip(texts.iter()) {
                        if self.stop.load(Ordering::SeqCst) {
                            return;
                        }
                        match crate::translate_online::translate_remote(
                            &self.cfg, t, &self.from, &self.to,
                        ) {
                            Ok(tr) => {
                                self.cues[*i].translated = Some(tr);
                                self.translated_count += 1;
                            }
                            Err(e) => {
                                failed = Some(e);
                                break;
                            }
                        }
                    }
                    if let Some(e) = failed {
                        fluxhub::elog!(
                            "[bilingual] degraded gen={} translated={}/{} reason={e}",
                            self.gen,
                            self.translated_count,
                            self.total
                        );
                        self.publish("degraded", Some(e));
                        return;
                    }
                }
            }
            if self.stop.load(Ordering::SeqCst) {
                return;
            }
            if let Err(e) = write_ass(&self.ass, &self.cues) {
                fluxhub::elog!("[bilingual] 写 ASS 失败：{e}");
                self.publish("degraded", Some(format!("写入双语字幕失败：{e}")));
                return;
            }
            if let Err(e) = send_ipc(&self.ipc, json!({ "command": ["sub-reload"] })) {
                fluxhub::elog!("[bilingual] sub-reload 失败：{e}");
                self.publish("degraded", Some(format!("刷新字幕轨失败：{e}")));
                return;
            }
            self.publish("working", None);
            first = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(start: i64, end: i64, orig: &str, tr: Option<&str>) -> Cue {
        Cue {
            start_ms: start,
            end_ms: end,
            original: orig.into(),
            translated: tr.map(str::to_string),
        }
    }

    #[test]
    fn ass_time_formats_centiseconds() {
        assert_eq!(ass_time(0), "0:00:00.00");
        assert_eq!(ass_time(1023), "0:00:01.02");
        assert_eq!(ass_time(3_723_459), "1:02:03.45");
        assert_eq!(ass_time(-50), "0:00:00.00", "负值归零");
    }

    #[test]
    fn ass_escape_neutralizes_override_and_newlines() {
        assert_eq!(ass_escape("hello\r\nworld"), "hello\\Nworld");
        assert_eq!(ass_escape("a {\\b1}bold"), "a ｛＼b1｝bold");
        assert_eq!(ass_escape("back\\slash"), "back＼slash");
    }

    #[test]
    fn render_ass_bilingual_vs_original_only() {
        let cues = vec![
            cue(1000, 5000, "Hello there.", Some("你好。")),
            cue(5500, 9000, "Not yet translated.", None),
        ];
        let ass = render_ass(&cues);
        assert!(ass.contains("Style: Bi,"), "主样式在");
        assert!(ass.contains("Style: Small,"), "原文小号样式在");
        assert!(
            ass.contains("Dialogue: 0,0:00:01.00,0:00:05.00,Bi,,0,0,0,,{\\rSmall}Hello there.{\\rBi}\\N你好。"),
            "双语行：{ass}"
        );
        assert!(
            ass.contains("Dialogue: 0,0:00:05.50,0:00:09.00,Bi,,0,0,0,,{\\rBi}Not yet translated."),
            "未译行保留原文且不带双语标记"
        );
        let same = render_ass(&[cue(0, 1000, "同上", Some("同上"))]);
        assert!(
            same.contains("{\\rBi}同上") && !same.contains("{\\rSmall}"),
            "译文等于原文不重复叠行"
        );
    }

    #[test]
    fn pick_chunk_prefers_current_position_then_wraps() {
        let mut cues: Vec<Cue> = (0..10)
            .map(|i| cue(i * 1000, i * 1000 + 900, "x", None))
            .collect();
        let got = pick_chunk(&cues, 4_200, 3);
        assert_eq!(got, vec![4, 5, 6], "从当前位置所在句向后取");
        // 译过的跳过
        cues[4].translated = Some("done".into());
        cues[5].translated = Some("done".into());
        assert_eq!(pick_chunk(&cues, 4_200, 3), vec![6, 7, 8]);
        // 后面全译完 → 回头补前面的
        for c in cues.iter_mut().skip(4) {
            c.translated = Some("done".into());
        }
        assert_eq!(pick_chunk(&cues, 4_200, 2), vec![0, 1]);
        // 全译完 → 空
        for c in cues.iter_mut() {
            c.translated = Some("done".into());
        }
        assert!(pick_chunk(&cues, 0, 4).is_empty());
    }

    #[test]
    fn pick_lang_prefers_track_tag_then_script() {
        assert_eq!(pick_lang("zh", "anything"), ("zh", "en"));
        assert_eq!(pick_lang("zh-CN", "hello"), ("zh", "en"));
        assert_eq!(pick_lang("en", "你好世界"), ("en", "zh"));
        assert_eq!(
            pick_lang("", "这是一段很长的中文字幕文本内容"),
            ("zh", "en")
        );
        assert_eq!(
            pick_lang("", "This is a plain English sentence."),
            ("en", "zh")
        );
        assert_eq!(pick_lang("und", "short"), ("en", "zh"));
    }

    #[test]
    fn decode_text_strips_bom_and_falls_back() {
        assert_eq!(decode_text(&[0xEF, 0xBB, 0xBF, b'h', b'i']), "hi");
        // 非 UTF-8 字节不应 panic：至少产出非空字符串
        let garbled = decode_text(&[0xC4, 0xE3, 0xBA, 0xC3]);
        assert!(!garbled.is_empty());
    }

    #[test]
    fn cues_from_reply_parses_host_shape() {
        let reply = json!({ "cues": [
            { "start_ms": 1000, "end_ms": 2000, "original": "Hi", "translated": "嗨", "hasTranslation": true },
            { "start_ms": 2100, "end_ms": 3000, "original": "Yo", "translated": null, "hasTranslation": false }
        ]});
        let cues = cues_from_reply(&reply).unwrap();
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].translated.as_deref(), Some("嗨"));
        assert!(cues[1].translated.is_none());
        assert!(cues_from_reply(&json!({})).is_none());
    }
}
