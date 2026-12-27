//! S8 `book_source_provider` / `book_renderer` 能力缝（规格 §4.10.1 / §7 阅读器 / WBS S8）。
//!
//! 契约优先（D0）：**只定义类型化结构与两个可替换 trait，不含任何文件 IO 实现**。
//! 插件只描述「一本书长什么样、目录怎么排、章节内容是什么、渲染成什么节点」，
//! 真正的目录扫描 / 文件读取 / epub 解包按 `local_file` 权限由壳体注入——
//! 内核与契约都不直接碰 `std::fs`，也不绑定任何具体书籍格式或厂商。
//!
//! 规格要点：
//! - `book_source_provider` 四方法 `search/list_catalog/get_chapter/get_book_meta`（§4.10.1）；
//! - `book_renderer` 独立可替换：简易文本 / 富文本 epub，产出结构化段落节点；
//! - 漫画源（图片页序列）复用同一契约，只是 [`ChapterBody::Pages`] 形态不同；
//! - 缺书 / 缺章节 / 权限不足一律明确报错，绝不伪造占位内容（§8.3⑥ 的「不伪造」口径）。
use serde::{Deserialize, Serialize};

/// 书籍种类。文本书走段落渲染，漫画走图片页序列；两者共用同一 provider 契约。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BookKind {
    /// 纯文本 / epub（可按渲染器选择简易文本或富文本）。
    Text,
    /// 漫画：一章 = 一组图片页。
    Comic,
}

impl BookKind {
    pub fn as_str(self) -> &'static str {
        match self {
            BookKind::Text => "text",
            BookKind::Comic => "comic",
        }
    }
}

/// 书籍元信息（书卡封面 44×60 用 `cover`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookMeta {
    pub book_id: String,
    pub title: String,
    pub author: String,
    /// 封面 URI / 路径（可选；契约不读文件，只传形状）。
    pub cover: Option<String>,
    pub kind: BookKind,
    pub language: Option<String>,
    pub chapter_count: usize,
}

/// 目录条目（章行 30h；`index` 决定顺序，不依赖 HashMap 迭代序）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub chapter_id: String,
    pub index: u32,
    pub title: String,
}

/// 富文本简化节点（epub 用，不引入外部 crate）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RichNode {
    Text(String),
    Emphasis(String),
    Strong(String),
    Quote(String),
    Heading { text: String, level: u8 },
}

impl RichNode {
    /// 忠实转写为纯文本（简易文本渲染器降级用，不新增内容）。
    pub fn plain_text(&self) -> &str {
        match self {
            RichNode::Text(s)
            | RichNode::Emphasis(s)
            | RichNode::Strong(s)
            | RichNode::Quote(s)
            | RichNode::Heading { text: s, .. } => s,
        }
    }
}

/// 漫画图片页（ URI / 路径 + 无障碍替代文本；契约不解码图片）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImagePage {
    pub src: String,
    pub alt: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// 章节原始内容。三形态对应：简易文本 / 富文本 epub / 漫画图片页。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChapterBody {
    /// 纯文本：以 `\n` 分段，段落文本保持原样。
    Plain(String),
    /// 富文本 epub：结构化节点序列。
    Rich(Vec<RichNode>),
    /// 漫画：图片页序列（顺序即页序）。
    Pages(Vec<ImagePage>),
}

/// 一章（provider 的 `get_chapter` 返回值）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    pub book_id: String,
    pub chapter_id: String,
    pub title: String,
    pub body: ChapterBody,
}

/// 渲染结果中的一个结构化段落 / 富文本节点。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RenderBlock {
    /// 章节标题（正文标题 19px）。
    Heading(String),
    /// 正文段落：`indent` 对应首行缩进 2em。
    Paragraph { text: String, indent: bool },
    /// 富文本行（epub 保留强调 / 引用 / 标题层级）。
    Rich(Vec<RichNode>),
    /// 漫画图片页（不伪造文字）。
    Image(ImagePage),
}

impl RenderBlock {
    pub fn kind_str(&self) -> &'static str {
        match self {
            RenderBlock::Heading(_) => "heading",
            RenderBlock::Paragraph { .. } => "paragraph",
            RenderBlock::Rich(_) => "rich",
            RenderBlock::Image(_) => "image",
        }
    }
}

/// `render_chapter` 的结构化产物。`renderer_id` 让「替换渲染器」可审计：
/// 换 provider 后节点结构逐字段一致、仅此字段变化（对齐 §8.3 验收②）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderDocument {
    pub renderer_id: String,
    pub chapter_id: String,
    pub blocks: Vec<RenderBlock>,
}

/// 书籍源错误：明确区分「缺书 / 缺章节 / 权限不足 / 形态不支持」，
/// 便于上层降级或如实上报，绝不返回伪造的空章节充数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BookSourceError {
    BookNotFound(String),
    ChapterNotFound(String),
    PermissionDenied(String),
    Unsupported(String),
}

impl BookSourceError {
    pub fn message(&self) -> &str {
        match self {
            BookSourceError::BookNotFound(m) => m,
            BookSourceError::ChapterNotFound(m) => m,
            BookSourceError::PermissionDenied(m) => m,
            BookSourceError::Unsupported(m) => m,
        }
    }
}

impl std::fmt::Display for BookSourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message())
    }
}

impl std::error::Error for BookSourceError {}

/// 书籍源 provider 契约（插件实现，内核只认这个缝）。
///
/// `&self` 而非 `&mut self`：目录是注入式只读快照，四方法都是纯查询；
/// 真实 IO 由壳体在权限校验后注入，provider 不持有文件句柄（D0）。
pub trait BookSourceProvider {
    fn search(&self, query: &str) -> Result<Vec<BookMeta>, BookSourceError>;
    fn list_catalog(&self, book_id: &str) -> Result<Vec<CatalogEntry>, BookSourceError>;
    fn get_chapter(&self, book_id: &str, chapter_id: &str) -> Result<Chapter, BookSourceError>;
    fn get_book_meta(&self, book_id: &str) -> Result<BookMeta, BookSourceError>;
}

/// 章节渲染器契约（独立可替换，§4.10.1「简易文本 / 富文本 epub」）。
pub trait BookRenderer {
    /// renderer 身份，进入 [`RenderDocument::renderer_id`]。
    fn id(&self) -> &str;
    fn render_chapter(&self, chapter: &Chapter) -> Result<RenderDocument, BookSourceError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_explicit_and_never_a_fake_chapter() {
        let e = BookSourceError::ChapterNotFound("book-1/ch-9 missing".into());
        assert!(e.to_string().contains("ch-9"));
        assert_ne!(
            BookSourceError::BookNotFound("x".into()),
            BookSourceError::ChapterNotFound("x".into()),
            "缺书与缺章节必须是不同错误，便于上层如实上报"
        );
    }

    #[test]
    fn rich_node_flattens_without_inventing_text() {
        let nodes = vec![
            RichNode::Heading {
                text: "第一章".into(),
                level: 1,
            },
            RichNode::Emphasis("重点".into()),
        ];
        let flat: Vec<&str> = nodes.iter().map(RichNode::plain_text).collect();
        assert_eq!(flat, vec!["第一章", "重点"]);
    }

    #[test]
    fn render_blocks_expose_their_kind() {
        let b = RenderBlock::Paragraph {
            text: "正文".into(),
            indent: true,
        };
        assert_eq!(b.kind_str(), "paragraph");
        assert_eq!(
            RenderBlock::Image(ImagePage {
                src: "p1.png".into(),
                alt: "第 1 页".into(),
                width: None,
                height: None,
            })
            .kind_str(),
            "image"
        );
    }
}
