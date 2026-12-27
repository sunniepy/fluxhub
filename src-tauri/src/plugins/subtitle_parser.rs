//! com.acme.subtitle-parser —— seam:subtitle（§8.2 #7，S3 头部）。
//! 解析 SRT/VTT/ASS 喂 pill 衬底（§7.5）；不做 ASR。
use crate::kernel::error::KernelError;
use crate::kernel::manifest::Manifest;
use crate::kernel::registry::{Host, Plugin};
use crate::seam::Cue;
use std::any::Any;

pub const MANIFEST_JSON: &str =
    include_str!("../../../plugins/acme.subtitle-parser/flux.plugin.json");

fn ts_ms(s: &str) -> Option<i64> {
    // 00:01:02,500 / 00:01:02.500 / 1:02:03.50 / VTT 两段式 01:02.500
    let s = s.trim().replace(',', ".");
    let parts: Vec<&str> = s.split(':').collect();
    let (h, m, sec) = match parts.len() {
        3 => {
            let h: i64 = parts[0].trim().parse().ok()?;
            let m: i64 = parts[1].trim().parse().ok()?;
            (h, m, parts[2].trim())
        }
        2 => {
            let m: i64 = parts[0].trim().parse().ok()?;
            (0i64, m, parts[1].trim())
        }
        _ => return None,
    };
    let (whole, frac) = sec.split_once('.').unwrap_or((sec, "0"));
    let sec_v: i64 = whole.parse().ok()?;
    let frac_v: f64 = format!("0.{}", frac).parse().unwrap_or(0.0);
    Some(h * 3_600_000 + m * 60_000 + sec_v * 1000 + (frac_v * 1000.0) as i64)
}

/// SRT：序号块 + 时间轴 + 文本。
pub fn parse_srt(text: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let line = line.trim();
        if line.is_empty() || line.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if let Some(arrow) = line.find("-->") {
            let start = ts_ms(line[..arrow].trim());
            let end = ts_ms(line[arrow + 3..].split_whitespace().next().unwrap_or(""));
            if let (Some(s), Some(e)) = (start, end) {
                let mut body = Vec::new();
                for l in lines.by_ref() {
                    if l.trim().is_empty() {
                        break;
                    }
                    body.push(l.trim().to_string());
                }
                cues.push(Cue {
                    start_ms: s,
                    end_ms: e,
                    text: body.join("\n"),
                });
            }
        }
    }
    cues
}

/// WebVTT：WEBVTT 头、时间轴点号、可带 cue settings。
/// VTT 头/NOTE/数字序号均被 SRT 解析器自然忽略，直接复用。
pub fn parse_vtt(text: &str) -> Vec<Cue> {
    let body = text.trim_start_matches('\u{feff}');
    if !body.trim_start().starts_with("WEBVTT") {
        return Vec::new();
    }
    parse_srt(body)
}

/// ASS：[Events] Dialogue: layer,start,end,style,name,marginL,marginR,marginV,effect,text
pub fn parse_ass(text: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if !line.starts_with("Dialogue:") {
            continue;
        }
        let body = &line["Dialogue:".len()..];
        let mut fields = body.splitn(10, ',');
        let _layer = fields.next();
        let start = fields.next().and_then(ts_ms);
        let end = fields.next().and_then(ts_ms);
        // 3=style 4=name 5=marginL 6=marginR 7=marginV 8=effect 9=text
        let _ = fields.next();
        let _ = fields.next();
        let _ = fields.next();
        let _ = fields.next();
        let _ = fields.next();
        let _ = fields.next();
        let raw = fields.next().unwrap_or("");
        if let (Some(s), Some(e)) = (start, end) {
            let text = raw
                .replace("\\N", "\n")
                .replace("\\n", "\n")
                .lines()
                .map(|l| {
                    let mut s = l.to_string();
                    while s.starts_with('{') {
                        match s.find('}') {
                            Some(close) => s = s[close + 1..].to_string(),
                            None => break,
                        }
                    }
                    s
                })
                .collect::<Vec<_>>()
                .join("\n");
            cues.push(Cue {
                start_ms: s,
                end_ms: e,
                text,
            });
        }
    }
    cues
}

/// 按文件名自动选择解析器。
pub fn parse_auto(name: &str, data: &str) -> Result<Vec<Cue>, KernelError> {
    let lower = name.to_lowercase();
    let cues = if lower.ends_with(".ass") || lower.ends_with(".ssa") {
        parse_ass(data)
    } else if lower.ends_with(".vtt") {
        parse_vtt(data)
    } else {
        parse_srt(data)
    };
    if cues.is_empty() {
        return Err(KernelError::ManifestInvalid(format!(
            "no cues parsed from {name}"
        )));
    }
    Ok(cues)
}

/// 取时刻字幕（喂 pill 衬底）。
pub fn cue_at(cues: &[Cue], t_ms: i64) -> Option<&Cue> {
    cues.iter().find(|c| t_ms >= c.start_ms && t_ms < c.end_ms)
}

pub struct SubtitleParser {
    manifest: Manifest,
}

impl SubtitleParser {
    pub fn new() -> Self {
        Self {
            manifest: serde_json::from_str(MANIFEST_JSON).expect("acme.subtitle-parser manifest"),
        }
    }
}

impl Default for SubtitleParser {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for SubtitleParser {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        host.events.emit(
            "com.acme.subtitle-parser",
            "subtitle:ready",
            serde_json::json!({ "formats": ["srt", "vtt", "ass"] }),
        );
        Ok(())
    }

    fn on_disable(&mut self, _host: &mut Host) -> Result<(), KernelError> {
        Ok(())
    }

    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srt_comma_and_dot() {
        let srt =
            "1\n00:00:01,000 --> 00:00:03,000\n你好\n\n2\n00:00:04.500 --> 00:00:06,000\n第二行";
        let cues = parse_srt(srt);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].start_ms, 1000);
        assert_eq!(cues[0].text, "你好");
        assert_eq!(cues[1].start_ms, 4500);
        assert!(cue_at(&cues, 5000).unwrap().text.contains("第二"));
        assert!(cue_at(&cues, 3500).is_none());
    }

    #[test]
    fn vtt_header_and_settings() {
        let vtt = "WEBVTT\n\n00:01.000 --> 00:02.000 align:start\n字幕A";
        let cues = parse_vtt(vtt);
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].start_ms, 1000);
    }

    #[test]
    fn ass_dialogue_strips_tags() {
        let ass =
            "[Events]\nDialogue: 0,0:00:01.00,0:00:03.00,Default,,0,0,0,,{\\an8}上沿字幕\\N第二行";
        let cues = parse_ass(ass);
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].start_ms, 1000);
        assert_eq!(cues[0].end_ms, 3000);
        assert_eq!(cues[0].text, "上沿字幕\n第二行");
    }

    #[test]
    fn auto_rejects_empty() {
        assert!(parse_auto("x.srt", "").is_err());
    }
}
