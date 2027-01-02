//! 离线神经语音（VITS fanchen-C 16kHz）：主程序「语音播报」可选的自然音色。
//!
//! 运行时与模型复用桌宠的 `tools/pet-tts/`（sherpa-onnx CLI + vits-zh-hf-fanchen-C），
//! 不新增依赖：先用 CLI 合成 16-bit PCM WAV，Rust 侧按播报音量缩放采样，再交给 `tts.rs`
//! 用 PowerShell `SoundPlayer` 播放。模型缺失、文本超长（>400 字）或合成失败时由 `tts.rs`
//! 自动回退到系统 SAPI 默认音色，不阻断自动播报。

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

pub const ENGINE: &str = "neural";
pub const VOICE_PREFIX: &str = "neural:";
/// 神经语音适合短通知：更长文本直接回退系统语音，避免阻塞播报链路。
pub const MAX_TEXT_CHARS: usize = 400;
/// 单次合成最长等待：超时杀子进程，避免占住发声槽。
pub const SYNTH_TIMEOUT: Duration = Duration::from_secs(15);
/// 磁盘短时缓存上限：按 `voice + 语速档位 + 文本` 哈希命名，超出淘汰最久未用的 WAV。
pub const CACHE_MAX_FILES: usize = 32;
const CACHE_PREFIX: &str = "tts-";
/// 模型/音色版本标记：写进缓存键，换模型后旧缓存自动作废。
const ENGINE_TAG: &str = "fanchen-C-v1";

/// R69：随模型换成 fanchen-C 16kHz 后的男女声说话人（原 aishell3 的 sid 80/45 已不适用）。
const SOFT_SID: u32 = 1;
const SOFT_LENGTH_SCALE: f32 = 1.05;
const CHILD_SID: u32 = 50;
const CHILD_LENGTH_SCALE: f32 = 0.95;

static WAV_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeuralVoice {
    pub key: &'static str,
    pub sid: u32,
    /// 1.0× 语速对应的 VITS length-scale（越小越快）。
    pub base_length_milli: u32,
}

pub const VOICES: [NeuralVoice; 2] = [
    NeuralVoice {
        key: "neural:soft",
        sid: SOFT_SID,
        base_length_milli: (SOFT_LENGTH_SCALE * 1000.0) as u32,
    },
    NeuralVoice {
        key: "neural:child",
        sid: CHILD_SID,
        base_length_milli: (CHILD_LENGTH_SCALE * 1000.0) as u32,
    },
];

/// 是否属于神经音色命名空间（未知 `neural:*` 也应回退系统语音，而不是把值丢给 SAPI SelectVoice）。
pub fn is_neural_voice(voice: &str) -> bool {
    voice.starts_with(VOICE_PREFIX)
}

pub fn parse_voice(voice: &str) -> Option<NeuralVoice> {
    VOICES.iter().copied().find(|v| v.key == voice)
}

/// 语速 0.5–2.0 → VITS length-scale（0.5× 放慢一倍、2.0× 加快一倍）。
pub fn length_scale_milli(voice: NeuralVoice, rate: f32) -> u32 {
    let r = if rate.is_finite() {
        rate.clamp(0.5, 2.0)
    } else {
        1.0
    };
    let scaled = voice.base_length_milli as f32 / r;
    (scaled.clamp(350.0, 2600.0)).round() as u32
}

fn format_length_scale(milli: u32) -> String {
    format!("{:.3}", milli as f32 / 1000.0)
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

pub fn available() -> bool {
    tools_dir().is_some()
}

fn temp_wav_path() -> PathBuf {
    let n = WAV_SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir()
        .join(format!("fluxhub-tts-{}-{n}", std::process::id()))
        .with_extension("wav")
}

/// 短时缓存目录：`%LOCALAPPDATA%\fluxhub\tts-cache`（无该环境变量时退临时目录）。
fn cache_dir() -> PathBuf {
    match std::env::var("LOCALAPPDATA") {
        Ok(local) if !local.trim().is_empty() => PathBuf::from(local).join("fluxhub").join("tts-cache"),
        _ => std::env::temp_dir().join("fluxhub-tts-cache"),
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// 缓存键只依赖真正影响合成结果的参数：音色、取整后的 length-scale、清洗后的文本。
fn cache_key(nv: NeuralVoice, scale_milli: u32, clean: &str) -> String {
    let voice_short = nv.key.strip_prefix(VOICE_PREFIX).unwrap_or(nv.key);
    format!(
        "{voice_short}-{:016x}",
        fnv1a64(format!("{ENGINE_TAG}|{}|{}|{}", nv.key, scale_milli, clean).as_bytes())
    )
}

fn cache_file_path(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("{CACHE_PREFIX}{key}.wav"))
}

fn is_valid_wav(bytes: &[u8]) -> bool {
    bytes.len() > 2000 && bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE"
}

/// 读取缓存 WAV；缺失或损坏返回 None（损坏文件顺手删掉，下一次调用自然重建）。
fn cache_get(dir: &Path, key: &str) -> Option<Vec<u8>> {
    let path = cache_file_path(dir, key);
    let bytes = std::fs::read(&path).ok()?;
    if !is_valid_wav(&bytes) {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    // 命中刷新 mtime，作为 LRU 的「最近使用」标记。
    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&path) {
        let _ = f.set_modified(SystemTime::now());
    }
    Some(bytes)
}

/// 写入缓存并淘汰超额旧文件（失败不阻断播报，调用方按 best-effort 处理）。
fn cache_put(dir: &Path, key: &str, bytes: &[u8]) -> std::io::Result<()> {
    if !is_valid_wav(bytes) {
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    let n = WAV_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{CACHE_PREFIX}{key}.tmp-{}-{n}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    let dest = cache_file_path(dir, key);
    if let Err(e) = std::fs::rename(&tmp, &dest) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    prune_cache(dir, CACHE_MAX_FILES);
    Ok(())
}

/// 只保留最近修改的 `max` 个缓存文件（mtime 升序删最旧）。
fn prune_cache(dir: &Path, max: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(CACHE_PREFIX) || !name.ends_with(".wav") {
            continue;
        }
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        entries.push((mtime, path));
    }
    if entries.len() <= max {
        return;
    }
    let overflow = entries.len() - max;
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (_, path) in entries.into_iter().take(overflow) {
        let _ = std::fs::remove_file(path);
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

/// 按播报音量（0–100）缩放 16-bit PCM 的 data 区；非 PCM16 / 非 RIFF 时原样返回。
fn apply_wav_volume(wav: &mut [u8], volume: i32) {
    let pct = volume.clamp(0, 100);
    if pct == 100 || wav.len() < 12 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return;
    }
    let mut pos = 12usize;
    let mut pcm16 = false;
    while pos + 8 <= wav.len() {
        let id = &wav[pos..pos + 4];
        let size = u32::from_le_bytes([wav[pos + 4], wav[pos + 5], wav[pos + 6], wav[pos + 7]]) as usize;
        let body = pos + 8;
        if id == b"fmt " && size >= 16 && body + 16 <= wav.len() {
            let audio_format = u16::from_le_bytes([wav[body], wav[body + 1]]);
            let bits = u16::from_le_bytes([wav[body + 14], wav[body + 15]]);
            pcm16 = audio_format == 1 && bits == 16;
        } else if id == b"data" && pcm16 {
            let end = body.saturating_add(size).min(wav.len());
            let mut i = body;
            while i + 1 < end {
                let sample = i16::from_le_bytes([wav[i], wav[i + 1]]) as i32;
                let scaled = ((sample * pct) / 100).clamp(-32768, 32767) as i16;
                let bytes = scaled.to_le_bytes();
                wav[i] = bytes[0];
                wav[i + 1] = bytes[1];
                i += 2;
            }
            return;
        }
        pos = body.saturating_add(size).saturating_add(size & 1);
    }
}

/// 合成并写出 WAV 文件；成功返回临时 WAV 路径（调用方负责在播完后删除）。
pub fn synth_to_wav(text: &str, voice: &str, rate: f32, volume: i32) -> Result<PathBuf, String> {
    synth_to_wav_in(text, voice, rate, volume, None)
}

/// 同 `synth_to_wav`，但允许显式指定缓存目录（测试用临时目录隔离，不碰用户真实 tts-cache）。
fn synth_to_wav_in(
    text: &str,
    voice: &str,
    rate: f32,
    volume: i32,
    cache_override: Option<&Path>,
) -> Result<PathBuf, String> {
    let Some(nv) = parse_voice(voice) else {
        return Err(format!("unknown-voice: {voice}"));
    };
    let clean = clean_text(text);
    if clean.is_empty() {
        return Err("empty".into());
    }
    let milli = length_scale_milli(nv, rate);
    let key = cache_key(nv, milli, &clean);
    let fallback;
    let cache: &Path = match cache_override {
        Some(dir) => dir,
        None => {
            fallback = cache_dir();
            &fallback
        }
    };
    // 缓存存的是未缩放的原始 PCM16：音量按本次播报配置再缩放，切音量不会绕过/污染缓存。
    if let Some(mut bytes) = cache_get(cache, &key) {
        apply_wav_volume(&mut bytes, volume);
        let out = temp_wav_path();
        std::fs::write(&out, &bytes).map_err(|e| format!("write: {e}"))?;
        return Ok(out);
    }
    let dir = tools_dir().ok_or_else(|| "no-model".to_string())?;
    let out = temp_wav_path();
    let scale = format_length_scale(milli);
    let mut cmd = Command::new(dir.join("sherpa-onnx-offline-tts.exe"));
    cmd.arg("--print-args=false")
        .arg(format!("--vits-model={}", dir.join("model.onnx").display()))
        .arg(format!("--vits-lexicon={}", dir.join("lexicon.txt").display()))
        .arg(format!("--vits-tokens={}", dir.join("tokens.txt").display()));
    // R69：数字/日期规则 FST 与模型同目录；不传会吞掉数字。
    let rule_fsts: Vec<String> = ["date.fst", "phone.fst", "number.fst", "new_heteronym.fst"]
        .iter()
        .map(|n| dir.join(n))
        .filter(|p| p.is_file())
        .map(|p| p.display().to_string())
        .collect();
    if !rule_fsts.is_empty() {
        cmd.arg(format!("--tts-rule-fsts={}", rule_fsts.join(",")));
    }
    cmd.arg(format!("--sid={}", nv.sid))
        .arg(format!("--vits-length-scale={scale}"))
        .arg("--num-threads=4")
        .arg(format!("--output-filename={}", out.display()))
        .arg(&clean)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match run_with_timeout(cmd, SYNTH_TIMEOUT) {
        Ok(st) if st.success() => {}
        Ok(st) => {
            let _ = std::fs::remove_file(&out);
            return Err(format!("exit:{}", st.code().unwrap_or(-1)));
        }
        Err(e) => {
            let _ = std::fs::remove_file(&out);
            return Err(e);
        }
    }
    let mut bytes = std::fs::read(&out).map_err(|e| {
        let _ = std::fs::remove_file(&out);
        format!("read: {e}")
    })?;
    if !is_valid_wav(&bytes) {
        let _ = std::fs::remove_file(&out);
        return Err("empty-audio".into());
    }
    let _ = cache_put(cache, &key, &bytes);
    apply_wav_volume(&mut bytes, volume);
    std::fs::write(&out, &bytes).map_err(|e| {
        let _ = std::fs::remove_file(&out);
        format!("write: {e}")
    })?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_parse_and_length_scale_are_stable() {
        assert!(is_neural_voice("neural:soft"));
        assert!(is_neural_voice("neural:unknown"));
        assert!(!is_neural_voice("Microsoft Huihui Desktop"));
        let soft = parse_voice("neural:soft").unwrap();
        let child = parse_voice("neural:child").unwrap();
        assert_eq!(soft.sid, 1);
        assert_eq!(child.sid, 50);
        assert_eq!(length_scale_milli(soft, 1.0), 1050);
        assert_eq!(length_scale_milli(soft, 2.0), 525);
        assert_eq!(length_scale_milli(soft, 0.5), 2100);
        assert_eq!(length_scale_milli(soft, f32::NAN), 1050);
        assert!(parse_voice("neural:unknown").is_none());
    }

    #[test]
    fn wav_volume_scales_pcm16_samples_only() {
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&0u32.to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
        wav.extend_from_slice(&8000u32.to_le_bytes());
        wav.extend_from_slice(&16000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&8u32.to_le_bytes());
        for s in [1000i16, -1000, 20000, 0] {
            wav.extend_from_slice(&s.to_le_bytes());
        }
        apply_wav_volume(&mut wav, 50);
        let mut it = wav[44..].chunks_exact(2);
        let got: Vec<i16> = it.by_ref().map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(got, vec![500, -500, 10000, 0]);
        apply_wav_volume(&mut wav, 0);
        assert!(wav[44..].iter().all(|b| *b == 0));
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
        let len = 2048u32;
        wav.extend_from_slice(&len.to_le_bytes());
        wav.resize(2400, tag);
        wav
    }

    fn test_cache_dir(tag: &str) -> PathBuf {
        let n = WAV_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("fluxhub-tts-cache-test-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn cache_key_and_lru_are_stable_and_bounded() {
        let soft = parse_voice("neural:soft").unwrap();
        let child = parse_voice("neural:child").unwrap();
        let clean = clean_text("下载完成");
        let k1 = cache_key(soft, length_scale_milli(soft, 1.0), &clean);
        let k1_again = cache_key(soft, length_scale_milli(soft, 1.0), &clean);
        assert_eq!(k1, k1_again);
        assert_ne!(k1, cache_key(child, length_scale_milli(child, 1.0), &clean));
        assert_ne!(k1, cache_key(soft, length_scale_milli(soft, 2.0), &clean));
        assert_ne!(k1, cache_key(soft, length_scale_milli(soft, 1.0), "语音播报测试"));

        let dir = test_cache_dir("lru");
        for i in 1u8..=4 {
            std::thread::sleep(Duration::from_millis(12));
            cache_put(&dir, &format!("k{i}"), &fake_wav(i)).unwrap();
        }
        prune_cache(&dir, 2);
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        left.sort();
        assert_eq!(left, vec!["tts-k3.wav".to_string(), "tts-k4.wav".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_roundtrip_and_corrupt_file_rebuilds() {
        let dir = test_cache_dir("roundtrip");
        let bad = cache_file_path(&dir, "bad");
        std::fs::write(&bad, b"not a wav").unwrap();
        assert!(cache_get(&dir, "bad").is_none(), "损坏缓存必须按未命中处理");
        assert!(!bad.exists(), "损坏缓存文件应被删除以便重建");

        let wav = fake_wav(7);
        cache_put(&dir, "ok", &wav).unwrap();
        assert_eq!(cache_get(&dir, "ok").unwrap(), wav);
        // 非法内容不落盘
        cache_put(&dir, "tiny", b"RIFF").unwrap();
        assert!(!cache_file_path(&dir, "tiny").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn synth_vits_fanchen_produces_playable_wav() {
        if tools_dir().is_none() {
            eprintln!("跳过：未找到 tools/pet-tts 模型与运行时");
            return;
        }
        let dir = test_cache_dir("synth");
        let soft = parse_voice("neural:soft").unwrap();
        let clean = clean_text("语音播报测试");
        let key = cache_key(soft, length_scale_milli(soft, 1.25), &clean);
        let _ = std::fs::remove_file(cache_file_path(&dir, &key));

        let started = Instant::now();
        let out = synth_to_wav_in("语音播报测试", "neural:soft", 1.25, 50, Some(&dir)).expect("synth failed");
        let first_ms = started.elapsed().as_millis();
        let bytes = std::fs::read(&out).unwrap();
        let _ = std::fs::remove_file(&out);
        assert!(bytes.len() > 4000, "wav too small: {}", bytes.len());
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert!(cache_file_path(&dir, &key).is_file(), "首次合成应写入磁盘缓存");

        let started = Instant::now();
        let out2 = synth_to_wav_in("语音播报测试", "neural:soft", 1.25, 50, Some(&dir)).expect("cached synth failed");
        let second_ms = started.elapsed().as_millis();
        let bytes2 = std::fs::read(&out2).unwrap();
        let _ = std::fs::remove_file(&out2);
        assert_eq!(bytes, bytes2);
        assert_ne!(out, out2, "每次播报仍写独立临时文件，清理互不影响");
        if first_ms > 15 {
            assert!(
                second_ms < first_ms,
                "命中缓存应明显快于重新合成：first={first_ms}ms second={second_ms}ms"
            );
        }

        // 同一缓存条目按本次音量重新缩放，不被前一次音量污染
        let out3 = synth_to_wav_in("语音播报测试", "neural:soft", 1.25, 100, Some(&dir)).expect("volume cache failed");
        let bytes3 = std::fs::read(&out3).unwrap();
        let _ = std::fs::remove_file(&out3);
        assert_eq!(bytes.len(), bytes3.len());
        assert_ne!(bytes, bytes3);

        let child = synth_to_wav_in("下载完成", "neural:child", 1.0, 80, Some(&dir)).expect("child synth failed");
        let _ = std::fs::remove_file(child);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
