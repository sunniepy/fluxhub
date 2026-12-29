//! 桌宠离线神经 TTS：VITS aishell3（sherpa-onnx 预编译 CLI）。
//!
//! 固定短句优先走前端内嵌的 voicePack.ts；未收录的动态文案（对话回复、自定义公告）
//! 经 `pet_tts_synth` 在宿主侧调用 `tools/pet-tts/sherpa-onnx-offline-tts.exe` 合成 wav，
//! 以 data URI 回给页面播放。找不到运行时/模型、合成失败或超时时返回 ok=false，
//! 前端自动回落到 Web Speech，不阻断提示。

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MAX_TEXT_CHARS: usize = 160;
const SYNTH_TIMEOUT: Duration = Duration::from_secs(8);
const CACHE_MAX_FILES: usize = 64;
/// 柔声：aishell3 女声 sid 80（约 195Hz，偏温和），语速略慢。
const SOFT_SID: u32 = 80;
const SOFT_LENGTH_SCALE: &str = "1.03";
/// 童声：aishell3 女声 sid 45（约 267Hz，更亮更高），语速略快。
const CHILD_SID: u32 = 45;
const CHILD_LENGTH_SCALE: &str = "0.92";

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
    if tone == "child" {
        (CHILD_SID, CHILD_LENGTH_SCALE)
    } else {
        (SOFT_SID, SOFT_LENGTH_SCALE)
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

fn prune_cache(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<(std::time::SystemTime, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("wav") {
                return None;
            }
            let t = e.metadata().ok()?.modified().ok()?;
            Some((t, p))
        })
        .collect();
    if items.len() <= CACHE_MAX_FILES {
        return;
    }
    items.sort_by_key(|(t, _)| *t);
    let remove_n = items.len() - CACHE_MAX_FILES;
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
    let clean = clean_text(text);
    if clean.is_empty() {
        return json!({ "ok": false, "code": "empty" });
    }
    let Some(dir) = tools_dir() else {
        return json!({ "ok": false, "code": "no-model" });
    };
    let cache = match ensure_cache_dir() {
        Ok(d) => d,
        Err(e) => return json!({ "ok": false, "code": e }),
    };
    let (sid, length_scale) = tone_params(tone);
    let key = fnv1a(&format!("{tone}\0{clean}"));
    let out = cache.join(format!("pet-{key:016x}.wav"));
    if let Ok(meta) = std::fs::metadata(&out) {
        if meta.len() > 2000 {
            if let Ok(bytes) = std::fs::read(&out) {
                return json!({
                    "ok": true,
                    "audio": format!("data:audio/wav;base64,{}", b64_encode(&bytes)),
                    "cached": true,
                });
            }
        }
    }
    let started = Instant::now();
    let mut cmd = Command::new(dir.join("sherpa-onnx-offline-tts.exe"));
    cmd.arg("--print-args=false")
        .arg(format!("--vits-model={}", dir.join("model.onnx").display()))
        .arg(format!("--vits-lexicon={}", dir.join("lexicon.txt").display()))
        .arg(format!("--vits-tokens={}", dir.join("tokens.txt").display()))
        .arg(format!("--sid={sid}"))
        .arg(format!("--vits-length-scale={length_scale}"))
        .arg("--num-threads=2")
        .arg(format!("--output-filename={}", out.display()))
        .arg(&clean)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match run_with_timeout(cmd, SYNTH_TIMEOUT) {
        Ok(st) if st.success() => {
            let bytes = match std::fs::read(&out) {
                Ok(b) if b.len() > 2000 => b,
                _ => return json!({ "ok": false, "code": "empty-audio" }),
            };
            prune_cache(&cache);
            json!({
                "ok": true,
                "audio": format!("data:audio/wav;base64,{}", b64_encode(&bytes)),
                "cached": false,
                "ms": started.elapsed().as_millis() as u64,
            })
        }
        Ok(st) => json!({ "ok": false, "code": format!("exit:{}", st.code().unwrap_or(-1)) }),
        Err(e) => json!({ "ok": false, "code": e }),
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
        assert_eq!(clean_text("  你好 \n 世界  "), "你好 世界");
    }

    #[test]
    fn base64_encodes_wav_header() {
        assert_eq!(b64_encode(b"RIFF"), "UklGRg==");
        assert_eq!(b64_encode(b"abc"), "YWJj");
        assert_eq!(b64_encode(b""), "");
    }

    #[test]
    fn synth_vits_aishell3_produces_wav() {
        if tools_dir().is_none() {
            return;
        }
        let r = synth("我没听清呀，靠近一点再说一次好吗？", "soft");
        assert_eq!(r["ok"], true, "synth failed: {r}");
        let audio = r["audio"].as_str().unwrap_or("");
        assert!(audio.starts_with("data:audio/wav;base64,"));
        assert!(audio.len() > 4000, "audio too short: {}", audio.len());
        let child = synth("下载完成", "child");
        assert_eq!(child["ok"], true, "child synth failed: {child}");
    }
}
