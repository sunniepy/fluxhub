//! S8 阅读插件核心（规格 §4.10.1 / §7 阅读器 / §8.3 / WBS S8「book/comic provider、渲染器、进度独立存储、TTS 联动」）。
//!
//! 全部「契约优先 + 纯逻辑」，与 `s7_ai_chain.rs` 同款风格：
//! - **S8-A 书籍源**：[`LocalBookSource`] 只认 `local_file` 权限语义，内存 / 注入式目录；
//!   [`ComicBookSource`] 用图片页序列复用同一 [`BookSourceProvider`] 契约。缺书 / 缺章节 /
//!   越权一律明确报错，**绝不伪造占位内容**（§8.3⑥「不伪造」）。
//! - **S8-A 渲染器**：[`PlainTextRenderer`] / [`EpubRichRenderer`] 都实现独立可替换的
//!   [`BookRenderer`]，产出结构化段落 / 富文本节点；富文本 epub 用简化节点表示，不引入外部 crate。
//! - **S8-B 进度独立域**：[`BookProgressStore`] 用 `book_id+chapter_id+offset` 独立命名空间 / 表，
//!   带 `updated_at`，**不与播放历史 / EPG 混用**（常量 + 运行时双重断言）。
//! - **S8-C AI 联动**：[`ReadingChain`] 选中文字 → 复用 `s7_ai_chain::TranslationChain`
//!   （`LocalDictProvider` + `Hint::Plain`、失效只留原文）；章节文本 → `TtsController` 订阅
//!   `TTS_READ_TOPICS` 里的 [`BOOK_READ_TOPIC`]（`book:text_for_read`）。密钥 / 配置私有字段不落日志。
//!
//! D0：目录是注入式快照，provider 不持有文件句柄、不碰 `std::fs`；真实 IO 由壳体按
//! `local_file` 权限注入。事件载荷统一含 `pluginId` / `time`（§8.3③），由 s7 的
//! `TranslationOutcome::to_payload` / `TtsDirective::to_payload` 产出。

use crate::kernel::manifest::Permission;
use crate::plugins::s7_ai_chain::{
    LocalDictProvider, TranslationChain, TranslationOutcome, TtsController, TtsDirective,
    TTS_READ_TOPICS,
};
use crate::seam::{
    BookKind, BookMeta, BookRenderer, BookSourceError, BookSourceProvider, CatalogEntry, Chapter,
    ChapterBody, Hint, ImagePage, RenderBlock, RenderDocument, RichNode, TranslateCtx,
};
use std::collections::HashMap;

/// TTS 订阅的阅读朗读主题（规格 §4.10.1「TTS 订阅 book:text_for_read」）。
/// 值必须落在 `s7_ai_chain::TTS_READ_TOPICS` 里，门禁会逐一核对。
pub const BOOK_READ_TOPIC: &str = "book:text_for_read";
/// 本插件 id，进入 TTS 指令的 `pluginId`。
pub const READER_PLUGIN_ID: &str = "com.acme.reader.s8";

// ============================================================================
// S8-A · 书籍源 provider（本地文本 / 漫画，共用同一契约）
// ============================================================================

/// 一本书在「注入式目录」里的记录：元信息 + 目录 + 章节内容快照。
#[derive(Debug, Clone)]
struct BookRecord {
    meta: BookMeta,
    catalog: Vec<CatalogEntry>,
    chapters: HashMap<String, Chapter>,
}

/// 本地书籍源：只认 `local_file` 权限语义（§4.10.1「本地书籍源仅 local_file 权限」）。
///
/// - 目录完全由 `add_book` 注入（内存快照），不做任何文件 IO —— 便于纯逻辑测试与 D0；
/// - `permission` 不等于 `LocalFile` 时四方法一律 `PermissionDenied`，**不越权**；
/// - 查不到的书 / 章节明确报错，绝不返回伪造的空章节或占位文本。
pub struct LocalBookSource {
    permission: Permission,
    books: HashMap<String, BookRecord>,
}

impl LocalBookSource {
    /// 默认即 `local_file` 权限。
    pub fn new() -> Self {
        Self {
            permission: Permission::LocalFile,
            books: HashMap::new(),
        }
    }

    /// 显式指定权限（门禁用它验证「非 local_file 一律拒绝」）。
    pub fn with_permission(permission: Permission) -> Self {
        Self {
            permission,
            books: HashMap::new(),
        }
    }

    pub fn permission(&self) -> Permission {
        self.permission
    }

    /// 注入一本书（真实部署由壳体按 `local_file` 权限扫描目录后填充）。
    pub fn add_book(&mut self, meta: BookMeta, catalog: Vec<CatalogEntry>, chapters: Vec<Chapter>) {
        let chapters = chapters
            .into_iter()
            .map(|c| (c.chapter_id.clone(), c))
            .collect();
        self.books.insert(
            meta.book_id.clone(),
            BookRecord {
                meta,
                catalog,
                chapters,
            },
        );
    }

    pub fn book_count(&self) -> usize {
        self.books.len()
    }

    /// 权限闸门：所有查询前调用，越权明确拒绝而不是静默返回空。
    fn ensure_permission(&self) -> Result<(), BookSourceError> {
        if self.permission != Permission::LocalFile {
            return Err(BookSourceError::PermissionDenied(format!(
                "book source requires local_file permission, got {}",
                self.permission.as_str()
            )));
        }
        Ok(())
    }

    fn record(&self, book_id: &str) -> Result<&BookRecord, BookSourceError> {
        self.books
            .get(book_id)
            .ok_or_else(|| BookSourceError::BookNotFound(format!("book not found: {book_id}")))
    }
}

impl Default for LocalBookSource {
    fn default() -> Self {
        Self::new()
    }
}

impl BookSourceProvider for LocalBookSource {
    fn search(&self, query: &str) -> Result<Vec<BookMeta>, BookSourceError> {
        self.ensure_permission()?;
        let q = query.trim().to_lowercase();
        let mut out: Vec<BookMeta> = self
            .books
            .values()
            .filter(|r| {
                q.is_empty()
                    || r.meta.title.to_lowercase().contains(&q)
                    || r.meta.author.to_lowercase().contains(&q)
            })
            .map(|r| r.meta.clone())
            .collect();
        out.sort_by(|a, b| a.book_id.cmp(&b.book_id));
        // 没命中就是空列表，不伪造一本书凑数。
        Ok(out)
    }

    fn list_catalog(&self, book_id: &str) -> Result<Vec<CatalogEntry>, BookSourceError> {
        self.ensure_permission()?;
        let r = self.record(book_id)?;
        let mut catalog = r.catalog.clone();
        catalog.sort_by_key(|c| c.index);
        Ok(catalog)
    }

    fn get_chapter(&self, book_id: &str, chapter_id: &str) -> Result<Chapter, BookSourceError> {
        self.ensure_permission()?;
        let r = self.record(book_id)?;
        r.chapters.get(chapter_id).cloned().ok_or_else(|| {
            BookSourceError::ChapterNotFound(format!("chapter not found: {book_id}/{chapter_id}"))
        })
    }

    fn get_book_meta(&self, book_id: &str) -> Result<BookMeta, BookSourceError> {
        self.ensure_permission()?;
        Ok(self.record(book_id)?.meta.clone())
    }
}

/// 漫画源：一章 = 一组图片页（[`ChapterBody::Pages`]），**复用同一 `BookSourceProvider` 契约**。
///
/// 与 `LocalBookSource` 一样只认 `local_file` 权限、注入式目录、缺书 / 缺章明确报错；
/// 差别只在内容形态，渲染器据此产出 [`RenderBlock::Image`] 而不是段落。
pub struct ComicBookSource {
    permission: Permission,
    books: HashMap<String, BookRecord>,
}

impl ComicBookSource {
    pub fn new() -> Self {
        Self {
            permission: Permission::LocalFile,
            books: HashMap::new(),
        }
    }

    pub fn with_permission(permission: Permission) -> Self {
        Self {
            permission,
            books: HashMap::new(),
        }
    }

    /// 注入一本漫画：`chapters` 每项为 (章节 id, 标题, 图片页)。
    pub fn add_comic(
        &mut self,
        book_id: &str,
        title: &str,
        author: &str,
        chapters: Vec<(String, String, Vec<ImagePage>)>,
    ) {
        let mut index = 0u32;
        let mut catalog = Vec::new();
        let mut bodies: HashMap<String, Chapter> = HashMap::new();
        for (chapter_id, chapter_title, pages) in &chapters {
            catalog.push(CatalogEntry {
                chapter_id: chapter_id.clone(),
                index,
                title: chapter_title.clone(),
            });
            bodies.insert(
                chapter_id.clone(),
                Chapter {
                    book_id: book_id.to_string(),
                    chapter_id: chapter_id.clone(),
                    title: chapter_title.clone(),
                    body: ChapterBody::Pages(pages.clone()),
                },
            );
            index += 1;
        }
        let meta = BookMeta {
            book_id: book_id.to_string(),
            title: title.to_string(),
            author: author.to_string(),
            cover: None,
            kind: BookKind::Comic,
            language: None,
            chapter_count: catalog.len(),
        };
        self.books.insert(
            book_id.to_string(),
            BookRecord {
                meta,
                catalog,
                chapters: bodies,
            },
        );
    }

    fn ensure_permission(&self) -> Result<(), BookSourceError> {
        if self.permission != Permission::LocalFile {
            return Err(BookSourceError::PermissionDenied(format!(
                "comic source requires local_file permission, got {}",
                self.permission.as_str()
            )));
        }
        Ok(())
    }

    fn record(&self, book_id: &str) -> Result<&BookRecord, BookSourceError> {
        self.books
            .get(book_id)
            .ok_or_else(|| BookSourceError::BookNotFound(format!("comic not found: {book_id}")))
    }
}

impl Default for ComicBookSource {
    fn default() -> Self {
        Self::new()
    }
}

impl BookSourceProvider for ComicBookSource {
    fn search(&self, query: &str) -> Result<Vec<BookMeta>, BookSourceError> {
        self.ensure_permission()?;
        let q = query.trim().to_lowercase();
        let mut out: Vec<BookMeta> = self
            .books
            .values()
            .filter(|r| {
                (q.is_empty()
                    || r.meta.title.to_lowercase().contains(&q)
                    || r.meta.author.to_lowercase().contains(&q))
                    && r.meta.kind == BookKind::Comic
            })
            .map(|r| r.meta.clone())
            .collect();
        out.sort_by(|a, b| a.book_id.cmp(&b.book_id));
        Ok(out)
    }

    fn list_catalog(&self, book_id: &str) -> Result<Vec<CatalogEntry>, BookSourceError> {
        self.ensure_permission()?;
        let mut catalog = self.record(book_id)?.catalog.clone();
        catalog.sort_by_key(|c| c.index);
        Ok(catalog)
    }

    fn get_chapter(&self, book_id: &str, chapter_id: &str) -> Result<Chapter, BookSourceError> {
        self.ensure_permission()?;
        self.record(book_id)?
            .chapters
            .get(chapter_id)
            .cloned()
            .ok_or_else(|| {
                BookSourceError::ChapterNotFound(format!(
                    "comic page-set not found: {book_id}/{chapter_id}"
                ))
            })
    }

    fn get_book_meta(&self, book_id: &str) -> Result<BookMeta, BookSourceError> {
        self.ensure_permission()?;
        Ok(self.record(book_id)?.meta.clone())
    }
}

// ============================================================================
// S8-A · 可替换渲染器（简易文本 / 富文本 epub）
// ============================================================================

/// 把一个章节渲染成结构化文档——接受 `&dyn BookRenderer`，证明渲染器可替换 / 互换。
pub fn render_with(
    renderer: &dyn BookRenderer,
    chapter: &Chapter,
) -> Result<RenderDocument, BookSourceError> {
    renderer.render_chapter(chapter)
}

/// 简易文本渲染器：标题 + 逐段正文，首行缩进；富文本降级为纯文本（不新增内容）；
/// 漫画图片页原样产出图片块（不伪造文字）。
pub struct PlainTextRenderer;

impl BookRenderer for PlainTextRenderer {
    fn id(&self) -> &str {
        "com.acme.renderer.plain"
    }

    fn render_chapter(&self, chapter: &Chapter) -> Result<RenderDocument, BookSourceError> {
        let mut blocks = vec![RenderBlock::Heading(chapter.title.clone())];
        match &chapter.body {
            ChapterBody::Plain(text) => {
                for line in text.lines() {
                    let line = line.trim();
                    if line.is_empty() {
                        continue; // 空行不产出空段落，不伪造内容
                    }
                    blocks.push(RenderBlock::Paragraph {
                        text: line.to_string(),
                        indent: true,
                    });
                }
            }
            ChapterBody::Rich(nodes) => {
                // 富文本降级：忠实转写为段落，不丢字也不加字。
                for n in nodes {
                    let text = n.plain_text().trim();
                    if text.is_empty() {
                        continue;
                    }
                    blocks.push(RenderBlock::Paragraph {
                        text: text.to_string(),
                        indent: true,
                    });
                }
            }
            ChapterBody::Pages(pages) => {
                for p in pages {
                    blocks.push(RenderBlock::Image(p.clone()));
                }
            }
        }
        Ok(RenderDocument {
            renderer_id: self.id().to_string(),
            chapter_id: chapter.chapter_id.clone(),
            blocks,
        })
    }
}

/// 富文本 epub 渲染器：保留简化结构化节点（强调 / 引用 / 标题层级），
/// 纯文本按行升级为富文本行，漫画页仍是图片块。不引入任何外部 crate。
pub struct EpubRichRenderer;

impl BookRenderer for EpubRichRenderer {
    fn id(&self) -> &str {
        "com.acme.renderer.epub-rich"
    }

    fn render_chapter(&self, chapter: &Chapter) -> Result<RenderDocument, BookSourceError> {
        let mut blocks = vec![RenderBlock::Heading(chapter.title.clone())];
        match &chapter.body {
            ChapterBody::Plain(text) => {
                for line in text.lines() {
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    blocks.push(RenderBlock::Rich(vec![RichNode::Text(line.to_string())]));
                }
            }
            ChapterBody::Rich(nodes) => {
                if nodes.is_empty() {
                    return Err(BookSourceError::Unsupported(
                        "empty rich chapter: nothing to render".into(),
                    ));
                }
                // 相邻行合并成一条 Rich 块，保持结构化节点不丢。
                blocks.push(RenderBlock::Rich(nodes.clone()));
            }
            ChapterBody::Pages(pages) => {
                for p in pages {
                    blocks.push(RenderBlock::Image(p.clone()));
                }
            }
        }
        Ok(RenderDocument {
            renderer_id: self.id().to_string(),
            chapter_id: chapter.chapter_id.clone(),
            blocks,
        })
    }
}

// ============================================================================
// S8-B · 阅读进度独立域（不与播放历史 / EPG 混用）
// ============================================================================

/// 阅读进度独立域的命名空间（§6「阅读进度独立存储」）。
pub const BOOK_PROGRESS_DOMAIN: &str = "s8.reader.book_progress";
/// 阅读进度专属表（§6 已存在的 `book_progress`，主键 `(book_id, chapter_id)`）。
pub const BOOK_PROGRESS_TABLE: &str = "book_progress";
/// 播放历史表（§6 `history`）—— 阅读进度绝不能写进这里。
pub const PLAYBACK_HISTORY_TABLE: &str = "history";
/// EPG 表（§6 `epg`）—— 阅读进度绝不能写进这里。
pub const EPG_TABLE: &str = "epg";

/// 独立域断言：命名空间与表名都不与播放历史 / EPG 混用（门禁与单测共用）。
pub fn progress_domain_is_isolated() -> bool {
    BOOK_PROGRESS_DOMAIN != "history"
        && BOOK_PROGRESS_DOMAIN != "epg"
        && BOOK_PROGRESS_TABLE != PLAYBACK_HISTORY_TABLE
        && BOOK_PROGRESS_TABLE != EPG_TABLE
        && !BOOK_PROGRESS_DOMAIN.contains("playback")
        && !BOOK_PROGRESS_DOMAIN.contains("epg")
}

/// 一条阅读进度：书籍 + 章节 + 字符偏移 + 更新时间。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookProgress {
    pub book_id: String,
    pub chapter_id: String,
    pub offset: i64,
    pub updated_at: i64,
}

/// 阅读进度独立域存储（内存 / 注入式，可 `rows()` 导出后由 `Storage::book_progress_*` 落库）。
///
/// 只认 `book_id+chapter_id+offset`，主key等价 `(book_id, chapter_id)`；不读也不写
/// 播放历史 / EPG 域。`latest()` 按 `updated_at` 取一本书最近阅读的章节。
pub struct BookProgressStore {
    domain: String,
    entries: HashMap<(String, String), BookProgress>,
}

impl BookProgressStore {
    pub fn new() -> Self {
        Self {
            domain: BOOK_PROGRESS_DOMAIN.to_string(),
            entries: HashMap::new(),
        }
    }

    pub fn domain(&self) -> &str {
        &self.domain
    }

    /// 保存 / 覆盖一章进度（同一 book+chapter 后写覆盖，不新增重复行）。
    pub fn save(&mut self, book_id: &str, chapter_id: &str, offset: i64, updated_at: i64) {
        let key = (book_id.to_string(), chapter_id.to_string());
        self.entries.insert(
            key,
            BookProgress {
                book_id: book_id.to_string(),
                chapter_id: chapter_id.to_string(),
                offset,
                updated_at,
            },
        );
    }

    /// 读取指定章节进度；从未读过返回 `None`（不伪造 0 之外的默认值）。
    pub fn load(&self, book_id: &str, chapter_id: &str) -> Option<BookProgress> {
        self.entries
            .get(&(book_id.to_string(), chapter_id.to_string()))
            .cloned()
    }

    /// 一本书最近阅读的章节（`updated_at` 最大者）；并列时按 chapter_id 兜底，保证确定性。
    pub fn latest(&self, book_id: &str) -> Option<BookProgress> {
        self.entries
            .values()
            .filter(|p| p.book_id == book_id)
            .max_by(|a, b| {
                a.updated_at
                    .cmp(&b.updated_at)
                    .then_with(|| b.chapter_id.cmp(&a.chapter_id))
            })
            .cloned()
    }

    /// 导出全部进度行（供 `Storage::book_progress_save` 落 `book_progress` 表）。
    pub fn rows(&self) -> Vec<BookProgress> {
        let mut out: Vec<BookProgress> = self.entries.values().cloned().collect();
        out.sort_by(|a, b| {
            a.book_id
                .cmp(&b.book_id)
                .then(a.chapter_id.cmp(&b.chapter_id))
        });
        out
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl Default for BookProgressStore {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// S8-C · 选中文字翻译 + 章节文本送 TTS
// ============================================================================

/// 阅读链：复用 S7 的翻译降级链与 TTS 控制器，不另起一套语义。
///
/// `api_key` 私有：即使注入也绝不进入任何事件载荷 / 日志（§8.3⑤）。
/// `translation` 用 `Hint::Plain`（阅读选中的是普通文本，不是歌词 / 字幕）。
pub struct ReadingChain {
    translator: TranslationChain,
    tts: TtsController,
    timeout_ms: u64,
    api_key: Option<String>,
}

impl ReadingChain {
    pub fn new(timeout_ms: u64) -> Self {
        let mut translator = TranslationChain::new(timeout_ms);
        translator.push(Box::new(LocalDictProvider::new()));
        Self {
            translator,
            tts: TtsController::new(),
            timeout_ms,
            api_key: None,
        }
    }

    /// 配置注入：密钥私有保存，只暴露「是否配置」，不返回明文。
    pub fn with_api_key(mut self, key: impl Into<String>) -> Self {
        self.api_key = Some(key.into());
        self
    }

    pub fn api_key_configured(&self) -> bool {
        self.api_key.is_some()
    }

    pub fn timeout_ms(&self) -> u64 {
        self.timeout_ms
    }

    pub fn translation_provider_ids(&self) -> Vec<String> {
        self.translator.provider_ids()
    }

    /// 选中文字 → `translate_provider`。全链失败 `degraded` 且只留原文（§8.3⑥）。
    pub fn translate_selection(
        &mut self,
        text: &str,
        from: &str,
        to: &str,
        time_ms: u64,
    ) -> TranslationOutcome {
        let ctx = TranslateCtx {
            from: from.to_string(),
            to: to.to_string(),
            hint: Hint::Plain,
        };
        // 阅读选中文字：无字幕上下文窗口，传空 context（不伪造上下文）。
        self.translator.translate(text, &[], &ctx, None, time_ms)
    }

    /// 章节文本 → `tts_provider`，只订阅 `book:text_for_read`。
    /// 非订阅主题 / 空文本返回 `None`（不误触发、不伪造朗读）。
    pub fn read_chapter(&mut self, text: &str, time_ms: u64) -> Option<TtsDirective> {
        // 双保险：主题必须落在 S7 的订阅表内，否则不订阅（防手滑改名后静默失效）。
        if !TTS_READ_TOPICS.contains(&BOOK_READ_TOPIC) {
            return None;
        }
        self.tts
            .subscribe(BOOK_READ_TOPIC, text, READER_PLUGIN_ID, time_ms)
    }

    /// TTS 控制器只读借用（门禁核对主题订阅与参数钳制）。
    pub fn tts(&self) -> &TtsController {
        &self.tts
    }

    pub fn tts_mut(&mut self) -> &mut TtsController {
        &mut self.tts
    }

    /// 脱敏审计视图：只有非敏感配置，绝不含 `api_key`。
    pub fn audit_payload(&self) -> serde_json::Value {
        serde_json::json!({
            "pluginId": READER_PLUGIN_ID,
            "translationChain": self.translation_provider_ids(),
            "timeoutMs": self.timeout_ms,
            "apiKeyConfigured": self.api_key_configured(),
            "ttsTopic": BOOK_READ_TOPIC,
        })
    }
}

// ============================================================================
// 演示目录：供 host_api 的 4 个共享命令与前端预览共用（显式注入，不是查不到时伪造）
// ============================================================================

/// 构造一份明确的演示目录（一本书 2 章 + 一本漫画 2 话）。
/// 这是「注入式目录」的样例，缺书 / 缺章依旧报错，不改变 provider 语义。
pub fn demo_library() -> LocalBookSource {
    let mut src = LocalBookSource::new();
    let book_id = "local-shanju";
    let catalog = vec![
        CatalogEntry {
            chapter_id: "ch-1".into(),
            index: 0,
            title: "第一章 · 初雪".into(),
        },
        CatalogEntry {
            chapter_id: "ch-2".into(),
            index: 1,
            title: "第二章 · 炉边".into(),
        },
    ];
    let chapters = vec![
        Chapter {
            book_id: book_id.into(),
            chapter_id: "ch-1".into(),
            title: "第一章 · 初雪".into(),
            body: ChapterBody::Plain(
                "山居的第一个清晨，雪落得很轻。\n窗外的松枝压着一层白，风一过便簌簌地掉。\n我把炉火拨旺，翻开了随身带来的那本旧书。\nhello world，是书页间夹着的一行批注。".into(),
            ),
        },
        Chapter {
            book_id: book_id.into(),
            chapter_id: "ch-2".into(),
            title: "第二章 · 炉边".into(),
            body: ChapterBody::Plain(
                "炉边的光很暖，字句也慢了下来。\n远处的钟声隔了很久才到，像从另一个季节走来。\n合上书时，雪已经停了。".into(),
            ),
        },
    ];
    src.add_book(
        BookMeta {
            book_id: book_id.into(),
            title: "山居笔记".into(),
            author: "林涧".into(),
            cover: Some("covers/shanju.png".into()),
            kind: BookKind::Text,
            language: Some("zh".into()),
            chapter_count: catalog.len(),
        },
        catalog,
        chapters,
    );
    src
}

/// 构造演示漫画目录（图片页序列，不解码图片）。
pub fn demo_comic() -> ComicBookSource {
    let mut src = ComicBookSource::new();
    let pages = |base: &str| {
        (1..=3)
            .map(|i| ImagePage {
                src: format!("{base}/p{i}.png"),
                alt: format!("第 {i} 页"),
                width: Some(800),
                height: Some(1200),
            })
            .collect::<Vec<_>>()
    };
    src.add_comic(
        "comic-xinghai",
        "星海拾遗",
        "拾遗社",
        vec![
            (
                "ch-1".into(),
                "第一话 · 起航".into(),
                pages("comic/xinghai/1"),
            ),
            (
                "ch-2".into(),
                "第二话 · 灯塔".into(),
                pages("comic/xinghai/2"),
            ),
        ],
    );
    src
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- S8-A 四方法 / 不伪造 / 不越权 ----
    #[test]
    fn local_source_four_methods_and_missing_are_explicit() {
        let src = demo_library();
        let metas = src.search("山居").unwrap();
        assert_eq!(metas.len(), 1);
        assert_eq!(metas[0].book_id, "local-shanju");
        assert_eq!(src.get_book_meta("local-shanju").unwrap().author, "林涧");
        let catalog = src.list_catalog("local-shanju").unwrap();
        assert_eq!(catalog.len(), 2);
        assert_eq!(catalog[0].index, 0);
        let ch = src.get_chapter("local-shanju", "ch-1").unwrap();
        assert!(matches!(ch.body, ChapterBody::Plain(ref t) if t.contains("山居的第一个清晨")));
        assert_eq!(ch.title, "第一章 · 初雪");

        // 缺书 / 缺章节明确报错，不伪造空章节
        assert!(matches!(
            src.get_book_meta("ghost"),
            Err(BookSourceError::BookNotFound(_))
        ));
        assert!(matches!(
            src.get_chapter("local-shanju", "ch-999"),
            Err(BookSourceError::ChapterNotFound(_))
        ));
        assert!(
            src.search("不存在的书名").unwrap().is_empty(),
            "查不到就是空，不凑一本"
        );
    }

    #[test]
    fn non_local_file_permission_is_denied_not_silently_empty() {
        let src = LocalBookSource::with_permission(Permission::Network);
        assert!(matches!(
            src.search(""),
            Err(BookSourceError::PermissionDenied(_))
        ));
        assert!(matches!(
            src.list_catalog("x"),
            Err(BookSourceError::PermissionDenied(_))
        ));
        assert!(matches!(
            src.get_chapter("x", "y"),
            Err(BookSourceError::PermissionDenied(_))
        ));
        assert!(matches!(
            src.get_book_meta("x"),
            Err(BookSourceError::PermissionDenied(_))
        ));
    }

    #[test]
    fn comic_source_reuses_the_same_contract_with_page_sequence() {
        let src = demo_comic();
        let metas = src.search("星海").unwrap();
        assert_eq!(metas[0].kind, BookKind::Comic);
        assert_eq!(src.list_catalog("comic-xinghai").unwrap().len(), 2);
        let ch = src.get_chapter("comic-xinghai", "ch-1").unwrap();
        match ch.body {
            ChapterBody::Pages(p) => assert_eq!(p.len(), 3),
            _ => panic!("漫画章节必须是图片页序列"),
        }
        assert!(matches!(
            src.get_chapter("comic-xinghai", "ch-999"),
            Err(BookSourceError::ChapterNotFound(_))
        ));
    }

    // ---- S8-A 渲染器可替换与互换 ----
    #[test]
    fn renderers_are_interchangeable_via_dyn_trait() {
        let src = demo_library();
        let ch = src.get_chapter("local-shanju", "ch-1").unwrap();
        let plain = render_with(&PlainTextRenderer, &ch).unwrap();
        let rich = render_with(&EpubRichRenderer, &ch).unwrap();
        assert_eq!(plain.renderer_id, "com.acme.renderer.plain");
        assert_eq!(rich.renderer_id, "com.acme.renderer.epub-rich");
        assert_ne!(
            plain.renderer_id, rich.renderer_id,
            "替换渲染器后身份必须变化"
        );
        assert_eq!(plain.chapter_id, rich.chapter_id);
        assert_eq!(plain.blocks.len(), rich.blocks.len(), "同一章节点数一致");
        assert!(matches!(plain.blocks[0], RenderBlock::Heading(_)));
        assert!(matches!(
            plain.blocks[1],
            RenderBlock::Paragraph { indent: true, .. }
        ));

        // 盒装 trait 对象互换：同一函数接两种渲染器都能产出结构化节点。
        let renderers: Vec<Box<dyn BookRenderer>> =
            vec![Box::new(PlainTextRenderer), Box::new(EpubRichRenderer)];
        for r in &renderers {
            assert!(!render_with(r.as_ref(), &ch).unwrap().blocks.is_empty());
        }
    }

    #[test]
    fn rich_renderer_keeps_structure_and_comic_pages_stay_images() {
        let rich_ch = Chapter {
            book_id: "b".into(),
            chapter_id: "r1".into(),
            title: "富文本章".into(),
            body: ChapterBody::Rich(vec![
                RichNode::Heading {
                    text: "小标题".into(),
                    level: 2,
                },
                RichNode::Emphasis("重点句".into()),
            ]),
        };
        let doc = EpubRichRenderer.render_chapter(&rich_ch).unwrap();
        assert!(doc.blocks.iter().any(|b| matches!(b, RenderBlock::Rich(_))));
        // 简易文本渲染器忠实降级：文字不丢、不新增
        let flat = PlainTextRenderer.render_chapter(&rich_ch).unwrap();
        assert!(flat
            .blocks
            .iter()
            .any(|b| matches!(b, RenderBlock::Paragraph { text, .. } if text == "重点句")));

        let comic = demo_comic().get_chapter("comic-xinghai", "ch-1").unwrap();
        let doc = render_with(&EpubRichRenderer, &comic).unwrap();
        assert!(
            doc.blocks
                .iter()
                .all(|b| matches!(b, RenderBlock::Heading(_) | RenderBlock::Image(_))),
            "漫画页不得被伪造为文字段落"
        );
    }

    // ---- S8-B 进度独立域 ----
    #[test]
    fn progress_domain_is_isolated_from_history_and_epg() {
        assert!(progress_domain_is_isolated());
        let store = BookProgressStore::new();
        assert_eq!(store.domain(), BOOK_PROGRESS_DOMAIN);
        assert_ne!(BOOK_PROGRESS_TABLE, PLAYBACK_HISTORY_TABLE);
        assert_ne!(BOOK_PROGRESS_TABLE, EPG_TABLE);
        assert!(!BOOK_PROGRESS_DOMAIN.contains("epg"));
    }

    #[test]
    fn progress_save_load_latest_are_per_book_and_per_chapter() {
        let mut store = BookProgressStore::new();
        assert!(store.is_empty());
        store.save("b1", "ch-1", 120, 1000);
        store.save("b1", "ch-2", 40, 2000);
        store.save("b2", "ch-1", 999, 3000);
        assert_eq!(store.len(), 3);
        // 后写覆盖同一 (book, chapter)
        store.save("b1", "ch-1", 260, 4000);
        assert_eq!(store.len(), 3);
        assert_eq!(store.load("b1", "ch-1").unwrap().offset, 260);
        assert!(store.load("b1", "ch-999").is_none(), "没读过不伪造默认值");
        assert_eq!(
            store.latest("b1").unwrap().chapter_id,
            "ch-1",
            "按 updated_at 取最近"
        );
        assert_eq!(store.latest("b2").unwrap().chapter_id, "ch-1");
        assert!(store.latest("b-ghost").is_none());
        assert_eq!(store.rows().len(), 3);
    }

    // ---- S8-C 翻译降级 / TTS 主题订阅 / 密钥不落日志 ----
    #[test]
    fn selection_translation_hits_local_dict_and_degrades_to_original() {
        let mut chain = ReadingChain::new(800);
        assert_eq!(
            chain.translation_provider_ids(),
            vec!["com.acme.translate.local"]
        );
        let ok = chain.translate_selection("hello", "en", "zh", 1);
        assert!(!ok.degraded);
        assert_eq!(ok.translated, "你好");
        assert_eq!(ok.hint, "plain", "阅读选中文字用 Hint::Plain");
        // 翻不出 → 只留原文，不伪造译文
        let miss = chain.translate_selection("拗口的生僻句", "en", "zh", 2);
        assert!(miss.degraded);
        assert_eq!(miss.translated, "拗口的生僻句");
        assert!(!miss.has_translation());
    }

    #[test]
    fn chapter_text_subscribes_to_book_read_topic_only() {
        assert!(
            TTS_READ_TOPICS.contains(&BOOK_READ_TOPIC),
            "主题必须在 S7 订阅表内"
        );
        let mut chain = ReadingChain::new(800);
        let d = chain.read_chapter("山居的第一个清晨", 10).unwrap();
        assert_eq!(d.topic, BOOK_READ_TOPIC);
        assert_eq!(d.plugin_id, READER_PLUGIN_ID);
        assert!(d.to_payload().get("pluginId").is_some());
        assert!(d.to_payload().get("time").is_some());
        assert_eq!(chain.tts().pending(), 1);
        // 空文本不误触发
        assert!(chain.read_chapter("   ", 11).is_none());
        chain.tts_mut().set_local_available(false);
        assert_eq!(chain.tts().engine(), "system", "本地不可用 → 系统语音兜底");
    }

    #[test]
    fn api_key_never_leaks_into_any_payload_or_audit() {
        let secret = "sk-S8-MUST-NOT-APPEAR-42ab";
        let mut chain = ReadingChain::new(800).with_api_key(secret);
        assert!(chain.api_key_configured());
        let out = chain.translate_selection("world", "en", "zh", 7);
        let directive = chain.read_chapter("世界", 8).unwrap();
        let blob = format!(
            "{}{}{}",
            out.to_payload(),
            directive.to_payload(),
            chain.audit_payload()
        );
        assert!(
            !blob.contains(secret),
            "密钥不得进入事件载荷 / 审计视图 / 日志"
        );
        assert_eq!(
            chain.audit_payload()["apiKeyConfigured"],
            true,
            "只暴露是否配置"
        );
    }
}
