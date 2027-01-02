//! com.acme.asr 的真实本地语音识别实现（Windows 壳侧）。
//!
//! 内核 `plugins::s7_asr::LocalAsr` 只描述 `asr_provider` 的能力缝与降级语义；
//! 真正「把声音变成文字」在这里完成，两条本地引擎按配置优先：
//!
//! 1. **whisper-cli**（whisper.cpp / faster-whisper 兼容 CLI）：插件配置 `binary`
//!    指向可执行文件且 `model` 指向已存在的 ggml 模型时启用——对音频文件跑
//!    `whisper-cli -m <model> -f <wav> -l <lang> -otxt -of <prefix>`，朗读分片由
//!    FFmpeg dshow 采集后交给它；
//! 2. **Windows 系统语音识别（SAPI）**：未配置 whisper 时自动回落到系统自带的
//!    `System.Speech.Recognition.SpeechRecognitionEngine`（DictationGrammar），
//!    支持「识别 WAV 文件」与「麦克风听一句」；脚本经 UTF-16LE Base64
//!    `-EncodedCommand` 执行，结果写 UTF-8 临时文件回传，避免中文控制台编码问题。
//!
//! 两条都不可用时 `probe` 如实报不可用、`listen` / `recognize_file` 明确拒绝；
//! 识别出的文本复用内核 `s7_ai_chain::normalize_voice` 归一化成动作 id（§7A.8），
//! 不另立一套口令。未启用 `com.acme.asr` 时所有能力关闭。

use fluxhub::plugins::s7_ai_chain::normalize_voice;
use serde_json::{json, Value};
use tauri::AppHandle;

use crate::asr_arbiter;
use crate::util::{powershell, where_exe, CREATE_NO_WINDOW};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

pub const PLUGIN_ID: &str = "com.acme.asr";
pub const ENGINE_SAPI: &str = "sapi";
pub const ENGINE_WHISPER: &str = "whisper";
/// 主引擎：SenseVoice Small（CTC，快、短句准）。语音键默认走它。
pub const ENGINE_FUNASR_SENSEVOICE: &str = "funasr-sensevoice";
/// 托底引擎：Fun-ASR-Nano（SAN-M encoder + Qwen3-0.6B LLM）。SenseVoice 失败时自动接棒。
pub const ENGINE_FUNASR_NANO: &str = "funasr-nano";

#[derive(Debug, Clone)]
struct AsrCfg {
    binary: String,
    model: String,
    language: String,
    slice_s: u32,
    funasr_bin: String,
    funasr_model: String,
    funasr_vad: String,
    nano_bin: String,
    nano_enc: String,
    nano_llm: String,
}

impl Default for AsrCfg {
    fn default() -> Self {
        Self {
            binary: String::new(),
            model: String::new(),
            language: "zh".into(),
            slice_s: 3,
            funasr_bin: String::new(),
            funasr_model: String::new(),
            funasr_vad: String::new(),
            nano_bin: String::new(),
            nano_enc: String::new(),
            nano_llm: String::new(),
        }
    }
}

fn clean_path(s: &str) -> String {
    s.trim().trim_matches('"').to_string()
}

fn load_cfg() -> AsrCfg {
    let mut cfg = AsrCfg::default();
    let reply = fluxhub::shell::host_api::plugin_config_get(&json!({ "pluginId": PLUGIN_ID }));
    if !reply.ok {
        return cfg;
    }
    let Some(o) = reply.result.get("config").and_then(Value::as_object) else {
        return cfg;
    };
    if let Some(s) = o.get("binary").and_then(Value::as_str) {
        cfg.binary = clean_path(s);
    }
    if let Some(s) = o.get("model").and_then(Value::as_str) {
        cfg.model = clean_path(s);
    }
    if let Some(s) = o
        .get("language")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        cfg.language = s.to_string();
    }
    if let Some(n) = o.get("slice_s").and_then(Value::as_f64) {
        cfg.slice_s = (n.round() as i64).clamp(2, 4) as u32;
    }
    for (key, slot) in [
        ("funasr_bin", &mut cfg.funasr_bin),
        ("funasr_model", &mut cfg.funasr_model),
        ("funasr_vad", &mut cfg.funasr_vad),
        ("nano_bin", &mut cfg.nano_bin),
        ("nano_enc", &mut cfg.nano_enc),
        ("nano_llm", &mut cfg.nano_llm),
    ] {
        if let Some(s) = o.get(key).and_then(Value::as_str) {
            *slot = clean_path(s);
        }
    }
    cfg
}

fn resolve_whisper(cfg: &AsrCfg) -> Option<PathBuf> {
    let raw = cfg.binary.trim();
    if raw.is_empty() {
        return None;
    }
    let p = PathBuf::from(raw);
    if p.is_file() {
        return Some(p);
    }
    where_exe(raw)
}

static SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_path(ext: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("fluxhub-asr-{}-{n}.{ext}", std::process::id()))
}

// ---------------------------------------------------------------------------
// SAPI 探针（缓存一次）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct SapiInfo {
    /// `(culture, name)`，来自 `SpeechRecognitionEngine.InstalledRecognizers()`。
    recognizers: Vec<(String, String)>,
}

static SAPI_CACHE: OnceLock<Mutex<Option<SapiInfo>>> = OnceLock::new();

fn sapi_probe_script() -> String {
    let mut s = String::new();
    s.push_str("[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)\n");
    s.push_str("Add-Type -AssemblyName System.Speech\n");
    s.push_str("foreach ($r in [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers()) { Write-Output ($r.Culture.Name + '|' + $r.Name) }\n");
    s
}

fn parse_recognizers(stdout: &str) -> Vec<(String, String)> {
    stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .filter_map(|l| {
            let (c, n) = l.split_once('|')?;
            let c = c.trim();
            let n = n.trim();
            if c.is_empty() {
                None
            } else {
                Some((c.to_string(), n.to_string()))
            }
        })
        .collect()
}

fn sapi_info(refresh: bool) -> SapiInfo {
    let cell = SAPI_CACHE.get_or_init(|| Mutex::new(None));
    if !refresh {
        if let Ok(g) = cell.lock() {
            if let Some(info) = g.as_ref() {
                return info.clone();
            }
        }
    }
    let info = match powershell(&sapi_probe_script()).output() {
        Ok(out) if out.status.success() => {
            let recognizers = parse_recognizers(&String::from_utf8_lossy(&out.stdout));
            SapiInfo { recognizers }
        }
        _ => SapiInfo::default(),
    };
    if let Ok(mut g) = cell.lock() {
        *g = Some(info.clone());
    }
    info
}

// ---------------------------------------------------------------------------
// 引擎解析
// ---------------------------------------------------------------------------

struct EnginePick {
    engine: &'static str,
    whisper_bin: Option<PathBuf>,
    model: Option<String>,
    sapi: Option<SapiInfo>,
    /// FunASR SenseVoice：可执行文件 / 模型 / VAD。
    sensevoice: Option<(PathBuf, String, Option<String>)>,
    /// Fun-ASR-Nano 托底：可执行文件 / encoder / llm（VAD 共用 `funasr_vad`）。
    nano: Option<(PathBuf, String, String)>,
    funasr_vad: Option<String>,
    reason: Option<String>,
}

/// FunASR 常见安装根目录（`bin/` + `models/` 两层）。
fn funasr_roots() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Ok(h) = std::env::var("FUNDASR_HOME") {
        let h = clean_path(&h);
        if !h.is_empty() {
            v.push(PathBuf::from(h));
        }
    }
    for p in [r"D:\FunASR", r"C:\FunASR"] {
        v.push(PathBuf::from(p));
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        v.push(PathBuf::from(local).join("FunASR"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            v.push(dir.join("tools").join("funasr"));
            v.push(dir.join("funasr"));
        }
    }
    v
}

fn pick_file(cands: &[PathBuf]) -> Option<PathBuf> {
    cands.iter().find(|p| p.is_file()).cloned()
}

/// 在候选模型目录里按文件名找第一个存在的文件。
fn find_model(bin: &Path, names: &[&str]) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(d) = bin.parent() {
        dirs.push(d.join("..").join("models"));
        dirs.push(d.join("models"));
        dirs.push(d.join(".."));
        dirs.push(d.to_path_buf());
    }
    for d in dirs {
        let cands: Vec<PathBuf> = names.iter().map(|n| d.join(n)).collect();
        if let Some(p) = pick_file(&cands) {
            return Some(p);
        }
    }
    None
}

fn resolve_funasr_bin(cfg_raw: &str, exe: &str, root_rel: &[&str]) -> Option<PathBuf> {
    if !cfg_raw.is_empty() {
        let p = PathBuf::from(cfg_raw);
        if p.is_file() {
            return Some(p);
        }
        if let Some(p) = where_exe(cfg_raw) {
            return Some(p);
        }
    }
    if let Some(p) = where_exe(exe) {
        return Some(p);
    }
    let mut cands = Vec::new();
    for r in funasr_roots() {
        for rel in root_rel {
            cands.push(r.join(rel).join(exe));
        }
        cands.push(r.join(exe));
    }
    pick_file(&cands)
}

fn funasr_vad_from(cfg: &AsrCfg, bin: &Path, model: &Path) -> Option<String> {
    if !cfg.funasr_vad.is_empty() && Path::new(&cfg.funasr_vad).is_file() {
        return Some(cfg.funasr_vad.clone());
    }
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Some(d) = model.parent() {
        cands.push(d.join("fsmn-vad.gguf"));
    }
    if let Some(d) = bin.parent() {
        cands.push(d.join("..").join("models").join("fsmn-vad.gguf"));
        cands.push(d.join("fsmn-vad.gguf"));
    }
    pick_file(&cands).map(|p| p.to_string_lossy().to_string())
}

fn resolve_sensevoice(cfg: &AsrCfg) -> Option<(PathBuf, String, Option<String>)> {
    let bin = resolve_funasr_bin(&cfg.funasr_bin, "llama-funasr-sensevoice.exe", &["bin"])?;
    let model_path = if !cfg.funasr_model.is_empty() && Path::new(&cfg.funasr_model).is_file() {
        Some(PathBuf::from(&cfg.funasr_model))
    } else {
        find_model(
            &bin,
            &[
                "sensevoice-small-q8.gguf",
                "sensevoice-small-f16.gguf",
                "sensevoice-small.gguf",
                "sensevoice-small-f32.gguf",
            ],
        )
    }?;
    let vad = funasr_vad_from(cfg, &bin, &model_path);
    Some((bin, model_path.to_string_lossy().to_string(), vad))
}

fn resolve_nano(cfg: &AsrCfg, sensevoice_bin: Option<&Path>) -> Option<(PathBuf, String, String)> {
    let mut bin = resolve_funasr_bin(&cfg.nano_bin, "llama-funasr-cli.exe", &["bin"]);
    if bin.is_none() {
        if let Some(sb) = sensevoice_bin {
            if let Some(d) = sb.parent() {
                let p = d.join("llama-funasr-cli.exe");
                if p.is_file() {
                    bin = Some(p);
                }
            }
        }
    }
    let bin = bin?;
    let enc = if !cfg.nano_enc.is_empty() && Path::new(&cfg.nano_enc).is_file() {
        Some(PathBuf::from(&cfg.nano_enc))
    } else {
        find_model(
            &bin,
            &[
                "funasr-encoder-f16.gguf",
                "funasr-encoder-q8.gguf",
                "funasr-encoder.gguf",
            ],
        )
    }?;
    let llm = if !cfg.nano_llm.is_empty() && Path::new(&cfg.nano_llm).is_file() {
        Some(PathBuf::from(&cfg.nano_llm))
    } else {
        find_model(
            &bin,
            &[
                "qwen3-0.6b-q8_0.gguf",
                "qwen3-0.6b-q5km.gguf",
                "qwen3-0.6b-q4km.gguf",
            ],
        )
    }?;
    Some((
        bin,
        enc.to_string_lossy().to_string(),
        llm.to_string_lossy().to_string(),
    ))
}

fn pick_engine(cfg: &AsrCfg) -> EnginePick {
    let mut notes: Vec<String> = Vec::new();
    let sensevoice = resolve_sensevoice(cfg);
    let nano = resolve_nano(cfg, sensevoice.as_ref().map(|(b, _, _)| b.as_path()));
    let funasr_vad = sensevoice
        .as_ref()
        .and_then(|(_, _, v)| v.clone())
        .or_else(|| {
            nano.as_ref().and_then(|(b, _, _)| {
                funasr_vad_from(cfg, b, Path::new("")).or_else(|| {
                    pick_file(&[b.parent()?.join("..").join("models").join("fsmn-vad.gguf")])
                        .map(|p| p.to_string_lossy().to_string())
                })
            })
        });
    if sensevoice.is_some() {
        return EnginePick {
            engine: ENGINE_FUNASR_SENSEVOICE,
            whisper_bin: None,
            model: None,
            sapi: None,
            sensevoice,
            nano,
            funasr_vad,
            reason: None,
        };
    }
    if let Some(n) = &nano {
        return EnginePick {
            engine: ENGINE_FUNASR_NANO,
            whisper_bin: None,
            model: None,
            sapi: None,
            sensevoice: None,
            nano: Some(n.clone()),
            funasr_vad,
            reason: Some("未找到 SenseVoice Small（llama-funasr-sensevoice.exe + sensevoice-small-q8.gguf），使用 Fun-ASR-Nano 托底".into()),
        };
    }
    if let Some(bin) = resolve_whisper(cfg) {
        let model = cfg.model.trim();
        if !model.is_empty() && Path::new(model).is_file() {
            return EnginePick {
                engine: ENGINE_WHISPER,
                whisper_bin: Some(bin),
                model: Some(model.to_string()),
                sapi: None,
                sensevoice: None,
                nano: None,
                funasr_vad: None,
                reason: None,
            };
        }
        notes.push(format!(
            "已找到 whisper-cli（{}），但模型文件不可用（model={}）",
            bin.display(),
            if model.is_empty() { "未配置" } else { model }
        ));
    }
    let info = sapi_info(false);
    if !info.recognizers.is_empty() {
        notes.push("未找到 FunASR 运行时/模型（SenseVoice Small / Fun-ASR-Nano），回落 Windows 系统语音识别（SAPI）".into());
        return EnginePick {
            engine: ENGINE_SAPI,
            whisper_bin: None,
            model: None,
            sapi: Some(info),
            sensevoice: None,
            nano: None,
            funasr_vad: None,
            reason: Some(notes.join("；")),
        };
    }
    notes.push("未检测到 FunASR 运行时/模型、whisper-cli 或 Windows 语音识别器（SAPI）".into());
    EnginePick {
        engine: "none",
        whisper_bin: None,
        model: None,
        sapi: None,
        sensevoice: None,
        nano: None,
        funasr_vad: None,
        reason: Some(notes.join("；")),
    }
}

// ---------------------------------------------------------------------------
// SAPI 脚本：识别 WAV 文件 / 麦克风听一句
// ---------------------------------------------------------------------------

fn sapi_result_script_head(out_file: &Path) -> String {
    let mut s = String::new();
    s.push_str("$ErrorActionPreference = 'Stop'\n");
    s.push_str("$out = ");
    s.push_str(&crate::tts::ps_quote(&out_file.to_string_lossy()));
    s.push_str("\nfunction Save([string]$t) { [IO.File]::WriteAllText($out, $t, (New-Object System.Text.UTF8Encoding($false))) }\n");
    s.push_str("try {\n");
    s.push_str("Add-Type -AssemblyName System.Speech\n");
    s.push_str(
        "$rs = @([System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers())\n",
    );
    s.push_str("if ($rs.Count -eq 0) { Save 'ERR|no speech recognizer installed'; exit 0 }\n");
    s.push_str("$want = ");
    s.push_str(&crate::tts::ps_quote("__LANG__"));
    s.push_str("\n$r = $null\n");
    s.push_str("if ($want -ne '') { $base = ($want.Split('-')[0]).ToLower(); foreach ($x in $rs) { if ($x.Culture.Name -ieq $want -or $x.Culture.Name.ToLower().StartsWith($base + '-')) { $r = $x; break } } }\n");
    s.push_str("if ($r -eq $null) { $r = $rs[0] }\n");
    s.push_str("$e = New-Object System.Speech.Recognition.SpeechRecognitionEngine($r)\n");
    s.push_str("$e.LoadGrammar((New-Object System.Speech.Recognition.DictationGrammar))\n");
    s
}

fn sapi_tail() -> &'static str {
    "if ($res -ne $null) { Save ('OK|' + $res.Text + '|' + [int]($res.Confidence * 100)) } else { Save 'NONE|' }\n} catch { Save ('ERR|' + $_.Exception.Message) }\n"
}

fn sapi_wave_script(wav: &Path, lang: &str, out_file: &Path) -> String {
    let mut s =
        sapi_result_script_head(out_file).replace("'__LANG__'", &crate::tts::ps_quote(lang));
    s.push_str("$e.SetInputToWaveFile(");
    s.push_str(&crate::tts::ps_quote(&wav.to_string_lossy()));
    s.push_str(")\n$res = $e.Recognize()\n");
    s.push_str(sapi_tail());
    s
}

fn sapi_mic_script(lang: &str, timeout_ms: u64, out_file: &Path) -> String {
    let mut s =
        sapi_result_script_head(out_file).replace("'__LANG__'", &crate::tts::ps_quote(lang));
    s.push_str("$e.SetInputToDefaultAudioDevice()\n");
    s.push_str(&format!(
        "$res = $e.Recognize([TimeSpan]::FromMilliseconds({timeout_ms}))\n"
    ));
    s.push_str(sapi_tail());
    s
}

/// 解析 SAPI 结果文件：`OK|text|confidence` / `NONE|` / `ERR|message`。
fn parse_sapi_result(raw: &str) -> Result<(String, u32), String> {
    let t = raw.trim();
    if let Some(rest) = t.strip_prefix("OK|") {
        let mut it = rest.rsplitn(2, '|');
        let conf_str = it.next().unwrap_or("");
        let text = it.next().unwrap_or("").to_string();
        let conf = conf_str.trim().parse::<u32>().unwrap_or(0).min(100);
        return Ok((text, conf));
    }
    if t.starts_with("NONE|") {
        return Ok((String::new(), 0));
    }
    if let Some(msg) = t.strip_prefix("ERR|") {
        return Err(msg.trim().to_string());
    }
    Err(format!(
        "语音识别返回无法解析：{}",
        t.chars().take(120).collect::<String>()
    ))
}

fn read_result_file(out: &Path) -> String {
    std::fs::read_to_string(out).unwrap_or_default()
}

fn run_sapi_wave(wav: &Path, lang: &str) -> Result<(String, u32), String> {
    let out = temp_path("txt");
    let script = sapi_wave_script(wav, lang, &out);
    let status = powershell(&script)
        .output()
        .map_err(|e| format!("asr: 启动系统语音识别失败：{e}"))?;
    let raw = read_result_file(&out);
    let _ = std::fs::remove_file(&out);
    if raw.trim().is_empty() {
        return Err(format!(
            "asr: 系统语音识别没有返回结果（退出码 {:?}）",
            status.status.code()
        ));
    }
    parse_sapi_result(&raw)
}

fn run_sapi_mic(lang: &str, timeout_ms: u64) -> Result<(String, u32), String> {
    let out = temp_path("txt");
    let script = sapi_mic_script(lang, timeout_ms, &out);
    let status = powershell(&script)
        .output()
        .map_err(|e| format!("asr: 启动系统语音识别失败：{e}"))?;
    let raw = read_result_file(&out);
    let _ = std::fs::remove_file(&out);
    if raw.trim().is_empty() {
        return Err(format!(
            "asr: 系统语音识别没有返回结果（退出码 {:?}）",
            status.status.code()
        ));
    }
    parse_sapi_result(&raw)
}

// ---------------------------------------------------------------------------
// whisper-cli 路径
// ---------------------------------------------------------------------------

fn run_whisper_file(bin: &Path, model: &str, lang: &str, wav: &Path) -> Result<String, String> {
    let prefix = temp_path("whisper");
    let prefix_str = prefix.to_string_lossy().to_string();
    let mut cmd = Command::new(bin);
    cmd.args(["-m", model, "-f"])
        .arg(wav)
        .args(["-l", lang, "-otxt", "-of", &prefix_str])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd
        .output()
        .map_err(|e| format!("asr: 启动 whisper-cli 失败（{}）：{e}", bin.display()))?;
    let txt_path = PathBuf::from(format!("{prefix_str}.txt"));
    let text = std::fs::read_to_string(&txt_path).unwrap_or_default();
    let _ = std::fs::remove_file(&txt_path);
    if !out.status.success() && text.trim().is_empty() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "whisper-cli 失败（{:?}）：{}",
            out.status.code(),
            err.trim().chars().take(200).collect::<String>()
        ));
    }
    Ok(text.trim().to_string())
}

/// 一条 FunASR 识别段（`--srt` 真时间轴；C1/C3）。
/// C4 `asr_stream` 直接消费同一结构（壳层路线 A，内核 seam / manifest 零改动）。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AsrSeg {
    pub(crate) seq: u32,
    pub(crate) start_ms: u64,
    pub(crate) end_ms: u64,
    pub(crate) text: String,
    /// 该段 `<|xx|>` 语种标签（无标签为 `None`）。
    pub(crate) lang: Option<String>,
}

/// 拆 FunASR 输出（C2）：取首个语种标签（2–3 个小写 ASCII 字母，如 `<|zh|>` → `zh`），
/// 其余控制标签（`<|NEUTRAL|>`/`<|Speech|>`/`<|withitn|>`…）全部清掉，合并空白行。
fn split_funasr_tags(raw: &str) -> (Option<String>, String) {
    let mut s = raw.replace("\r\n", "\n").replace('\r', "");
    let mut lang: Option<String> = None;
    loop {
        let Some(a) = s.find("<|") else { break };
        let Some(rel) = s[a..].find("|>") else { break };
        let tag = &s[a + 2..a + rel];
        if lang.is_none()
            && (2..=3).contains(&tag.len())
            && tag.bytes().all(|b| b.is_ascii_lowercase())
        {
            lang = Some(tag.to_string());
        }
        s.replace_range(a..a + rel + 2, "");
    }
    let text = s
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string();
    (lang, text)
}

/// FunASR 工具输出清洗：去 CR、去 SenseVoice 控制标签 `<|...|>`，合并空白行。
/// （复用 `split_funasr_tags`，语种标签同样被剥掉，行为与改造前一致。）
fn clean_funasr_text(raw: &str) -> String {
    split_funasr_tags(raw).1
}

/// `HH:MM:SS,mmm`（或 `.mmm`）→ 毫秒。
fn parse_srt_ms(s: &str) -> Option<u64> {
    let mut it = s.trim().split(':');
    let h: u64 = it.next()?.trim().parse().ok()?;
    let m: u64 = it.next()?.trim().parse().ok()?;
    let sec_part = it.next()?;
    let (sec, frac) = match sec_part.split_once(',') {
        Some(v) => v,
        None => sec_part.split_once('.').unwrap_or((sec_part, "0")),
    };
    let sec: u64 = sec.trim().parse().ok()?;
    let frac = format!("{:0<3}", frac.trim());
    let ms: u64 = frac.get(..3)?.parse().ok()?;
    Some(((h * 60 + m) * 60 + sec) * 1000 + ms)
}

/// 解析 SenseVoice `--srt --keep-tags` 的标准 SRT：每块「序号 / 起止行 / 文本行」，
/// 文本里的 `<|xx|>` 由 `split_funasr_tags` 拆出；无文本的块丢弃。返回（首个语种, 段）。
fn parse_srt(raw: &str) -> (Option<String>, Vec<AsrSeg>) {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "");
    let mut lang: Option<String> = None;
    let mut out: Vec<AsrSeg> = Vec::new();
    for block in normalized.split("\n\n") {
        let lines: Vec<&str> = block
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if lines.is_empty() {
            continue;
        }
        let Some(ti) = lines.iter().position(|l| l.contains("-->")) else {
            continue;
        };
        let Some((a, b)) = lines[ti].split_once("-->") else {
            continue;
        };
        let (Some(start_ms), Some(end_ms)) = (parse_srt_ms(a), parse_srt_ms(b)) else {
            continue;
        };
        let seq = lines[..ti]
            .first()
            .and_then(|l| l.parse::<u32>().ok())
            .unwrap_or(out.len() as u32 + 1);
        let body = lines[ti + 1..].join(" ");
        let (seg_lang, text) = split_funasr_tags(&body);
        if lang.is_none() && seg_lang.is_some() {
            lang = seg_lang.clone();
        }
        if text.is_empty() {
            continue;
        }
        out.push(AsrSeg {
            seq,
            start_ms,
            end_ms,
            text,
            lang: seg_lang,
        });
    }
    (lang, out)
}

/// SenseVoice 原生调用：`-m model [--vad vad] -a wav <extra>`，stdout 原样返回（UTF-8）。
fn run_sensevoice_raw(
    bin: &Path,
    model: &str,
    vad: Option<&str>,
    wav: &Path,
    extra: &[&str],
) -> Result<String, String> {
    let mut cmd = Command::new(bin);
    cmd.arg("-m").arg(model);
    if let Some(v) = vad.filter(|v| !v.is_empty()) {
        cmd.arg("--vad").arg(v);
    }
    cmd.arg("-a").arg(wav);
    cmd.args(extra);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().map_err(|e| {
        format!(
            "asr: 启动 llama-funasr-sensevoice 失败（{}）：{e}",
            bin.display()
        )
    })?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: String = err
            .lines()
            .rev()
            .take(3)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" / ");
        return Err(format!(
            "SenseVoice 失败（{:?}）：{}",
            out.status.code(),
            tail.chars().take(200).collect::<String>()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// SenseVoice Small：`llama-funasr-sensevoice -m model [--vad vad] -a wav`，文本走 stdout（UTF-8）。
fn run_sensevoice(
    bin: &Path,
    model: &str,
    vad: Option<&str>,
    wav: &Path,
) -> Result<String, String> {
    let raw = run_sensevoice_raw(bin, model, vad, wav, &[])?;
    Ok(clean_funasr_text(&raw))
}

/// C1：`--srt --keep-tags` → 真时间轴段 + 语种标签；无有效段返回 Err，由调用方退回单段。
fn run_sensevoice_srt(
    bin: &Path,
    model: &str,
    vad: Option<&str>,
    wav: &Path,
) -> Result<(Option<String>, Vec<AsrSeg>), String> {
    let raw = run_sensevoice_raw(bin, model, vad, wav, &["--srt", "--keep-tags"])?;
    let (lang, segs) = parse_srt(&raw);
    if segs.is_empty() {
        return Err("SRT 输出没有有效段".into());
    }
    Ok((lang, segs))
}

/// 读 WAV 头算实际时长（毫秒）：按 `fmt ` 的 byteRate 与 `data` 块大小估算；
/// 截断文件用剩余字节数（`endMs` 不再硬编码 1000ms，C3 的单段兜底也用它）。
fn wav_duration_ms(path: &Path) -> Option<u64> {
    let b = std::fs::read(path).ok()?;
    if b.len() < 44 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return None;
    }
    let mut i = 12usize;
    let mut byte_rate = 0u32;
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let size = u32::from_le_bytes([b[i + 4], b[i + 5], b[i + 6], b[i + 7]]) as usize;
        if id == b"fmt " && i + 20 <= b.len() {
            byte_rate = u32::from_le_bytes([b[i + 16], b[i + 17], b[i + 18], b[i + 19]]);
        }
        if id == b"data" {
            if byte_rate == 0 {
                return None;
            }
            let data_size = (b.len() - (i + 8)).min(size);
            return Some((data_size as u64) * 1000 / byte_rate as u64);
        }
        let step = 8usize.saturating_add(size).saturating_add(size & 1);
        if step == 0 {
            break;
        }
        i = i.saturating_add(step);
    }
    None
}

/// Fun-ASR-Nano 托底：`llama-funasr-cli --enc enc.gguf -m llm.gguf [--vad vad] -a wav`。
fn run_nano(
    bin: &Path,
    enc: &str,
    llm: &str,
    vad: Option<&str>,
    wav: &Path,
) -> Result<String, String> {
    let mut cmd = Command::new(bin);
    cmd.arg("--enc").arg(enc).arg("-m").arg(llm);
    if let Some(v) = vad.filter(|v| !v.is_empty()) {
        cmd.arg("--vad").arg(v);
    }
    cmd.arg("-a").arg(wav);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd
        .output()
        .map_err(|e| format!("asr: 启动 llama-funasr-cli 失败（{}）：{e}", bin.display()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: String = err
            .lines()
            .rev()
            .take(3)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" / ");
        return Err(format!(
            "Fun-ASR-Nano 失败（{:?}）：{}",
            out.status.code(),
            tail.chars().take(200).collect::<String>()
        ));
    }
    Ok(clean_funasr_text(&String::from_utf8_lossy(&out.stdout)))
}

/// FFmpeg dshow 抓一段麦克风到 16k 单声道 WAV（仅 whisper 引擎下使用）。
fn capture_dshow(ffmpeg: &Path, secs: u32) -> Result<PathBuf, String> {
    let dev = dshow_audio_device(ffmpeg)?;
    let wav = temp_path("wav");
    let mut cmd = Command::new(ffmpeg);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "dshow",
        "-i",
    ])
    .arg(format!("audio={dev}"))
    .args([
        "-t",
        &secs.clamp(2, 4).to_string(),
        "-ar",
        "16000",
        "-ac",
        "1",
        "-c:a",
        "pcm_s16le",
    ])
    .arg(&wav)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().map_err(|e| format!("asr: 录制失败：{e}"))?;
    if !out.status.success() || !wav.is_file() {
        let _ = std::fs::remove_file(&wav);
        return Err(format!(
            "asr: 录制失败：{}",
            String::from_utf8_lossy(&out.stderr)
                .trim()
                .chars()
                .take(160)
                .collect::<String>()
        ));
    }
    Ok(wav)
}

/// 找 FFmpeg dshow 的第一块音频设备（返回设备友好名，如 "USBAudio2.0 麦克风"）。
fn dshow_audio_device(ffmpeg: &Path) -> Result<String, String> {
    let mut list_cmd = Command::new(ffmpeg);
    list_cmd
        .args([
            "-hide_banner",
            "-list_devices",
            "true",
            "-f",
            "dshow",
            "-i",
            "dummy",
        ])
        .stdin(Stdio::null());
    // 每次按下语音键都会枚举设备：GUI 进程拉控制台程序不带 CREATE_NO_WINDOW 会闪黑框。
    #[cfg(windows)]
    list_cmd.creation_flags(CREATE_NO_WINDOW);
    let list = list_cmd
        .output()
        .map_err(|e| format!("asr: 启动 FFmpeg 失败：{e}"))?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&list.stdout),
        String::from_utf8_lossy(&list.stderr)
    );
    for line in text.lines() {
        if !line.contains("(audio)") {
            continue;
        }
        if let (Some(a), Some(b)) = (line.find('"'), line.rfind('"')) {
            if b > a + 1 {
                return Ok(line[a + 1..b].to_string());
            }
        }
    }
    // 枚举没找到音频设备时留下现场（ffmpeg 路径 / 返回码 / 输出摘要），避免只剩一句「无设备」没法排查。
    fluxhub::elog!(
        "[asr] dshow_audio_none ffmpeg={} status={:?} stdout={} stderr={} head={:?}",
        ffmpeg.display(),
        list.status.code(),
        list.stdout.len(),
        list.stderr.len(),
        text.chars().take(180).collect::<String>()
    );
    Err("asr: 未找到可用录音设备（FFmpeg dshow 没有 audio 设备）".into())
}

// ---------------------------------------------------------------------------
// 命令入口
// ---------------------------------------------------------------------------

fn route_json(text: &str) -> (Value, Option<String>) {
    match normalize_voice(text) {
        Some(a) => {
            let id = a.as_id().to_string();
            (json!(id), Some(id))
        }
        None => (Value::Null, None),
    }
}

/// 候选 C：规则命中零推理直接回动作；规则未命中且文本可识别时启动后台语义兜底
/// （`ai_voice::request` 只入队立刻返回，本命令不等模型）；返回值第三项 = 语义解析在途。
///
/// P0-A：`voice_id` / `voice_epoch` 是语音键轮的会话令牌（运维/文件入口传 `None` 保持旧行为）；
/// 令牌随语义兜底一起带到 `commit` / `emit` 前复核，取消或换轮后迟到的语义结果不下发。
/// `voice_stop { route }`：缺省 true（保持按住说话的命令路由）；显式 `false` 只返回识别文本
/// （桌宠对话用：用户对果果说的话不执行遥控动作，也不触发后台语义推理）。
fn route_wanted(args: &Value) -> bool {
    args.get("route").and_then(Value::as_bool).unwrap_or(true)
}

fn route_json_with_fallback(
    app: &AppHandle,
    text: &str,
    voice_id: Option<u64>,
    voice_epoch: Option<u64>,
) -> (Value, Option<String>, bool) {
    let (action, action_id) = route_json(text);
    if action_id.is_some() {
        return (action, action_id, false);
    }
    let pending = crate::ai_voice::request(app, text, voice_id, voice_epoch);
    (action, action_id, pending)
}

/// `asr_probe {}` → 当前可用引擎与原因（不伪造可用）。
pub fn probe(args: &Value) -> Result<Value, String> {
    let enabled = fluxhub::shell::host_api::plugin_enabled(PLUGIN_ID);
    let cfg = load_cfg();
    let refresh = args
        .get("refresh")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if refresh {
        let _ = sapi_info(true);
    }
    let pick = pick_engine(&cfg);
    let languages: Vec<String> = pick
        .sapi
        .as_ref()
        .map(|i| {
            let mut v: Vec<String> = i.recognizers.iter().map(|(c, _)| c.clone()).collect();
            v.sort();
            v.dedup();
            v
        })
        .unwrap_or_default();
    let version = pick
        .sapi
        .as_ref()
        .and_then(|i| i.recognizers.first().map(|(_, n)| n.clone()))
        .or_else(|| {
            pick.sensevoice
                .as_ref()
                .map(|(b, m, _)| format!("{} + {}", b.display(), m))
        })
        .or_else(|| {
            pick.nano
                .as_ref()
                .map(|(b, e, l)| format!("{} + {} + {}", b.display(), e, l))
        })
        .or_else(|| {
            pick.whisper_bin
                .as_ref()
                .map(|p| p.to_string_lossy().to_string())
        });
    let binary = pick
        .sensevoice
        .as_ref()
        .map(|(b, _, _)| b.to_string_lossy().to_string())
        .or_else(|| {
            pick.nano
                .as_ref()
                .map(|(b, _, _)| b.to_string_lossy().to_string())
        })
        .or_else(|| {
            pick.whisper_bin
                .as_ref()
                .map(|p| p.to_string_lossy().to_string())
        });
    let model = pick
        .sensevoice
        .as_ref()
        .map(|(_, m, _)| m.clone())
        .or_else(|| pick.nano.as_ref().map(|(_, e, l)| format!("{e} + {l}")))
        .or_else(|| pick.model.clone());
    Ok(json!({
        "pluginId": PLUGIN_ID,
        "enabled": enabled,
        "available": enabled && pick.engine != "none",
        "engine": pick.engine,
        "binary": binary,
        "model": model,
        "funasrVad": pick.funasr_vad,
        "fallback": if pick.engine == ENGINE_FUNASR_SENSEVOICE && pick.nano.is_some() { json!(ENGINE_FUNASR_NANO) } else { Value::Null },
        // 候选 D：主/次引擎都就绪时语音入口走并发候选 + 仲裁（不是串行托底）。
        "dualEngines": pick.engine == ENGINE_FUNASR_SENSEVOICE && pick.nano.is_some(),
        "voiceHold": true,
        "language": cfg.language,
        "sliceS": cfg.slice_s,
        "languages": languages,
        "version": version,
        "reason": pick.reason,
        "arbitrate": asr_arbiter::status(),
    }))
}

fn funasr_vad_of(pick: &EnginePick) -> Option<&str> {
    pick.funasr_vad.as_deref()
}

/// 一次识别结果（候选 D 起统一承载胜出引擎与换台丢弃标记）。
#[derive(Debug, Clone)]
struct Recognize {
    text: String,
    confidence: u32,
    /// 实际产出文本的引擎（双引擎时是仲裁胜者，不是配置主引擎）。
    engine: &'static str,
    /// 候选收集完成前换台（`LIVE_GEN` 变更）→ 全部候选丢弃。
    stale: bool,
}

impl Recognize {
    fn stale() -> Self {
        Self {
            text: String::new(),
            confidence: 0,
            engine: "arbitrate",
            stale: true,
        }
    }
}

/// 次引擎用 WAV 临时副本：主引擎快通返回后调用方会删原文件，仍在跑的次引擎
/// 线程/子进程读副本并在结束时自行清理（不遗留临时文件、不阻塞主路径）。
fn copy_wav_temp(wav: &Path) -> Result<PathBuf, String> {
    let dst = temp_path("wav");
    std::fs::copy(wav, &dst).map_err(|e| format!("复制候选音频失败：{e}"))?;
    Ok(dst)
}

/// 串行识别（主 → 失败才托底；不做并发仲裁、不做代次判定）：
/// 供 `asr_stream` 的实时窗口（`stream_srt` / `stream_prefix`）与单引擎兜底复用，
/// 保护 C4 每句 ≤3 次 ASR 的窗口预算，不在这里额外拉起次引擎。
/// 置信度按候选 D 的规则估计（干净输出仍为 SenseVoice 88 / Nano 84）。
fn recognize_with(
    _cfg: &AsrCfg,
    pick: &EnginePick,
    wav: &Path,
    lang: &str,
) -> Result<(String, u32), String> {
    match pick.engine {
        ENGINE_FUNASR_SENSEVOICE => {
            let (bin, model, vad) = pick
                .sensevoice
                .as_ref()
                .ok_or_else(|| "asr: SenseVoice 未就绪".to_string())?;
            match run_sensevoice(bin, model, vad.as_deref(), wav) {
                Ok(t) => {
                    let conf = asr_arbiter::estimate_confidence(ENGINE_FUNASR_SENSEVOICE, &t);
                    Ok((t, conf))
                }
                Err(primary) => {
                    // 托底：SenseVoice 报错时自动换 Fun-ASR-Nano 再识别一次。
                    if let Some((nb, enc, llm)) = &pick.nano {
                        match run_nano(nb, enc, llm, funasr_vad_of(pick), wav) {
                            Ok(t) => {
                                fluxhub::elog!(
                                    "[asr] SenseVoice 失败，已由 Fun-ASR-Nano 托底：{primary}"
                                );
                                let conf = asr_arbiter::estimate_confidence(ENGINE_FUNASR_NANO, &t);
                                Ok((t, conf))
                            }
                            Err(fallback) => {
                                Err(format!("{primary}；Fun-ASR-Nano 托底也失败：{fallback}"))
                            }
                        }
                    } else {
                        Err(primary)
                    }
                }
            }
        }
        ENGINE_FUNASR_NANO => {
            let (bin, enc, llm) = pick
                .nano
                .as_ref()
                .ok_or_else(|| "asr: Fun-ASR-Nano 未就绪".to_string())?;
            let t = run_nano(bin, enc, llm, funasr_vad_of(pick), wav)?;
            let conf = asr_arbiter::estimate_confidence(ENGINE_FUNASR_NANO, &t);
            Ok((t, conf))
        }
        ENGINE_WHISPER => {
            let bin = pick
                .whisper_bin
                .as_ref()
                .ok_or_else(|| "asr: whisper 未就绪".to_string())?;
            let model = pick.model.as_deref().unwrap_or("");
            let text = run_whisper_file(bin, model, lang, wav)?;
            let conf = if text.is_empty() { 0 } else { 80 };
            Ok((text, conf))
        }
        ENGINE_SAPI => run_sapi_wave(wav, lang),
        _ => Err(pick
            .reason
            .clone()
            .unwrap_or_else(|| "asr: 没有可用的语音识别引擎".into())),
    }
}

/// 候选 D：识别入口（单/双引擎统一出口）。
///
/// 配置了 SenseVoice + Fun-ASR-Nano 时**并发**跑两引擎，候选交内核 `arbitrate` 取唯一胜者
/// （置信度=规则估计；主引擎干净高置信时按 `DUAL_GRACE` 快通，不让语音键等慢引擎）。
/// `gate = Some(gen)`（直播/语音键路径）：开始前与候选收集完成后各校验一次 `LIVE_GEN`，
/// 换台 → 全部候选丢弃（返回 `stale` 空结果，不产出文本/动作）；`None`（文件级调用）不随换台失效。
fn recognize_arbitrated(
    cfg: &AsrCfg,
    pick: &EnginePick,
    wav: &Path,
    lang: &str,
    gate: Option<u64>,
) -> Result<Recognize, String> {
    let still_current = || gate.is_none_or(crate::live_state::gen_matches);
    if !still_current() {
        asr_arbiter::record(&asr_arbiter::Verdict::Stale, false, &[]);
        return Ok(Recognize::stale());
    }
    if pick.engine == ENGINE_FUNASR_SENSEVOICE {
        if let (Some((sbin, smodel, svad)), Some((nbin, nenc, nllm))) =
            (pick.sensevoice.as_ref(), pick.nano.as_ref())
        {
            let nano_wav = match copy_wav_temp(wav) {
                Ok(p) => p,
                Err(e) => {
                    fluxhub::elog!("[asr] 候选音频副本创建失败，回落串行：{e}");
                    let (text, confidence) = recognize_with(cfg, pick, wav, lang)?;
                    if !still_current() {
                        asr_arbiter::record(&asr_arbiter::Verdict::Stale, false, &[]);
                        return Ok(Recognize::stale());
                    }
                    return Ok(Recognize {
                        text,
                        confidence,
                        engine: pick.engine,
                        stale: false,
                    });
                }
            };
            let sbin = sbin.clone();
            let smodel = smodel.clone();
            let svad = svad.clone();
            let wav_p = wav.to_path_buf();
            let primary_call = move || run_sensevoice(&sbin, &smodel, svad.as_deref(), &wav_p);
            let nbin = nbin.clone();
            let nenc = nenc.clone();
            let nllm = nllm.clone();
            let vad_n = funasr_vad_of(pick).map(str::to_string);
            let secondary_call = move || {
                let r = run_nano(&nbin, &nenc, &nllm, vad_n.as_deref(), &nano_wav);
                let _ = std::fs::remove_file(&nano_wav);
                r
            };
            let (outcomes, fast_accepted) = asr_arbiter::race(
                asr_arbiter::SENSEVOICE,
                primary_call,
                asr_arbiter::NANO,
                secondary_call,
                asr_arbiter::DUAL_GRACE,
            );
            // 候选收集完成后做最终代次判定：换台 → 全部候选丢弃（不只是丢弃胜者）。
            let verdict = asr_arbiter::arbitrate_outcomes(&outcomes, still_current());
            asr_arbiter::record(&verdict, fast_accepted, &outcomes);
            return match verdict {
                asr_arbiter::Verdict::Winner {
                    engine,
                    text,
                    confidence,
                    considered,
                    ..
                } => {
                    fluxhub::elog!(
                        "[asr] 仲裁 engine={engine} confidence={confidence} considered={considered} fastAccepted={fast_accepted} text={}",
                        text.chars().take(40).collect::<String>()
                    );
                    Ok(Recognize {
                        text,
                        confidence,
                        engine,
                        stale: false,
                    })
                }
                asr_arbiter::Verdict::Stale => Ok(Recognize::stale()),
                asr_arbiter::Verdict::Failed { reason } => {
                    Err(format!("asr: 双引擎并发候选均失败（{reason}）"))
                }
            };
        }
    }
    // 单引擎（仅 SenseVoice / 仅 Nano / whisper / SAPI）：沿用既有路径 + 代次判定。
    let (text, confidence) = recognize_with(cfg, pick, wav, lang)?;
    if !still_current() {
        asr_arbiter::record(&asr_arbiter::Verdict::Stale, false, &[]);
        return Ok(Recognize::stale());
    }
    Ok(Recognize {
        text,
        confidence,
        engine: pick.engine,
        stale: false,
    })
}

/// 文件级识别结果（文本 / 置信度 / 语种 / 段 / 胜出引擎）。
struct TrackOut {
    text: String,
    confidence: u32,
    lang: String,
    segs: Vec<AsrSeg>,
    engine: &'static str,
}

/// 识别文件并给出「文本 / 置信度 / 语种 / 真时间轴段」（C1+C2+C3）：
/// SenseVoice 走 `--srt --keep-tags`；`--srt` 不可用或无有效段时退回纯文本单段
/// （`endMs` 取 WAV 实际时长，不再是硬编码 1000ms）。其它引擎仍是单段 0→时长。
fn recognize_file_track(
    cfg: &AsrCfg,
    pick: &EnginePick,
    wav: &Path,
    requested_lang: &str,
) -> Result<TrackOut, String> {
    if pick.engine == ENGINE_FUNASR_SENSEVOICE {
        if let Some((bin, model, vad)) = pick.sensevoice.as_ref() {
            match run_sensevoice_srt(bin, model, vad.as_deref(), wav) {
                Ok((lang, segs)) => {
                    let text = segs
                        .iter()
                        .map(|s| s.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" ");
                    let lang = lang.unwrap_or_else(|| requested_lang.to_string());
                    let confidence =
                        asr_arbiter::estimate_confidence(ENGINE_FUNASR_SENSEVOICE, &text);
                    return Ok(TrackOut {
                        text,
                        confidence,
                        lang,
                        segs,
                        engine: ENGINE_FUNASR_SENSEVOICE,
                    });
                }
                Err(e) => {
                    fluxhub::elog!("[asr] SRT 输出不可用，尝试 --keep-tags 纯文本单段：{e}");
                    if let Ok(raw) =
                        run_sensevoice_raw(bin, model, vad.as_deref(), wav, &["--keep-tags"])
                    {
                        let (tag_lang, text) = split_funasr_tags(&raw);
                        if !text.is_empty() {
                            let lang = tag_lang.unwrap_or_else(|| requested_lang.to_string());
                            let seg = AsrSeg {
                                seq: 1,
                                start_ms: 0,
                                end_ms: wav_duration_ms(wav).unwrap_or(1000),
                                text: text.clone(),
                                lang: Some(lang.clone()),
                            };
                            let confidence =
                                asr_arbiter::estimate_confidence(ENGINE_FUNASR_SENSEVOICE, &text);
                            return Ok(TrackOut {
                                text,
                                confidence,
                                lang: lang.clone(),
                                segs: vec![seg],
                                engine: ENGINE_FUNASR_SENSEVOICE,
                            });
                        }
                    }
                }
            }
        }
    }
    // 兜底路径：配置了主/次引擎时走候选 D 并发仲裁；文件级调用不随换台失效（gate=None）。
    let rec = recognize_arbitrated(cfg, pick, wav, requested_lang, None)?;
    let text = rec.text;
    let segs = if text.trim().is_empty() || rec.stale {
        Vec::new()
    } else {
        vec![AsrSeg {
            seq: 1,
            start_ms: 0,
            end_ms: wav_duration_ms(wav).unwrap_or(1000),
            text: text.clone(),
            lang: None,
        }]
    };
    Ok(TrackOut {
        text,
        confidence: rec.confidence,
        lang: requested_lang.to_string(),
        segs,
        engine: rec.engine,
    })
}

// ---------------------------------------------------------------------------
// C4 路线 A：给 `asr_stream` 复用的壳层入口（内核 seam / manifest 零改动）
// ---------------------------------------------------------------------------

/// 批窗口粗筛：一次 `--srt --keep-tags` 拿真时间轴 + 语种标签。
/// SenseVoice 不可用时降级为单段纯文本（`endMs` 用 WAV 实际时长），原文轨不断。
pub(crate) fn stream_srt(wav: &Path) -> Result<(Option<String>, Vec<AsrSeg>), String> {
    let cfg = load_cfg();
    let pick = pick_engine(&cfg);
    if pick.engine == ENGINE_FUNASR_SENSEVOICE {
        if let Some((bin, model, vad)) = pick.sensevoice.as_ref() {
            return run_sensevoice_srt(bin, model, vad.as_deref(), wav);
        }
    }
    let (text, _) = recognize_with(&cfg, &pick, wav, &cfg.language)?;
    if text.trim().is_empty() {
        return Ok((None, Vec::new()));
    }
    Ok((
        None,
        vec![AsrSeg {
            seq: 1,
            start_ms: 0,
            end_ms: wav_duration_ms(wav).unwrap_or(1000),
            text,
            lang: None,
        }],
    ))
}

/// F6：毫秒 → 整数帧（`(ms*16000+500)/1000`），切点严格用样本索引、禁止左 padding。
pub(crate) fn ms_to_frames(ms: u64) -> u64 {
    ms.saturating_mul(16000).saturating_add(500) / 1000
}

/// 校验 16k/mono/s16le 并定位 data 块；返回 (数据起点, 可用字节数, 帧数)。
fn wav_layout(b: &[u8]) -> Result<(usize, usize, u64), String> {
    if b.len() < 44 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err("asr_stream: 不是有效 WAV".into());
    }
    let mut i = 12usize;
    let mut rate = 0u32;
    let mut channels = 0u16;
    let mut bits = 0u16;
    let mut byte_rate = 0u32;
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let size = u32::from_le_bytes([b[i + 4], b[i + 5], b[i + 6], b[i + 7]]) as usize;
        if id == b"fmt " && i + 24 <= b.len() {
            channels = u16::from_le_bytes([b[i + 10], b[i + 11]]);
            rate = u32::from_le_bytes([b[i + 12], b[i + 13], b[i + 14], b[i + 15]]);
            byte_rate = u32::from_le_bytes([b[i + 16], b[i + 17], b[i + 18], b[i + 19]]);
            bits = u16::from_le_bytes([b[i + 22], b[i + 23]]);
        }
        if id == b"data" {
            let avail = (b.len() - (i + 8)).min(size);
            if rate != 16000 || channels != 1 || bits != 16 || byte_rate != 32000 {
                return Err("asr_stream: 窗口音频必须是 16k/mono/s16le PCM".into());
            }
            return Ok((i + 8, avail / 2 * 2, (avail / 2) as u64));
        }
        let step = 8usize.saturating_add(size).saturating_add(size & 1);
        if step == 0 {
            break;
        }
        i = i.saturating_add(step);
    }
    Err("asr_stream: WAV 缺少 data 块".into())
}

/// WAV 的 data 帧数（供 `asr_stream` 的文件窗口源判断 EOF）。
pub(crate) fn wav_frames(wav: &Path) -> Result<u64, String> {
    let b = std::fs::read(wav).map_err(|e| format!("asr_stream: 读取 WAV 失败：{e}"))?;
    Ok(wav_layout(&b)?.2)
}

/// 按**帧**取 WAV 窗口并重写 44 字节头：F6 的整数样本索引，绝无左 padding。
pub(crate) fn wav_window(wav: &Path, from_frames: u64, frames: u64) -> Result<PathBuf, String> {
    let b = std::fs::read(wav).map_err(|e| format!("asr_stream: 读取 WAV 失败：{e}"))?;
    let (start, avail, total) = wav_layout(&b)?;
    let from = from_frames.min(total);
    let take = frames.min(total.saturating_sub(from));
    let a = start + (from as usize) * 2;
    let z = a + (take as usize) * 2;
    if z > start + avail {
        return Err("asr_stream: 窗口越界".into());
    }
    let out = temp_path("wav");
    write_wav_16k_mono(&b[a..z], &out)?;
    Ok(out)
}

/// 从持续追加的裸 PCM 文件里按帧取窗口（C4 采集侧与 `voice` 同款裸 PCM 写法）。
pub(crate) fn pcm_window(pcm: &Path, from_bytes: u64, frames: u64) -> Result<PathBuf, String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(pcm).map_err(|e| format!("asr_stream: 读取 PCM 失败：{e}"))?;
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let want = (frames as usize).saturating_mul(2);
    let from = (from_bytes as usize).min(len as usize);
    let n = want.min((len as usize).saturating_sub(from) / 2 * 2);
    let mut buf = vec![0u8; n];
    f.seek(SeekFrom::Start(from as u64))
        .map_err(|e| format!("asr_stream: PCM 定位失败：{e}"))?;
    f.read_exact(&mut buf)
        .map_err(|e| format!("asr_stream: PCM 读取失败：{e}"))?;
    let out = temp_path("wav");
    write_wav_16k_mono(&buf, &out)?;
    Ok(out)
}

/// 段尾确认窗：取 `[from_ms, upto_ms)` 帧精确切片后走同一条引擎降级链（O6），只回文本不做 SRT 解析。
///
/// 切片起点必须对齐本段段首（`from_ms`）：从窗口 0 帧起会把前面各段也算进 `hyp`，
/// 与本段局部 `shown` 的前缀比对必然失配 → 整段误落粗文本兜底（实测非首段全部 fallback）。
pub(crate) fn stream_prefix(wav: &Path, from_ms: u64, upto_ms: u64) -> Result<String, String> {
    let a = ms_to_frames(from_ms);
    let b = ms_to_frames(upto_ms);
    let take = b.saturating_sub(a);
    if take == 0 {
        // 空切片不调引擎（调用方按不可用处理）。
        return Ok(String::new());
    }
    let sliced = wav_window(wav, a, take)?;
    let cfg = load_cfg();
    let pick = pick_engine(&cfg);
    let r = recognize_with(&cfg, &pick, &sliced, &cfg.language);
    let _ = std::fs::remove_file(&sliced);
    Ok(r?.0)
}

/// FFmpeg dshow 的第一块音频设备友好名（C4 麦克风连续录制复用）。
pub(crate) fn dshow_device() -> Result<String, String> {
    let ff = crate::relay::find_ffmpeg()
        .ok_or_else(|| "asr_stream: 采集需要 FFmpeg（未找到）".to_string())?;
    dshow_audio_device(&ff)
}

pub(crate) fn ffmpeg_path() -> Result<PathBuf, String> {
    crate::relay::find_ffmpeg().ok_or_else(|| "asr_stream: 采集需要 FFmpeg（未找到）".to_string())
}

/// FFmpeg「dshow → 裸 PCM 落盘」的输出参数（`voice_start` 与 `asr_stream::PcmTailSource` 共用）。
///
/// `-flush_packets 1` 是 P0 修复点：默认 FFmpeg 会把写出的 PCM 攒在它自己的缓冲里，
/// 采集中途目标文件可能一直是 0 字节；一旦进程被收尾（`asr_voice_cancel` / 看门狗 / 换台），
/// 录到的内容一段都读不出来（实测 dshow 4s 强杀 = 0 字节）。加它以后每个音频包立刻落盘。
pub(crate) fn pcm_out_args(sample_rate: u32) -> Vec<String> {
    vec![
        "-ar".into(),
        sample_rate.to_string(),
        "-ac".into(),
        "1".into(),
        "-f".into(),
        "s16le".into(),
        "-flush_packets".into(),
        "1".into(),
    ]
}

/// `asr_recognize_file { path, language? }`：识别本地音频文件（WAV / 可被引擎读取的音频）。
pub fn recognize_file(app: &AppHandle, args: &Value) -> Result<Value, String> {
    if !fluxhub::shell::host_api::plugin_enabled(PLUGIN_ID) {
        return Err("com.acme.asr 未启用：请先到「插件市场 → 本地 ASR 语音识别」启用".into());
    }
    let raw = args
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .trim_matches('"');
    if raw.is_empty() {
        return Err("asr_recognize_file: 缺少音频文件路径（path）".into());
    }
    let wav = PathBuf::from(raw);
    if !wav.is_file() {
        return Err(format!("asr_recognize_file: 文件不存在：{raw}"));
    }
    let cfg = load_cfg();
    let pick = pick_engine(&cfg);
    if pick.engine == "none" {
        return Err(format!(
            "asr_recognize_file: 没有可用的语音识别引擎（{}）",
            pick.reason.unwrap_or_default()
        ));
    }
    let lang = args
        .get("language")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&cfg.language)
        .to_string();
    let track = recognize_file_track(&cfg, &pick, &wav, &lang)?;
    let text = track.text;
    let confidence = track.confidence;
    let language = track.lang;
    let segs = track.segs;
    let recognized = !text.trim().is_empty();
    let (action, action_id, semantic_pending) = if recognized {
        // 文件识别没有语音键会话：传 null 令牌保持旧行为（只校验换台代次）。
        route_json_with_fallback(app, &text, None, None)
    } else {
        (Value::Null, None, false)
    };
    let segments: Vec<Value> = if recognized {
        segs.iter()
            .map(|s| {
                json!({
                    "seq": s.seq,
                    "startMs": s.start_ms,
                    "endMs": s.end_ms,
                    "text": s.text,
                    "language": s.lang.clone().unwrap_or_else(|| language.clone()),
                    "final": true,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    Ok(json!({
        "pluginId": PLUGIN_ID,
        "engine": pick.engine,
        "winnerEngine": track.engine,
        "language": language,
        "text": text,
        "confidence": confidence,
        "recognized": recognized,
        "stale": false,
        "action": action,
        "actionId": action_id,
        "semanticPending": semantic_pending,
        "segments": segments,
    }))
}

// ---------------------------------------------------------------------------
// C5：ASR → MT 串联（asr_translate_file）
// ---------------------------------------------------------------------------

/// 批 2.5 / D4 缓存单主：原 `TR_CACHE`（HashMap、满即清、键公式分叉）已淘汰。
/// `asr_translate_file` 与 `translation_route` 共用 `backend_router::prod()` 的 LRU 池，
/// 键统一由 `backend_router::cache_key` 生成（含 backend 名 + provider/model/endpoint），
/// 落盘 / 淘汰策略只在 router 一处演进。

/// 译文缓存键归一化（O5 约定）：全角 ASCII→半角、表意空格→空格、空白折叠 + trim。
pub(crate) fn norm_for_cache(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let c = match ch {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            _ => ch,
        };
        out.push(c);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// MT 分批：首批 4 句，之后每批 12 句（与 `bilingual.rs` 的 CHUNK_FIRST/CHUNK 一致）。
fn mt_chunk_ranges(n: usize) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0usize;
    let mut first = true;
    while start < n {
        let cap = if first { 4 } else { 12 };
        let end = (start + cap).min(n);
        ranges.push((start, end));
        start = end;
        first = false;
    }
    ranges
}

/// 逐段翻译结果：条数与输入一致；失败/未配置时 `translated[i]` 保留原文（`degraded=true`）。
#[derive(Debug, Clone, PartialEq)]
struct MtOutcome {
    translated: Vec<String>,
    cached: Vec<bool>,
    degraded: bool,
    reason: Option<String>,
}

/// 核心：查缓存 → 分批调 `translate_batch_auto`（F1：单句直走单句接口）→ 批量失败逐句兜底
/// → 第一句也失败就整批起保留原文（不让 12×6s 阻塞）。`cfg=None` 表示翻译未启用/未配置。
fn translate_segments_core(
    cfg: Option<&crate::translate_online::CloudCfg>,
    texts: &[String],
    from: &str,
    to: &str,
) -> MtOutcome {
    let n = texts.len();
    let mut translated: Vec<String> = texts.to_vec();
    let mut cached = vec![false; n];
    if n == 0 {
        return MtOutcome {
            translated,
            cached,
            degraded: false,
            reason: None,
        };
    }
    let Some(cfg) = cfg else {
        return MtOutcome {
            translated,
            cached,
            degraded: true,
            reason: Some("翻译未启用或未配置，保留原文".into()),
        };
    };
    if from.eq_ignore_ascii_case(to) {
        // 源/目标同语种：不送模型，原样返回（不算降级）。
        return MtOutcome {
            translated,
            cached,
            degraded: false,
            reason: None,
        };
    }
    // D4：唯一缓存池；键公式与 `translation_route` 完全一致，故两条链路可互相命中。
    let router = crate::backend_router::prod();
    let key_of = |t: &str| crate::backend_router::cache_key(t, from, to, router.local_name(), cfg);
    let mut pending: Vec<usize> = Vec::new();
    for (i, t) in texts.iter().enumerate() {
        if t.trim().is_empty() {
            continue;
        }
        if let Some(hit) = router.cache_lookup(&key_of(t)) {
            translated[i] = hit;
            cached[i] = true;
        } else {
            pending.push(i);
        }
    }
    let mut degraded = false;
    let mut reason: Option<String> = None;
    for (s, e) in mt_chunk_ranges(pending.len()) {
        if degraded {
            break;
        }
        let chunk: Vec<String> = pending[s..e].iter().map(|&i| texts[i].clone()).collect();
        match crate::translate_online::translate_batch_auto(cfg, &chunk, from, to) {
            Ok(v) if v.len() == chunk.len() => {
                for (k, tr) in v.into_iter().enumerate() {
                    let idx = pending[s + k];
                    translated[idx] = tr.clone();
                    router.cache_store(key_of(&texts[idx]), tr); // LRU 淘汰由 router 统一负责
                }
            }
            Ok(v) => {
                degraded = true;
                reason = Some(format!(
                    "批量译文条数不符（{}≠{}），保留原文",
                    v.len(),
                    chunk.len()
                ));
            }
            Err(batch_err) => {
                fluxhub::elog!("[asr] mt batch miss → 单句兜底：{batch_err}");
                let mut failed: Option<String> = None;
                for (k, item) in chunk.iter().enumerate() {
                    match crate::translate_online::translate_remote(cfg, item, from, to) {
                        Ok(tr) => {
                            let idx = pending[s + k];
                            translated[idx] = tr.clone();
                            router.cache_store(key_of(&texts[idx]), tr);
                        }
                        Err(e) => {
                            failed = Some(e);
                            break;
                        }
                    }
                }
                if let Some(e) = failed {
                    degraded = true;
                    reason = Some(e);
                }
            }
        }
    }
    MtOutcome {
        translated,
        cached,
        degraded,
        reason,
    }
}

/// `asr_translate_file { path, language?, to? }`：本地音频 → SenseVoice `--srt` 真时间轴段
/// → 逐段翻译（C5）。`translated` 条数与 `segments` 一致；翻译失败/未配置时 `degraded:true`
/// 且 `translated` 保留原文（不伪造译文）。
pub fn translate_file(args: &Value) -> Result<Value, String> {
    if !fluxhub::shell::host_api::plugin_enabled(PLUGIN_ID) {
        return Err("com.acme.asr 未启用：请先到「插件市场 → 本地 ASR 语音识别」启用".into());
    }
    let mt_cfg = crate::translate_online::ready_cfg();
    translate_file_core(args, mt_cfg)
}

/// Core of `translate_file` with injectable MT config (`None` = MT disabled -> degrade).
fn translate_file_core(
    args: &Value,
    mt_cfg: Option<crate::translate_online::CloudCfg>,
) -> Result<Value, String> {
    let raw = args
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .trim_matches('"');
    if raw.is_empty() {
        return Err("asr_translate_file: 缺少音频文件路径（path）".into());
    }
    let wav = PathBuf::from(raw);
    if !wav.is_file() {
        return Err(format!("asr_translate_file: 文件不存在：{raw}"));
    }
    let cfg = load_cfg();
    let pick = pick_engine(&cfg);
    if pick.engine == "none" {
        return Err(format!(
            "asr_translate_file: 没有可用的语音识别引擎（{}）",
            pick.reason.unwrap_or_default()
        ));
    }
    let requested = args
        .get("language")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&cfg.language)
        .to_string();
    let track = recognize_file_track(&cfg, &pick, &wav, &requested)?;
    let text = track.text;
    let confidence = track.confidence;
    let from = track.lang;
    let segs = track.segs;
    let recognized = !text.trim().is_empty();
    let to = match args
        .get("to")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(s) => s.to_string(),
        None if from.to_ascii_lowercase().starts_with("zh") => "en".to_string(),
        None => "zh".to_string(),
    };
    let texts: Vec<String> = segs.iter().map(|s| s.text.clone()).collect();
    let outcome = if recognized {
        translate_segments_core(mt_cfg.as_ref(), &texts, &from, &to)
    } else {
        MtOutcome {
            translated: Vec::new(),
            cached: Vec::new(),
            degraded: false,
            reason: None,
        }
    };
    let segments: Vec<Value> = segs
        .iter()
        .enumerate()
        .map(|(i, s)| {
            json!({
                "seq": s.seq,
                "startMs": s.start_ms,
                "endMs": s.end_ms,
                "text": s.text,
                "language": s.lang.clone().unwrap_or_else(|| from.clone()),
                "final": true,
                "translated": outcome.translated.get(i).cloned().unwrap_or_else(|| s.text.clone()),
                "cached": outcome.cached.get(i).copied().unwrap_or(false),
            })
        })
        .collect();
    fluxhub::elog!(
        "[asr] translate_file engine={} lang={from}->{to} segs={} mtDegraded={} chars={}",
        pick.engine,
        segs.len(),
        outcome.degraded,
        text.chars().count()
    );
    Ok(json!({
        "pluginId": PLUGIN_ID,
        "engine": pick.engine,
        "winnerEngine": track.engine,
        "language": from,
        "to": to,
        "text": text,
        "confidence": confidence,
        "recognized": recognized,
        "degraded": outcome.degraded,
        "degradedReason": outcome.reason,
        "segments": segments,
    }))
}

static LISTENING: AtomicBool = AtomicBool::new(false);

struct ListenGuard;
impl Drop for ListenGuard {
    fn drop(&mut self) {
        LISTENING.store(false, Ordering::SeqCst);
    }
}

/// `asr_listen { language?, timeoutMs? }`：麦克风听一句并归一化成动作。
pub fn listen(app: &AppHandle, args: &Value) -> Result<Value, String> {
    if !fluxhub::shell::host_api::plugin_enabled(PLUGIN_ID) {
        return Err("com.acme.asr 未启用：请先到「插件市场 → 本地 ASR 语音识别」启用".into());
    }
    if LISTENING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("asr_listen: 正在聆听中，请稍候".into());
    }
    let _guard = ListenGuard;
    let cfg = load_cfg();
    let pick = pick_engine(&cfg);
    if pick.engine == "none" {
        return Err(format!(
            "asr_listen: 没有可用的语音识别引擎（{}）",
            pick.reason.unwrap_or_default()
        ));
    }
    let lang = args
        .get("language")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&cfg.language)
        .to_string();
    let timeout_ms = args
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .unwrap_or(6000)
        .clamp(1500, 15000);
    let gen = crate::live_state::current_gen();
    let rec = match pick.engine {
        ENGINE_SAPI => {
            let (text, confidence) = run_sapi_mic(&lang, timeout_ms)?;
            if crate::live_state::gen_matches(gen) {
                Recognize {
                    text,
                    confidence,
                    engine: ENGINE_SAPI,
                    stale: false,
                }
            } else {
                asr_arbiter::record(&asr_arbiter::Verdict::Stale, false, &[]);
                Recognize::stale()
            }
        }
        engine => {
            // whisper / FunASR：FFmpeg dshow 抓一段再交给引擎识别（FunASR 双引擎走候选 D 并发仲裁）。
            let ff = crate::relay::find_ffmpeg().ok_or_else(|| {
                format!("asr_listen: {engine} 模式需要 FFmpeg 采集麦克风（未找到 FFmpeg）")
            })?;
            let wav = capture_dshow(&ff, cfg.slice_s)?;
            let r = recognize_arbitrated(&cfg, &pick, &wav, &lang, Some(gen));
            let _ = std::fs::remove_file(&wav);
            r?
        }
    };
    let text = rec.text;
    let confidence = rec.confidence;
    let stale = rec.stale;
    let recognized = !stale && !text.trim().is_empty();
    let (action, action_id, semantic_pending) = if recognized {
        // `asr_listen` 不是语音键会话：传 null 令牌保持旧行为（只校验换台代次）。
        route_json_with_fallback(app, &text, None, None)
    } else {
        (Value::Null, None, false)
    };
    fluxhub::elog!(
        "[asr] listen engine={} winner={} stale={} lang={lang} recognized={recognized} text={}",
        pick.engine,
        rec.engine,
        stale,
        text.chars().take(40).collect::<String>()
    );
    Ok(json!({
        "pluginId": PLUGIN_ID,
        "engine": pick.engine,
        "winnerEngine": rec.engine,
        "language": lang,
        "timeoutMs": timeout_ms,
        "text": text,
        "confidence": confidence,
        "recognized": recognized,
        "stale": stale,
        "reason": if stale { json!("换台：候选结果已丢弃") } else { Value::Null },
        "action": action,
        "actionId": action_id,
        "semanticPending": semantic_pending,
        "segments": if recognized {
            json!([{ "seq": 1, "startMs": 0, "endMs": timeout_ms, "text": text, "language": lang, "final": true }])
        } else {
            json!([])
        },
    }))
}

// ---------------------------------------------------------------------------
// 语音键（按住说话）：asr_voice_start / asr_voice_stop
// ---------------------------------------------------------------------------
//
// 遥控语音键（G23 Pro 的 Win+H）在壳钩子里被翻译成 `Voice` 按下/抬起：
// 按下时前端调 asr_voice_start 让 FFmpeg 开始录 16k 单声道裸 PCM，松开时调
// asr_voice_stop 结束录制（杀进程→补 WAV 头→交引擎识别）并一次性返回文本。
// 用裸 PCM 而不是让 FFmpeg 直接写 WAV，是因为按住时长不定、中途终止的进程
// 来不及回填 RIFF/data 长度；裸流自己补 44 字节头，截断多少都能读。

/// 按住说话的录音上限：到点由看门狗自动停采集（前端经 `voice.ended` 得知后取走结果识别）。
pub const VOICE_MAX_HOLD_MS: u64 = 20_000;
/// P0-3：tap（短按）转自动收尾后的录音上限，到点按 `timeout` 收尾（从松手进入自动收尾起算）。
pub const VOICE_MAX_TAP_MS: u64 = 10_000;
/// P0-3：自动收尾的尾静音阈值——累计有效人声后，静音满 1.2s 视为一句说完。
pub const VOICE_TAP_SILENCE_MS: u64 = 1_200;
/// P0-3：至少累计这么多人声帧才允许按尾静音提前收尾（防咳一声/碰麦就截断）。
pub const VOICE_TAP_MIN_SPEECH_MS: u64 = 200;
/// P0-3：一直没检测到有效人声时多久收尾（避免空等满 10s，也避免把纯静音送进引擎产生幻觉文本）。
pub const VOICE_TAP_IDLE_MS: u64 = 3_000;
/// P0-3/R71c：能量 VAD 的绝对下限与相对底噪倍数（双条件：阈值 = max(绝对下限, 底噪 × 倍数)）。
/// R71c：真机实测 USB 远场麦正常说话分帧 RMS 只有 120–300（300+ 的 350 会被整轮判 no-speech 丢掉）。
pub const VOICE_VAD_ABS_RMS: f32 = 120.0;
pub const VOICE_VAD_NOISE_MULT: f32 = 3.0;
/// 看门狗轮询周期（hold 超时与 tap 尾静音判定共用；只在该轮会话存活期间耗这点 CPU）。
const VOICE_WATCH_POLL_MS: u64 = 100;
/// 看门狗自动收尾后等前端来取结果的宽限；到期仍无人取走则释放会话、删临时 PCM。
const VOICE_REAP_GRACE_MS: u64 = 8_000;
/// 白名单事件（`live_state::LIVE_TOPICS`）：壳侧看门狗自动收尾时通知前端来取结果或清 OSD。
pub const TOPIC_VOICE_ENDED: &str = "voice.ended";

/// 16k / 单声道 / s16le 的一帧：20ms = 320 采样 = 640 字节（与 FFmpeg 写出格式一致）。
const VAD_FRAME_BYTES: usize = 640;

/// P0-3：手势形态。`Hold` = 按住说话（松手即识别）；`Tap` = 短按后交壳侧 VAD 自动收尾。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VoiceMode {
    Hold,
    Tap,
}

impl VoiceMode {
    fn as_str(self) -> &'static str {
        match self {
            VoiceMode::Hold => "hold",
            VoiceMode::Tap => "tap",
        }
    }
}

/// VAD 单帧后的判定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TapVadEnd {
    Continue,
    /// 有人声且尾静音到点：一句话说完。
    SpeechEnd,
    /// 一直没形成有效人声（几乎静音 / 只有零星噪声）：直接收尾为「未检测到说话」。
    NoSpeech,
}

/// P0-3：tap 自动收尾的能量 VAD（纯状态机，按 20ms 帧喂入，单测可直接拨帧）。
///
/// 阈值 = max(`VOICE_VAD_ABS_RMS`, 自适应底噪 × `VOICE_VAD_NOISE_MULT`)：绝对下限挡住安静房间里的
/// 细微电流声，相对倍数在环境噪声偏高时抬高门槛；底噪只在非人声帧上慢速跟踪。
#[derive(Debug)]
struct TapVad {
    noise: f32,
    speech_ms: u64,
    tail_ms: u64,
    elapsed_ms: u64,
}

impl TapVad {
    fn new() -> Self {
        Self {
            noise: 0.0,
            speech_ms: 0,
            tail_ms: 0,
            elapsed_ms: 0,
        }
    }

    fn push_frame(&mut self, samples: &[i16]) -> TapVadEnd {
        if samples.is_empty() {
            return TapVadEnd::Continue;
        }
        let frame_ms = ((samples.len() as u64 * 1000) / 16_000).max(1);
        let rms = frame_rms(samples);
        let threshold = (self.noise * VOICE_VAD_NOISE_MULT).max(VOICE_VAD_ABS_RMS);
        self.elapsed_ms += frame_ms;
        if rms >= threshold {
            self.speech_ms += frame_ms;
            self.tail_ms = 0;
        } else {
            self.tail_ms += frame_ms;
            self.noise = if self.noise <= 0.0 {
                rms.max(1.0)
            } else {
                self.noise * 0.9 + rms * 0.1
            };
        }
        if self.tail_ms >= VOICE_TAP_SILENCE_MS && self.speech_ms >= VOICE_TAP_MIN_SPEECH_MS {
            return TapVadEnd::SpeechEnd;
        }
        if self.elapsed_ms >= VOICE_TAP_IDLE_MS
            && self.speech_ms < VOICE_TAP_MIN_SPEECH_MS
            && self.tail_ms >= VOICE_TAP_SILENCE_MS
        {
            return TapVadEnd::NoSpeech;
        }
        TapVadEnd::Continue
    }
}

/// 一帧 s16 采样的 RMS（s16 标度；纯静音为 0，近讲人声通常 1000–6000）。
fn frame_rms(samples: &[i16]) -> f32 {
    let sum: f64 = samples
        .iter()
        .map(|&s| {
            let f = s as f64;
            f * f
        })
        .sum();
    ((sum / samples.len() as f64).sqrt()) as f32
}

/// P0-6：壳侧错误码 → `{"code","message"}` JSON 字符串（传输层是 `Result<_, String>`）。
///
/// 前端按 `code` 映射人话，`message` 只进日志 / 旧壳兜底；纯文本旧错误仍按原样兜底。
fn voice_error(code: &str, message: impl Into<String>) -> String {
    json!({ "code": code, "message": message.into() }).to_string()
}

/// 起录失败的可见日志 + 结构化错误（`message` 保留原始原因，不丢真相）。
fn voice_fail(code: &str, message: impl Into<String>) -> String {
    let message = message.into();
    fluxhub::elog!("[asr] voice_fail code={code} {message}");
    voice_error(code, message)
}

/// 起录前置检查的失败类别（P0-6：每类一个稳定错误码，单测穷举；与设计 §4.7 映射表逐字一致）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartFail {
    PluginDisabled,
    NoEngine,
    NoFfmpeg,
    MicUnavailable,
    Busy,
}

fn start_fail_code(fail: StartFail) -> &'static str {
    match fail {
        StartFail::PluginDisabled => "plugin-disabled",
        StartFail::NoEngine => "no-engine",
        StartFail::NoFfmpeg => "no-ffmpeg",
        StartFail::MicUnavailable => "mic-unavailable",
        StartFail::Busy => "busy",
    }
}

struct VoiceSession {
    /// 会话 token（单调递增）：`voice_stop` / `voice_cancel` / `voice.ended` 按它对齐，旧回包可据此丢弃。
    id: u64,
    /// P0-A：起录时捕获的语音纪元（`VOICE_EPOCH`）。`voice_cancel` / `shutdown` 递增后，
    /// 旧纪元的在途识别 / 语义兜底 / 迟到回包一律失效；`voice_start` 不递增（同纪元靠 `id` 分轮）。
    epoch: u64,
    child: std::process::Child,
    pcm: PathBuf,
    started: std::time::Instant,
    /// 候选 D：录音开始时的唯一代次（采集/识别期间换台 → 松开时整轮候选丢弃）。
    gen: u64,
    /// 看门狗已停采集（`child` 已收割）：PCM 暂留，等 `voice_stop` 取走识别；`ended_at` 起算宽限。
    ended: bool,
    ended_reason: Option<&'static str>,
    ended_at: Option<std::time::Instant>,
    /// P0-3：手势形态；`auto_end` 为真表示 tap 松手后已交壳侧 VAD 自动收尾。
    mode: VoiceMode,
    auto_end: bool,
    auto_started_at: Option<std::time::Instant>,
    vad: TapVad,
    /// 已喂给 VAD 的 PCM 字节偏移（增量读文件，不重复算帧）。
    vad_cursor: usize,
    /// VAD 判定整段没有有效人声：`voice_stop` 直接回 unrecognized，不把纯静音喂给引擎。
    no_speech: bool,
}

static VOICE: OnceLock<Mutex<Option<VoiceSession>>> = OnceLock::new();

fn voice_cell() -> &'static Mutex<Option<VoiceSession>> {
    VOICE.get_or_init(|| Mutex::new(None))
}

fn next_voice_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// R45：当前是否有会话（含刚被看门狗收尾、结果还没被取走的那一轮）。
///
/// 唤醒循环每轮起录前用它让路：别人在录、或别人刚录完还没取结果时都不插队——
/// 后者若被 `voice_start` 顶掉，按住说话那一轮的结果就永远取不到了。
pub fn voice_busy() -> bool {
    voice_cell()
        .lock()
        .map(|g| g.as_ref().is_some())
        .unwrap_or(false)
}

/// R45：等指定会话被壳侧看门狗收尾（与 `voice.ended` 同源，只是改成同步轮询）。
///
/// 唤醒循环是单线程同步等待：等到 `ended` 再 `voice_stop` 取文本即可，不必订阅事件。
/// 会话被换走 / 被回收 / 锁中毒都按「没等到」返回，调用方随后取消，绝不悬挂。
pub fn voice_wait_ended(id: u64, timeout: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        {
            let Ok(cell) = voice_cell().lock() else {
                return false;
            };
            match cell.as_ref() {
                Some(sess) if sess.id == id => {
                    if sess.ended {
                        return true;
                    }
                }
                // 会话已被 `voice_stop` / `voice_cancel` 取走，或看门狗过宽限期回收。
                _ => return false,
            }
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// P0-A：语音键的**独立纪元**（不复用 `live_state` 的换台代次）。
///
/// `voice_cancel` / `shutdown` 先递增：取消后旧纪元里在途的识别、语义兜底与迟到回包全部失效；
/// `voice_start` **不**递增（同一纪元内用单调 `id` 区分轮次，旧 `stop` 凭 id 不会碰到新会话）。
static VOICE_EPOCH: AtomicU64 = AtomicU64::new(0);
/// 最近一次 `voice_start` 分配的会话 id：新轮起录后，旧轮迟到的识别结果据此判失效。
static LAST_VOICE_ID: AtomicU64 = AtomicU64::new(0);

pub(crate) fn voice_epoch() -> u64 {
    VOICE_EPOCH.load(Ordering::SeqCst)
}

pub(crate) fn bump_voice_epoch() -> u64 {
    VOICE_EPOCH.fetch_add(1, Ordering::SeqCst) + 1
}

pub(crate) fn last_voice_id() -> u64 {
    LAST_VOICE_ID.load(Ordering::SeqCst)
}

/// 一次语音会话的令牌是否仍然有效：语音纪元未变（未 cancel / shutdown）+ 没有更新的轮次起录
/// （`id` 仍是最新）+ 换台代次未变。识别前 / 识别后 / route 前都用它复核。
fn voice_token_valid(id: u64, epoch: u64, gen: u64) -> bool {
    epoch == voice_epoch() && id == last_voice_id() && crate::live_state::gen_matches(gen)
}

/// `voice_stop` / `voice_cancel` / `arm_voice_auto_end` 的会话定位参数：`{ id?, voiceEpoch? }`。
/// `voiceId` 是 `id` 的别名（前端统一用 voiceId/voiceEpoch）；两者都缺省 = 旧前端无参兼容。
fn voice_token_args(args: &Value) -> (Option<u64>, Option<u64>) {
    let id = args
        .get("id")
        .and_then(Value::as_u64)
        .or_else(|| args.get("voiceId").and_then(Value::as_u64));
    let epoch = args.get("voiceEpoch").and_then(Value::as_u64);
    (id, epoch)
}

/// 请求里的 id/epoch（缺省 = 旧客户端不校验）是否与当前会话一致。
fn session_token_matches(sess: &VoiceSession, req_id: Option<u64>, req_epoch: Option<u64>) -> bool {
    req_id.is_none_or(|v| v == sess.id) && req_epoch.is_none_or(|v| v == sess.epoch)
}

/// 单测用：模拟一次 `voice_start` 的 id 分配（记为最新一轮，不改纪元），返回 `(id, epoch)`。
/// 与 `ai_voice` 的令牌门控测试共用同一把 [`VOICE_TEST_LOCK`] 串行化全局状态。
#[cfg(test)]
pub(crate) fn test_begin_voice_round() -> (u64, u64) {
    let id = next_voice_id();
    LAST_VOICE_ID.store(id, Ordering::SeqCst);
    (id, voice_epoch())
}

/// 全局 `VOICE` 单例 + 语音纪元的测试串行锁：看门狗 / 取消 / 回收 / 令牌门控都动它们，
/// 并发跑会互相顶掉会话（`ai_voice` 的令牌门控测试也取这把锁）。
#[cfg(test)]
pub(crate) static VOICE_TEST_LOCK: Mutex<()> = Mutex::new(());

/// 停采集并收割 FFmpeg（幂等：已停过就不再杀）。看门狗与 `voice_stop` / `voice_cancel` 共用。
fn stop_voice_child(sess: &mut VoiceSession) {
    if sess.ended {
        return;
    }
    let _ = sess.child.kill();
    let _ = sess.child.wait();
    sess.ended = true;
}

/// 看门狗单步决策（纯逻辑：时钟由参数传入，单测可把时间拨快验证超时与回收）。
enum VoiceWatch {
    /// 本轮未到点：继续轮询。
    Continue,
    /// 会话已被取走或换成新一轮：线程退出。
    Exit,
    /// 自动收尾：已停采集（PCM 留下等 `voice_stop` 取走），调用方负责推 `voice.ended`。
    /// `epoch` 随事件带给前端，旧轮回包/旧事件按它对齐丢弃。
    Ended {
        ms: u64,
        epoch: u64,
        reason: &'static str,
    },
    /// 自动收尾后宽限期满仍无人取结果：已释放会话、删临时 PCM。
    Reaped { id: u64 },
}

/// 增量读取 FFmpeg 写出的 PCM，按 20ms 帧喂给 VAD；到点返回结束原因（`vad` / `no-speech`）。
fn drain_tap_vad(sess: &mut VoiceSession) -> Option<&'static str> {
    let Ok(bytes) = std::fs::read(&sess.pcm) else {
        return None;
    };
    let mut off = sess.vad_cursor.min(bytes.len());
    let mut end = None;
    while off + VAD_FRAME_BYTES <= bytes.len() {
        let frame = &bytes[off..off + VAD_FRAME_BYTES];
        let samples: Vec<i16> = frame
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        off += VAD_FRAME_BYTES;
        match sess.vad.push_frame(&samples) {
            TapVadEnd::Continue => {}
            TapVadEnd::SpeechEnd => {
                end = Some("vad");
                break;
            }
            TapVadEnd::NoSpeech => {
                end = Some("no-speech");
                break;
            }
        }
    }
    sess.vad_cursor = off;
    end
}

fn voice_watch_step(
    id: u64,
    now: std::time::Instant,
    max_hold: std::time::Duration,
    max_tap: std::time::Duration,
    grace: std::time::Duration,
) -> VoiceWatch {
    let Ok(mut cell) = voice_cell().lock() else {
        return VoiceWatch::Exit;
    };
    let Some(sess) = cell.as_mut() else {
        return VoiceWatch::Exit;
    };
    if sess.id != id {
        return VoiceWatch::Exit;
    }
    let elapsed = now.saturating_duration_since(sess.started);
    if !sess.ended {
        // ① 墙钟上限：hold 20s；tap 10s（从松手进入自动收尾起算）。
        let over = match sess.mode {
            VoiceMode::Hold => elapsed >= max_hold,
            VoiceMode::Tap => {
                let base = sess.auto_started_at.unwrap_or(sess.started);
                now.saturating_duration_since(base) >= max_tap
            }
        };
        if over {
            stop_voice_child(sess);
            sess.ended_reason = Some("timeout");
            sess.ended_at = Some(now);
            return VoiceWatch::Ended {
                ms: elapsed.as_millis() as u64,
                epoch: sess.epoch,
                reason: "timeout",
            };
        }
        // ② tap 自动收尾：增量吃 PCM 帧，尾静音到点 / 一直没说话到点 → 停采集等前端取结果。
        if sess.auto_end {
            if let Some(reason) = drain_tap_vad(sess) {
                stop_voice_child(sess);
                if reason == "no-speech" {
                    sess.no_speech = true;
                }
                sess.ended_reason = Some(reason);
                sess.ended_at = Some(now);
                return VoiceWatch::Ended {
                    ms: elapsed.as_millis() as u64,
                    epoch: sess.epoch,
                    reason,
                };
            }
        }
    }
    if sess.ended
        && sess
            .ended_at
            .is_some_and(|t| now.saturating_duration_since(t) >= grace)
    {
        let pcm = std::mem::take(&mut sess.pcm);
        let sid = sess.id;
        *cell = None;
        let _ = std::fs::remove_file(&pcm);
        return VoiceWatch::Reaped { id: sid };
    }
    VoiceWatch::Continue
}

/// 会话看门狗：hold 超 20s / tap 超 10s / tap 尾静音到点 → 自动停采集并推 `voice.ended`；
/// 宽限期满无人取走则回收。线程随会话结束（单例被取走/换轮）自然退出，不常驻。
fn spawn_voice_watchdog(app: AppHandle, id: u64) {
    std::thread::Builder::new()
        .name(format!("fluxhub-voice-watch-{id}"))
        .spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_millis(VOICE_WATCH_POLL_MS));
            let step = voice_watch_step(
                id,
                std::time::Instant::now(),
                std::time::Duration::from_millis(VOICE_MAX_HOLD_MS),
                std::time::Duration::from_millis(VOICE_MAX_TAP_MS),
                std::time::Duration::from_millis(VOICE_REAP_GRACE_MS),
            );
            match step {
                VoiceWatch::Continue => continue,
                VoiceWatch::Exit => return,
                VoiceWatch::Ended { ms, epoch, reason } => {
                    fluxhub::elog!(
                        "[asr] voice_auto_end id={id} epoch={epoch} reason={reason} durMs={ms}"
                    );
                    // 只通知「会话被壳侧收尾了」这一事实，不绑代次：换台与否前端都要清聆听态。
                    // P0-A：带上 voiceId/voiceEpoch，前端按轮次/令牌对齐，旧事件不得清掉新一轮的 OSD。
                    let _ = crate::engine::emit_live_state(
                        &app,
                        TOPIC_VOICE_ENDED,
                        json!({
                            "id": id,
                            "voiceId": id,
                            "voiceEpoch": epoch,
                            "reason": reason,
                            "durationMs": ms,
                        }),
                    );
                }
                VoiceWatch::Reaped { id } => {
                    fluxhub::elog!(
                        "[asr] voice_reaped id={id}（自动收尾后无人取结果，已释放会话）"
                    );
                    return;
                }
            }
        })
        .ok();
}

/// R71c：小音量 / 远场录音在送 ASR 前做峰值提升（只放大偏小但非静音的片段，最多 8 倍）。
/// 真机录音峰值常只有几百（满量程 32767），提升后识别更稳，减少「果果」被听成别的词。
fn boost_quiet_pcm16(pcm: &[u8]) -> Vec<u8> {
    const TARGET_PEAK: i32 = 12_000;
    const MIN_PEAK: i32 = 200;
    const MAX_GAIN: f32 = 8.0;
    if pcm.len() < 2 {
        return pcm.to_vec();
    }
    let mut peak = 0i32;
    for ch in pcm.chunks_exact(2) {
        let v = i16::from_le_bytes([ch[0], ch[1]]) as i32;
        peak = peak.max(v.abs());
    }
    if peak < MIN_PEAK || peak >= TARGET_PEAK {
        return pcm.to_vec();
    }
    let gain = (TARGET_PEAK as f32 / peak as f32).min(MAX_GAIN);
    let mut out = Vec::with_capacity(pcm.len());
    for ch in pcm.chunks_exact(2) {
        let v = i16::from_le_bytes([ch[0], ch[1]]) as f32;
        let s = (v * gain).round().clamp(-32767.0, 32767.0) as i16;
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// 写 16k / 单声道 / 16-bit PCM 的 WAV 头 + 数据。
fn write_wav_16k_mono(pcm: &[u8], wav: &Path) -> Result<(), String> {
    let data_len = pcm.len() as u32;
    let mut b = Vec::with_capacity(44 + pcm.len());
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36u32.saturating_add(data_len)).to_le_bytes());
    b.extend_from_slice(b"WAVE");
    b.extend_from_slice(b"fmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&16000u32.to_le_bytes());
    b.extend_from_slice(&32000u32.to_le_bytes()); // byte rate
    b.extend_from_slice(&2u16.to_le_bytes()); // block align
    b.extend_from_slice(&16u16.to_le_bytes()); // bits
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data_len.to_le_bytes());
    b.extend_from_slice(pcm);
    std::fs::write(wav, b).map_err(|e| format!("asr: 写 WAV 失败：{e}"))
}

/// `asr_voice_start {}`：开始按住说话录音（FFmpeg dshow → 裸 PCM）。
///
/// 返回 `id`（会话 token）：`voice.ended` / `asr_voice_stop` / `asr_voice_cancel` 与之对齐。
/// 起录即挂看门狗（[`spawn_voice_watchdog`]）：`Voice up` 丢失也不会让会话永久占着单例。
pub fn voice_start(app: &AppHandle, _args: &Value) -> Result<Value, String> {
    if !fluxhub::shell::host_api::plugin_enabled(PLUGIN_ID) {
        return Err(voice_fail(
            start_fail_code(StartFail::PluginDisabled),
            "com.acme.asr 未启用：请先到「插件市场 → 本地 ASR 语音识别」启用",
        ));
    }
    let cfg = load_cfg();
    let pick = pick_engine(&cfg);
    if pick.engine == "none" {
        return Err(voice_fail(
            start_fail_code(StartFail::NoEngine),
            format!(
                "asr_voice_start: 没有可用的语音识别引擎（{}）",
                pick.reason.unwrap_or_default()
            ),
        ));
    }
    let ff = crate::relay::find_ffmpeg().ok_or_else(|| {
        voice_fail(
            start_fail_code(StartFail::NoFfmpeg),
            "asr_voice_start: 语音键录音需要 FFmpeg 采集麦克风（未找到 FFmpeg）",
        )
    })?;
    let dev = dshow_audio_device(&ff)
        .map_err(|e| voice_fail(start_fail_code(StartFail::MicUnavailable), e))?;
    let mut cell = voice_cell()
        .lock()
        .map_err(|_| voice_error("internal", "asr_voice_start: lock poisoned"))?;
    if cell.as_ref().is_some_and(|s| !s.ended) {
        return Err(voice_fail(
            start_fail_code(StartFail::Busy),
            "asr_voice_start: 已在录音中",
        ));
    }
    if let Some(old) = cell.take() {
        // 上一轮已被看门狗收尾但没人取走结果：新一次按下直接顶掉它，不报「已在录音中」。
        let _ = std::fs::remove_file(&old.pcm);
        fluxhub::elog!(
            "[asr] voice_supersede id={} ended={}",
            old.id,
            old.ended_reason.unwrap_or("?")
        );
    }
    let pcm = temp_path("pcm");
    let mut cmd = Command::new(&ff);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "dshow",
        "-i",
    ])
    .arg(format!("audio={dev}"))
    .args(pcm_out_args(16000))
    .arg(&pcm)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let child = cmd.spawn().map_err(|e| {
        voice_fail(
            start_fail_code(StartFail::NoFfmpeg),
            format!("asr_voice_start: 启动 FFmpeg 录音失败：{e}"),
        )
    })?;
    // R70b：录音 ffmpeg 纳入宿主 Job（KILL_ON_JOB_CLOSE）。宿主被强杀 / 崩溃 / 重启时子进程随之终止，
    // 不再留孤儿 ffmpeg 占着 dshow 麦克风——真机上这会让之后所有唤醒录音变成静音（noSpeech）且长按报 too-short。
    crate::pet_ipc::assign_to_job_quiet(&child, child.id(), "asr-rec");
    let gen = crate::live_state::current_gen();
    let id = next_voice_id();
    // 纪元在起录时捕获、不递增：同一纪元内靠单调 id 分轮（cancel / shutdown 才递增纪元）。
    let epoch = voice_epoch();
    LAST_VOICE_ID.store(id, Ordering::SeqCst);
    *cell = Some(VoiceSession {
        id,
        epoch,
        child,
        pcm: pcm.clone(),
        started: std::time::Instant::now(),
        gen,
        ended: false,
        ended_reason: None,
        ended_at: None,
        mode: VoiceMode::Hold,
        auto_end: false,
        auto_started_at: None,
        vad: TapVad::new(),
        vad_cursor: 0,
        no_speech: false,
    });
    drop(cell);
    spawn_voice_watchdog(app.clone(), id);
    fluxhub::elog!(
        "[asr] voice_start id={id} epoch={epoch} engine={} dev={dev}",
        pick.engine
    );
    Ok(json!({
        "recording": true,
        "id": id,
        "voiceId": id,
        "voiceEpoch": epoch,
        "engine": pick.engine,
        "device": dev,
        "maxMs": VOICE_MAX_HOLD_MS,
    }))
}

/// P0-A：`arm_voice_auto_end` 的三态结果（id/epoch 不匹配必须回 cancelled，绝不能落到 take）。
enum VoiceArm {
    /// 已转入 tap 自动收尾，回包直接返回前端。
    Armed(Value),
    /// 没有会话、或会话已被看门狗收尾：交普通 stop 流程取走/识别。
    NotApplicable,
    /// id/epoch 与当前会话不匹配：只回 `cancelled`，不碰当前会话。
    Mismatch(Value),
}

/// P0-3：`asr_voice_stop { mode: "tap" }` 的自动收尾分支——把活跃会话转给看门狗，
/// 由能量 VAD 判尾静音 / 上限后推 `voice.ended`，前端再调一次 `asr_voice_stop {}` 取结果。
///
/// P0-A：`req_id` / `req_epoch` 为本轮令牌（缺省 = 旧前端无参兼容）。锁内先比令牌再动会话：
/// 不匹配时返回 [`VoiceArm::Mismatch`]，绝不把新起的录音转成自动收尾。
fn arm_voice_auto_end(req_id: Option<u64>, req_epoch: Option<u64>) -> Result<VoiceArm, String> {
    let mut cell = voice_cell()
        .lock()
        .map_err(|_| "asr_voice_stop: lock poisoned".to_string())?;
    let Some(sess) = cell.as_mut() else {
        return Ok(VoiceArm::NotApplicable);
    };
    if !session_token_matches(sess, req_id, req_epoch) {
        return Ok(VoiceArm::Mismatch(voice_cancelled_reply(
            sess.id,
            Some(sess.epoch),
        )));
    }
    if sess.ended {
        return Ok(VoiceArm::NotApplicable);
    }
    sess.mode = VoiceMode::Tap;
    sess.auto_end = true;
    if sess.auto_started_at.is_none() {
        sess.auto_started_at = Some(std::time::Instant::now());
    }
    fluxhub::elog!(
        "[asr] voice_autoend_armed id={} epoch={} maxMs={}",
        sess.id,
        sess.epoch,
        VOICE_MAX_TAP_MS
    );
    Ok(VoiceArm::Armed(json!({
        "pluginId": PLUGIN_ID,
        "pending": true,
        "autoEnd": true,
        "id": sess.id,
        "voiceId": sess.id,
        "voiceEpoch": sess.epoch,
        "mode": "tap",
        "maxMs": VOICE_MAX_TAP_MS,
        "silenceMs": VOICE_TAP_SILENCE_MS,
    })))
}

/// P0-A：`voice_stop` 取会话的三态结果。
enum VoiceTake {
    /// 令牌匹配（或无参旧客户端）：会话已被取走，可继续停采集/识别。
    Taken(VoiceSession),
    /// 令牌不匹配：回 `cancelled`，当前（新）会话原样保留。
    Cancelled(Value),
    /// 当前没有会话：回 `no-session`，不当作异常。
    Empty,
}

/// 锁内先比 `id`/`voiceEpoch` 再 `take`：旧 stop 绝不能取走新起的会话（P0-A）。
fn voice_take_for_stop(req_id: Option<u64>, req_epoch: Option<u64>) -> Result<VoiceTake, String> {
    let mut cell = voice_cell()
        .lock()
        .map_err(|_| "asr_voice_stop: lock poisoned".to_string())?;
    if let Some(sess) = cell.as_ref() {
        if !session_token_matches(sess, req_id, req_epoch) {
            return Ok(VoiceTake::Cancelled(voice_cancelled_reply(
                sess.id,
                Some(sess.epoch),
            )));
        }
    }
    Ok(match cell.take() {
        Some(sess) => VoiceTake::Taken(sess),
        None => VoiceTake::Empty,
    })
}

/// `asr_voice_stop { id?, voiceEpoch?, language?, mode?, route? }`：结束录音并识别，返回与 recognize_file 同形的结果。
/// `route:false`（v0.11 桌宠对话）只回识别文本，不做指令路由 / 语义兜底。
///
/// `mode:"tap"` 且会话仍活跃时**不**立即识别：转入自动收尾并回 `{pending:true, autoEnd:true, ...}`，
/// 等壳侧 VAD 推 `voice.ended` 后再调用本命令取走结果（hold 缺省保持原行为）。
///
/// P0-A：识别前 / 识别后 / route 前都复核令牌（独立纪元 + 最新 id + 换台代次）；任一失效即回
/// `code:"cancelled", recognized:false, action:null, semanticPending:false`，不识别、不路由、不下发。
pub fn voice_stop(app: &AppHandle, args: &Value) -> Result<Value, String> {
    let (req_id, req_epoch) = voice_token_args(args);
    if args.get("mode").and_then(Value::as_str) == Some("tap") {
        match arm_voice_auto_end(req_id, req_epoch)? {
            VoiceArm::Armed(reply) | VoiceArm::Mismatch(reply) => return Ok(reply),
            VoiceArm::NotApplicable => {}
        }
    }
    let mut sess = match voice_take_for_stop(req_id, req_epoch)? {
        VoiceTake::Taken(sess) => sess,
        VoiceTake::Cancelled(reply) => return Ok(reply),
        // 会话已不在（被取消 / 超时回收 / 令牌不匹配）：结构化回包，不当作异常抛给前端弹「识别失败」。
        VoiceTake::Empty => return Ok(voice_no_session_reply(req_id, req_epoch)),
    };
    stop_voice_child(&mut sess);
    let duration_ms = sess.started.elapsed().as_millis() as u64;
    let voice_id = sess.id;
    let epoch = sess.epoch;
    let gen = sess.gen;
    // 令牌复核闭包：独立纪元未被 cancel/shutdown 递增 + 没有新轮起录 + 未换台。
    let still_current = || voice_token_valid(voice_id, epoch, gen);
    let pcm = std::fs::read(&sess.pcm).unwrap_or_default();
    let _ = std::fs::remove_file(&sess.pcm);
    // 0.15s 以下：几乎没说话，直接返回空文本，不去惊动引擎。
    if pcm.len() < 4800 {
        fluxhub::elog!(
            "[asr] voice_stop tooShort id={voice_id} bytes={} durationMs={duration_ms}",
            pcm.len()
        );
        return Ok(if still_current() {
            voice_too_short_reply(voice_id, epoch, duration_ms)
        } else {
            voice_cancelled_reply(voice_id, Some(epoch))
        });
    }
    // P0-3：VAD 判定整段没有有效人声（几乎静音）——直接回未识别，不把纯静音喂给引擎（防幻觉文本）。
    if sess.no_speech {
        fluxhub::elog!(
            "[asr] voice_stop noSpeech id={voice_id} mode={} durationMs={duration_ms}",
            sess.mode.as_str()
        );
        return Ok(if still_current() {
            voice_unrecognized_reply(voice_id, epoch, duration_ms, "未检测到说话")
        } else {
            voice_cancelled_reply(voice_id, Some(epoch))
        });
    }
    // 识别前校验：取消 / 新一轮 / 换台已发生 → 不把旧录音喂给引擎。
    if !still_current() {
        fluxhub::elog!("[asr] voice_stop cancelled id={voice_id} epoch={epoch} stage=pre-asr");
        return Ok(voice_cancelled_reply(voice_id, Some(epoch)));
    }
    if !fluxhub::shell::host_api::plugin_enabled(PLUGIN_ID) {
        return Err(voice_fail(
            "plugin-disabled",
            "com.acme.asr 未启用：请先到「插件市场 → 本地 ASR 语音识别」启用",
        ));
    }
    let cfg = load_cfg();
    let pick = pick_engine(&cfg);
    if pick.engine == "none" {
        return Err(voice_fail(
            "no-engine",
            format!(
                "asr_voice_stop: 没有可用的语音识别引擎（{}）",
                pick.reason.unwrap_or_default()
            ),
        ));
    }
    let lang = args
        .get("language")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&cfg.language)
        .to_string();
    let wav = temp_path("wav");
    let boosted = boost_quiet_pcm16(&pcm);
    write_wav_16k_mono(&boosted, &wav)?;
    let res = recognize_arbitrated(&cfg, &pick, &wav, &lang, Some(sess.gen));
    let _ = std::fs::remove_file(&wav);
    let rec = res?;
    let text = rec.text;
    let confidence = rec.confidence;
    let stale = rec.stale;
    // 识别后校验：识别期间被取消 / 新轮起录 / 换台 → 结果作废（绝不回文本、绝不路由）。
    if stale || !still_current() {
        fluxhub::elog!("[asr] voice_stop cancelled id={voice_id} epoch={epoch} stage=post-asr");
        return Ok(voice_cancelled_reply(voice_id, Some(epoch)));
    }
    let recognized = !stale && !text.trim().is_empty();
    // route 前校验：规则命中是同步的，但后台语义兜底会把令牌一起带进 ai_voice；
    // 这里先挡掉已失效的令牌，避免任何动作落到新一轮上。
    if recognized && !still_current() {
        fluxhub::elog!("[asr] voice_stop cancelled id={voice_id} epoch={epoch} stage=pre-route");
        return Ok(voice_cancelled_reply(voice_id, Some(epoch)));
    }
    // 桌宠对话（v0.11）：`route:false` 只取识别文本，不当遥控指令路由（不问语义模型、不下发动作）。
    let (action, action_id, semantic_pending) = if recognized && route_wanted(args) {
        route_json_with_fallback(app, &text, Some(voice_id), Some(epoch))
    } else {
        (Value::Null, None, false)
    };
    fluxhub::elog!(
        "[asr] voice_stop id={voice_id} engine={} winner={} stale={} durationMs={duration_ms} recognized={recognized} text={}",
        pick.engine,
        rec.engine,
        stale,
        text.chars().take(60).collect::<String>()
    );
    let code = voice_result_code(stale, recognized);
    if let Some(c) = code.as_str() {
        fluxhub::elog!(
            "[asr] voice_stop code={c} id={voice_id} textLen={}",
            text.chars().count()
        );
    }
    Ok(json!({
        "pluginId": PLUGIN_ID,
        "engine": pick.engine,
        "winnerEngine": rec.engine,
        "language": lang,
        "text": text,
        "confidence": confidence,
        "recognized": recognized,
        "stale": stale,
        "reason": if stale { json!("换台：候选结果已丢弃") } else { Value::Null },
        "durationMs": duration_ms,
        "action": action,
        "actionId": action_id,
        "semanticPending": semantic_pending,
        "segments": if recognized {
            json!([{ "seq": 1, "startMs": 0, "endMs": duration_ms, "text": text, "language": lang, "final": true }])
        } else {
            json!([])
        },
        "id": voice_id,
        "voiceId": voice_id,
        "voiceEpoch": epoch,
        "code": code,
    }))
}

/// P0-6：`voice_stop` 结果码——换台丢弃 `stale` / 空文本 `unrecognized` / 有结果 `null`。
fn voice_result_code(stale: bool, recognized: bool) -> Value {
    if stale {
        json!("stale")
    } else if !recognized {
        json!("unrecognized")
    } else {
        Value::Null
    }
}

/// P0-6：`voice_stop` 判定「说话时间太短」时的结构化回包（`code:"too-short"`，保留旧 `reason`）。
/// P0-A：所有回包都带 `voiceId` / `voiceEpoch`，前端按令牌对齐丢弃旧轮回包。
fn voice_too_short_reply(voice_id: u64, epoch: u64, duration_ms: u64) -> Value {
    json!({
        "pluginId": PLUGIN_ID,
        "engine": Value::Null,
        "language": Value::Null,
        "text": "",
        "confidence": 0,
        "recognized": false,
        "reason": "说话时间太短",
        "durationMs": duration_ms,
        "stale": false,
        "action": Value::Null,
        "actionId": Value::Null,
        "semanticPending": false,
        "segments": [],
        "id": voice_id,
        "voiceId": voice_id,
        "voiceEpoch": epoch,
        "code": "too-short",
    })
}

/// P0-3：VAD 判「整段没有有效人声」时的结构化回包（`code:"unrecognized"`，不打搅识别引擎）。
fn voice_unrecognized_reply(voice_id: u64, epoch: u64, duration_ms: u64, reason: &str) -> Value {
    json!({
        "pluginId": PLUGIN_ID,
        "engine": Value::Null,
        "language": Value::Null,
        "text": "",
        "confidence": 0,
        "recognized": false,
        "reason": reason,
        "durationMs": duration_ms,
        "stale": false,
        "action": Value::Null,
        "actionId": Value::Null,
        "semanticPending": false,
        "segments": [],
        "id": voice_id,
        "voiceId": voice_id,
        "voiceEpoch": epoch,
        "code": "unrecognized",
    })
}

/// `voice_stop` 找不到会话时的回包（与正常回包同形，多一个 `code:"no-session"`）。
/// P0-A：回带请求里的 `voiceId` / `voiceEpoch`（旧前端无参时为 null），前端据此丢弃旧轮。
fn voice_no_session_reply(req_id: Option<u64>, req_epoch: Option<u64>) -> Value {
    json!({
        "pluginId": PLUGIN_ID,
        "engine": Value::Null,
        "language": Value::Null,
        "text": "",
        "confidence": 0,
        "recognized": false,
        "reason": Value::Null,
        "durationMs": 0,
        "stale": false,
        "action": Value::Null,
        "actionId": Value::Null,
        "semanticPending": false,
        "segments": [],
        "id": req_id,
        "voiceId": req_id,
        "voiceEpoch": req_epoch,
        "code": "no-session",
    })
}

/// P0-A：令牌失效（被取消 / 新一轮起录 / 换台）时的唯一回包形状：
/// `code:"cancelled", recognized:false, action:null, semanticPending:false`（不识别、不路由、不下发）。
fn voice_cancelled_reply(voice_id: u64, epoch: Option<u64>) -> Value {
    json!({
        "pluginId": PLUGIN_ID,
        "engine": Value::Null,
        "language": Value::Null,
        "text": "",
        "confidence": 0,
        "recognized": false,
        "reason": "已取消",
        "durationMs": 0,
        "stale": false,
        "action": Value::Null,
        "actionId": Value::Null,
        "semanticPending": false,
        "segments": [],
        "id": voice_id,
        "voiceId": voice_id,
        "voiceEpoch": epoch,
        "code": "cancelled",
    })
}

/// `asr_voice_cancel { id?, voiceEpoch? }`：取消当前录音会话——停采集、删临时 PCM、不识别、不留结果。
///
/// P0-A：**先判过期、后递增纪元**（都在 `voice_cell` 锁内，避免旧轮取消晚到把当前纪元顶掉、让新会话的
/// stop 校验失败）：
/// - `voiceEpoch` 不是当前纪元 → 过期请求：直接返回，**不递增纪元、不碰会话**；
/// - 给了 `id` 且存在当前会话但与当前 id 不符 → 旧轮取消晚到：同样不递增、不碰会话；
/// - 匹配当前会话 / 无参 → 递增独立语音纪元（在途识别 / 语义兜底 / 旧回包立即失效）再取走会话；
/// - 没有会话：仅非过期请求递增纪元（作废在途结果），幂等返回 `ok:true, cancelled:true`；
///   已无会话时「过期」还包括：给了 `id` 但与最新一轮 `LAST_VOICE_ID` 不符（旧轮取消晚于新 stop 到达，
///   不能顶掉新纪元、误废在途识别）。
pub fn voice_cancel(args: &Value) -> Result<Value, String> {
    let (req_id, req_epoch) = voice_token_args(args);
    let mut cell = voice_cell()
        .lock()
        .map_err(|_| "asr_voice_cancel: lock poisoned".to_string())?;
    let prev_epoch = voice_epoch();
    let stale_req = req_epoch.is_some_and(|e| e != prev_epoch);
    let reply_for_other = |epoch: u64| {
        json!({
            "ok": true,
            "cancelled": true,
            "id": Value::Null,
            "voiceId": Value::Null,
            "voiceEpoch": epoch,
        })
    };
    if stale_req {
        return Ok(reply_for_other(prev_epoch));
    }
    let Some(current_id) = cell.as_ref().map(|s| s.id) else {
        // 无会话（新一轮 stop 已取走、识别在途）：给了 id 但与最新一轮不符 → 旧轮取消晚到，视为过期请求，
        // 不递增纪元（否则误废在途识别）；匹配最新 id 或无参才递增纪元，作废在途识别 / 语义兜底。
        if !req_id.is_none_or(|v| v == last_voice_id()) {
            return Ok(reply_for_other(prev_epoch));
        }
        let epoch = bump_voice_epoch();
        return Ok(reply_for_other(epoch));
    };
    if !req_id.is_none_or(|v| v == current_id) {
        return Ok(reply_for_other(prev_epoch));
    }
    let epoch = bump_voice_epoch();
    let mut sess = cell.take().expect("checked some above");
    stop_voice_child(&mut sess);
    let _ = std::fs::remove_file(&sess.pcm);
    fluxhub::elog!(
        "[asr] voice_cancel id={} epoch={} durMs={} ended={}",
        sess.id,
        epoch,
        sess.started.elapsed().as_millis(),
        sess.ended_reason.unwrap_or("none")
    );
    Ok(json!({
        "ok": true,
        "cancelled": true,
        "id": sess.id,
        "voiceId": sess.id,
        "voiceEpoch": epoch,
    }))
}

/// 退出应用时收尾：先递增语音纪元（在途语义兜底/回包全部失效），再结束在录的会话，不留孤儿 FFmpeg。
pub fn shutdown() {
    let _ = bump_voice_epoch();
    LISTENING.store(false, Ordering::SeqCst);
    if let Ok(mut cell) = voice_cell().lock() {
        if let Some(mut s) = cell.take() {
            stop_voice_child(&mut s);
            let _ = std::fs::remove_file(&s.pcm);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn funasr_text_cleanup_strips_control_tags_and_crlf() {
        assert_eq!(clean_funasr_text("打开播放\r\n"), "打开播放");
        assert_eq!(
            clean_funasr_text("<|zh|><|NEUTRAL|><|Speech|>你好 世界<|withitn|>\r\n"),
            "你好 世界"
        );
        assert_eq!(clean_funasr_text("\r\n \r\n"), "");
    }

    #[test]
    fn wav_header_is_16k_mono_pcm16() {
        let pcm = vec![0u8; 3200]; // 0.1s
        let wav = temp_path("wav");
        write_wav_16k_mono(&pcm, &wav).unwrap();
        let b = std::fs::read(&wav).unwrap();
        let _ = std::fs::remove_file(&wav);
        assert_eq!(b.len(), 44 + 3200);
        assert_eq!(&b[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes([b[4], b[5], b[6], b[7]]), 36 + 3200);
        assert_eq!(&b[8..12], b"WAVE");
        assert_eq!(u32::from_le_bytes([b[24], b[25], b[26], b[27]]), 16000);
        assert_eq!(u16::from_le_bytes([b[22], b[23]]), 1);
        assert_eq!(u16::from_le_bytes([b[34], b[35]]), 16);
        assert_eq!(&b[36..40], b"data");
        assert_eq!(u32::from_le_bytes([b[40], b[41], b[42], b[43]]), 3200);
    }

    /// P0 回归护栏：FFmpeg 写 PCM 必须带 `-flush_packets 1`。
    ///
    /// 不带它时采样数据攒在 FFmpeg 缓冲里，录音进行中目标文件可能是 0 字节，
    /// 被强杀（cancel / 看门狗 / 换台）后一个字都读不出来。
    #[test]
    fn pcm_out_args_flush_packets_so_pcm_lands_on_disk_live() {
        let a = pcm_out_args(16000);
        assert_eq!(
            a,
            [
                "-ar",
                "16000",
                "-ac",
                "1",
                "-f",
                "s16le",
                "-flush_packets",
                "1"
            ]
            .map(String::from)
            .to_vec()
        );
        let i = a
            .iter()
            .position(|x| x == "-flush_packets")
            .expect("缺 -flush_packets");
        assert_eq!(a[i + 1], "1", "-flush_packets 必须为 1（每包刷盘）");
        // 采样率由调用方传入：直连 16k 采集链路，别被改成别的值。
        assert_eq!(crate::asr_stream::SAMPLE_RATE, 16000);

        // 两个真实采集点必须走这条参数，防止有人回退成手写 args 又漏掉刷盘。
        // （needle 用 concat! 拆开写，否则本测试自己的源码文本就会命中，断言形同虚设。）
        let voice_needle = concat!(".args(", "pcm_out_args(16000))");
        let stream_needle = concat!(".args(asr::", "pcm_out_args(SAMPLE_RATE as u32))");
        assert!(
            include_str!("asr.rs").contains(voice_needle),
            "voice_start 未使用 pcm_out_args"
        );
        assert!(
            include_str!("asr_stream.rs").contains(stream_needle),
            "PcmTailSource 未使用 pcm_out_args"
        );
    }

    #[test]
    fn sapi_scripts_quote_paths_and_language() {
        let out = Path::new(r"C:\Temp\it's out.txt");
        let wav = Path::new(r"C:\Temp\a'b.wav");
        let s = sapi_wave_script(wav, "zh-CN", out);
        assert!(s.contains("'zh-CN'"), "语言应写成单引号字面量：{s}");
        assert!(s.contains("it''s out.txt"), "单引号转义：{s}");
        assert!(s.contains("a''b.wav"));
        assert!(s.contains("SetInputToWaveFile"));
        let m = sapi_mic_script("en-US", 6000, out);
        assert!(m.contains("SetInputToDefaultAudioDevice"));
        assert!(m.contains("FromMilliseconds(6000)"));
    }

    #[test]
    fn sapi_result_parsing_handles_ok_none_err_and_pipes_in_text() {
        assert_eq!(
            parse_sapi_result("OK|打开播放|87\r\n").unwrap(),
            ("打开播放".into(), 87)
        );
        assert_eq!(
            parse_sapi_result("OK|音量 | 一点|60").unwrap(),
            ("音量 | 一点".into(), 60)
        );
        assert_eq!(parse_sapi_result("NONE|").unwrap(), (String::new(), 0));
        assert!(parse_sapi_result("ERR|no speech recognizer installed")
            .unwrap_err()
            .contains("no speech recognizer"));
        assert!(parse_sapi_result("garbage").is_err());
    }

    #[test]
    fn probe_reports_honest_engine_state() {
        let r = probe(&json!({})).unwrap();
        assert_eq!(r["pluginId"], PLUGIN_ID);
        assert!(r["engine"].is_string());
        if r["available"] == json!(true) {
            assert_ne!(r["engine"], "none");
        } else {
            assert!(r["reason"].is_string() || r["enabled"] == json!(false));
        }
        // 候选 D：探针同时回报双引擎门控与仲裁只读状态（结构存在，不断言并发计数）。
        assert!(r["dualEngines"].is_boolean());
        assert!(r["arbitrate"]["graceMs"].is_number());
        assert!(r["arbitrate"]["fastAcceptMin"].is_number());
        eprintln!("asr probe on this machine: {r}");
    }

    #[test]
    fn sapi_tts_to_wave_then_recognize_smoke() {
        let info = sapi_info(true);
        if info.recognizers.is_empty() {
            eprintln!("跳过：本机没有 SAPI 语音识别器");
            return;
        }
        let lang = info.recognizers[0].0.clone();
        let phrase = if lang.to_ascii_lowercase().starts_with("zh") {
            "打开播放"
        } else {
            "play"
        };
        let wav = temp_path("wav");
        let mut script = String::new();
        script.push_str("$ErrorActionPreference = 'Stop'\nAdd-Type -AssemblyName System.Speech\n");
        script.push_str("$s = New-Object System.Speech.Synthesis.SpeechSynthesizer\n");
        script.push_str(&format!("try {{ $s.SelectVoiceByHints(0, 0, 0, [System.Globalization.CultureInfo]::GetCultureInfo({})) }} catch {{ }}\n", crate::tts::ps_quote(&lang)));
        script.push_str(&format!(
            "$s.SetOutputToWaveFile({})\n",
            crate::tts::ps_quote(&wav.to_string_lossy())
        ));
        script.push_str(&format!(
            "$s.Speak({})\n$s.Dispose()\n",
            crate::tts::ps_quote(phrase)
        ));
        let out = powershell(&script).output();
        let ok = out.as_ref().map(|o| o.status.success()).unwrap_or(false) && wav.is_file();
        if !ok {
            eprintln!("跳过：无法用 SAPI TTS 生成测试 WAV（本机可能没有匹配语言包）");
            let _ = std::fs::remove_file(&wav);
            return;
        }
        let res = run_sapi_wave(&wav, &lang);
        let _ = std::fs::remove_file(&wav);
        let (text, conf) = res.expect("SAPI 识别脚本应正常返回");
        eprintln!("SAPI loopback lang={lang} phrase={phrase} -> text={text:?} conf={conf}");
        assert!(text.len() <= 200);
    }

    #[test]
    fn split_funasr_tags_extracts_first_lang_and_strips_all_tags() {
        let (lang, text) =
            split_funasr_tags("<|en|><|NEUTRAL|><|Speech|><|withitn|>Hello  world<|itn|>\r\n");
        assert_eq!(lang.as_deref(), Some("en"));
        assert_eq!(text, "Hello  world");
        // 大写事件/情绪标签（BGM/HAPPY）不是语种
        let (lang, text) = split_funasr_tags("<|BGM|><|HAPPY|>背景音乐");
        assert_eq!(lang, None);
        assert_eq!(text, "背景音乐");
    }

    #[test]
    fn parse_srt_ms_reads_comma_or_dot_and_rejects_junk() {
        assert_eq!(parse_srt_ms("00:00:00,610"), Some(610));
        assert_eq!(parse_srt_ms("00:00:05,530"), Some(5530));
        assert_eq!(parse_srt_ms("01:02:03.004"), Some(3723004));
        assert_eq!(parse_srt_ms("00:00:05,5"), Some(5500));
        assert_eq!(parse_srt_ms("junk"), None);
        assert_eq!(parse_srt_ms(""), None);
    }

    #[test]
    fn parse_srt_handles_multi_blocks_tags_and_crlf() {
        let srt = "1\r\n00:00:00,610 --> 00:00:05,530\r\n<|zh|><|NEUTRAL|><|Speech|><|withitn|>大家好\r\n\r\n2\r\n00:00:05,600 --> 00:00:09,005\r\n<|en|><|Speech|>Hello world.\r\n";
        let (lang, segs) = parse_srt(srt);
        assert_eq!(lang.as_deref(), Some("zh"));
        assert_eq!(segs.len(), 2);
        assert_eq!(
            segs[0],
            AsrSeg {
                seq: 1,
                start_ms: 610,
                end_ms: 5530,
                text: "大家好".into(),
                lang: Some("zh".into())
            }
        );
        assert_eq!(
            segs[1],
            AsrSeg {
                seq: 2,
                start_ms: 5600,
                end_ms: 9005,
                text: "Hello world.".into(),
                lang: Some("en".into())
            }
        );
        // 无 --> 的块与无文本块被忽略
        let (lang, segs) =
            parse_srt("\r\n\r\ngarbage\r\n\r\n1\r\n00:00:01,000 --> 00:00:02,000\r\n\r\n");
        assert_eq!(lang, None);
        assert_eq!(segs.len(), 0);
    }

    #[test]
    fn wav_duration_reads_byte_rate_and_data_size() {
        let pcm = vec![0u8; 3200]; // 0.1s @ 16k mono 16-bit
        let wav = temp_path("wav");
        write_wav_16k_mono(&pcm, &wav).unwrap();
        assert_eq!(wav_duration_ms(&wav), Some(100));
        let _ = std::fs::remove_file(&wav);
        assert_eq!(wav_duration_ms(Path::new(r"C:\__no_such__.wav")), None);
    }

    fn test_mt_cfg(model: &str) -> crate::translate_online::CloudCfg {
        crate::translate_online::CloudCfg {
            provider: "openai".into(),
            endpoint: "http://127.0.0.1:1/v1/chat/completions".into(),
            api_key: "test".into(),
            model: model.into(),
            allow_private: true,
        }
    }

    #[test]
    fn mt_chunk_ranges_are_first_4_then_12() {
        assert_eq!(mt_chunk_ranges(0), Vec::<(usize, usize)>::new());
        assert_eq!(mt_chunk_ranges(1), vec![(0, 1)]);
        assert_eq!(mt_chunk_ranges(4), vec![(0, 4)]);
        assert_eq!(mt_chunk_ranges(5), vec![(0, 4), (4, 5)]);
        assert_eq!(mt_chunk_ranges(16), vec![(0, 4), (4, 16)]);
        assert_eq!(mt_chunk_ranges(17), vec![(0, 4), (4, 16), (16, 17)]);
    }

    #[test]
    fn translation_cache_key_normalizes_and_isolates_backend() {
        // D4：键公式已统一到 backend_router::cache_key（多一个 backend 名）。
        let key = |t: &str, f: &str, to: &str, c: &crate::translate_online::CloudCfg| {
            crate::backend_router::cache_key(t, f, to, "local-hymt3", c)
        };
        let cfg = test_mt_cfg("Hy-MT3-1.8B-StreamRevise");
        let k1 = key("  Hello   world ", "en", "zh", &cfg);
        let k2 = key("Hello world", "en", "zh", &cfg);
        assert_eq!(k1, k2);
        assert_eq!(k1.len(), 64);
        assert_ne!(k1, key("Hello world", "en", "zh", &test_mt_cfg("Qwen3-4B")));
        let mut c2 = test_mt_cfg("Hy-MT3-1.8B-StreamRevise");
        c2.endpoint = "http://127.0.0.1:8081/v1/chat/completions".into();
        assert_ne!(k1, key("Hello world", "en", "zh", &c2));
        assert_ne!(k1, key("Hello world", "en", "ja", &cfg));
        assert_ne!(k1, key("Hello world", "de", "zh", &cfg));
        assert_ne!(
            k1,
            crate::backend_router::cache_key("Hello world", "en", "zh", "online-openai", &cfg)
        );
        assert_eq!(norm_for_cache("Ａｂｃ　１２３  x"), "Abc 123 x");
    }

    #[test]
    fn d4_asr_file_hits_the_shared_router_cache_pool() {
        let cfg = test_mt_cfg("Hy-MT3-1.8B-StreamRevise");
        let router = crate::backend_router::prod();
        let k = crate::backend_router::cache_key(
            "Good morning, everyone.",
            "en",
            "zh",
            router.local_name(),
            &cfg,
        );
        assert!(router.cache_store(k, "大家早上好".into()));
        let out = translate_segments_core(
            Some(&cfg),
            &["Good morning, everyone.".to_string()],
            "en",
            "zh",
        );
        assert_eq!(
            out.translated[0], "大家早上好",
            "文件链路命中调度器的缓存池"
        );
        assert!(out.cached[0]);
        assert!(!out.degraded);
    }

    #[test]
    fn translate_segments_degrade_and_same_lang_passthrough() {
        let texts = vec!["你好".to_string(), " 世界 ".to_string()];
        // 未配置翻译 → 保留原文并标记 degraded
        let out = translate_segments_core(None, &texts, "zh", "en");
        assert!(out.degraded);
        assert_eq!(out.translated, texts);
        assert_eq!(out.cached, vec![false, false]);
        // 同语种直通：不调后端、不算降级
        let cfg = test_mt_cfg("Hy-MT3-1.8B-StreamRevise");
        let out = translate_segments_core(Some(&cfg), &texts, "zh", "zh");
        assert!(!out.degraded);
        assert_eq!(out.translated, texts);
        assert_eq!(out.cached, vec![false, false]);
    }

    /// C6 夹具回归（A1–A3）：D:\FunASR\sample-zh.wav → 文本 / SRT 真时间轴 / 语种 zh。
    /// 环境没有 FunASR 运行时/模型或夹具文件时直接跳过（不算失败）。
    #[test]
    fn sensevoice_fixture_zh_text_timeline_and_language() {
        let cfg = AsrCfg::default();
        let pick = pick_engine(&cfg);
        let Some((bin, model, vad)) = pick.sensevoice.as_ref() else {
            eprintln!("跳过：本机未就绪 SenseVoice（engine={}）", pick.engine);
            return;
        };
        let fixture = std::env::var("FLUXHUB_ASR_FIXTURE_ZH")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"D:\FunASR\sample-zh.wav"));
        if !fixture.is_file() {
            eprintln!("跳过：缺少中文夹具 {}", fixture.display());
            return;
        }
        let expected = "欢迎大家来体验达摩院推出的语音识别模型。";
        // A1 纯文本
        let plain =
            run_sensevoice(bin, model, vad.as_deref(), &fixture).expect("SenseVoice 纯文本识别");
        assert_eq!(plain, expected);
        // A2 + A3 SRT 真时间轴 + 语种标签
        let (lang, segs) = run_sensevoice_srt(bin, model, vad.as_deref(), &fixture)
            .expect("SenseVoice --srt 识别");
        assert_eq!(lang.as_deref(), Some("zh"));
        assert_eq!(segs.len(), 1, "夹具应只有 1 段：{segs:?}");
        assert_eq!(segs[0].seq, 1);
        assert_eq!(segs[0].start_ms, 610);
        assert_eq!(segs[0].end_ms, 5530);
        assert_eq!(segs[0].text, expected);
        assert!(
            segs[0].text.find("<|").is_none(),
            "标签必须清干净：{:?}",
            segs[0].text
        );
        let raw = run_sensevoice_raw(bin, model, vad.as_deref(), &fixture, &["--keep-tags"])
            .expect("raw keep-tags");
        let (kl, kt) = split_funasr_tags(&raw);
        assert_eq!(kl.as_deref(), Some("zh"));
        assert_eq!(kt, expected);
    }

    /// 真机链路（`#[ignore]`，需 127.0.0.1:8080 的 Qwen3-4B llama-server 单实例）：
    /// `translate_segments_core` 走生产 `translate_batch_auto`（2 句走批量）+ 二次命中缓存。
    #[test]
    #[ignore = "live: 需要本机 llama-server 在 127.0.0.1:8080 运行（Qwen3-4B）"]
    fn asr_translate_segments_live_local_llama() {
        let cfg = crate::translate_online::CloudCfg {
            provider: "openai".into(),
            endpoint: "http://127.0.0.1:8080/v1/chat/completions".into(),
            api_key: "local".into(),
            model: "Qwen3-4B-Instruct-2507-Q5_K_M".into(),
            allow_private: true,
        };
        let texts = vec![
            "Good morning, everyone.".to_string(),
            "Thank you for watching the show.".to_string(),
        ];
        let out = translate_segments_core(Some(&cfg), &texts, "en", "zh");
        assert!(!out.degraded, "本地翻译不应降级：{:?}", out.reason);
        assert_eq!(out.translated.len(), 2);
        assert!(
            out.translated
                .iter()
                .all(|s| s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))),
            "译文应为中文：{:?}",
            out.translated
        );
        let again = translate_segments_core(Some(&cfg), &texts, "en", "zh");
        assert!(
            again.cached.iter().all(|&c| c),
            "第二次应全部命中缓存：{:?}",
            again.cached
        );
        assert_eq!(again.translated, out.translated);
    }

    /// C5 夹具回归（A8 降级口径）：未配置翻译 → segments 仍带真时间轴/语种、条数一致，
    /// `translated` 保留原文且 `degraded=true`（不伪造译文）。
    #[test]
    fn translate_file_core_degrades_but_keeps_timeline() {
        let cfg = AsrCfg::default();
        let pick = pick_engine(&cfg);
        if pick.sensevoice.is_none() {
            eprintln!("跳过：本机未就绪 SenseVoice");
            return;
        }
        let fixture = std::env::var("FLUXHUB_ASR_FIXTURE_ZH")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"D:\FunASR\sample-zh.wav"));
        if !fixture.is_file() {
            eprintln!("跳过：缺少中文夹具 {}", fixture.display());
            return;
        }
        let args = json!({ "path": fixture.display().to_string(), "to": "en" });
        let v = translate_file_core(&args, None).expect("translate_file_core 降级路径");
        assert_eq!(v["language"], "zh");
        assert_eq!(v["to"], "en");
        assert_eq!(v["degraded"], true);
        assert_eq!(v["winnerEngine"], ENGINE_FUNASR_SENSEVOICE);
        assert_eq!(v["confidence"], 88);
        let segs = v["segments"].as_array().expect("segments 应为数组");
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0]["startMs"], 610);
        assert_eq!(segs[0]["endMs"], 5530);
        assert_eq!(segs[0]["language"], "zh");
        assert_eq!(segs[0]["text"], "欢迎大家来体验达摩院推出的语音识别模型。");
        assert_eq!(segs[0]["translated"], segs[0]["text"], "降级必须保留原文");
        assert_eq!(segs[0]["cached"], false);
        let args2 = json!({ "path": fixture.display().to_string() });
        let v2 = translate_file_core(&args2, None).expect("auto to");
        assert_eq!(v2["to"], "en");
    }

    /// 真机 A8（`#[ignore]`，需 127.0.0.1:8080 Qwen3-4B 单实例）：中文夹具 zh→en，
    /// 返回真时间轴 + 英译文。
    #[test]
    #[ignore = "live: 需要本机 llama-server 在 127.0.0.1:8080 运行（Qwen3-4B）"]
    fn translate_file_core_live_zh_to_en() {
        let fixture = std::env::var("FLUXHUB_ASR_FIXTURE_ZH")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"D:\FunASR\sample-zh.wav"));
        assert!(fixture.is_file(), "缺少夹具 {}", fixture.display());
        let cfg = crate::translate_online::CloudCfg {
            provider: "openai".into(),
            endpoint: "http://127.0.0.1:8080/v1/chat/completions".into(),
            api_key: "local".into(),
            model: "Qwen3-4B-Instruct-2507-Q5_K_M".into(),
            allow_private: true,
        };
        let args = json!({ "path": fixture.display().to_string(), "to": "en" });
        let v = translate_file_core(&args, Some(cfg)).expect("translate_file_core 真机");
        assert_eq!(v["degraded"], false, "不应降级：{}", v["degradedReason"]);
        let segs = v["segments"].as_array().expect("segments");
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0]["startMs"], 610);
        let tr = segs[0]["translated"].as_str().unwrap_or("");
        assert_ne!(
            tr,
            segs[0]["text"].as_str().unwrap_or(""),
            "译文不应等于原文"
        );
        assert!(
            tr.chars().any(|c| c.is_ascii_alphabetic()),
            "译文应为英文：{tr}"
        );
    }

    /// 候选 D 接线约束：直播/语音键路径必须捕获 `LIVE_GEN` 并把最终代次判定交给
    /// `arbitrate_outcomes`；实时窗口（stream_prefix/stream_srt）保持串行不额外拉起次引擎；
    /// 换台时返回 `Recognize::stale()`（全部候选丢弃）。
    #[test]
    fn candidate_d_wiring_gates_live_voice_paths_with_unique_gen() {
        let src = include_str!("asr.rs");
        assert!(src.contains("asr_arbiter::race("), "双引擎必须并发跑");
        assert!(src.contains("asr_arbiter::arbitrate_outcomes(&outcomes, still_current())"));
        assert!(
            src.contains("crate::live_state::gen_matches"),
            "换台判定用唯一代次源"
        );
        assert!(
            src.contains("recognize_arbitrated(&cfg, &pick, &wav, &lang, Some(gen))"),
            "listen 必须传入入口捕获的代次"
        );
        assert!(
            src.contains("recognize_arbitrated(&cfg, &pick, &wav, &lang, Some(sess.gen))"),
            "voice_stop 必须传入录音会话开始时的代次"
        );
        assert!(src.contains("Recognize::stale()"));
        assert!(src.contains("\"stale\": stale"));
        assert!(
            src.contains("recognize_with(&cfg, &pick, &sliced, &cfg.language)"),
            "asr_stream 实时确认窗必须保持串行（C4 每句 ≤3 次 ASR 预算）"
        );
        assert!(src.contains("\"dualEngines\""));
        let main_src = include_str!("main.rs");
        assert!(main_src.contains("\"asr_arbitrate_status\" => Ok(asr_arbiter::status())"));
        assert!(main_src.contains("\"asrArbitrate\".into(), asr_arbiter::status()"));
    }

    /// 候选 D 真机夹具回归（`#[ignore]`）：
    /// `D:\FunASR\sample-zh.wav` 上两引擎并发（宽限 15s 收齐两候选）→ 内核 `arbitrate`
    /// 唯一胜者 SenseVoice（干净文本 88 > Nano 84）；规则置信度在真实输出上复验；
    /// 并走一遍生产入口 `recognize_arbitrated`（真实并发 + 默认 250ms 快通）。
    #[test]
    #[ignore = "live: 需要本机 FunASR 运行时/模型（D:\\FunASR）与 sample-zh.wav"]
    fn dual_engine_real_arbitration_on_fixture() {
        let cfg = AsrCfg::default();
        let pick = pick_engine(&cfg);
        let Some((sbin, smodel, svad)) = pick.sensevoice.clone() else {
            panic!("需要 SenseVoice 引擎（D:\\FunASR）");
        };
        let Some((nbin, nenc, nllm)) = pick.nano.clone() else {
            panic!("需要 Fun-ASR-Nano 引擎（D:\\FunASR）");
        };
        let fixture = std::env::var("FLUXHUB_ASR_FIXTURE_ZH")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"D:\FunASR\sample-zh.wav"));
        assert!(fixture.is_file(), "缺少夹具 {}", fixture.display());
        let nano_wav = copy_wav_temp(&fixture).expect("复制次引擎副本");
        let sbin2 = sbin.clone();
        let smodel2 = smodel.clone();
        let vad_s = svad.clone();
        let wav_p = fixture.clone();
        let primary = move || run_sensevoice(&sbin2, &smodel2, vad_s.as_deref(), &wav_p);
        let vad_n = funasr_vad_of(&pick).map(str::to_string);
        let secondary = move || {
            let r = run_nano(&nbin, &nenc, &nllm, vad_n.as_deref(), &nano_wav);
            let _ = std::fs::remove_file(&nano_wav);
            r
        };
        let (outcomes, fast) = asr_arbiter::race(
            asr_arbiter::SENSEVOICE,
            primary,
            asr_arbiter::NANO,
            secondary,
            std::time::Duration::from_secs(15),
        );
        assert_eq!(outcomes.len(), 2, "宽限 15s 应集齐两引擎候选：{outcomes:?}");
        assert!(!fast);
        let verdict = asr_arbiter::arbitrate_outcomes(&outcomes, true);
        match verdict {
            asr_arbiter::Verdict::Winner {
                engine,
                text,
                confidence,
                considered,
                ..
            } => {
                eprintln!(
                    "候选 D 真机仲裁：engine={engine} confidence={confidence} considered={considered} text={text}"
                );
                assert_eq!(
                    engine, ENGINE_FUNASR_SENSEVOICE,
                    "干净输出下 SenseVoice 88 > Nano 84"
                );
                assert_eq!(confidence, 88);
                assert_eq!(considered, 2);
                assert!(text.contains("欢迎大家来体验"), "文本：{text}");
            }
            v => panic!("应唯一胜出：{v:?}"),
        }
        // 真实干净输出置信度 = 88；退化重复文本 43 < 干净 Nano 84 → Nano 反超（确定性规则）。
        assert_eq!(
            asr_arbiter::estimate_confidence(
                ENGINE_FUNASR_SENSEVOICE,
                "欢迎大家来体验达摩院推出的语音识别模型。"
            ),
            88
        );
        let degraded = vec![
            asr_arbiter::Outcome::ok(asr_arbiter::SENSEVOICE, "好的好的好的好的好的好的", 0),
            asr_arbiter::Outcome::ok(
                asr_arbiter::NANO,
                "欢迎大家来体验达摩院推出的语音识别模型。",
                0,
            ),
        ];
        match asr_arbiter::arbitrate_outcomes(&degraded, true) {
            asr_arbiter::Verdict::Winner {
                engine, confidence, ..
            } => {
                assert_eq!(engine, ENGINE_FUNASR_NANO);
                assert_eq!(confidence, 84);
            }
            v => panic!("退化主引擎应被 Nano 反超：{v:?}"),
        }
        // 生产入口：真实双引擎并发 + 默认 250ms 宽限快通，结果来自 SenseVoice 且高置信。
        let rec = recognize_arbitrated(&cfg, &pick, &fixture, "zh", None).expect("生产入口识别");
        assert!(!rec.stale);
        assert_eq!(rec.engine, ENGINE_FUNASR_SENSEVOICE);
        assert_eq!(rec.confidence, 88);
        assert!(rec.text.contains("欢迎大家来体验"), "text={}", rec.text);
        // 快通后次引擎线程在后台收尾并清理自己的副本（~1.5s）；等它完成再退出进程，
        // 避免测试进程直接回收线程留下临时 WAV 副本。
        std::thread::sleep(std::time::Duration::from_millis(1800));
    }

    /// 全局 `VOICE` 单例 + 语音纪元的测试串行锁已提到模块级（`VOICE_TEST_LOCK`，与 `ai_voice` 共用）。
    /// P0-1/P0-2：停采集助手真杀子进程并收割，且幂等（已 ended 直接返回）。
    #[test]
    fn stop_voice_child_reaps_child_and_is_idempotent() {
        let child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .expect("spawn ping");
        let mut sess = VoiceSession {
            id: 1,
            epoch: 0,
            child,
            pcm: temp_path("pcm"),
            started: std::time::Instant::now(),
            gen: 0,
            ended: false,
            ended_reason: None,
            ended_at: None,
            mode: VoiceMode::Hold,
            auto_end: false,
            auto_started_at: None,
            vad: TapVad::new(),
            vad_cursor: 0,
            no_speech: false,
        };
        stop_voice_child(&mut sess);
        assert!(sess.ended, "停采集后必须置 ended");
        assert!(
            sess.child.try_wait().unwrap().is_some(),
            "kill 后必须已收割"
        );
        stop_voice_child(&mut sess); // 幂等：再调不 panic、不再动 child
        assert!(sess.ended);
    }

    /// P0-2 + P0-A：取消先递增独立纪元、释放单例、删临时 PCM、不识别；无会话也幂等回 cancelled=true。
    #[test]
    fn voice_cancel_frees_session_removes_pcm_and_is_idempotent() {
        let _g = VOICE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .expect("spawn ping");
        let pcm = temp_path("pcm");
        std::fs::write(&pcm, b"pcm-voice").unwrap();
        let id = next_voice_id();
        let epoch = voice_epoch();
        {
            let mut cell = voice_cell().lock().unwrap();
            *cell = Some(VoiceSession {
                id,
                epoch,
                child,
                pcm: pcm.clone(),
                started: std::time::Instant::now(),
                gen: crate::live_state::current_gen(),
                ended: false,
                ended_reason: None,
                ended_at: None,
                mode: VoiceMode::Hold,
                auto_end: false,
                auto_started_at: None,
                vad: TapVad::new(),
                vad_cursor: 0,
                no_speech: false,
            });
        }
        let r = voice_cancel(&json!({})).expect("cancel");
        assert_eq!(r["ok"], json!(true));
        assert_eq!(r["cancelled"], json!(true));
        assert_eq!(r["id"], json!(id));
        assert_eq!(r["voiceId"], json!(id));
        assert_eq!(
            r["voiceEpoch"],
            json!(epoch + 1),
            "取消必须先递增独立语音纪元"
        );
        assert_eq!(
            voice_epoch(),
            epoch + 1,
            "纪元真的自增了（在途识别/语义兜底据此失效）"
        );
        assert!(!pcm.exists(), "临时 PCM 必须删除");
        assert!(voice_cell().lock().unwrap().is_none(), "单例必须释放");
        let again = voice_cancel(&json!({})).expect("cancel again");
        assert_eq!(again["ok"], json!(true));
        assert_eq!(
            again["cancelled"],
            json!(true),
            "无会话也回 cancelled=true（幂等）"
        );
        assert_eq!(again["id"], Value::Null);
        assert_eq!(again["voiceId"], Value::Null);
        assert_eq!(again["voiceEpoch"], json!(epoch + 2), "再取消再递增纪元");
    }

    /// P0-1：看门狗到点停采集（置 ended、留下 PCM 等取），宽限期满无人取才回收单例并删 PCM。
    #[test]
    fn voice_watchdog_times_out_then_reaps() {
        let _g = VOICE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .expect("spawn ping");
        let pcm = temp_path("pcm");
        std::fs::write(&pcm, b"pcm-voice").unwrap();
        let id = next_voice_id();
        let t0 = std::time::Instant::now();
        {
            let mut cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            *cell = Some(VoiceSession {
                id,
                epoch: 0,
                child,
                pcm: pcm.clone(),
                started: t0,
                gen: 0,
                ended: false,
                ended_reason: None,
                ended_at: None,
                mode: VoiceMode::Hold,
                auto_end: false,
                auto_started_at: None,
                vad: TapVad::new(),
                vad_cursor: 0,
                no_speech: false,
            });
        }
        let hold = std::time::Duration::from_millis(VOICE_MAX_HOLD_MS);
        let max_tap = std::time::Duration::from_millis(VOICE_MAX_TAP_MS);
        let grace = std::time::Duration::from_millis(VOICE_REAP_GRACE_MS);
        // 未到上限：继续轮询，不动会话。
        assert!(matches!(
            voice_watch_step(
                id,
                t0 + std::time::Duration::from_millis(VOICE_MAX_HOLD_MS - 100),
                hold,
                max_tap,
                grace
            ),
            VoiceWatch::Continue
        ));
        assert!(!voice_cell().lock().unwrap().as_ref().unwrap().ended);
        // 到上限：停采集（子进程收割）、置 ended、PCM 暂留待取；返回 Ended 由调用方推 voice.ended。
        let t1 = t0 + std::time::Duration::from_millis(VOICE_MAX_HOLD_MS + 100);
        match voice_watch_step(id, t1, hold, max_tap, grace) {
            VoiceWatch::Ended { ms, epoch, reason } => {
                assert!(ms >= VOICE_MAX_HOLD_MS, "ms={ms}");
                assert_eq!(epoch, 0, "voice.ended 带会话纪元");
                assert_eq!(reason, "timeout");
            }
            _ => panic!("应到点 TimedOut"),
        }
        {
            let mut cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            let sess = cell.as_mut().expect("到点后会话暂留等前端取结果");
            assert!(sess.ended && sess.ended_reason == Some("timeout"));
            assert!(sess.child.try_wait().unwrap().is_some(), "子进程应已收割");
            assert!(pcm.exists(), "PCM 要留到 voice_stop 取走识别");
        }
        // 宽限内：继续等前端来取。
        assert!(matches!(
            voice_watch_step(
                id,
                t1 + std::time::Duration::from_millis(VOICE_REAP_GRACE_MS - 200),
                hold,
                max_tap,
                grace
            ),
            VoiceWatch::Continue
        ));
        // 宽限期满：回收单例、删 PCM。
        let t2 = t1 + std::time::Duration::from_millis(VOICE_REAP_GRACE_MS + 100);
        match voice_watch_step(id, t2, hold, max_tap, grace) {
            VoiceWatch::Reaped { id: rid } => assert_eq!(rid, id),
            _ => panic!("应回收"),
        }
        assert!(voice_cell().lock().unwrap().is_none(), "回收后单例释放");
        assert!(!pcm.exists(), "回收时删 PCM");
        // 会话没了：下一步即退出。
        assert!(matches!(
            voice_watch_step(id, t2, hold, max_tap, grace),
            VoiceWatch::Exit
        ));
    }

    /// P0-1：会话被取走/换轮后看门狗退出；旧轮 id 的残留线程不得误停新一轮。
    #[test]
    fn voice_watchdog_exits_when_session_gone_or_replaced() {
        let _g = VOICE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        *voice_cell().lock().unwrap_or_else(|p| p.into_inner()) = None;
        let now = std::time::Instant::now();
        let hold = std::time::Duration::from_millis(VOICE_MAX_HOLD_MS);
        let max_tap = std::time::Duration::from_millis(VOICE_MAX_TAP_MS);
        let grace = std::time::Duration::from_millis(VOICE_REAP_GRACE_MS);
        assert!(
            matches!(
                voice_watch_step(1, now, hold, max_tap, grace),
                VoiceWatch::Exit
            ),
            "空会话 → 退出"
        );
        let child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .expect("spawn ping");
        let pcm = temp_path("pcm");
        std::fs::write(&pcm, b"pcm-voice").unwrap();
        let id = next_voice_id();
        {
            let mut cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            *cell = Some(VoiceSession {
                id,
                epoch: 0,
                child,
                pcm,
                started: now,
                gen: 0,
                ended: false,
                ended_reason: None,
                ended_at: None,
                mode: VoiceMode::Hold,
                auto_end: false,
                auto_started_at: None,
                vad: TapVad::new(),
                vad_cursor: 0,
                no_speech: false,
            });
        }
        let far_future = now + std::time::Duration::from_secs(60);
        assert!(matches!(
            voice_watch_step(id.wrapping_sub(1), far_future, hold, max_tap, grace),
            VoiceWatch::Exit
        ));
        {
            let cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            assert!(!cell.as_ref().unwrap().ended, "不得被旧轮看门狗停掉");
        }
        let _ = voice_cancel(&json!({}));
        assert!(voice_cell()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_none());
    }

    /// P0-1 + P0-A：`voice_stop` 空会话回包带 `code:"no-session"` 与请求的 `voiceId`/`voiceEpoch`。
    #[test]
    fn voice_stop_no_session_reply_is_structured() {
        let r = voice_no_session_reply(None, None);
        assert_eq!(r["code"], json!("no-session"));
        assert_eq!(r["recognized"], json!(false));
        assert_eq!(r["stale"], json!(false));
        assert_eq!(r["segments"], json!([]));
        assert!(r["actionId"].is_null());
        assert!(r["id"].is_null());
        assert!(r["voiceId"].is_null(), "旧前端无参：voiceId 为 null");
        assert!(r["voiceEpoch"].is_null());
        // P0-A：带令牌请求的回包回带同一令牌，前端按它对轮
        let r = voice_no_session_reply(Some(7), Some(3));
        assert_eq!(r["code"], json!("no-session"));
        assert_eq!(r["voiceId"], json!(7));
        assert_eq!(r["voiceEpoch"], json!(3));
        assert_eq!(r["id"], json!(7));
    }

    /// P0-A：令牌失效回包形状固定：`code:"cancelled", recognized:false, action:null, semanticPending:false`。
    #[test]
    fn voice_cancelled_reply_shape_is_stable() {
        let r = voice_cancelled_reply(12, Some(4));
        assert_eq!(r["code"], json!("cancelled"));
        assert_eq!(r["recognized"], json!(false));
        assert!(r["action"].is_null());
        assert!(r["actionId"].is_null());
        assert_eq!(r["semanticPending"], json!(false));
        assert_eq!(r["segments"], json!([]));
        assert_eq!(r["text"], "");
        assert_eq!(r["voiceId"], json!(12));
        assert_eq!(r["voiceEpoch"], json!(4));
        assert_eq!(r["id"], json!(12));
    }

    /// P0-6：起录五类失败各有一条稳定错误码，错误串是 `{code,message}` JSON（message 保留原文）。
    #[test]
    fn voice_error_codes_cover_start_failures() {
        for (fail, code) in [
            (StartFail::PluginDisabled, "plugin-disabled"),
            (StartFail::NoEngine, "no-engine"),
            (StartFail::NoFfmpeg, "no-ffmpeg"),
            (StartFail::MicUnavailable, "mic-unavailable"),
            (StartFail::Busy, "busy"),
        ] {
            let raw = voice_fail(start_fail_code(fail), format!("原因-{code}"));
            let v: Value = serde_json::from_str(&raw).expect("错误串必须是合法 JSON");
            assert_eq!(v["code"], json!(code), "{raw}");
            assert_eq!(v["message"], json!(format!("原因-{code}")), "{raw}");
        }
        // 没有 code 的旧壳纯文本仍能解析失败 → 前端走原样兜底（不误伤）。
        assert!(serde_json::from_str::<Value>("未找到 FFmpeg").is_err());
    }

    /// v0.11：`voice_stop { route:false }` 只取识别文本、不做指令路由（桌宠对话）；缺省仍为 true。
    #[test]
    fn voice_stop_route_flag_defaults_true_and_can_be_disabled() {
        assert!(route_wanted(&serde_json::json!({})));
        assert!(route_wanted(&serde_json::json!({ "route": true })));
        assert!(!route_wanted(&serde_json::json!({ "route": false })));
    }

    /// P0-6：`voice_stop` 结果码契约（too-short / stale / unrecognized / 成功为 null）。
    #[test]
    fn voice_stop_result_codes_match_contract() {
        let short = voice_too_short_reply(9, 2, 120);
        assert_eq!(short["code"], json!("too-short"));
        assert_eq!(short["reason"], json!("说话时间太短"));
        assert_eq!(short["id"], json!(9));
        assert_eq!(short["voiceId"], json!(9));
        assert_eq!(short["voiceEpoch"], json!(2));
        assert_eq!(short["durationMs"], json!(120));
        assert_eq!(short["recognized"], json!(false));
        assert_eq!(short["semanticPending"], json!(false));
        let unrec = voice_unrecognized_reply(11, 3, 3_000, "未检测到说话");
        assert_eq!(unrec["code"], json!("unrecognized"));
        assert_eq!(unrec["voiceId"], json!(11));
        assert_eq!(unrec["voiceEpoch"], json!(3));

        assert_eq!(voice_result_code(true, false), json!("stale"));
        assert_eq!(voice_result_code(false, false), json!("unrecognized"));
        assert!(
            voice_result_code(false, true).is_null(),
            "识别成功不给错误码"
        );
    }

    // ---- P0-3：hold/tap 双模 + 能量 VAD 自动收尾 ----

    fn speech_frame() -> Vec<i16> {
        vec![3000i16; 320] // 20ms @16k，RMS 3000（近讲人声量级）
    }

    fn silent_frame() -> Vec<i16> {
        vec![10i16; 320] // 20ms 底噪
    }

    /// 生成 16k/mono/s16le PCM：先 3000 幅度人声 ms，再静音 ms。
    fn pcm_bytes(speech_ms: u64, silence_ms: u64) -> Vec<u8> {
        let mut out = Vec::new();
        for &(ms, amp) in &[(speech_ms, 3000i16), (silence_ms, 0i16)] {
            let n = (16_000 * ms / 1000) as usize;
            for _ in 0..n {
                out.extend_from_slice(&amp.to_le_bytes());
            }
        }
        out
    }

    fn spawn_ping() -> std::process::Child {
        Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .expect("spawn ping")
    }

    /// R71c：远场小音量人声（分帧 RMS 300）也要能触发 VAD 收尾，不再整轮当静音丢掉。
    #[test]
    fn tap_vad_detects_quiet_far_field_speech() {
        let mut vad = TapVad::new();
        let quiet = vec![300i16; 320];
        for _ in 0..10 {
            assert_eq!(vad.push_frame(&quiet), TapVadEnd::Continue);
        }
        for _ in 0..59 {
            assert_eq!(vad.push_frame(&silent_frame()), TapVadEnd::Continue);
        }
        assert_eq!(vad.push_frame(&silent_frame()), TapVadEnd::SpeechEnd);
    }

    /// R71c：小音量录音送识别前被提升，响录音与静音保持原样。
    #[test]
    fn boost_quiet_pcm16_lifts_peak_and_keeps_loud_and_silent() {
        let quiet: Vec<u8> = vec![500i16; 4]
            .into_iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let out = boost_quiet_pcm16(&quiet);
        let p = i16::from_le_bytes([out[0], out[1]]);
        assert!(p >= 3999 && p <= 4001, "500 * 8 = 4000, got {p}");
        let loud: Vec<u8> = vec![20_000i16; 4]
            .into_iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        assert_eq!(boost_quiet_pcm16(&loud), loud);
        let zero: Vec<u8> = vec![0u8; 8];
        assert_eq!(boost_quiet_pcm16(&zero), zero);
    }

    /// P0-3：人声满 200ms 后，尾静音累计到 1.2s 整（第 60 帧）才收尾；差一帧不收。
    #[test]
    fn tap_vad_ends_after_tail_silence() {
        let mut vad = TapVad::new();
        for _ in 0..10 {
            assert_eq!(vad.push_frame(&speech_frame()), TapVadEnd::Continue); // 200ms 人声
        }
        for _ in 0..59 {
            assert_eq!(vad.push_frame(&silent_frame()), TapVadEnd::Continue); // 1.18s 尾静音
        }
        assert_eq!(vad.push_frame(&silent_frame()), TapVadEnd::SpeechEnd);
    }

    /// P0-3：一直没人声（纯底噪）→ 3s 判无有效人声，不必空等 10s。
    #[test]
    fn tap_vad_reports_no_speech_after_idle_window() {
        let mut vad = TapVad::new();
        for _ in 0..149 {
            assert_eq!(vad.push_frame(&silent_frame()), TapVadEnd::Continue); // 2.98s
        }
        assert_eq!(vad.push_frame(&silent_frame()), TapVadEnd::NoSpeech); // 3.0s
    }

    /// P0-3：人声不足 200ms（咳一声/碰麦）不被尾静音提前截断，空等到 3s 才判无有效人声。
    #[test]
    fn tap_vad_needs_min_speech_before_silence_cut() {
        let mut vad = TapVad::new();
        for _ in 0..5 {
            assert_eq!(vad.push_frame(&speech_frame()), TapVadEnd::Continue); // 100ms 人声
        }
        for _ in 0..60 {
            assert_eq!(vad.push_frame(&silent_frame()), TapVadEnd::Continue); // 尾静音 1.2s 也不截断
        }
        for _ in 0..84 {
            assert_eq!(vad.push_frame(&silent_frame()), TapVadEnd::Continue); // 2.98s
        }
        assert_eq!(vad.push_frame(&silent_frame()), TapVadEnd::NoSpeech); // 3.0s
    }

    /// P0-3：连续人声（不停顿）VAD 自身不截断，交给看门狗 10s 墙钟上限收尾。
    #[test]
    fn tap_vad_keeps_continuous_speech_until_watchdog_cap() {
        let mut vad = TapVad::new();
        for _ in 0..500 {
            assert_eq!(vad.push_frame(&speech_frame()), TapVadEnd::Continue); // 10s 连续人声
        }
    }

    /// P0-3：tap 自动收尾——看门狗增量读 PCM，尾静音到点停采集并报 `vad`（PCM 留待 stop 取）。
    #[test]
    fn voice_watchdog_tap_ends_on_vad_silence() {
        let _g = VOICE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let pcm = temp_path("pcm");
        std::fs::write(&pcm, pcm_bytes(300, 1300)).unwrap();
        let id = next_voice_id();
        let t0 = std::time::Instant::now();
        {
            let mut cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            *cell = Some(VoiceSession {
                id,
                epoch: 0,
                child: spawn_ping(),
                pcm: pcm.clone(),
                started: t0,
                gen: 0,
                ended: false,
                ended_reason: None,
                ended_at: None,
                mode: VoiceMode::Tap,
                auto_end: true,
                auto_started_at: Some(t0),
                vad: TapVad::new(),
                vad_cursor: 0,
                no_speech: false,
            });
        }
        let hold = std::time::Duration::from_millis(VOICE_MAX_HOLD_MS);
        let max_tap = std::time::Duration::from_millis(VOICE_MAX_TAP_MS);
        let grace = std::time::Duration::from_millis(VOICE_REAP_GRACE_MS);
        match voice_watch_step(
            id,
            t0 + std::time::Duration::from_millis(200),
            hold,
            max_tap,
            grace,
        ) {
            VoiceWatch::Ended { reason, .. } => assert_eq!(reason, "vad"),
            _ => panic!("尾静音到点应 VAD 收尾"),
        }
        {
            let mut cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            let sess = cell.as_mut().expect("已 ended 的会话暂留等 stop 取结果");
            assert!(sess.ended && sess.ended_reason == Some("vad"));
            assert!(!sess.no_speech, "有人声不能标 no_speech");
            assert!(sess.child.try_wait().unwrap().is_some(), "子进程应已收割");
            assert!(pcm.exists(), "PCM 要留到 voice_stop 取走识别");
        }
        let _ = voice_cancel(&json!({}));
        assert!(voice_cell()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_none());
    }

    /// P0-3：tap 自动收尾最多 10s（从松手进入自动收尾起算）——到点按 timeout 收尾。
    #[test]
    fn voice_watchdog_tap_caps_at_ten_seconds() {
        let _g = VOICE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let pcm = temp_path("pcm");
        std::fs::write(&pcm, b"").unwrap();
        let id = next_voice_id();
        let t0 = std::time::Instant::now();
        {
            let mut cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            *cell = Some(VoiceSession {
                id,
                epoch: 0,
                child: spawn_ping(),
                pcm: pcm.clone(),
                started: t0,
                gen: 0,
                ended: false,
                ended_reason: None,
                ended_at: None,
                mode: VoiceMode::Tap,
                auto_end: true,
                auto_started_at: Some(t0),
                vad: TapVad::new(),
                vad_cursor: 0,
                no_speech: false,
            });
        }
        let hold = std::time::Duration::from_millis(VOICE_MAX_HOLD_MS);
        let max_tap = std::time::Duration::from_millis(VOICE_MAX_TAP_MS);
        let grace = std::time::Duration::from_millis(VOICE_REAP_GRACE_MS);
        assert!(matches!(
            voice_watch_step(
                id,
                t0 + std::time::Duration::from_millis(VOICE_MAX_TAP_MS - 100),
                hold,
                max_tap,
                grace
            ),
            VoiceWatch::Continue
        ));
        match voice_watch_step(
            id,
            t0 + std::time::Duration::from_millis(VOICE_MAX_TAP_MS + 100),
            hold,
            max_tap,
            grace,
        ) {
            VoiceWatch::Ended { ms, epoch, reason } => {
                assert!(ms >= VOICE_MAX_TAP_MS, "ms={ms}");
                assert_eq!(epoch, 0);
                assert_eq!(reason, "timeout");
            }
            _ => panic!("tap 超 10s 应 timeout 收尾"),
        }
        {
            let cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            let sess = cell.as_ref().expect("会话暂留等 stop 取结果");
            assert!(sess.ended && sess.ended_reason == Some("timeout"));
        }
        let _ = voice_cancel(&json!({}));
    }

    /// P0-3 + P0-A：`asr_voice_stop {mode:"tap"}` 把活跃会话转入自动收尾并回 pending；重复 arm 不改起点；
    /// 空会话返回 NotApplicable；id/epoch 不匹配回 Mismatch（绝不把新会话转成自动收尾）。
    #[test]
    fn voice_stop_tap_arms_auto_end() {
        let _g = VOICE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let pcm = temp_path("pcm");
        std::fs::write(&pcm, b"pcm-voice").unwrap();
        let id = next_voice_id();
        let epoch = 5;
        {
            let mut cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            *cell = Some(VoiceSession {
                id,
                epoch,
                child: spawn_ping(),
                pcm: pcm.clone(),
                started: std::time::Instant::now(),
                gen: 0,
                ended: false,
                ended_reason: None,
                ended_at: None,
                mode: VoiceMode::Hold,
                auto_end: false,
                auto_started_at: None,
                vad: TapVad::new(),
                vad_cursor: 0,
                no_speech: false,
            });
        }
        // 旧 id / 错纪元：不 arm、不动会话，只回 cancelled。
        for (bad_id, bad_epoch) in [
            (Some(id.wrapping_sub(1)), None),
            (None, Some(epoch + 1)),
            (Some(id), Some(epoch + 1)),
        ] {
            match arm_voice_auto_end(bad_id, bad_epoch).unwrap() {
                VoiceArm::Mismatch(v) => {
                    assert_eq!(v["code"], json!("cancelled"), "不匹配必须回 cancelled");
                    assert_eq!(v["recognized"], json!(false));
                    assert!(v["action"].is_null());
                    assert_eq!(v["semanticPending"], json!(false));
                    assert_eq!(v["voiceId"], json!(id), "回包带当前会话 id/epoch");
                    assert_eq!(v["voiceEpoch"], json!(epoch));
                }
                VoiceArm::Armed(_) | VoiceArm::NotApplicable => panic!("令牌不匹配不得 arm"),
            }
            let cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            let sess = cell.as_ref().expect("新会话不得被旧令牌取走/改动");
            assert_eq!(sess.mode, VoiceMode::Hold, "不得被旧令牌转成 tap");
            assert!(!sess.auto_end);
        }
        let r = match arm_voice_auto_end(Some(id), Some(epoch)).unwrap() {
            VoiceArm::Armed(v) => v,
            _ => panic!("活跃会话应转入自动收尾"),
        };
        assert_eq!(r["pending"], json!(true));
        assert_eq!(r["autoEnd"], json!(true));
        assert_eq!(r["mode"], json!("tap"));
        assert_eq!(r["maxMs"], json!(VOICE_MAX_TAP_MS));
        assert_eq!(r["silenceMs"], json!(VOICE_TAP_SILENCE_MS));
        assert_eq!(r["id"], json!(id));
        assert_eq!(r["voiceId"], json!(id));
        assert_eq!(r["voiceEpoch"], json!(epoch));
        let first = {
            let cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            let sess = cell.as_ref().unwrap();
            assert_eq!(sess.mode, VoiceMode::Tap);
            assert!(sess.auto_end);
            sess.auto_started_at
        };
        assert!(first.is_some());
        // 幂等：重复 arm 不重置计时起点（旧前端无参同样可 arm）。
        let _ = arm_voice_auto_end(None, None).unwrap();
        {
            let cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            assert_eq!(
                cell.as_ref().unwrap().auto_started_at,
                first,
                "重复 arm 不得重置起点"
            );
        }
        let _ = voice_cancel(&json!({}));
        assert!(
            matches!(
                arm_voice_auto_end(None, None).unwrap(),
                VoiceArm::NotApplicable
            ),
            "没有会话时交普通 stop 处理"
        );
    }

    /// P0-3：VAD 判「整段无有效人声」时走 unrecognized 结构化回包（不调识别引擎、不产生幻觉文本）。
    #[test]
    fn voice_no_speech_reply_is_unrecognized_without_engine() {
        let r = voice_unrecognized_reply(11, 6, 3_000, "未检测到说话");
        assert_eq!(r["code"], json!("unrecognized"));
        assert_eq!(r["reason"], json!("未检测到说话"));
        assert_eq!(r["recognized"], json!(false));
        assert_eq!(r["stale"], json!(false));
        assert!(r["engine"].is_null(), "不调引擎");
        assert_eq!(r["id"], json!(11));
        assert_eq!(r["voiceId"], json!(11));
        assert_eq!(r["voiceEpoch"], json!(6));
    }

    // ---- P0-A：独立语音纪元 + 会话令牌（旧 stop/cancel 不得碰新会话） ----

    /// P0-A：独立纪元与 `live_state` 换台代次互不影响；`voice_cancel` / `shutdown` 递增，起录不递增。
    #[test]
    fn voice_epoch_is_independent_and_bumped_by_cancel_and_shutdown() {
        let _g = VOICE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let before = voice_epoch();
        // `voice_start` 不递增纪元：模拟新一轮 id 分配后纪元不变。
        let (_id, epoch) = test_begin_voice_round();
        assert_eq!(epoch, before, "voice_start 不 bump 纪元");
        let _ = voice_cancel(&json!({})).expect("cancel");
        let after_cancel = voice_epoch();
        assert_eq!(
            after_cancel,
            before + 1,
            "voice_cancel 先递增独立纪元（无会话也递增）"
        );
        // 无参调用不受影响：仍返回 ok + cancelled=true。
        let r = voice_cancel(&json!({})).expect("cancel again");
        assert_eq!(r["ok"], json!(true));
        assert_eq!(r["cancelled"], json!(true));
        assert_eq!(r["voiceEpoch"], json!(after_cancel + 1));
        shutdown();
        assert_eq!(
            voice_epoch(),
            after_cancel + 2,
            "shutdown 先 bump 纪元再清理"
        );
    }

    /// P0-A：令牌 = 纪元 + 最新 id + 换台代次，三者任一失效即判过期（识别前/后/route 前据此返回 cancelled）。
    #[test]
    fn voice_token_invalid_after_new_round_cancel_or_stale_gen() {
        let _g = VOICE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let gen = crate::live_state::current_gen();
        let (id, epoch) = test_begin_voice_round();
        assert!(voice_token_valid(id, epoch, gen), "当前轮令牌有效");
        // 换台代次变了 → 失效（用旧代次值模拟，不改全局 LIVE_GEN）。
        assert!(
            !voice_token_valid(id, epoch, gen.wrapping_add(1)),
            "换台后令牌失效"
        );
        // 新一轮起录（id 变了，纪元不变）→ 旧 id 失效，新 id 有效。
        let (id2, epoch2) = test_begin_voice_round();
        assert_eq!(epoch2, epoch, "voice_start 不递增纪元");
        assert!(!voice_token_valid(id, epoch, gen), "旧轮 id 失效");
        assert!(voice_token_valid(id2, epoch, gen));
        // 取消递增纪元 → 所有旧令牌失效（延迟识别/语义兜底不得再下发）。
        let _ = voice_cancel(&json!({})).expect("cancel");
        assert!(!voice_token_valid(id2, epoch, gen), "cancel 后旧令牌失效");
        assert_eq!(voice_epoch(), epoch + 1);
    }

    /// P0-A：旧 `stop` 的 id/epoch 与当前会话不符 → 回 cancelled 且**不**取走新会话（新录音继续）。
    #[test]
    fn voice_stop_token_mismatch_never_takes_new_session() {
        let _g = VOICE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let pcm = temp_path("pcm");
        std::fs::write(&pcm, b"pcm-voice").unwrap();
        let id = next_voice_id();
        let epoch = voice_epoch();
        {
            let mut cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            *cell = Some(VoiceSession {
                id,
                epoch,
                child: spawn_ping(),
                pcm: pcm.clone(),
                started: std::time::Instant::now(),
                gen: crate::live_state::current_gen(),
                ended: false,
                ended_reason: None,
                ended_at: None,
                mode: VoiceMode::Hold,
                auto_end: false,
                auto_started_at: None,
                vad: TapVad::new(),
                vad_cursor: 0,
                no_speech: false,
            });
        }
        // 无参 stop（旧前端）仍按旧行为取走：先验证不匹配的三种情况都不动会话。
        for (bad_id, bad_epoch) in [
            (Some(id.wrapping_sub(1)), Some(epoch)),
            (Some(id), Some(epoch.wrapping_sub(1))),
            (Some(id.wrapping_add(1)), None),
        ] {
            match voice_take_for_stop(bad_id, bad_epoch).expect("take") {
                VoiceTake::Cancelled(v) => {
                    assert_eq!(v["code"], json!("cancelled"));
                    assert_eq!(v["recognized"], json!(false));
                    assert!(v["action"].is_null());
                    assert_eq!(v["semanticPending"], json!(false));
                }
                VoiceTake::Taken(_) | VoiceTake::Empty => panic!("旧令牌绝不得取走新会话"),
            }
            let mut cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            let sess = cell.as_mut().expect("新会话必须原样保留");
            assert_eq!(sess.id, id);
            assert!(!sess.ended, "旧 stop 不得停掉新录音");
            assert!(
                sess.child.try_wait().unwrap().is_none(),
                "新录音子进程仍在跑"
            );
            assert!(pcm.exists(), "新录音 PCM 不得被删");
        }
        // 令牌匹配（或缺省无参）才取走；随后会话为空 → Empty（no-session 回包）。
        match voice_take_for_stop(Some(id), Some(epoch)).expect("take") {
            VoiceTake::Taken(mut sess) => {
                assert_eq!(sess.id, id);
                stop_voice_child(&mut sess); // 收尾：不给测试留孤儿 ping
            }
            _ => panic!("匹配令牌应取走会话"),
        }
        assert!(matches!(
            voice_take_for_stop(None, None).expect("take"),
            VoiceTake::Empty
        ));
    }

    /// P0-A：`voice_cancel` 带旧 id / 旧 epoch 属过期请求——不递增纪元、不动当前会话（新录音照样能正常 stop）；
    /// 只有匹配当前会话或无参取消才递增纪元并取走会话。
    #[test]
    fn voice_cancel_stale_token_spares_current_session() {
        let _g = VOICE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let pcm = temp_path("pcm");
        std::fs::write(&pcm, b"pcm-voice").unwrap();
        let (id, epoch) = test_begin_voice_round();
        {
            let mut cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            *cell = Some(VoiceSession {
                id,
                epoch,
                child: spawn_ping(),
                pcm: pcm.clone(),
                started: std::time::Instant::now(),
                gen: crate::live_state::current_gen(),
                ended: false,
                ended_reason: None,
                ended_at: None,
                mode: VoiceMode::Hold,
                auto_end: false,
                auto_started_at: None,
                vad: TapVad::new(),
                vad_cursor: 0,
                no_speech: false,
            });
        }
        // 旧 id（同一纪元）：过期请求 → 不递增纪元，新会话原封不动、仍可正常 stop。
        let r = voice_cancel(&json!({ "id": id.wrapping_sub(1), "voiceEpoch": epoch }))
            .expect("cancel old id");
        assert_eq!(r["cancelled"], json!(true));
        assert_eq!(r["id"], Value::Null);
        assert_eq!(
            r["voiceEpoch"],
            json!(epoch),
            "旧 id 的过期取消不得递增纪元"
        );
        assert_eq!(voice_epoch(), epoch);
        {
            let cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            let sess = cell.as_ref().expect("旧 id 的取消不得取走当前会话");
            assert_eq!(sess.id, id);
            assert!(!sess.ended);
            assert!(pcm.exists());
        }
        assert!(
            voice_token_valid(id, epoch, crate::live_state::current_gen()),
            "新会话令牌不得被旧取消作废"
        );
        // 旧 epoch（纪元已过期）：同样不递增、不动会话。
        let r = voice_cancel(&json!({ "id": id, "voiceEpoch": epoch.wrapping_sub(1) }))
            .expect("cancel stale epoch");
        assert_eq!(r["voiceEpoch"], json!(epoch), "过期纪元的取消不得再递增");
        assert_eq!(voice_epoch(), epoch);
        assert!(
            voice_cell()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .is_some(),
            "过期纪元不得取走当前会话"
        );
        // 新会话仍可正常 stop（旧取消晚到没有把它的令牌弄失效）。
        match voice_take_for_stop(Some(id), Some(epoch)).expect("take") {
            VoiceTake::Taken(mut sess) => {
                assert_eq!(sess.id, id);
                stop_voice_child(&mut sess);
            }
            _ => panic!("旧取消晚到后，新会话仍应能用本令牌正常 stop"),
        }
        let _ = std::fs::remove_file(&pcm);
    }

    /// P0-A：旧轮取消（旧 id / 旧 epoch）在新会话起来前后到达都不得污染纪元；无参 cancel 仍递增纪元作废在途结果。
    #[test]
    fn voice_cancel_stale_request_keeps_epoch_and_accepts_no_arg_cancel() {
        let _g = VOICE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _ = voice_cancel(&json!({})).expect("settle");
        // 无会话时：过期请求不递增纪元。
        let epoch0 = voice_epoch();
        let _ = voice_cancel(&json!({ "id": 999_999u64, "voiceEpoch": epoch0.wrapping_sub(1) }))
            .expect("stale no session");
        assert_eq!(voice_epoch(), epoch0, "无会话 + 过期纪元：不得递增");
        // 无会话 + 旧 id（纪元还是当前值）：旧轮取消晚到 → 过期请求，不得递增纪元。
        let _ = voice_cancel(&json!({ "id": 999_999u64, "voiceEpoch": epoch0 }))
            .expect("old id no session");
        assert_eq!(voice_epoch(), epoch0, "无会话 + 旧 id：不得递增");
        // 无会话 + 最新 id：递增以作废在途结果，不误伤后续新会话（新会话拿新纪元）。
        let latest = last_voice_id();
        let _ = voice_cancel(&json!({ "id": latest, "voiceEpoch": epoch0 }))
            .expect("latest id no session");
        assert_eq!(
            voice_epoch(),
            epoch0 + 1,
            "无会话 + 最新 id：递增纪元作废在途结果"
        );
        // 新会话（拿当前纪元）：旧 id / 旧纪元取消均不改变纪元，新会话可正常 stop。
        let pcm = temp_path("pcm");
        std::fs::write(&pcm, b"pcm-voice").unwrap();
        let (id, epoch) = test_begin_voice_round();
        assert_eq!(epoch, epoch0 + 1, "新会话拿的是取消后的当前纪元");
        {
            let mut cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            *cell = Some(VoiceSession {
                id,
                epoch,
                child: spawn_ping(),
                pcm: pcm.clone(),
                started: std::time::Instant::now(),
                gen: crate::live_state::current_gen(),
                ended: false,
                ended_reason: None,
                ended_at: None,
                mode: VoiceMode::Hold,
                auto_end: false,
                auto_started_at: None,
                vad: TapVad::new(),
                vad_cursor: 0,
                no_speech: false,
            });
        }
        for bad in [
            json!({ "id": id.wrapping_sub(1), "voiceEpoch": epoch }),
            json!({ "id": id, "voiceEpoch": epoch.wrapping_sub(1) }),
        ] {
            let _ = voice_cancel(&bad).expect("stale cancel");
            assert_eq!(voice_epoch(), epoch, "过期取消不得递增纪元：{bad}");
            let cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            let sess = cell.as_ref().expect("当前会话必须保留");
            assert_eq!(sess.id, id);
            assert!(pcm.exists());
        }
        // 无参 cancel 仍能递增纪元作废在途结果并取走当前会话。
        let r = voice_cancel(&json!({})).expect("no-arg cancel");
        assert_eq!(r["cancelled"], json!(true));
        assert_eq!(r["id"], json!(id));
        assert_eq!(voice_epoch(), epoch + 1, "无参取消仍递增纪元");
        assert!(
            !voice_token_valid(id, epoch, crate::live_state::current_gen()),
            "无参取消后在途令牌失效"
        );
        assert!(voice_cell()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_none());
        assert!(!pcm.exists());
    }

    /// P0-A（P2-b）：新一轮已 stop 取走会话、识别在途（此刻无会话）时，**旧 id** 的取消晚到不得递增纪元
    /// （否则误废新识别）；当前 id（或旧前端无参）的取消仍递增纪元，作废在途识别。
    #[test]
    fn voice_cancel_old_id_after_stop_keeps_inflight_recognition() {
        let _g = VOICE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let pcm = temp_path("pcm");
        std::fs::write(&pcm, b"pcm-voice").unwrap();
        let (id, epoch) = test_begin_voice_round();
        let gen = crate::live_state::current_gen();
        {
            let mut cell = voice_cell().lock().unwrap_or_else(|p| p.into_inner());
            *cell = Some(VoiceSession {
                id,
                epoch,
                child: spawn_ping(),
                pcm: pcm.clone(),
                started: std::time::Instant::now(),
                gen,
                ended: false,
                ended_reason: None,
                ended_at: None,
                mode: VoiceMode::Hold,
                auto_end: false,
                auto_started_at: None,
                vad: TapVad::new(),
                vad_cursor: 0,
                no_speech: false,
            });
        }
        // 模拟 stop 取走会话：此刻无会话、识别在途。
        match voice_take_for_stop(Some(id), Some(epoch)).expect("take") {
            VoiceTake::Taken(mut sess) => {
                stop_voice_child(&mut sess);
                let _ = std::fs::remove_file(&sess.pcm);
            }
            _ => panic!("匹配令牌应取走会话"),
        }
        assert!(voice_cell()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_none());
        // 旧 id（同一纪元）晚到：不递增纪元，新令牌仍有效（在途识别不被误废）。
        let r = voice_cancel(&json!({ "id": id.wrapping_sub(1), "voiceEpoch": epoch }))
            .expect("old id cancel");
        assert_eq!(r["cancelled"], json!(true));
        assert_eq!(r["id"], Value::Null);
        assert_eq!(
            r["voiceEpoch"],
            json!(epoch),
            "旧 id 的无会话取消不得递增纪元"
        );
        assert_eq!(voice_epoch(), epoch);
        assert!(voice_token_valid(id, epoch, gen), "新识别令牌必须仍有效");
        // 当前 id 的取消：递增纪元，在途识别失效。
        let r = voice_cancel(&json!({ "id": id, "voiceEpoch": epoch })).expect("current id cancel");
        assert_eq!(r["cancelled"], json!(true));
        assert_eq!(voice_epoch(), epoch + 1, "当前 id 取消仍递增纪元");
        assert!(
            !voice_token_valid(id, epoch, gen),
            "当前 id 取消后在途识别失效"
        );
        // 旧前端无参取消：同样递增纪元（兼容旧行为）。
        let _ = voice_cancel(&json!({})).expect("no-arg cancel");
        assert_eq!(voice_epoch(), epoch + 2, "无参取消仍递增纪元");
    }

    /// P0-A：换台/换片/停播的取消接线——壳侧 play_open / load / stop 兜底 + 前端各播放入口先 cancelVoice。
    /// 只做接线防回退（真行为靠语音键端到端验收）：任何一处被删掉，这里立刻红。
    #[test]
    fn p0a_playback_entries_cancel_voice() {
        let main_src = include_str!("main.rs");
        assert!(
            main_src.contains("\"play_open\" => {")
                && main_src.contains("let _ = asr::voice_cancel(&json!({}));"),
            "main.rs play_open 必须在耗时前取消在听语音"
        );
        assert!(
            main_src.find("asr::voice_cancel(&json!({}))").unwrap()
                < main_src.find("player::play_open(&app, &args)").unwrap(),
            "voice_cancel 必须在 player::play_open 之前"
        );
        let player_src = include_str!("player.rs");
        assert_eq!(
            player_src
                .matches("let _ = crate::asr::voice_cancel(&json!({}));")
                .count(),
            2,
            "player.rs command 的 load / stop 都要先取消语音"
        );
        let remote_src = include_str!("../../src/lib/stores/remote.ts");
        for needle in [
            "export async function cancelVoiceForPlayback",
            "async function finalizeVoice(round: number, reason: VoiceFinalizeReason)",
            "function consumeVoiceIntent(payload: Record<string, unknown>): void",
        ] {
            assert!(
                remote_src.contains(needle),
                "remote.ts 缺 P0-A 出口/入口：{needle}"
            );
        }
        assert!(include_str!("../../src/App.svelte")
            .contains("if (name === 'play_open') await cancelVoiceForPlayback();"));
        let pv = include_str!("../../src/lib/components/PlayerView.svelte");
        assert!(pv.contains(
            "if (action === 'load' || action === 'stop') await cancelVoiceForPlayback();"
        ));
        assert!(
            include_str!("../../src/lib/components/PlaylistImport.svelte")
                .contains("await cancelVoiceForPlayback();")
        );
        assert!(
            include_str!("../../src/lib/components/DownloadPanel.svelte")
                .contains("await cancelVoiceForPlayback();")
        );
    }

    /// 段尾确认空切片（take == 0）短路：不读盘、不拉引擎、不报错。
    #[test]
    fn stream_prefix_empty_slice_returns_empty_without_engine() {
        let missing = Path::new("Z:/definitely-missing.wav");
        assert_eq!(
            stream_prefix(missing, 5000, 5000).expect("from == upto 不应报错"),
            String::new(),
            "空切片直接返回空串（不读盘、不拉引擎）"
        );
        assert_eq!(
            stream_prefix(missing, 6000, 4000).expect("upto < from 按空切片处理，不应报错"),
            String::new(),
            "倒挂区间 saturating_sub → take == 0，同样短路"
        );
        // 对照：非空切片会真正读盘，缺失文件必须报错——证明上面的 Ok 来自短路而非吞错。
        assert!(
            stream_prefix(missing, 0, 1000).is_err(),
            "非空切片读盘失败必须报错；短路只在 take == 0 生效"
        );
    }
}
