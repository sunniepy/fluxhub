//! com.acme.tts 的真实发声实现（Windows 壳侧，SAPI Adapter）。
//!
//! 内核的 `tts_provider`（`plugins::tts::TtsPlugin` / `s7_ai_chain::TtsController`）只负责
//! 订阅主题、钳制参数、排队与降级判定——它没有音频设备，也不该有（三壳共用一份内核）。
//! 「把朗读指令真的念出来」属于平台能力，在 Windows 壳用系统自带的 **SAPI**
//! （`System.Speech.Synthesis.SpeechSynthesizer`，Win10/11 必装）完成：
//!
//! - 语速 0.5–3.0 映射到 SAPI `Rate` −10..+10（对数刻度，1.0 → 0，2.0 → +6）；
//! - 实例播报音量 0..100 映射到 `$s.Volume`，与播放器 ducking 音量分离（D12）；
//! - 文本写 UTF-8 临时文件再由 PowerShell 读，避免 `-Command` 引号/中文转义与命令行长度限制；
//! - 脚本用 UTF-16LE + Base64 经 `-EncodedCommand` 传入，`CREATE_NO_WINDOW` 不闪黑框；
//! - 真实消费子进程 `ExitStatus`：completed / failed / timeout / external_stop 四类结果，
//!   连续失败 3 次熔断 30 秒；`status().available` 由插件启用、退出码与熔断状态合成。
//!
//! 本模块只做底层发声，不做业务优先级与 ducking：策略与单线程 Action Executor 在
//! [`crate::announce`]；`speak_raw` 不隐式杀旧进程，须由执行器先发 Stop 再发 Speak。
//! 未启用 `com.acme.tts` 插件时明确拒绝——与市场里的启停开关保持同一份真值。

use crate::util::{now_ms, powershell};
use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

/// 与内核清单一致的插件 id：启用状态从这里查，不另写字符串。
pub const PLUGIN_ID: &str = "com.acme.tts";
pub const ENGINE: &str = "sapi";
/// 单次朗读文本上限（约 2 万汉字；再长请分章）。
pub const MAX_TEXT_CHARS: usize = 20_000;
/// SAPI 实例播报音量（与播放器 ducking 分离，D12）。
pub const DEFAULT_VOLUME: i32 = 80;
/// 连续失败熔断参数（D11）。
pub const MAX_FAILURES_BEFORE_CIRCUIT: u32 = 3;
pub const CIRCUIT_COOLDOWN_MS: u64 = 30_000;
/// 单子进程最长存活时间：超时主动 kill，避免 SAPI 挂死占住发声槽。
pub const DEFAULT_TIMEOUT_MS: u64 = 180_000;
pub const MIN_TIMEOUT_MS: u64 = 10_000;
pub const MAX_TIMEOUT_MS: u64 = 600_000;

/// 语速（0.5–3.0）→ SAPI Rate（−10..+10）。对应对数刻度：0.5→−6，1→0，2→+6，3→+10。
pub fn sapi_rate(rate: f32) -> i32 {
    let r = if rate.is_finite() {
        rate.clamp(0.5, 3.0)
    } else {
        1.0
    };
    ((r.log2() * 6.0).round() as i32).clamp(-10, 10)
}

pub fn clamp_volume(volume: i32) -> i32 {
    volume.clamp(0, 100)
}

/// PowerShell 单引号字面量转义：`'` → `''`；换行折成空格（不让脚本被注入换行）。
pub fn ps_quote(s: &str) -> String {
    let clean: String = s
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect();
    format!("'{}'", clean.replace('\'', "''"))
}

/// 朗读脚本：选音色、设实例音量，再把文本从 UTF-8 文件读出来念。
pub fn speak_script(text_file: &str, rate: i32, voice: &str, volume: i32) -> String {
    let mut s = String::new();
    s.push_str("[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)\n");
    s.push_str("Add-Type -AssemblyName System.Speech\n");
    s.push_str("$s = New-Object System.Speech.Synthesis.SpeechSynthesizer\n");
    s.push_str(&format!("$s.Rate = {}\n", rate.clamp(-10, 10)));
    s.push_str(&format!("$s.Volume = {}\n", clamp_volume(volume)));
    if !voice.trim().is_empty() && voice != "default" {
        s.push_str(&format!(
            "try {{ $s.SelectVoice({}) }} catch {{ }}\n",
            ps_quote(voice)
        ));
    }
    s.push_str(&format!(
        "$t = [System.IO.File]::ReadAllText({}, [System.Text.Encoding]::UTF8)\n",
        ps_quote(text_file)
    ));
    s.push_str("$s.Speak($t)\n");
    s.push_str("$s.Dispose()\n");
    s
}

/// 带握手的朗读脚本（隐藏 duck 启动空窗）：冷启动 PowerShell/SAPI 时播放器保持原音量，
/// 就绪写 `ready_file` → 等 `go_file`（执行器收到 ready 后才淡出播放器再放行）→ 再 Speak。
pub fn speak_script_handshake(
    text_file: &str,
    rate: i32,
    voice: &str,
    volume: i32,
    ready_file: &str,
    go_file: &str,
) -> String {
    let mut s = String::new();
    s.push_str("[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)\n");
    s.push_str("Add-Type -AssemblyName System.Speech\n");
    s.push_str("$s = New-Object System.Speech.Synthesis.SpeechSynthesizer\n");
    s.push_str(&format!("$s.Rate = {}\n", rate.clamp(-10, 10)));
    s.push_str(&format!("$s.Volume = {}\n", clamp_volume(volume)));
    if !voice.trim().is_empty() && voice != "default" {
        s.push_str(&format!(
            "try {{ $s.SelectVoice({}) }} catch {{ }}\n",
            ps_quote(voice)
        ));
    }
    s.push_str(&format!(
        "$t = [System.IO.File]::ReadAllText({}, [System.Text.Encoding]::UTF8)\n",
        ps_quote(text_file)
    ));
    s.push_str(&format!(
        "[System.IO.File]::WriteAllText({}, 'ready')\n",
        ps_quote(ready_file)
    ));
    s.push_str(&format!(
        "$deadline = [DateTime]::UtcNow.AddMilliseconds(8000)\nwhile (-not [System.IO.File]::Exists({})) {{\n  if ([DateTime]::UtcNow -gt $deadline) {{ $s.Dispose(); exit 0 }}\n  [System.Threading.Thread]::Sleep(5)\n}}\n",
        ps_quote(go_file)
    ));
    s.push_str("$s.Speak($t)\n");
    s.push_str("$s.Dispose()\n");
    s
}

/// 离线神经语音的播放脚本：加载 WAV →（握手模式）写 ready 等 go → `PlaySync` 播完退出。
/// 语速与音量已在合成阶段写进 WAV，播放端只负责出声与握手。
pub fn play_wav_script(wav_file: &std::path::Path, ready_go: Option<(&std::path::Path, &std::path::Path)>) -> String {
    let mut s = String::new();
    s.push_str("$p = New-Object System.Media.SoundPlayer\n");
    s.push_str(&format!(
        "$p.SoundLocation = {}\n",
        ps_quote(&wav_file.to_string_lossy())
    ));
    s.push_str("$p.Load()\n");
    if let Some((ready_file, go_file)) = ready_go {
        s.push_str(&format!(
            "[System.IO.File]::WriteAllText({}, 'ready')\n",
            ps_quote(&ready_file.to_string_lossy())
        ));
        s.push_str(&format!(
            "$deadline = [DateTime]::UtcNow.AddMilliseconds(8000)\nwhile (-not [System.IO.File]::Exists({})) {{\n  if ([DateTime]::UtcNow -gt $deadline) {{ $p.Dispose(); exit 0 }}\n  [System.Threading.Thread]::Sleep(5)\n}}\n",
            ps_quote(&go_file.to_string_lossy())
        ));
    }
    s.push_str("$p.PlaySync()\n");
    s.push_str("$p.Dispose()\n");
    s
}

/// 当前生效的引擎名（`voice` 为 `neural:*` 表示离线神经语音，其余为 SAPI）。
fn engine_for(voice: &str) -> &'static str {
    if crate::neural_tts::is_neural_voice(voice) {
        crate::neural_tts::ENGINE
    } else {
        ENGINE
    }
}

/// 列出已装音色：每行一个 `Name|Culture`，供前端下拉。
///
/// 结果写临时文件而不是 stdout：`-EncodedCommand` 下 PowerShell 5.1 的 `Write-Output`
/// 不落到 stdout 管道（脚本确实执行了，但 stdout 恒为空，实测见 asr.rs 同款做法）。
pub fn voices_script(out_file: &str) -> String {
    let mut s = String::new();
    s.push_str("Add-Type -AssemblyName System.Speech\n");
    s.push_str("$s = New-Object System.Speech.Synthesis.SpeechSynthesizer\n");
    s.push_str("$lines = @()\n");
    s.push_str("foreach ($v in $s.GetInstalledVoices()) { if ($v.Enabled) { $lines += ($v.VoiceInfo.Name + '|' + $v.VoiceInfo.Culture.Name) } }\n");
    s.push_str(&format!(
        "Set-Content -LiteralPath {} -Value ($lines -join [Environment]::NewLine) -Encoding UTF8\n",
        ps_quote(out_file)
    ));
    s.push_str("$s.Dispose()\n");
    s
}

/// 解析 `voices` 输出：`Name|Culture` 行 → `[{name, culture}]`。容错空行/无竖线行。
pub fn parse_voices(stdout: &str) -> Vec<(String, String)> {
    stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| match l.split_once('|') {
            Some((n, c)) => (n.trim().to_string(), c.trim().to_string()),
            None => (l.to_string(), String::new()),
        })
        .filter(|(n, _)| !n.is_empty())
        .collect()
}

/// 子进程退出分类：只有 `completed` 可更新业务完成状态。
pub fn classify_exit(exit_code: Option<i32>, timed_out: bool) -> &'static str {
    if timed_out {
        return "timeout";
    }
    match exit_code {
        Some(0) => "completed",
        Some(_) | None => "failed",
    }
}

static SEQ: AtomicU64 = AtomicU64::new(1);
static RUN_SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_text_path() -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("fluxhub-tts-{}-{n}.txt", std::process::id()))
}

/// 其他进程遗留的 `fluxhub-tts-*` 临时文件超过该时长才清（避免误删并行实例正在用的文件）。
const ORPHAN_TEMP_MAX_AGE: Duration = Duration::from_secs(24 * 3600);

fn is_tts_temp_name(name: &str) -> bool {
    name.starts_with("fluxhub-tts-")
        && (name.ends_with(".txt")
            || name.ends_with(".wav")
            || name.ends_with(".ready")
            || name.ends_with(".go"))
}

/// 清本进程遗留的一次性临时文件（启动与退出各一次），防子进程树被杀后留文件；
/// 同时扫掉其它进程（崩溃/强杀遗留）超过 24 小时的同类孤儿文件。本进程文件不等年龄立即清。
pub fn cleanup_orphan_temp_files() -> usize {
    let prefix = format!("fluxhub-tts-{}-", std::process::id());
    let cutoff = SystemTime::now()
        .checked_sub(ORPHAN_TEMP_MAX_AGE)
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let mut removed = 0;
    if let Ok(dir) = std::fs::read_dir(std::env::temp_dir()) {
        for entry in dir.flatten() {
            let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
            if !is_file {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !is_tts_temp_name(&name) {
                continue;
            }
            if name.starts_with(&prefix) {
                if std::fs::remove_file(entry.path()).is_ok() {
                    removed += 1;
                }
                continue;
            }
            let stale = entry
                .metadata()
                .and_then(|m| m.modified())
                .map(|t| t < cutoff)
                .unwrap_or(false);
            if stale && std::fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

struct Runtime {
    child: Option<Child>,
    text_file: Option<PathBuf>,
    ready_file: Option<PathBuf>,
    go_file: Option<PathBuf>,
    voice: String,
    rate: f32,
    chars: usize,
    started_ms: u64,
    run_id: u64,
    volume: i32,
    timeout_ms: u64,
    last_outcome: &'static str,
    last_exit_code: Option<i32>,
    consecutive_failures: u32,
    circuit_until_ms: u64,
    unavailable_reason: String,
}

static RUNTIME: OnceLock<Mutex<Runtime>> = OnceLock::new();

fn runtime() -> &'static Mutex<Runtime> {
    RUNTIME.get_or_init(|| {
        Mutex::new(Runtime {
            child: None,
            text_file: None,
            ready_file: None,
            go_file: None,
            voice: "default".into(),
            rate: 1.0,
            chars: 0,
            started_ms: 0,
            run_id: 0,
            volume: DEFAULT_VOLUME,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            last_outcome: "idle",
            last_exit_code: None,
            consecutive_failures: 0,
            circuit_until_ms: 0,
            unavailable_reason: String::new(),
        })
    })
}

fn clear_text_file(rt: &mut Runtime) {
    if let Some(p) = rt.text_file.take() {
        let _ = std::fs::remove_file(p);
    }
    if let Some(p) = rt.ready_file.take() {
        let _ = std::fs::remove_file(p);
    }
    if let Some(p) = rt.go_file.take() {
        let _ = std::fs::remove_file(p);
    }
}

/// 熔断冷却到期后自动解除（半开）：清零计数与原因，允许下一次探测。
/// 未到期或本就没熔断时不动状态，返回是否发生了解除。
fn expire_circuit_if_due(rt: &mut Runtime, now: u64) -> bool {
    if rt.circuit_until_ms != 0 && now >= rt.circuit_until_ms {
        rt.circuit_until_ms = 0;
        rt.consecutive_failures = 0;
        rt.unavailable_reason.clear();
        true
    } else {
        false
    }
}

fn record_outcome(rt: &mut Runtime, outcome: &'static str, exit_code: Option<i32>) {
    rt.last_outcome = outcome;
    rt.last_exit_code = exit_code;
    if outcome == "completed" {
        rt.consecutive_failures = 0;
        rt.circuit_until_ms = 0;
        rt.unavailable_reason.clear();
    } else if outcome == "failed" || outcome == "timeout" {
        rt.consecutive_failures = rt.consecutive_failures.saturating_add(1);
        if rt.consecutive_failures >= MAX_FAILURES_BEFORE_CIRCUIT {
            rt.circuit_until_ms = now_ms().saturating_add(CIRCUIT_COOLDOWN_MS);
            rt.unavailable_reason = format!(
                "SAPI 连续失败 {} 次，熔断 {} 秒",
                MAX_FAILURES_BEFORE_CIRCUIT,
                CIRCUIT_COOLDOWN_MS / 1000
            );
        }
    }
    if outcome != "idle" && outcome != "speaking" {
        fluxhub::elog!(
            "[tts] outcome={} exitCode={} runId={} failures={}",
            outcome,
            exit_code.map(|c| c.to_string()).unwrap_or_else(|| "-".into()),
            rt.run_id,
            rt.consecutive_failures
        );
    }
}

/// 收割已退出的子进程、消费 `ExitStatus` 并删临时文本；返回是否仍在朗读。
fn reap_locked(rt: &mut Runtime) -> bool {
    let Some(mut child) = rt.child.take() else {
        return false;
    };
    match child.try_wait() {
        Ok(Some(status)) => {
            let outcome = classify_exit(status.code(), false);
            let code = status.code();
            clear_text_file(rt);
            record_outcome(rt, outcome, code);
            false
        }
        Ok(None) => {
            if now_ms().saturating_sub(rt.started_ms) >= rt.timeout_ms {
                let _ = child.kill();
                let _ = child.wait();
                clear_text_file(rt);
                record_outcome(rt, "timeout", None);
                return false;
            }
            rt.child = Some(child);
            true
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            clear_text_file(rt);
            record_outcome(rt, "failed", None);
            false
        }
    }
}

fn stop_locked(rt: &mut Runtime) -> bool {
    let mut stopped = false;
    if let Some(mut child) = rt.child.take() {
        let _ = child.kill();
        let code = child.wait().ok().and_then(|s| s.code());
        rt.last_exit_code = code;
        record_outcome(rt, "external_stop", code);
        stopped = true;
    }
    clear_text_file(rt);
    stopped
}

/// 解析并校验朗读参数；与进程状态无关，便于单测与执行器复用。
fn parse_speak_args(args: &Value) -> Result<(String, f32, String, i32, u64, u64), String> {
    let text = args.get("text").and_then(Value::as_str).unwrap_or("");
    if text.trim().is_empty() {
        return Err("tts_speak: 没有可朗读的文本".into());
    }
    let chars = text.chars().count();
    if chars > MAX_TEXT_CHARS {
        return Err(format!(
            "tts_speak: 文本过长（{chars} 字 > {MAX_TEXT_CHARS} 字），请分章朗读"
        ));
    }
    let rate = args
        .get("rate")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .filter(|v| v.is_finite())
        .unwrap_or(1.0)
        .clamp(0.5, 3.0);
    let voice = args
        .get("voice")
        .and_then(Value::as_str)
        .unwrap_or("default")
        .trim()
        .to_string();
    let voice = if voice.is_empty() {
        "default".to_string()
    } else {
        voice
    };
    let volume = args
        .get("volume")
        .and_then(Value::as_i64)
        .map(|v| clamp_volume(v as i32))
        .unwrap_or(DEFAULT_VOLUME);
    let timeout_ms = args
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .map(|v| v.clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS))
        .unwrap_or(DEFAULT_TIMEOUT_MS);
    let run_id = args
        .get("runId")
        .and_then(Value::as_u64)
        .unwrap_or_else(|| RUN_SEQ.fetch_add(1, Ordering::Relaxed));
    Ok((text.to_string(), rate, voice, volume, timeout_ms, run_id))
}

fn speak_internal(args: &Value, stop_first: bool, handshake: bool) -> Result<Value, String> {
    if !fluxhub::shell::host_api::plugin_enabled(PLUGIN_ID) {
        return Err("com.acme.tts 未启用：请先到「插件市场 → 语音朗读」启用".into());
    }
    let (text, rate, voice, volume, timeout_ms, run_id) = parse_speak_args(args)?;
    let chars = text.chars().count();

    let mut rt = runtime()
        .lock()
        .map_err(|_| "tts: 状态锁已污染".to_string())?;
    let _ = reap_locked(&mut rt);
    expire_circuit_if_due(&mut rt, now_ms());
    let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);
    if !force && now_ms() < rt.circuit_until_ms {
        return Err(format!(
            "tts_speak: SAPI 熔断中（剩余 {}ms），可稍后重试或试听探测",
            rt.circuit_until_ms.saturating_sub(now_ms())
        ));
    }
    if stop_first {
        stop_locked(&mut rt);
    } else if rt.child.is_some() {
        return Err("tts_speak_raw: 已有朗读在播，须先 Stop 再发 Speak".into());
    }

    let wants_neural = crate::neural_tts::is_neural_voice(&voice);
    let mut effective_voice = if wants_neural {
        "default".to_string()
    } else {
        voice.clone()
    };
    let mut wav_path: Option<PathBuf> = None;
    let mut synth_ms = 0u64;
    if wants_neural {
        if chars > crate::neural_tts::MAX_TEXT_CHARS {
            fluxhub::elog!(
                "[tts] neural fallback reason=too-long chars={chars} max={}",
                crate::neural_tts::MAX_TEXT_CHARS
            );
        } else if !crate::neural_tts::available() {
            fluxhub::elog!("[tts] neural fallback reason=no-model voice={voice}");
        } else {
            let started = now_ms();
            match crate::neural_tts::synth_to_wav(&text, &voice, rate, volume) {
                Ok(path) => {
                    wav_path = Some(path);
                    effective_voice = voice.clone();
                    synth_ms = now_ms().saturating_sub(started);
                }
                Err(e) => {
                    fluxhub::elog!("[tts] neural fallback reason={e} voice={voice}");
                }
            }
        }
    }
    let (runtime_file, handshake_paths, script) = if let Some(wav) = wav_path {
        let hg = handshake.then(|| (wav.with_extension("ready"), wav.with_extension("go")));
        let script = play_wav_script(&wav, hg.as_ref().map(|(r, g)| (r.as_path(), g.as_path())));
        (wav, hg, script)
    } else {
        let path = temp_text_path();
        {
            let mut f = std::fs::File::create(&path)
                .map_err(|e| format!("tts_speak: 写临时文本失败：{e}"))?;
            f.write_all(text.as_bytes())
                .map_err(|e| format!("tts_speak: 写临时文本失败：{e}"))?;
        }
        let hg = handshake.then(|| (path.with_extension("ready"), path.with_extension("go")));
        let script = match &hg {
            Some((ready, go)) => speak_script_handshake(
                &path.to_string_lossy(),
                sapi_rate(rate),
                &effective_voice,
                volume,
                &ready.to_string_lossy(),
                &go.to_string_lossy(),
            ),
            None => speak_script(&path.to_string_lossy(), sapi_rate(rate), &effective_voice, volume),
        };
        (path, hg, script)
    };
    let child = powershell(&script)
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| {
            let _ = std::fs::remove_file(&runtime_file);
            format!("tts_speak: 启动系统语音（powershell）失败：{e}")
        })?;
    rt.child = Some(child);
    rt.text_file = Some(runtime_file);
    if let Some((ready, go)) = handshake_paths {
        let _ = std::fs::remove_file(&ready);
        let _ = std::fs::remove_file(&go);
        rt.ready_file = Some(ready);
        rt.go_file = Some(go);
    } else {
        rt.ready_file = None;
        rt.go_file = None;
    }
    rt.voice = effective_voice.clone();
    rt.rate = rate;
    rt.chars = chars;
    rt.started_ms = now_ms();
    rt.run_id = run_id;
    rt.volume = volume;
    rt.timeout_ms = timeout_ms;
    rt.last_outcome = "speaking";
    rt.last_exit_code = None;
    let engine = engine_for(&effective_voice);
    fluxhub::elog!(
        "[tts] speak engine={engine} chars={chars} rate={rate:.2} sapiRate={} volume={volume} runId={run_id} voice={} synthMs={synth_ms}",
        sapi_rate(rate),
        effective_voice
    );
    Ok(json!({
        "speaking": true,
        "engine": engine,
        "voice": effective_voice,
        "rate": rate,
        "chars": chars,
        "volume": volume,
        "runId": run_id,
        "handshake": handshake,
        "topic": "book:text_for_read",
        "pluginId": PLUGIN_ID,
    }))
}

/// `tts_speak { text, rate?, voice?, volume?, timeoutMs?, runId? }`：兼容旧入口，
/// 先停旧进程再起新进程（供 `tts_queue::SapiSpeaker` 与旧版前端直调）。
pub fn speak(args: &Value) -> Result<Value, String> {
    speak_internal(args, true, false)
}

/// 底层发声：不隐式杀旧进程，须由 Action Executor 在确认 Stop 完成后调用。
#[allow(dead_code)]
pub fn speak_raw(args: &Value) -> Result<Value, String> {
    speak_internal(args, false, false)
}

/// 武装发声（握手模式）：只拉起 PowerShell/SAPI 并等它加载完成，不立即出声。
/// 执行器在收到 ready 后再淡出播放器并调用 [`go_speak`] 放行，冷启动空窗被隐藏在正常播放里。
pub fn arm_speak(args: &Value) -> Result<Value, String> {
    speak_internal(args, false, true)
}

/// 等武装进程写完 `ready` 标记（10ms 轮询）。返回 `Ok(true)` 表示就绪，
/// `Ok(false)` 表示超时，`Err` 表示进程提前退出/启动失败。
pub fn wait_ready(run_id: u64, timeout_ms: u64) -> Result<bool, String> {
    let deadline = now_ms().saturating_add(timeout_ms);
    loop {
        {
            let mut rt = runtime()
                .lock()
                .map_err(|_| "tts: 状态锁已污染".to_string())?;
            if rt.run_id != run_id || rt.child.is_none() {
                return Err("tts: 朗读进程已退出".into());
            }
            if rt
                .ready_file
                .as_ref()
                .map(|p| p.exists())
                .unwrap_or(false)
            {
                return Ok(true);
            }
            // 进程若在 ready 前退出：reap 记录失败并返回 false。
            if !reap_locked(&mut rt) {
                return Err(format!(
                    "tts: 系统语音启动失败（{}）",
                    rt.last_outcome
                ));
            }
        }
        if now_ms() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// 放行握手：写 `go` 标记让已就绪的 SAPI 进程开始 `Speak`。
pub fn go_speak(run_id: u64) -> Result<(), String> {
    let rt = runtime()
        .lock()
        .map_err(|_| "tts: 状态锁已污染".to_string())?;
    if rt.run_id != run_id || rt.child.is_none() {
        return Err("tts: 朗读进程已退出".into());
    }
    let go = rt
        .go_file
        .as_ref()
        .ok_or_else(|| "tts: 当前朗读不是握手模式".to_string())?;
    std::fs::write(go, b"go").map_err(|e| format!("tts: 写 go 标记失败：{e}"))?;
    Ok(())
}

/// `tts_stop {}` → `{ speaking:false, stopped }`。
pub fn stop(_args: &Value) -> Result<Value, String> {
    let mut rt = runtime()
        .lock()
        .map_err(|_| "tts: 状态锁已污染".to_string())?;
    let stopped = stop_locked(&mut rt);
    if stopped {
        fluxhub::elog!("[tts] stop runId={}", rt.run_id);
    }
    Ok(json!({ "speaking": false, "engine": ENGINE, "stopped": stopped }))
}

/// `tts_status {}` → 既有字段 + `runId` / `volume` / `exitCode` / `lastOutcome` /
/// `available` / `unavailableReason` / `circuitUntilMs` / `consecutiveFailures`。
pub fn status(_args: &Value) -> Result<Value, String> {
    let mut rt = runtime()
        .lock()
        .map_err(|_| "tts: 状态锁已污染".to_string())?;
    let speaking = reap_locked(&mut rt);
    expire_circuit_if_due(&mut rt, now_ms());
    let elapsed = if speaking {
        now_ms().saturating_sub(rt.started_ms)
    } else {
        0
    };
    let plugin = fluxhub::shell::host_api::plugin_enabled(PLUGIN_ID);
    let circuit = now_ms() < rt.circuit_until_ms;
    let available = plugin && !circuit;
    let unavailable_reason = if !plugin {
        "com.acme.tts 未启用".to_string()
    } else if circuit {
        rt.unavailable_reason.clone()
    } else {
        String::new()
    };
    Ok(json!({
        "speaking": speaking,
        "engine": if speaking { engine_for(&rt.voice) } else { ENGINE },
        "voice": if speaking { rt.voice.clone() } else { "default".into() },
        "rate": if speaking { rt.rate } else { 1.0 },
        "chars": if speaking { rt.chars } else { 0 },
        "elapsedMs": elapsed,
        "available": available,
        "unavailableReason": unavailable_reason,
        "exitCode": rt.last_exit_code,
        "lastOutcome": rt.last_outcome,
        "runId": if speaking || rt.run_id > 0 { rt.run_id } else { 0 },
        "volume": if speaking { rt.volume } else { DEFAULT_VOLUME },
        "timeoutMs": rt.timeout_ms,
        "circuitUntilMs": rt.circuit_until_ms,
        "consecutiveFailures": rt.consecutive_failures,
    }))
}

/// 试听 `force=true`：手动重置熔断，允许重新探测 SAPI。
pub fn reset_circuit() -> bool {
    if let Ok(mut rt) = runtime().lock() {
        let had = now_ms() < rt.circuit_until_ms || rt.consecutive_failures > 0;
        rt.circuit_until_ms = 0;
        rt.consecutive_failures = 0;
        rt.unavailable_reason.clear();
        had
    } else {
        false
    }
}

/// `tts_voices {}` → `{ engine:"sapi", voices:[{name, culture}] }`（同步查询，第一次约 1s）。
pub fn voices(_args: &Value) -> Result<Value, String> {
    let out_file = temp_text_path().with_extension("voices.txt");
    let run = powershell(&voices_script(&out_file.to_string_lossy()))
        .stdout(Stdio::null())
        .output()
        .map_err(|e| format!("tts_voices: 启动系统语音失败：{e}"))?;
    let raw = std::fs::read_to_string(&out_file).unwrap_or_default();
    let _ = std::fs::remove_file(&out_file);
    if !run.status.success() {
        return Err(format!(
            "tts_voices: 查询系统音色失败（退出码 {:?}）",
            run.status.code()
        ));
    }
    // Set-Content -Encoding UTF8 在 PowerShell 5.1 带 BOM，解析前剥掉。
    let parsed = parse_voices(raw.trim_start_matches('\u{feff}'));
    let voices: Vec<Value> = parsed
        .iter()
        .map(|(n, c)| json!({ "name": n, "culture": c }))
        .collect();
    Ok(json!({
        "engine": ENGINE,
        "voices": voices,
        "neural": crate::neural_tts::available(),
        "neuralMaxChars": crate::neural_tts::MAX_TEXT_CHARS,
    }))
}

/// 退出应用时收尾：杀朗读子进程、删临时文本与遗留孤儿文本（在 `RunEvent::Exit` 里调）。
pub fn shutdown() {
    if let Some(lock) = RUNTIME.get() {
        if let Ok(mut rt) = lock.lock() {
            stop_locked(&mut rt);
        }
    }
    let _ = cleanup_orphan_temp_files();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::base64;

    #[test]
    fn rate_maps_logarithmically_and_clamps() {
        assert_eq!(sapi_rate(1.0), 0);
        assert_eq!(sapi_rate(2.0), 6);
        assert_eq!(sapi_rate(0.5), -6);
        assert_eq!(sapi_rate(3.0), 10);
        assert_eq!(sapi_rate(99.0), 10);
        assert_eq!(sapi_rate(0.0), -6);
        assert_eq!(sapi_rate(f32::NAN), 0);
    }

    #[test]
    fn volume_and_timeout_clamp() {
        assert_eq!(clamp_volume(-5), 0);
        assert_eq!(clamp_volume(150), 100);
        assert_eq!(DEFAULT_VOLUME, 80);
        let parsed = parse_speak_args(&json!({ "text": "测试", "volume": 200, "timeoutMs": 1, "runId": 42 })).unwrap();
        assert_eq!(parsed.3, 100);
        assert_eq!(parsed.4, MIN_TIMEOUT_MS);
        assert_eq!(parsed.5, 42);
    }

    #[test]
    fn classify_exit_distinguishes_outcomes() {
        assert_eq!(classify_exit(Some(0), false), "completed");
        assert_eq!(classify_exit(Some(1), false), "failed");
        assert_eq!(classify_exit(None, false), "failed");
        assert_eq!(classify_exit(None, true), "timeout");
    }

    #[test]
    fn circuit_trips_after_three_failures_and_completed_resets() {
        let mut rt = Runtime {
            child: None,
            text_file: None,
            ready_file: None,
            go_file: None,
            voice: "default".into(),
            rate: 1.0,
            chars: 0,
            started_ms: 0,
            run_id: 0,
            volume: DEFAULT_VOLUME,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            last_outcome: "idle",
            last_exit_code: None,
            consecutive_failures: 0,
            circuit_until_ms: 0,
            unavailable_reason: String::new(),
        };
        record_outcome(&mut rt, "failed", Some(1));
        record_outcome(&mut rt, "timeout", None);
        assert_eq!(rt.consecutive_failures, 2);
        assert_eq!(rt.circuit_until_ms, 0, "未达阈值不熔断");
        record_outcome(&mut rt, "failed", Some(1));
        assert_eq!(rt.consecutive_failures, 3);
        assert!(rt.circuit_until_ms > now_ms(), "第 3 次失败后熔断 30 秒");
        assert!(rt.unavailable_reason.contains("熔断"));
        // 外部 stop 不计失败也不重置熔断状态。
        record_outcome(&mut rt, "external_stop", Some(1));
        assert_eq!(rt.consecutive_failures, 3);
        // 成功完成后清零并恢复可用；试听 force 走 reset_circuit 同口径。
        record_outcome(&mut rt, "completed", Some(0));
        assert_eq!(rt.consecutive_failures, 0);
        assert_eq!(rt.circuit_until_ms, 0);
        assert!(rt.unavailable_reason.is_empty());
    }

    #[test]
    fn circuit_expires_and_half_open_recovers() {
        let mut rt = Runtime {
            child: None,
            text_file: None,
            ready_file: None,
            go_file: None,
            voice: "default".into(),
            rate: 1.0,
            chars: 0,
            started_ms: 0,
            run_id: 0,
            volume: DEFAULT_VOLUME,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            last_outcome: "idle",
            last_exit_code: None,
            consecutive_failures: 0,
            circuit_until_ms: 0,
            unavailable_reason: String::new(),
        };
        for _ in 0..MAX_FAILURES_BEFORE_CIRCUIT {
            record_outcome(&mut rt, "failed", Some(1));
        }
        let until = rt.circuit_until_ms;
        assert!(until > now_ms(), "3 次失败进入熔断");
        // 冷却期内：不解除，计数与原因保留。
        assert!(!expire_circuit_if_due(&mut rt, until - 1));
        assert_eq!(rt.consecutive_failures, 3);
        assert!(!rt.unavailable_reason.is_empty());
        // 到点：自动解除，计数清零、原因清空，available 恢复由 !circuit 决定。
        assert!(expire_circuit_if_due(&mut rt, until));
        assert_eq!(rt.circuit_until_ms, 0);
        assert_eq!(rt.consecutive_failures, 0);
        assert!(rt.unavailable_reason.is_empty());
        // 到期后为半开：单次失败只重新计数不立即熔断，满 3 次才再熔断。
        record_outcome(&mut rt, "failed", Some(1));
        assert_eq!(rt.consecutive_failures, 1);
        assert_eq!(rt.circuit_until_ms, 0);
        record_outcome(&mut rt, "timeout", None);
        assert_eq!(rt.consecutive_failures, 2);
        assert_eq!(rt.circuit_until_ms, 0);
        record_outcome(&mut rt, "failed", Some(1));
        assert_eq!(rt.consecutive_failures, 3);
        assert!(rt.circuit_until_ms >= until, "再次失败满 3 次重新熔断");
    }

    #[test]
    fn handshake_script_waits_for_go_after_ready() {
        let s = speak_script_handshake(
            "C:\\tmp\\a'b.txt",
            0,
            "default",
            80,
            "C:\\tmp\\r'1.ready",
            "C:\\tmp\\g'1.go",
        );
        assert!(s.contains("$s.Volume = 80"), "{s}");
        assert!(s.contains("WriteAllText('C:\\tmp\\r''1.ready', 'ready')"), "{s}");
        assert!(s.contains("File]::Exists('C:\\tmp\\g''1.go')"), "{s}");
        let ready_at = s.find("WriteAllText").unwrap();
        let wait_at = s.find("File]::Exists").unwrap();
        let speak_at = s.find("$s.Speak($t)").unwrap();
        assert!(ready_at < wait_at && wait_at < speak_at, "顺序应为 ready → 等 go → Speak");
        // 旧脚本（非握手）不引入等待逻辑，tts_speak 兼容入口行为不变。
        let plain = speak_script("x.txt", 0, "default", 80);
        assert!(!plain.contains("ready") && !plain.contains("Exists"));
    }

    #[test]
    fn play_wav_script_handshakes_before_play_sync() {
        let wav = std::path::Path::new("C:\\tmp\\a'b.wav");
        let ready = std::path::Path::new("C:\\tmp\\a'b.ready");
        let go = std::path::Path::new("C:\\tmp\\a'b.go");
        let s = play_wav_script(wav, Some((ready, go)));
        assert!(s.contains("New-Object System.Media.SoundPlayer"), "{s}");
        assert!(s.contains("SoundLocation = 'C:\\tmp\\a''b.wav'"), "{s}");
        assert!(s.contains("WriteAllText('C:\\tmp\\a''b.ready', 'ready')"), "{s}");
        assert!(s.contains("Exists('C:\\tmp\\a''b.go')"), "{s}");
        let load_at = s.find("$p.Load()").unwrap();
        let ready_at = s.find("WriteAllText").unwrap();
        let play_at = s.find("$p.PlaySync()").unwrap();
        assert!(load_at < ready_at && ready_at < play_at, "顺序应为 Load → ready → 等 go → PlaySync");
        let plain = play_wav_script(wav, None);
        assert!(plain.contains("$p.Load()") && plain.contains("$p.PlaySync()"));
        assert!(!plain.contains("ready"), "{plain}");
    }

    #[test]
    fn script_escapes_voice_and_file_paths_and_sets_volume() {
        let s = speak_script("C:\\tmp\\a'b.txt", 3, "Microsoft Huihui's Voice", 65);
        assert!(s.contains("$s.Rate = 3"), "{s}");
        assert!(s.contains("$s.Volume = 65"), "{s}");
        assert!(
            s.contains("SelectVoice('Microsoft Huihui''s Voice')"),
            "{s}"
        );
        assert!(s.contains("'C:\\tmp\\a''b.txt'"), "{s}");
        assert!(s.contains("$s.Speak($t)"));
        // default 不产生 SelectVoice（沿用系统默认音色）。
        let d = speak_script("x.txt", 0, "default", 200);
        assert!(!d.contains("SelectVoice"), "{d}");
        assert!(d.contains("$s.Volume = 100"), "{d}");
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64("测试".as_bytes()), "5rWL6K+V");
    }

    #[test]
    fn parsed_voices_tolerates_noise() {
        let v = parse_voices("Microsoft Huihui Desktop|zh-CN\n\nbroken\nX|en-US\n");
        assert_eq!(
            v,
            vec![
                ("Microsoft Huihui Desktop".to_string(), "zh-CN".to_string()),
                ("broken".to_string(), String::new()),
                ("X".to_string(), "en-US".to_string()),
            ]
        );
    }

    #[test]
    fn speak_rejects_bad_args_before_spawning() {
        assert!(speak(&json!({})).is_err());
        assert!(speak(&json!({ "text": "   " })).is_err());
        let long = "字".repeat(MAX_TEXT_CHARS + 1);
        let err = speak(&json!({ "text": long })).unwrap_err();
        assert!(err.contains("过长"), "{err}");
    }

    #[test]
    fn cleanup_removes_own_temp_and_only_stale_foreign_temps() {
        let temp = std::env::temp_dir();
        let pid = std::process::id();
        let own = temp.join(format!("fluxhub-tts-{pid}-987654.wav"));
        let foreign_fresh = temp.join(format!("fluxhub-tts-999999-987655.wav"));
        let foreign_stale = temp.join(format!("fluxhub-tts-999999-987656.txt"));
        let other = temp.join(format!("fluxhub-other-{pid}-987657.wav"));
        std::fs::write(&own, b"x").unwrap();
        std::fs::write(&foreign_fresh, b"x").unwrap();
        std::fs::write(&foreign_stale, b"x").unwrap();
        std::fs::write(&other, b"x").unwrap();
        let old = SystemTime::now() - Duration::from_secs(48 * 3600);
        let f = std::fs::OpenOptions::new().write(true).open(&foreign_stale).unwrap();
        f.set_modified(old).unwrap();
        drop(f);
        let removed = cleanup_orphan_temp_files();
        assert!(removed >= 2, "本进程与过期他进程文件都应清理：removed={removed}");
        assert!(!own.exists(), "本进程遗留应立即清理");
        assert!(foreign_fresh.exists(), "其它进程较新的文件不能动");
        assert!(!foreign_stale.exists(), "其它进程超过 24h 的孤儿应清理");
        assert!(other.exists(), "非 fluxhub-tts 文件不动");
        let _ = std::fs::remove_file(&foreign_fresh);
        let _ = std::fs::remove_file(&other);
    }

    #[test]
    fn status_when_idle_is_not_speaking() {
        let s = status(&json!({})).unwrap();
        assert_eq!(s["speaking"], json!(false));
        assert_eq!(s["engine"], json!(ENGINE));
        assert!(s.get("exitCode").is_some());
        assert!(s["lastOutcome"].is_string());
        assert!(s.get("circuitUntilMs").is_some());
        assert!(s.get("available").is_some());
    }

    /// 真机 SAPI 合成烟测：不依赖扬声器，用 `SetOutputToWaveFile` 把「测试」合成到 wav，
    /// 只校验系统真有可用音色且能写出音频字节（无声卡/无 SAPI 的机器自动跳过）。
    /// 只看 wav 文件而不看 stdout：`-EncodedCommand` 下 PowerShell 的 stdout 恒为空。
    #[test]
    fn sapi_renders_wave_smoke() {
        let wav = temp_text_path().with_extension("wav");
        let script = format!(
            "Add-Type -AssemblyName System.Speech\n\
             $s = New-Object System.Speech.Synthesis.SpeechSynthesizer\n\
             if ($s.GetInstalledVoices().Count -gt 0) {{\n\
               $s.SetOutputToWaveFile({})\n\
               $s.Speak('FluxHub test')\n\
             }}\n\
             $s.Dispose()\n",
            ps_quote(&wav.to_string_lossy())
        );
        let run = match powershell(&script).stdout(Stdio::null()).output() {
            Ok(o) => o,
            Err(_) => return, // 无 powershell：跳过
        };
        let bytes = std::fs::read(&wav).unwrap_or_default();
        let _ = std::fs::remove_file(&wav);
        if bytes.is_empty() {
            eprintln!(
                "跳过 SAPI 烟测：未生成 wav（status={:?}，可能本机未装 SAPI 音色或 System.Speech 不可用）",
                run.status.code()
            );
            return;
        }
        assert!(
            bytes.len() > 2000,
            "SAPI 生成的 wav 太小：{} 字节",
            bytes.len()
        );
        assert_eq!(&bytes[..4], b"RIFF", "SAPI 输出不是 RIFF/WAV");
    }

    /// 真机自检：`tts_voices` 走临时文件回传（不走 stdout），有语音包时列表不应为空。
    #[test]
    fn voices_lists_installed_sapi_voices() {
        let v = voices(&json!({})).unwrap();
        let arr = v["voices"].as_array().cloned().unwrap_or_default();
        let names: Vec<String> = arr
            .iter()
            .map(|x| x["name"].as_str().unwrap_or("").to_string())
            .collect();
        eprintln!("SAPI 音色（{}）：{names:?}", arr.len());
        assert_eq!(v["engine"], json!(ENGINE));
        assert!(v["neural"].is_boolean(), "tts_voices 应回报离线神经语音是否可用");
        if arr.is_empty() {
            eprintln!("跳过：本机 GetInstalledVoices 返回空（未装语音包）");
            return;
        }
        assert!(
            names.iter().all(|n| !n.is_empty()),
            "音色名不得为空：{names:?}"
        );
    }
}
