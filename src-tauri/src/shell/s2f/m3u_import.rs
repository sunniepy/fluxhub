//! S2-F M3U 导源表单（§7A.12 输入框 / §9.4.2 输入校验反馈 / §8.2 S2-F）。
//! 失焦即校验格式（非 http(s) 即报）+ 提交后异步连通 ≤3s；
//! 文案 ≤16 汉字、多错合并最多 2 条；成功后复用 core.m3u 解析 + 500/批。
use crate::plugins::core_m3u::{batch, parse_m3u};
use crate::seam::SourceItem;
use serde::Serialize;

/// 四条唯一文案（§7A.12 / §9.4.2）。
pub const MSG_URL: &str = "请输入http(s)链接";
pub const MSG_UNREACHABLE: &str = "链接连不上，请检查";
pub const MSG_FORMAT: &str = "清单缺失或格式错";
pub const MSG_SIGNATURE: &str = "签名失败，已拒绝";

/// 提交后连通硬上限（S2-F 验收句）。
pub const CONNECT_TIMEOUT_MS: u64 = 3000;
/// 大文件分批 500/批（§4.10.1）。
pub const BATCH_SIZE: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProbeResult {
    pub ok: bool,
    pub elapsed_ms: u64,
    pub body: String,
}

/// 连通探针：真 HTTP 由壳体层接入（需网络），逻辑层用注入实现做确定性门禁。
pub trait Connector {
    fn probe(&self, url: &str) -> ProbeResult;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ImportPhase {
    Editing,
    Validating,
    Connecting,
    Parsing,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImportReceipt {
    pub channels: usize,
    pub batches: usize,
    pub elapsed_ms: u64,
    pub focus: String,
}

pub struct M3uImport {
    pub url: String,
    /// 合并后的错误文案（去重、最多 2 条）。
    pub errors: Vec<String>,
    pub phase: ImportPhase,
    pub sources: Vec<SourceItem>,
}

impl M3uImport {
    pub fn new() -> Self {
        Self {
            url: String::new(),
            errors: Vec::new(),
            phase: ImportPhase::Editing,
            sources: Vec::new(),
        }
    }

    fn push_error(&mut self, msg: &str) {
        if self.errors.len() < 2 && !self.errors.iter().any(|e| e == msg) {
            self.errors.push(msg.into());
        }
    }

    fn clear_error(&mut self, msg: &str) {
        self.errors.retain(|e| e != msg);
    }

    /// 失焦即校验：仅 http(s) 合法；错误多合并、最多 2 条。
    pub fn on_blur(&mut self, url: &str) {
        self.url = url.trim().into();
        self.phase = ImportPhase::Validating;
        let valid = (self.url.starts_with("http://") || self.url.starts_with("https://"))
            && self
                .url
                .split("//")
                .nth(1)
                .map(|h| !h.is_empty())
                .unwrap_or(false);
        if valid {
            self.clear_error(MSG_URL);
        } else {
            self.push_error(MSG_URL);
        }
        if self.errors.is_empty() {
            self.phase = ImportPhase::Editing;
        }
    }

    /// 提交：先失焦校验 → 连通（≤3s）→ 清单格式 → 解析分批。
    /// 任何一步失败都保留文案、phase=Failed，且不写入 sources。
    pub fn submit<C: Connector>(&mut self, connector: &C) -> Result<ImportReceipt, String> {
        self.on_blur(&self.url.clone());
        if !self.errors.is_empty() {
            self.phase = ImportPhase::Failed;
            return Err(self.errors.join("；"));
        }
        self.phase = ImportPhase::Connecting;
        let result = connector.probe(&self.url);
        if !result.ok || result.elapsed_ms > CONNECT_TIMEOUT_MS {
            self.push_error(MSG_UNREACHABLE);
            self.phase = ImportPhase::Failed;
            return Err(MSG_UNREACHABLE.into());
        }
        self.phase = ImportPhase::Parsing;
        let body = result.body.trim_start_matches('\u{feff}').trim_start();
        let parsed = if body.starts_with("#EXTM3U") {
            parse_m3u(body)
        } else {
            Vec::new()
        };
        if parsed.is_empty() {
            self.push_error(MSG_FORMAT);
            self.phase = ImportPhase::Failed;
            return Err(MSG_FORMAT.into());
        }
        let batches = batch(parsed.clone(), BATCH_SIZE);
        self.sources = parsed;
        self.phase = ImportPhase::Done;
        Ok(ImportReceipt {
            channels: self.sources.len(),
            batches: batches.len(),
            elapsed_ms: result.elapsed_ms,
            focus: crate::shell::s2f::layout::FOCUS_ANCHOR.into(),
        })
    }
}

impl Default for M3uImport {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeConnector {
        ok: bool,
        elapsed_ms: u64,
        body: &'static str,
    }

    impl Connector for FakeConnector {
        fn probe(&self, _url: &str) -> ProbeResult {
            ProbeResult {
                ok: self.ok,
                elapsed_ms: self.elapsed_ms,
                body: self.body.into(),
            }
        }
    }

    const GOOD: &str = "#EXTM3U\n#EXTINF:-1 tvg-id=\"c1\" group-title=\"央视\",CCTV-1 综合\nhttp://example.com/1.m3u8\n#EXTINF:-1,CCTV-2 财经\nhttp://example.com/2.m3u8\n";

    #[test]
    fn blur_rejects_non_http_and_clears_on_fix() {
        let mut f = M3uImport::new();
        f.on_blur("ftp://x/y.m3u");
        assert_eq!(f.errors, vec![MSG_URL.to_string()]);
        // 多错合并最多 2 条
        f.on_blur("");
        assert_eq!(f.errors.len(), 1, "同一错去重");
        f.on_blur("https://example.com/list.m3u8");
        assert!(f.errors.is_empty(), "修正后错误清除");
    }

    #[test]
    fn submit_success_within_3s_and_batches() {
        let mut f = M3uImport::new();
        f.on_blur("https://example.com/list.m3u8");
        let r = f
            .submit(&FakeConnector {
                ok: true,
                elapsed_ms: 1200,
                body: GOOD,
            })
            .unwrap();
        assert_eq!(r.channels, 2);
        assert_eq!(r.batches, 1);
        assert!(r.elapsed_ms <= CONNECT_TIMEOUT_MS);
        assert_eq!(r.focus, "play_btn");
        assert_eq!(f.phase, ImportPhase::Done);
        assert_eq!(f.sources[0].group.as_deref(), Some("央视"));
    }

    #[test]
    fn connect_timeout_rejected() {
        let mut f = M3uImport::new();
        f.on_blur("https://example.com/list.m3u8");
        let e = f
            .submit(&FakeConnector {
                ok: true,
                elapsed_ms: 3001,
                body: GOOD,
            })
            .unwrap_err();
        assert_eq!(e, MSG_UNREACHABLE);
        assert_eq!(f.phase, ImportPhase::Failed);
        assert!(f.sources.is_empty());
    }

    #[test]
    fn connect_failed_rejected() {
        let mut f = M3uImport::new();
        f.on_blur("https://example.com/list.m3u8");
        let e = f
            .submit(&FakeConnector {
                ok: false,
                elapsed_ms: 800,
                body: GOOD,
            })
            .unwrap_err();
        assert_eq!(e, MSG_UNREACHABLE);
    }

    #[test]
    fn bad_playlist_format_rejected() {
        let mut f = M3uImport::new();
        f.on_blur("https://example.com/list.m3u8");
        let e = f
            .submit(&FakeConnector {
                ok: true,
                elapsed_ms: 300,
                body: "<html>not m3u</html>",
            })
            .unwrap_err();
        assert_eq!(e, MSG_FORMAT);
    }

    #[test]
    fn submit_blocked_by_blur_error() {
        let mut f = M3uImport::new();
        f.on_blur("javascript:alert(1)");
        assert!(f
            .submit(&FakeConnector {
                ok: true,
                elapsed_ms: 1,
                body: GOOD
            })
            .is_err());
        assert_eq!(f.phase, ImportPhase::Failed);
    }

    #[test]
    fn messages_within_16_hanzi() {
        for msg in [MSG_URL, MSG_UNREACHABLE, MSG_FORMAT, MSG_SIGNATURE] {
            assert!(msg.chars().count() <= 16, "{msg} 超 16 字");
        }
    }
}
