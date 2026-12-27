//! com.acme.local-file —— source_provider（§8.2 #10，S3 头部）。
//! 本地媒体/书籍目录扫描；仅 local_file 权限；路径穿越防护；不解析在线协议。
//!
//! 2026-12-19 补实现：原来的 `scan` 只看一层目录且只产出条目没人调用——现在
//! 递归扫描（默认深度 4、上限 5000 条、跳过隐藏目录/系统目录/符号链接环），按扩展名把
//! 条目分到「本地视频 / 本地音频 / 本地书籍」三组；宿主命令 `local_scan` 直接把它
//! 转成播放列表视图能吃的 `ImportResult` 形状（导入后即可搜索、排序、播放）。
use crate::kernel::error::KernelError;
use crate::kernel::fxhash;
use crate::kernel::manifest::Manifest;
use crate::kernel::registry::{Host, Plugin};
use crate::seam::{SourceItem, SourceKind};
use std::any::Any;
use std::path::{Component, Path, PathBuf};

pub const PLUGIN_ID: &str = "com.acme.local-file";
pub const MANIFEST_JSON: &str = include_str!("../../../plugins/acme.local-file/flux.plugin.json");

/// 扫描默认最大深度（根目录算第 0 层）。
pub const MAX_DEPTH: usize = 4;
/// 单次扫描条目上限（与播放列表导入的 5000 条上限一致）。
pub const MAX_ITEMS: usize = 5000;

const VIDEO_EXTS: &[&str] = &[
    "mp4", "mkv", "avi", "ts", "flv", "webm", "mov", "m4v", "wmv", "mpg", "mpeg", "m2ts", "rmvb",
];
const AUDIO_EXTS: &[&str] = &["mp3", "flac", "wav", "aac", "m4a", "ogg", "opus", "wma"];
const BOOK_EXTS: &[&str] = &["txt", "epub", "pdf"];
/// 目录名黑名单（大小写不敏感）：系统/工具目录，扫进来只会制造噪音。
const SKIP_DIRS: &[&str] = &[
    "$RECYCLE.BIN",
    "System Volume Information",
    "node_modules",
    ".git",
];

/// 媒体/书籍分类：返回 `"video"` / `"audio"` / `"book"`，不认识返回 `None`。
pub fn is_supported(name: &str) -> Option<&'static str> {
    let lower = name.to_lowercase();
    let ext = lower.rsplit('.').next()?;
    if ext == lower {
        return None; // 没有扩展名
    }
    if VIDEO_EXTS.contains(&ext) {
        Some("video")
    } else if AUDIO_EXTS.contains(&ext) {
        Some("audio")
    } else if BOOK_EXTS.contains(&ext) {
        Some("book")
    } else {
        None
    }
}

/// 分组名（播放列表分组栏显示的名字）。
pub fn group_of(kind: &str) -> &'static str {
    match kind {
        "video" => "本地视频",
        "audio" => "本地音频",
        "book" => "本地书籍",
        _ => "本地文件",
    }
}

/// 安全路径拼接：拒绝 `..`、绝对路径、越出根目录（§4.10.5 解压/读写限制在授权目录）。
pub fn safe_join(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return None;
    }
    for c in rel_path.components() {
        match c {
            Component::Normal(_) | Component::CurDir => {}
            _ => return None, // ParentDir / RootDir / Prefix 一律拒绝
        }
    }
    let joined = root.join(rel_path);
    let canon_root = root.canonicalize().ok()?;
    if joined.exists() {
        let canon = joined.canonicalize().ok()?;
        if !canon.starts_with(&canon_root) {
            return None;
        }
    }
    Some(joined)
}

/// 扫描选项：递归开关 / 最大深度 / 条目上限。
#[derive(Debug, Clone, Copy)]
pub struct ScanOptions {
    pub recursive: bool,
    pub max_depth: usize,
    pub limit: usize,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            recursive: true,
            max_depth: MAX_DEPTH,
            limit: MAX_ITEMS,
        }
    }
}

/// 一次扫描的结果概要。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub added: usize,
    pub truncated: bool,
    pub dirs_visited: usize,
    /// 遇到的书籍文件数（播放列表不收，由调用方决定是否提示）。
    pub books_seen: usize,
}

fn hidden_or_skip_dir(name: &str) -> bool {
    name.starts_with('.') || SKIP_DIRS.iter().any(|d| d.eq_ignore_ascii_case(name))
}

fn file_stem_or_name(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.to_string(),
        _ => name.to_string(),
    }
}

fn push_item(items: &mut Vec<SourceItem>, path: &Path, name: &str, kind: &str) {
    let url = path.to_string_lossy().to_string();
    let sk = if kind == "book" {
        SourceKind::Book
    } else {
        SourceKind::File
    };
    items.push(SourceItem {
        id: format!("local-{:x}", fxhash(&url)),
        kind: sk,
        title: file_stem_or_name(name),
        url,
        group: Some(group_of(kind).to_string()),
        logo: None,
        need_resolve: false,
    });
}

/// 单个本地媒体文件 → 与目录扫描同形的条目（下载完成后「入库」用）。
///
/// 只接受能进播放列表的音视频；电子书明确拒绝（书要进阅读器，不进 mpv 队列）。
pub fn single_item(path: &Path) -> Result<SourceItem, String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if name.is_empty() {
        return Err(format!("local_scan: 路径缺少文件名：{}", path.display()));
    }
    match is_supported(name) {
        None => Err(format!(
            "local_scan: 不支持的文件类型：{name}（支持视频 mp4/mkv/avi/ts/flv/webm/mov 等，音频 mp3/flac/wav/aac/m4a 等）"
        )),
        Some("book") => Err(format!("local_scan: 电子书不进播放列表：{name}")),
        Some(kind) => {
            let mut one = Vec::with_capacity(1);
            push_item(&mut one, path, name, kind);
            Ok(one.remove(0))
        }
    }
}

/// 递归扫描目录（按名称排序、确定性输出）；超过上限即停并置 `truncated`。
///
/// - `recursive=false` 或 `max_depth=0`：只扫根目录一层；
/// - 跳过以 `.` 开头的文件/目录、`SKIP_DIRS` 黑名单目录与符号链接目录（防环）；
/// - 读不了的子目录直接跳过，不让单个权限错误中断整次扫描。
pub fn scan_with(root: &Path, opts: &ScanOptions, items: &mut Vec<SourceItem>) -> ScanReport {
    let mut report = ScanReport::default();
    if !root.is_dir() {
        return report;
    }
    let start = items.len();
    let limit = opts.limit.max(1);
    let max_depth = if opts.recursive { opts.max_depth } else { 0 };
    scan_dir(root, 0, max_depth, limit, items, &mut report);
    report.added = items.len() - start;
    report
}

fn scan_dir(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    limit: usize,
    items: &mut Vec<SourceItem>,
    report: &mut ScanReport,
) {
    if items.len() >= limit {
        report.truncated = true;
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    report.dirs_visited += 1;
    let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());

    // 先文件后子目录：同一层期的条目顺序稳定（文件按名排，再进子目录）。
    let mut subdirs: Vec<PathBuf> = Vec::new();
    for e in entries {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue; // 不跟符号链接：防环 + 防越界
        }
        if ft.is_dir() {
            if depth < max_depth && !hidden_or_skip_dir(&name) {
                subdirs.push(path);
            }
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        if let Some(kind) = is_supported(&name) {
            if kind == "book" {
                report.books_seen += 1;
                continue; // 播放列表只收媒体；书籍不进 mpv 播放队列
            }
            if items.len() >= limit {
                report.truncated = true;
                return;
            }
            push_item(items, &path, &name, kind);
        }
    }
    for sub in subdirs {
        if items.len() >= limit {
            report.truncated = true;
            return;
        }
        scan_dir(&sub, depth + 1, max_depth, limit, items, report);
    }
}

/// 兼容旧签名：递归扫根目录下的媒体/书籍条目（默认选项），返回新增条数。
pub fn scan(root: &Path, items: &mut Vec<SourceItem>) -> usize {
    let before = items.len();
    let _ = scan_with(root, &ScanOptions::default(), items);
    items.len() - before
}

pub struct LocalFilePlugin {
    manifest: Manifest,
    root: Option<PathBuf>,
}

impl LocalFilePlugin {
    pub fn new() -> Self {
        Self {
            manifest: serde_json::from_str(MANIFEST_JSON).expect("acme.local-file manifest"),
            root: None,
        }
    }

    pub fn set_root(&mut self, root: PathBuf) {
        self.root = Some(root);
    }

    pub fn scan_root(&self) -> Result<Vec<SourceItem>, KernelError> {
        let root = self
            .root
            .clone()
            .ok_or_else(|| KernelError::PermissionDenied("root not set".into()))?;
        let mut items = Vec::new();
        scan(&root, &mut items);
        Ok(items)
    }
}

impl Default for LocalFilePlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for LocalFilePlugin {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        host.events.emit(
            "com.acme.local-file",
            "source_provider:ready",
            serde_json::json!({ "scope": "local" }),
        );
        Ok(())
    }

    fn on_disable(&mut self, _host: &mut Host) -> Result<(), KernelError> {
        self.root = None;
        Ok(())
    }

    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_tree(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("fluxhub-local-file-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("剧集/第一季")).unwrap();
        std::fs::create_dir_all(dir.join(".hidden")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
        std::fs::write(dir.join("电影.mp4"), b"x").unwrap();
        std::fs::write(dir.join("song.MP3"), b"x").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        std::fs::write(dir.join("封面.jpg"), b"x").unwrap();
        std::fs::write(dir.join("剧集/第一季/01.mkv"), b"x").unwrap();
        std::fs::write(dir.join(".hidden/secret.mp4"), b"x").unwrap();
        std::fs::write(dir.join("node_modules/pkg/x.mp4"), b"x").unwrap();
        dir
    }

    #[test]
    fn rejects_traversal() {
        let tmp = std::env::temp_dir();
        assert!(safe_join(&tmp, "../etc/passwd").is_none());
        assert!(safe_join(&tmp, "/etc/passwd").is_none());
        assert!(safe_join(&tmp, "a/../../b").is_none());
        assert!(safe_join(&tmp, "videos/movie.mp4").is_some());
    }

    #[test]
    fn ext_classification() {
        assert_eq!(is_supported("a.MP4"), Some("video"));
        assert_eq!(is_supported("song.mp3"), Some("audio"));
        assert_eq!(is_supported("book.epub"), Some("book"));
        assert_eq!(is_supported("cover.jpg"), None);
        assert_eq!(is_supported("noext"), None);
        assert_eq!(group_of("audio"), "本地音频");
    }

    #[test]
    fn recursive_scan_skips_hidden_and_blacklist_and_groups() {
        let root = tmp_tree("rec");
        let mut items = Vec::new();
        let r = scan_with(&root, &ScanOptions::default(), &mut items);
        let titles: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
        assert!(titles.contains(&"电影"), "{titles:?}");
        assert!(titles.contains(&"song"), "{titles:?}");
        assert!(
            titles.contains(&"01"),
            "子目录里的 mkv 应被递归扫到：{titles:?}"
        );
        assert!(!titles.contains(&"secret"), "隐藏目录不扫");
        assert!(!titles.contains(&"x"), "node_modules 黑名单不扫");
        assert!(!titles.iter().any(|t| *t == "notes"), "书籍不进播放列表");
        assert_eq!(r.books_seen, 1);
        assert_eq!(r.added, 3);
        assert!(!r.truncated);
        let groups: std::collections::BTreeMap<&str, usize> =
            items.iter().fold(Default::default(), |mut m, i| {
                *m.entry(i.group.as_deref().unwrap_or("")).or_insert(0) += 1;
                m
            });
        assert_eq!(groups.get("本地视频").copied(), Some(2));
        assert_eq!(groups.get("本地音频").copied(), Some(1));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn depth_and_limit_and_non_recursive_are_honoured() {
        let root = tmp_tree("depth");
        let mut one = Vec::new();
        let r1 = scan_with(
            &root,
            &ScanOptions {
                recursive: false,
                max_depth: 9,
                limit: 100,
            },
            &mut one,
        );
        assert_eq!(r1.added, 2, "非递归只扫根层：电影 + song");
        assert!(one.iter().all(|i| !i.title.starts_with("01")));

        let mut deep = Vec::new();
        let r2 = scan_with(
            &root,
            &ScanOptions {
                recursive: true,
                max_depth: 0,
                limit: 100,
            },
            &mut deep,
        );
        assert_eq!(r2.added, 2, "max_depth=0 等价于一层");

        let mut capped = Vec::new();
        let r3 = scan_with(
            &root,
            &ScanOptions {
                recursive: true,
                max_depth: 4,
                limit: 1,
            },
            &mut capped,
        );
        assert_eq!(r3.added, 1);
        assert!(r3.truncated, "超过上限必须标 truncated");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_legacy_wrapper_and_missing_root() {
        let root = tmp_tree("legacy");
        let mut items = Vec::new();
        assert_eq!(scan(&root, &mut items), 3);
        let mut none = Vec::new();
        assert_eq!(scan(&root.join("nope"), &mut none), 0);
        let _ = std::fs::remove_dir_all(&root);
    }
}
