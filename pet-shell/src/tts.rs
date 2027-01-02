//! 桌宠离线神经 TTS：VITS `vits-zh-hf-fanchen-C`（16 kHz / 187 说话人，sherpa-onnx CLI）。
//!
//! R69：旧的 `vits-icefall-zh-aishell3` 只有 8 kHz、单句读音错漏多（实测整句识别错误率高，
//! 听感发闷像方言）；换成 16 kHz 的 fanchen-C 后同测试集识别率与清晰度明显更好，
//! 并配 date/number/phone/new_heteronym 规则 FST 处理数字与日期。
//!
//! 固定短句优先走前端内嵌的 voicePack.ts；未收录的动态文案（对话回复、自定义公告）
//! 经 `pet_tts_synth` 在宿主侧调用 `tools/pet-tts/sherpa-onnx-offline-tts.exe` 合成 wav，
//! 以 data URI 回给页面播放。找不到运行时/模型、合成失败或超时时返回 ok=false，
//! 前端自动回落到 Web Speech，不阻断提示。

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

const MAX_TEXT_CHARS: usize = 160;
/// 单次合成上限：72 字左右的段落实测约 6–7s（含模型加载 ~1.5s），留足余量。
const SYNTH_TIMEOUT: Duration = Duration::from_secs(20);
const CACHE_MAX_FILES: usize = 64;
/// 与主壳共享 `tts-cache` 目录，但各自只淘汰自己的前缀，互不误删。
const CACHE_PREFIX: &str = "pet-";
/// 模型/音色版本标记：写进缓存键，换模型或重调参数后旧缓存自动作废（不误播旧声音）。
const ENGINE_TAG: &str = "fanchen-C-v3";
static PET_WAV_SEQ: AtomicU64 = AtomicU64::new(1);
/// 柔声：fanchen-C 女声 sid 1（约 246Hz，偏温和），语速略慢。
const SOFT_SID: u32 = 1;
const SOFT_LENGTH_SCALE: &str = "1.05";
/// 童声：fanchen-C 女声 sid 50（约 258Hz，更亮更高），语速略快。
const CHILD_SID: u32 = 50;
const CHILD_LENGTH_SCALE: &str = "0.95";
/// 播音（R68/R69/R69d/R71）：fanchen-C 女声 sid 80（约 210Hz，沉稳清晰的女播音员；测试集识别几乎全对，
/// 语速从容有顿挫），按用户要求由男声 sid 10 换成女声；R71 语速再放慢 8%（1.08）更清楚。
const BROADCAST_SID: u32 = 80;
const BROADCAST_LENGTH_SCALE: &str = "1.08";

fn b64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            T[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn clean_text(text: &str) -> String {
    let s: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    s.chars().take(MAX_TEXT_CHARS).collect()
}

fn tone_params(tone: &str) -> (u32, &'static str) {
    match tone {
        "child" => (CHILD_SID, CHILD_LENGTH_SCALE),
        "broadcast" => (BROADCAST_SID, BROADCAST_LENGTH_SCALE),
        _ => (SOFT_SID, SOFT_LENGTH_SCALE),
    }
}

/// FNV-1a 64：缓存文件名键（跨版本稳定，不依赖 Rust DefaultHasher 实现）。
fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn tools_dir() -> Option<PathBuf> {
    let ok = |p: &Path| {
        p.join("sherpa-onnx-offline-tts.exe").is_file()
            && p.join("onnxruntime.dll").is_file()
            && p.join("model.onnx").is_file()
            && p.join("lexicon.txt").is_file()
            && p.join("tokens.txt").is_file()
    };
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.join("tools").join("pet-tts"));
            for anc in dir.ancestors() {
                cands.push(anc.join("tools").join("pet-tts"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        cands.push(cwd.join("tools").join("pet-tts"));
    }
    cands.into_iter().find(|p| ok(p))
}

/// 缓存目录：优先 %LOCALAPPDATA%\fluxhub\tts-cache；受限环境不可写时退回系统临时目录。
fn ensure_cache_dir() -> Result<PathBuf, String> {
    let primary = crate::ipc::dirs_data().join("tts-cache");
    if std::fs::create_dir_all(&primary).is_ok() {
        return Ok(primary);
    }
    let fallback = std::env::temp_dir().join("fluxhub-pet-tts-cache");
    std::fs::create_dir_all(&fallback).map_err(|e| format!("cache-dir: {e}"))?;
    Ok(fallback)
}

fn is_valid_wav(bytes: &[u8]) -> bool {
    bytes.len() > 2000 && bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE"
}

/// 活跃段目标 RMS（线性幅度，约 -9.9 dBFS）：经软限幅后整句约 -13～-14.5 LUFS，
/// 接近主流语音播报响度，笔记本/小音箱外放也够响。
const PET_TTS_TARGET_RMS: f64 = 0.32;
/// 软限幅上限（线性幅度，约 -0.3 dBFS）：放大后峰值超过它时按 tanh 软压缩，避免硬削波破音。
const PET_TTS_CEILING: f64 = 0.97;
/// 已归一化判据一：峰值已达此比例（线性放大后 RMS 达标走 RMS 判据；触发软限幅时峰值必高于此值）。
const PET_TTS_DONE_PEAK: f64 = 0.70;
/// 活跃采样阈值（1% 满量程）：忽略停顿与底噪，只统计说话段。
const PET_TTS_ACTIVE_THRESHOLD: f64 = 0.01;

/// 桌宠 TTS 响度归一（R66/R69）：VITS 原始输出音量偏小且峰值因子差异大（实测活跃段 RMS 约 -25～-30 dB），
/// 外放听感「声音小」。按活跃段 RMS 放大到 `PET_TTS_TARGET_RMS`；放大后峰值若超过
/// `PET_TTS_CEILING` 用 tanh 软限幅（保清晰、不硬削波）。已够响或已归一化的音频不再处理，幂等。
fn normalize_wav_pcm16(bytes: &mut [u8]) {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return;
    }
    let mut off = 12usize;
    while off + 8 <= bytes.len() {
        let id = &bytes[off..off + 4];
        let size = u32::from_le_bytes([
            bytes[off + 4],
            bytes[off + 5],
            bytes[off + 6],
            bytes[off + 7],
        ]) as usize;
        let start = off + 8;
        let end = start.saturating_add(size).min(bytes.len());
        if id == b"data" {
            let samples = &mut bytes[start..end];
            let count = samples.len() / 2;
            if count == 0 {
                return;
            }
            let mut sum_sq = 0f64;
            let mut active_n = 0usize;
            let mut peak = 0f64;
            for c in samples.chunks_exact(2) {
                let s = i16::from_le_bytes([c[0], c[1]]) as f64 / 32768.0;
                let a = s.abs();
                if a > peak {
                    peak = a;
                }
                if a > PET_TTS_ACTIVE_THRESHOLD {
                    sum_sq += s * s;
                    active_n += 1;
                }
            }
            if active_n == 0 || peak <= 0.0 {
                return;
            }
            let active_rms = (sum_sq / active_n as f64).sqrt();
            if active_rms >= PET_TTS_TARGET_RMS * 0.9 || peak >= PET_TTS_DONE_PEAK {
                return;
            }
            let gain = PET_TTS_TARGET_RMS / active_rms;
            let need_limit = peak * gain > PET_TTS_CEILING;
            for c in samples.chunks_exact_mut(2) {
                let s = i16::from_le_bytes([c[0], c[1]]) as f64 / 32768.0;
                let y = if need_limit {
                    PET_TTS_CEILING * (gain * s / PET_TTS_CEILING).tanh()
                } else {
                    gain * s
                };
                let v = (y * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
                let b = v.to_le_bytes();
                c[0] = b[0];
                c[1] = b[1];
            }
            return;
        }
        off = end + (size & 1);
    }
}

fn cache_path(dir: &Path, key: u64) -> PathBuf {
    dir.join(format!("{CACHE_PREFIX}{key:016x}.wav"))
}

/// 读取缓存 WAV：缺失、过短或非 RIFF/WAVE 时按未命中处理并删掉坏文件，顺手刷新 mtime 作为 LRU 标记。
fn read_cached_wav(path: &Path) -> Option<Vec<u8>> {
    let mut bytes = std::fs::read(path).ok()?;
    if !is_valid_wav(&bytes) {
        let _ = std::fs::remove_file(path);
        return None;
    }
    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(path) {
        let _ = f.set_modified(SystemTime::now());
    }
    // 旧缓存里是未归一化的原始合成结果；读取时同样补归一（幂等，新缓存已是目标响度）。
    normalize_wav_pcm16(&mut bytes);
    Some(bytes)
}

/// 只清理 `pet-*.wav`：同目录下主壳的 `tts-*.wav` 属于另一套上限（32），不能在这里被连带删除。
fn prune_cache(dir: &Path) {
    prune_cache_to(dir, CACHE_MAX_FILES);
}

fn prune_cache_to(dir: &Path, max: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<(SystemTime, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with(CACHE_PREFIX) || !name.ends_with(".wav") {
                return None;
            }
            let p = e.path();
            if !p.is_file() {
                return None;
            }
            let t = e.metadata().ok()?.modified().ok()?;
            Some((t, p))
        })
        .collect();
    if items.len() <= max {
        return;
    }
    items.sort_by_key(|(t, _)| *t);
    let remove_n = items.len() - max;
    for (_, p) in items.into_iter().take(remove_n) {
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(windows)]
fn run_with_timeout(mut cmd: Command, timeout: Duration) -> Result<std::process::ExitStatus, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn().map_err(|e| format!("spawn: {e}"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return Ok(st),
            Ok(None) => {
                if started.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("timeout".into());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(format!("wait: {e}")),
        }
    }
}

#[cfg(not(windows))]
fn run_with_timeout(mut cmd: Command, _timeout: Duration) -> Result<std::process::ExitStatus, String> {
    cmd.status().map_err(|e| format!("spawn: {e}"))
}

/// 合成入口：返回 `{ ok, audio?, code?, ms? }`；失败时前端回落系统语音。
pub fn synth(text: &str, tone: &str) -> Value {
    synth_in(text, tone, None)
}

/// 同 `synth`，但允许显式指定缓存目录（测试用临时目录隔离，不碰用户真实 tts-cache）。
fn synth_in(text: &str, tone: &str, cache_override: Option<&Path>) -> Value {
    let clean = clean_text(text);
    if clean.is_empty() {
        return json!({ "ok": false, "code": "empty" });
    }
    let Some(dir) = tools_dir() else {
        return json!({ "ok": false, "code": "no-model" });
    };
    let cache = match cache_override {
        Some(d) => {
            if let Err(e) = std::fs::create_dir_all(d) {
                return json!({ "ok": false, "code": format!("cache-dir: {e}") });
            }
            d.to_path_buf()
        }
        None => match ensure_cache_dir() {
            Ok(d) => d,
            Err(e) => return json!({ "ok": false, "code": e }),
        },
    };
    let (sid, length_scale) = tone_params(tone);
    let key = fnv1a(&format!("{ENGINE_TAG}\0{tone}\0{clean}"));
    let out = cache_path(&cache, key);
    if let Some(bytes) = read_cached_wav(&out) {
        return json!({
            "ok": true,
            "audio": format!("data:audio/wav;base64,{}", b64_encode(&bytes)),
            "cached": true,
        });
    }
    let started = Instant::now();
    let seq = PET_WAV_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = cache.join(format!(".{CACHE_PREFIX}{key:016x}.tmp-{}-{seq}", std::process::id()));
    let mut cmd = Command::new(dir.join("sherpa-onnx-offline-tts.exe"));
    cmd.arg("--print-args=false")
        .arg(format!("--vits-model={}", dir.join("model.onnx").display()))
        .arg(format!("--vits-lexicon={}", dir.join("lexicon.txt").display()))
        .arg(format!("--vits-tokens={}", dir.join("tokens.txt").display()));
    // R69：数字/日期/单位等规则 FST（随模型放在同目录；在就必须传，否则数字会被吞掉）。
    let rule_fsts: Vec<String> = ["date.fst", "phone.fst", "number.fst", "new_heteronym.fst"]
        .iter()
        .map(|n| dir.join(n))
        .filter(|p| p.is_file())
        .map(|p| p.display().to_string())
        .collect();
    if !rule_fsts.is_empty() {
        cmd.arg(format!("--tts-rule-fsts={}", rule_fsts.join(",")));
    }
    cmd.arg(format!("--sid={sid}"))
        .arg(format!("--vits-length-scale={length_scale}"))
        .arg("--num-threads=4")
        .arg(format!("--output-filename={}", tmp.display()))
        .arg(&clean)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match run_with_timeout(cmd, SYNTH_TIMEOUT) {
        Ok(st) if st.success() => {
            let mut bytes = match std::fs::read(&tmp) {
                Ok(b) if is_valid_wav(&b) => b,
                _ => {
                    let _ = std::fs::remove_file(&tmp);
                    return json!({ "ok": false, "code": "empty-audio" });
                }
            };
            normalize_wav_pcm16(&mut bytes);
            // 回写归一化后的字节再原子改名：缓存里存的就是最终响度（旧实现直接改名原始 tmp，
            // 磁盘缓存一直是未归一化的原始输出）。子进程被中途杀掉也不会留下半截 WAV。
            if std::fs::write(&tmp, &bytes).is_err() || std::fs::rename(&tmp, &out).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            prune_cache(&cache);
            json!({
                "ok": true,
                "audio": format!("data:audio/wav;base64,{}", b64_encode(&bytes)),
                "cached": false,
                "ms": started.elapsed().as_millis() as u64,
            })
        }
        Ok(st) => {
            let _ = std::fs::remove_file(&tmp);
            json!({ "ok": false, "code": format!("exit:{}", st.code().unwrap_or(-1)) })
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            json!({ "ok": false, "code": e })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_and_tone_params_are_stable() {
        assert_eq!(fnv1a("a"), fnv1a("a"));
        assert_ne!(fnv1a("soft\0下载完成"), fnv1a("child\0下载完成"));
        assert_eq!(tone_params("soft"), (SOFT_SID, SOFT_LENGTH_SCALE));
        assert_eq!(tone_params("child"), (CHILD_SID, CHILD_LENGTH_SCALE));
        assert_eq!(tone_params("broadcast"), (BROADCAST_SID, BROADCAST_LENGTH_SCALE));
        assert_eq!(tone_params("unknown"), (SOFT_SID, SOFT_LENGTH_SCALE));
        assert_eq!(clean_text("  你好 \n 世界  "), "你好 世界");
    }

    #[test]
    fn base64_encodes_wav_header() {
        assert_eq!(b64_encode(b"RIFF"), "UklGRg==");
        assert_eq!(b64_encode(b"abc"), "YWJj");
        assert_eq!(b64_encode(b""), "");
    }

    fn wav_with_samples(samples: &[i16]) -> Vec<u8> {
        let data_len = (samples.len() * 2) as u32;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&8000u32.to_le_bytes());
        wav.extend_from_slice(&16000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        for s in samples {
            wav.extend_from_slice(&s.to_le_bytes());
        }
        wav
    }

    fn wav_peak(bytes: &[u8]) -> i32 {
        let data_at = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
        let mut peak = 0i32;
        for c in bytes[data_at..].chunks_exact(2) {
            peak = peak.max((i16::from_le_bytes([c[0], c[1]]) as i32).abs());
        }
        peak
    }

    fn wav_active_rms(bytes: &[u8]) -> f64 {
        let data_at = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
        let mut sum = 0f64;
        let mut n = 0usize;
        for c in bytes[data_at..].chunks_exact(2) {
            let s = i16::from_le_bytes([c[0], c[1]]) as f64 / 32768.0;
            if s.abs() > PET_TTS_ACTIVE_THRESHOLD {
                sum += s * s;
                n += 1;
            }
        }
        if n == 0 {
            0.0
        } else {
            (sum / n as f64).sqrt()
        }
    }

    #[test]
    fn normalize_wav_lifts_quiet_vits_output_and_is_idempotent() {
        // 线性放大分支：活跃段 RMS 拉到目标附近，峰值未触顶；再跑一次不再变化。
        let mut wav = wav_with_samples(&[5000, -5000, 2500, -1200, 0, 0, 4000, -4000]);
        normalize_wav_pcm16(&mut wav);
        let rms = wav_active_rms(&wav);
        assert!((rms - PET_TTS_TARGET_RMS).abs() < 0.01, "active rms={rms}");
        assert!(wav_peak(&wav) < (PET_TTS_CEILING * 32768.0) as i32);
        let once = wav.clone();
        normalize_wav_pcm16(&mut wav);
        assert_eq!(wav, once, "已够响的 wav 不再重复放大");

        // 软限幅分支（高波峰因子：单个大尖峰 + 一长串小声）：
        // 峰值被 tanh 软压到 ceiling 以下且仍高于 0.70，二次调用保持不变。
        let mut crest: Vec<i16> = vec![15000, -15000];
        for i in 0..20 {
            crest.push(if i % 2 == 0 { 1000 } else { -1000 });
        }
        let mut limited = wav_with_samples(&crest);
        normalize_wav_pcm16(&mut limited);
        let lp = wav_peak(&limited);
        assert!(lp > 22_900 && lp < 31_800, "soft-limited peak={lp}");
        let limited_once = limited.clone();
        normalize_wav_pcm16(&mut limited);
        assert_eq!(limited, limited_once, "软限幅后同样幂等");

        // 已很响的不动；全静音不动；非 RIFF 数据不 panic。
        let mut loud = wav_with_samples(&[30000, -30000]);
        let loud_before = loud.clone();
        normalize_wav_pcm16(&mut loud);
        assert_eq!(loud, loud_before);
        let mut silent = wav_with_samples(&[0, 0, 0]);
        let silent_before = silent.clone();
        normalize_wav_pcm16(&mut silent);
        assert_eq!(silent, silent_before);
        let mut junk = vec![0u8; 64];
        normalize_wav_pcm16(&mut junk);
    }

    fn fake_wav(tag: u8) -> Vec<u8> {
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&0u32.to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&8000u32.to_le_bytes());
        wav.extend_from_slice(&16000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&2048u32.to_le_bytes());
        wav.resize(2400, tag);
        wav
    }

    fn test_dir(tag: &str) -> PathBuf {
        let n = PET_WAV_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("fluxhub-pet-tts-test-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn prune_only_removes_own_prefix_and_keeps_main_shell_cache() {
        let dir = test_dir("prune");
        let main_cache = dir.join("tts-soft-0000000000000001.wav");
        std::fs::write(&main_cache, fake_wav(1)).unwrap();
        std::fs::write(dir.join("pet-keep-note.txt"), b"x").unwrap();
        for i in 1u8..=4 {
            std::thread::sleep(Duration::from_millis(12));
            std::fs::write(cache_path(&dir, i as u64), fake_wav(i)).unwrap();
        }
        prune_cache_to(&dir, 2);
        assert!(main_cache.is_file(), "主壳 tts-*.wav 不应被宠物缓存淘汰连带删除");
        assert!(dir.join("pet-keep-note.txt").is_file());
        let mut pet_left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with("pet-") && n.ends_with(".wav"))
            .collect();
        pet_left.sort();
        assert_eq!(
            pet_left,
            vec![
                "pet-0000000000000003.wav".to_string(),
                "pet-0000000000000004.wav".to_string()
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_cache_file_is_removed_and_valid_one_reads() {
        let dir = test_dir("read");
        let bad = cache_path(&dir, 9);
        std::fs::write(&bad, b"RIFF".to_vec()).unwrap();
        assert!(read_cached_wav(&bad).is_none());
        assert!(!bad.exists(), "损坏缓存应删除以便重建");

        // 长度够但不是 RIFF/WAVE 的脏数据也按未命中处理
        let dirty = cache_path(&dir, 10);
        std::fs::write(&dirty, vec![b'x'; 3000]).unwrap();
        assert!(read_cached_wav(&dirty).is_none());
        assert!(!dirty.exists());

        let good = cache_path(&dir, 11);
        let wav = fake_wav(7);
        std::fs::write(&good, &wav).unwrap();
        let mut expected = wav.clone();
        normalize_wav_pcm16(&mut expected);
        assert_eq!(read_cached_wav(&good).unwrap(), expected);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn synth_vits_fanchen_produces_wav() {
        if tools_dir().is_none() {
            return;
        }
        let dir = test_dir("synth");
        let r = synth_in("我没听清呀，靠近一点再说一次好吗？", "soft", Some(&dir));
        assert_eq!(r["ok"], true, "synth failed: {r}");
        let audio = r["audio"].as_str().unwrap_or("");
        assert!(audio.starts_with("data:audio/wav;base64,"));
        assert!(audio.len() > 4000, "audio too short: {}", audio.len());
        assert_eq!(r["cached"], false);
        // 磁盘缓存落盘的就是归一化后的字节（再归一化不应变化）。
        let key = fnv1a(&format!("{ENGINE_TAG}\0soft\0{}", clean_text("我没听清呀，靠近一点再说一次好吗？")));
        let on_disk = std::fs::read(cache_path(&dir, key)).unwrap();
        let mut again_norm = on_disk.clone();
        normalize_wav_pcm16(&mut again_norm);
        assert_eq!(on_disk, again_norm, "disk cache should already be normalized");
        // 同文案二次命中磁盘缓存，不再调合成 CLI。
        let again = synth_in("我没听清呀，靠近一点再说一次好吗？", "soft", Some(&dir));
        assert_eq!(again["ok"], true, "cached synth failed: {again}");
        assert_eq!(again["cached"], true);
        assert_eq!(again["audio"].as_str(), Some(audio));
        let child = synth_in("下载完成", "child", Some(&dir));
        assert_eq!(child["ok"], true, "child synth failed: {child}");
        let broadcast = synth_in("今天2026年12月31日，气温零下5度。", "broadcast", Some(&dir));
        assert_eq!(broadcast["ok"], true, "broadcast synth failed: {broadcast}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
