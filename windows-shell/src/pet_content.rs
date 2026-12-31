//! 桌宠 P3（v0.13 / R48–R49）：背唐诗宋词、唱儿歌、讲故事 —— 全离线语料，零出网。
//!
//! 语料随二进制发布（`assets/corpus/*.json`，四个文件共 300 篇：唐诗 100 / 宋词 80 / 儿歌 60 /
//! 故事 60，均由语料工程 `corpus` 原样拷入），编译期 `include_str!` 进程序，
//! 运行期首次用到时解析一次并缓存——不依赖安装目录外的东西，也不写任何缓存文件。
//!
//! 命中规则（纯本地关键词，不走模型、不出网）：
//! 1. 标题（含词牌 / 主标题 / 副标题别名，如「水调歌头」「赤壁怀古」）→ 直接讲那一篇；
//!    同时说了作者（「苏轼的念奴娇」）时优先该作者的那一篇；
//! 2. 否则按「唐诗 / 古诗 / 诗」「宋词 / 词」「儿歌 / 童谣 / 歌」「故事 / 寓言 / 童话」判类别，
//!    并支持作者（「李白的诗」）、体裁（「五绝」「七绝」「童话」「寓言」「摇篮曲」）收窄；
//!    R49 还支持「再来一首 / 换一个 / 下一首」沿用上一次点播的类别 / 作者 / 体裁；
//! 3. 同类里轮转取下一篇（连续点播不会老讲同一篇）；
//! 4. 都不沾边 → 返回 `None`，交回普通对话（模型）路径，绝不硬塞内容。
//!
//! 约束：识别原文与语料正文都不落日志（只记类别 / 字数 / 段数）；不问就不念，念完即停。

use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// 唐诗 100 篇。
const TANGSHI_JSON: &str = include_str!("../assets/corpus/tangshi.json");
/// 宋词 80 篇。
const SONGCI_JSON: &str = include_str!("../assets/corpus/songci.json");
/// 儿歌 60 首。
const ERGE_JSON: &str = include_str!("../assets/corpus/erge.json");
/// 故事 60 篇。
const GUSHI_JSON: &str = include_str!("../assets/corpus/gushi.json");

/// 四大类离线内容。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Tangshi,
    Songci,
    Erge,
    Gushi,
}

const ALL_KINDS: [Kind; 4] = [Kind::Tangshi, Kind::Songci, Kind::Erge, Kind::Gushi];

impl Kind {
    /// 页面上/语音里用的中文类别名。
    pub fn label(self) -> &'static str {
        match self {
            Kind::Tangshi => "唐诗",
            Kind::Songci => "宋词",
            Kind::Erge => "儿歌",
            Kind::Gushi => "故事",
        }
    }

    /// 事件里的稳定 id（页面按它挑语气，不随中文文案变）。
    pub fn key(self) -> &'static str {
        match self {
            Kind::Tangshi => "tangshi",
            Kind::Songci => "songci",
            Kind::Erge => "erge",
            Kind::Gushi => "gushi",
        }
    }

    fn items(self) -> &'static [Item] {
        let c = corpus();
        match self {
            Kind::Tangshi => &c.tangshi,
            Kind::Songci => &c.songci,
            Kind::Erge => &c.erge,
            Kind::Gushi => &c.gushi,
        }
    }

    /// 触发词（长的排前面不影响判定：同一类别，命中哪个都归这一类）。
    fn triggers(self) -> &'static [&'static str] {
        match self {
            Kind::Tangshi => &["唐诗", "古诗", "绝句", "律诗", "诗"],
            Kind::Songci => &["宋词", "词"],
            Kind::Erge => &["儿歌", "童谣", "摇篮曲", "绕口令", "唱歌", "唱首", "歌"],
            Kind::Gushi => &["故事", "寓言", "童话", "神话"],
        }
    }
}

/// 一篇内容：标题 / 作者 / 朝代 + 按行拆好的正文（诗按句、故事按段）。
#[derive(Debug, Clone)]
pub struct Piece {
    pub kind: Kind,
    pub title: String,
    pub author: String,
    pub dynasty: String,
    pub lines: Vec<String>,
}

impl Piece {
    /// 正文总字数（日志与上限判断用，不记正文）。
    pub fn chars(&self) -> usize {
        self.lines.iter().map(|l| l.chars().count()).sum()
    }
}

#[derive(Debug, Clone)]
struct Item {
    title: String,
    author: String,
    dynasty: String,
    content: String,
    subcategory: String,
    /// 标题归一化后的候选匹配键：完整标题、`·` 前主标题、`·` 后副标题（≥3 字才收，避免「春景」这类误触）。
    keys: Vec<String>,
    /// 归一化作者，供「李白的诗」零散匹配。
    author_key: String,
    /// 归一化体裁 / 词牌，供「五绝」「童话」「摇篮曲」收窄。
    sub_key: String,
}

#[derive(Debug, Default)]
struct Corpus {
    tangshi: Vec<Item>,
    songci: Vec<Item>,
    erge: Vec<Item>,
    gushi: Vec<Item>,
}

/// 点播收窄条件（作者 / 体裁 / 类别任选；全空表示不限制）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Filter {
    kind: Option<Kind>,
    author: Option<String>,
    sub: Option<String>,
}

static CORPUS: OnceLock<Corpus> = OnceLock::new();
/// 同类轮转游标：连续点播按顺序换篇，不随机、可复现。
static PICK: AtomicU64 = AtomicU64::new(0);
/// 上一次成功点播的收窄条件：「再来一首 / 换一个」沿用。
static LAST: Mutex<Option<Filter>> = Mutex::new(None);

fn last_lock() -> std::sync::MutexGuard<'static, Option<Filter>> {
    LAST.lock().unwrap_or_else(|p| p.into_inner())
}

fn remember_last(filter: Filter) {
    *last_lock() = Some(filter);
}

fn corpus() -> &'static Corpus {
    CORPUS.get_or_init(|| Corpus {
        tangshi: load(TANGSHI_JSON),
        songci: load(SONGCI_JSON),
        erge: load(ERGE_JSON),
        gushi: load(GUSHI_JSON),
    })
}

/// 解析一份语料：坏行 / 空标题 / 空正文一律跳过，绝不让一篇坏数据拖垮整类。
fn load(raw: &str) -> Vec<Item> {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        fluxhub::elog!("[pet] corpus parse failed");
        return Vec::new();
    };
    let Some(arr) = v.get("items").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|it| {
            let text = |k: &str| {
                it.get(k)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string()
            };
            let title = text("title");
            let content = text("content");
            if title.is_empty() || content.is_empty() {
                return None;
            }
            let author = text("author");
            let subcategory = text("subcategory");
            Some(Item {
                keys: title_keys(&title),
                author_key: squeeze(&author),
                sub_key: squeeze(&subcategory),
                title,
                author,
                dynasty: text("dynasty"),
                content,
                subcategory,
            })
        })
        .collect()
}

fn is_punct(c: char) -> bool {
    c.is_ascii_punctuation()
        || matches!(
            c,
            '，' | '。'
                | '！'
                | '？'
                | '、'
                | '；'
                | '：'
                | '“'
                | '”'
                | '‘'
                | '’'
                | '「'
                | '」'
                | '『'
                | '』'
                | '（'
                | '）'
                | '《'
                | '》'
                | '…'
                | '～'
                | '·'
                | '—'
        )
}

/// 归一化（全角转半角、去空白与标点、ASCII 小写）——只用于比对。
fn squeeze(s: &str) -> String {
    crate::asr::norm_for_cache(s)
        .chars()
        .filter(|c| !c.is_whitespace() && !is_punct(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

/// 标题候选键：完整标题 + `·` 前主标题 + `·` 后副标题（副标题 ≥3 字才收）。
fn title_keys(title: &str) -> Vec<String> {
    let full = squeeze(title);
    let mut keys = Vec::with_capacity(3);
    if full.chars().count() >= 2 {
        keys.push(full);
    }
    if let Some((main, rest)) = title.split_once('·') {
        let m = squeeze(main);
        if m.chars().count() >= 2 && !keys.contains(&m) {
            keys.push(m);
        }
        let s = squeeze(rest);
        if s.chars().count() >= 3 && !keys.contains(&s) {
            keys.push(s);
        }
    }
    keys
}

/// 标题命中：整句里含某篇标题（或主 / 副标题别名）就讲那一篇；
/// 多篇都命中按「完整标题 > 别名、长标题 > 短标题、作者吻合 > 不吻合」取胜。
fn by_title(text: &str, author: Option<&str>) -> Option<(Kind, &'static Item)> {
    let mut best: Option<(usize, Kind, &'static Item)> = None;
    let author_key = author.map(squeeze);
    for kind in ALL_KINDS {
        for it in kind.items() {
            for (i, key) in it.keys.iter().enumerate() {
                let n = key.chars().count();
                if n < 2 || !text.contains(key) {
                    continue;
                }
                // 先比命中长度（「赤壁怀古」压过唐诗《赤壁》），长度相同再比完整标题与作者吻合。
                let base = if i == 0 { 10 } else { 0 };
                let author_bonus = if author_key.as_deref() == Some(it.author_key.as_str()) {
                    50
                } else {
                    0
                };
                let score = n * 100 + base + author_bonus;
                if best.as_ref().is_none_or(|(bs, _, _)| score > *bs) {
                    best = Some((score, kind, it));
                }
            }
        }
    }
    best.map(|(_, kind, it)| (kind, it))
}

/// 作者命中：句子里出现语料库已知作者（≥2 字，跳过「佚名」），取最长匹配。
fn detect_author(text: &str) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for kind in ALL_KINDS {
        for it in kind.items() {
            let n = it.author_key.chars().count();
            if n < 2 || it.author == "佚名" || !text.contains(&it.author_key) {
                continue;
            }
            if best.as_ref().is_none_or(|(bn, _)| n > *bn) {
                best = Some((n, it.author.clone()));
            }
        }
    }
    best.map(|(_, a)| a)
}

/// 体裁同义词 → 语料 `subcategory`（「五绝」→ 五言绝句、「神话」→ 神话传说 等）。
const SUB_ALIASES: &[(&str, &str)] = &[
    ("五言绝句", "五言绝句"),
    ("五绝", "五言绝句"),
    ("七言绝句", "七言绝句"),
    ("七绝", "七言绝句"),
    ("五言律诗", "五言律诗"),
    ("五律", "五言律诗"),
    ("七言律诗", "七言律诗"),
    ("七律", "七言律诗"),
    ("五言古诗", "五言古诗"),
    ("五古", "五言古诗"),
    ("七言古诗", "七言古诗"),
    ("七古", "七言古诗"),
    ("成语故事", "成语故事"),
    ("民间故事", "民间故事"),
    ("神话传说", "神话传说"),
    ("神话", "神话传说"),
    ("童话", "童话"),
    ("寓言", "寓言"),
    ("摇篮曲", "摇篮曲"),
    ("绕口令", "绕口令"),
    ("数数歌", "数数歌"),
    ("手指游戏", "手指游戏"),
    ("传统童谣", "传统童谣"),
    ("自然认知", "自然认知"),
];

/// 体裁命中：语料 `subcategory` 原文或同义词出现在句子里，取最长匹配的规范全称。
fn detect_sub(text: &str) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    let mut consider = |needle: &str, canon: &str| {
        let n = squeeze(needle).chars().count();
        if n < 2 || !text.contains(&squeeze(needle)) {
            return;
        }
        if best
            .as_ref()
            .is_none_or(|(bn, _)| n > *bn)
        {
            best = Some((n, canon.to_string()));
        }
    };
    for kind in ALL_KINDS {
        for it in kind.items() {
            if it.sub_key.chars().count() >= 2 {
                consider(&it.subcategory, &it.subcategory);
            }
        }
    }
    for (needle, canon) in SUB_ALIASES {
        consider(needle, canon);
    }
    best.map(|(_, s)| s)
}

/// 类别命中：按「唐诗 → 宋词 → 儿歌 → 故事」顺序找第一个沾边的（「诗词」算唐诗，「故事」不会被「歌」抢）。
fn detect_kind(text: &str) -> Option<Kind> {
    ALL_KINDS
        .into_iter()
        .find(|k| k.triggers().iter().any(|t| text.contains(t)))
}

/// 体裁所属类别（用于没说「诗 / 词 / 故事」只说「五绝」「童话」时反推）。
fn kind_of_sub(sub: &str) -> Option<Kind> {
    ALL_KINDS
        .into_iter()
        .find(|k| k.items().iter().any(|it| it.subcategory == sub))
}

/// 作者所属类别（作者只跨一个类别时反推；跨类别返回 `None` 让过滤条件在全部类别里找）。
fn kind_of_author(author: &str) -> Option<Kind> {
    let mut hit: Option<Kind> = None;
    for kind in ALL_KINDS {
        if kind.items().iter().any(|it| it.author == author) {
            if hit.is_some() {
                return None;
            }
            hit = Some(kind);
        }
    }
    hit
}

fn to_piece(kind: Kind, it: &Item) -> Piece {
    Piece {
        kind,
        title: it.title.clone(),
        author: it.author.clone(),
        dynasty: it.dynasty.clone(),
        lines: it
            .content
            .split('\n')
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect(),
    }
}

impl Filter {
    fn matches(&self, kind: Kind, it: &Item) -> bool {
        if self.kind.is_some_and(|k| k != kind) {
            return false;
        }
        if self.author.as_ref().is_some_and(|a| it.author != *a) {
            return false;
        }
        if self.sub.as_ref().is_some_and(|s| it.subcategory != *s) {
            return false;
        }
        true
    }
}

/// 按收窄条件轮转取下一篇（取完从头再来）；没有命中返回 `None`。
fn pick_filtered(filter: &Filter) -> Option<Piece> {
    let mut hits: Vec<(Kind, &'static Item)> = Vec::new();
    for kind in ALL_KINDS {
        for it in kind.items() {
            if filter.matches(kind, it) {
                hits.push((kind, it));
            }
        }
    }
    if hits.is_empty() {
        return None;
    }
    let n = PICK.fetch_add(1, Ordering::Relaxed);
    let (kind, it) = hits[(n % hits.len() as u64) as usize];
    Some(to_piece(kind, it))
}

/// 「再来一首 / 换一个 / 下一首」这类续播说法。
fn wants_more(text: &str) -> bool {
    [
        "再来", "再背", "再讲", "再唱", "再念", "换首", "换一首", "换一个", "换个", "下一首", "下一个",
    ]
    .iter()
    .any(|w| text.contains(w))
}

/// 一句话决定「要不要背 / 唱 / 讲」。命中返回内容，不沾边返回 `None`（交回普通对话）。
pub fn answer(heard: &str) -> Option<Piece> {
    let text = squeeze(heard);
    if text.is_empty() {
        return None;
    }
    let author = detect_author(&text);
    let sub = detect_sub(&text);
    let kind = detect_kind(&text);

    // 1. 标题（含别名）优先；同时说了作者时由 by_title 加权到该作者那一篇。
    if let Some((hit_kind, it)) = by_title(&text, author.as_deref()) {
        let piece = to_piece(hit_kind, it);
        // 续播沿用这一篇的类别 + 作者（「静夜思」之后「再来一首」→ 李白另一首）。
        remember_last(Filter {
            kind: Some(hit_kind),
            author: (!it.author.trim().is_empty()).then(|| it.author.clone()),
            sub: None,
        });
        return Some(piece);
    }

    // 2. 说了类别 / 作者 / 体裁 → 按条件收窄并轮转。
    let explicit = kind.is_some() || author.is_some() || sub.is_some();
    if explicit {
        let filter = Filter {
            kind: kind
                .or_else(|| sub.as_deref().and_then(kind_of_sub))
                .or_else(|| author.as_deref().and_then(kind_of_author)),
            author,
            sub,
        };
        let piece = pick_filtered(&filter)?;
        remember_last(filter);
        return Some(piece);
    }

    // 3. 「再来一首 / 换一个」沿用上一次的类别 / 作者 / 体裁。
    if wants_more(&text) {
        let filter = last_lock().clone()?;
        return pick_filtered(&filter);
    }
    None
}

/// 朗读语速估算：约 240ms/字（与神经 TTS 语速同量级）。
const RECITE_CHAR_MS: u64 = 240;
/// 首包合成 / 起播余量（神经 TTS 首次合成约 0.5–1.5s）。
const RECITE_LEAD_MS: u64 = 1_200;
/// 最短静默窗口（与唤醒退出静音期同量级）。
const RECITE_MIN_WAIT_MS: u64 = 2_600;
/// 最长等待上限（最大故事 ~431 字 ≈ 105s，留余量）。
const RECITE_MAX_WAIT_MS: u64 = 120_000;

/// 估算外放 `chars` 字需要占住多久（首包余量 + 逐字时长，夹在最短 / 最长窗口之间）；
/// 朗读、唤醒应答、对话回复、错误兜底统一用这一口径让麦。
pub fn recite_wait_ms(chars: usize) -> u64 {
    (RECITE_LEAD_MS + chars as u64 * RECITE_CHAR_MS)
        .clamp(RECITE_MIN_WAIT_MS, RECITE_MAX_WAIT_MS)
}

/// 把一篇内容装成 `talk.recite` 事件（正文走 `lines` 数组，单行不被通知层的长度上限截断）。
pub fn recite_event(piece: &Piece, seq: u64) -> Value {
    serde_json::json!({
        "seq": seq,
        "kind": piece.kind.key(),
        "label": piece.kind.label(),
        "title": piece.title,
        "author": piece.author,
        "dynasty": piece.dynasty,
        "lines": piece.lines,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn item_of(p: &Piece) -> &'static Item {
        ALL_KINDS
            .into_iter()
            .flat_map(|k| k.items().iter())
            .find(|it| it.title == p.title)
            .expect("命中的篇目必须存在于语料")
    }

    #[test]
    fn corpus_parses_all_four_kinds() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        assert_eq!(Kind::Tangshi.items().len(), 100);
        assert_eq!(Kind::Songci.items().len(), 80);
        assert_eq!(Kind::Erge.items().len(), 60);
        assert_eq!(Kind::Gushi.items().len(), 60);
        for kind in ALL_KINDS {
            for it in kind.items() {
                assert!(!it.title.trim().is_empty(), "空标题");
                assert!(!it.content.trim().is_empty(), "空正文");
                // 单字标题（如「蝉」）不参与关键词匹配，避免误触；其余至少有一个匹配键。
                assert!(it.title.chars().count() < 2 || !it.keys.is_empty(), "标题至少有一个匹配键");
            }
        }
    }

    #[test]
    fn answer_by_kind_words() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        assert_eq!(answer("背首唐诗").map(|p| p.kind), Some(Kind::Tangshi));
        assert_eq!(answer("来一首古诗吧").map(|p| p.kind), Some(Kind::Tangshi));
        assert_eq!(answer("念首宋词").map(|p| p.kind), Some(Kind::Songci));
        assert_eq!(answer("唱个儿歌").map(|p| p.kind), Some(Kind::Erge));
        assert_eq!(answer("讲个故事").map(|p| p.kind), Some(Kind::Gushi));
        assert_eq!(answer("来个童话").map(|p| p.kind), Some(Kind::Gushi));
    }

    #[test]
    fn answer_by_title_wins() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let p = answer("背一下静夜思").expect("按标题命中");
        assert_eq!(p.title, "静夜思");
        assert_eq!(p.kind, Kind::Tangshi);
        assert!(!p.lines.is_empty());
        let s = answer("讲龟兔赛跑吧").expect("故事按标题命中");
        assert_eq!(s.title, "龟兔赛跑");
        assert_eq!(s.kind, Kind::Gushi);
    }

    #[test]
    fn title_alias_and_author_select_precisely() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        // R49：词牌主标题（`·` 前）与副标题别名都能点播。
        let a = answer("背首水调歌头").expect("主标题别名命中");
        assert!(a.title.starts_with("水调歌头"), "{}", a.title);
        assert_eq!(a.kind, Kind::Songci);
        let b = answer("讲一下赤壁怀古").expect("副标题别名命中");
        assert_eq!(b.title, "念奴娇·赤壁怀古");
        // 同名主标题多篇时，作者吻合者优先（「蝶恋花」有苏轼 / 柳永 / 晏殊三篇）。
        let c = answer("背苏轼的蝶恋花").expect("作者 + 别名命中");
        assert_eq!(c.author, "苏轼");
        assert!(c.title.starts_with("蝶恋花"));
        // 作者 + 类别收窄。
        let d = answer("背首李白的诗").expect("作者 + 类别");
        assert_eq!(d.kind, Kind::Tangshi);
        assert_eq!(d.author, "李白");
        let e = answer("念首苏轼的词").expect("作者 + 类别");
        assert_eq!(e.kind, Kind::Songci);
        assert_eq!(e.author, "苏轼");
    }

    #[test]
    fn subcategory_filters_and_infers_kind() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        // 只说体裁（「五绝」）也能反推出唐诗并按体裁收窄。
        assert_eq!(detect_sub("背首五绝").as_deref(), Some("五言绝句"));
        let a = answer("背首五绝").expect("体裁反推类别");
        assert_eq!(a.kind, Kind::Tangshi);
        assert_eq!(item_of(&a).subcategory, "五言绝句");
        let b = answer("背首七言律诗").expect("体裁全称");
        assert_eq!(b.kind, Kind::Tangshi);
        assert_eq!(item_of(&b).subcategory, "七言律诗");
        // 故事 / 儿歌体裁同义词。
        let c = answer("讲个寓言故事").expect("寓言");
        assert_eq!(c.kind, Kind::Gushi);
        assert_eq!(item_of(&c).subcategory, "寓言");
        let d = answer("唱首摇篮曲").expect("摇篮曲");
        assert_eq!(d.kind, Kind::Erge);
        assert_eq!(item_of(&d).subcategory, "摇篮曲");
    }

    #[test]
    fn follow_up_words_continue_last_request() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let first = answer("背首李白的诗").expect("先点播李白的诗");
        assert_eq!(first.author, "李白");
        let next = answer("再来一首").expect("再来一首沿用作者");
        assert_eq!(next.author, "李白");
        assert_ne!(next.title, first.title, "续播要换篇");
        let story = answer("讲个童话").expect("先点播童话");
        assert_eq!(item_of(&story).subcategory, "童话");
        let more = answer("换一个").expect("换一个沿用体裁");
        assert_eq!(more.kind, Kind::Gushi);
        assert_eq!(item_of(&more).subcategory, "童话");
        assert_ne!(more.title, story.title);
    }

    #[test]
    fn ordinary_chat_is_not_recite() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        assert!(answer("今天天气怎么样").is_none());
        assert!(answer("你好呀").is_none());
        assert!(answer("").is_none());
        assert!(answer("打开设置").is_none());
        assert!(detect_author(&squeeze("今天天气怎么样")).is_none());
        assert!(detect_sub(&squeeze("打开设置")).is_none());
    }

    #[test]
    fn picks_rotate_within_a_kind() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let a = answer("来首唐诗").expect("第一首");
        let b = answer("来首唐诗").expect("第二首");
        assert_ne!(a.title, b.title, "连续点播应换篇，不能老念同一首");
    }

    #[test]
    fn recite_wait_estimate_is_clamped() {
        assert_eq!(recite_wait_ms(1), RECITE_MIN_WAIT_MS, "短句也留足退出静音期");
        assert_eq!(recite_wait_ms(5), RECITE_MIN_WAIT_MS, "5 字应答仍走最短窗口");
        assert_eq!(recite_wait_ms(20), RECITE_LEAD_MS + 20 * RECITE_CHAR_MS);
        assert_eq!(recite_wait_ms(431), RECITE_LEAD_MS + 431 * RECITE_CHAR_MS);
        assert_eq!(recite_wait_ms(100_000), RECITE_MAX_WAIT_MS, "超长也不无限占麦");
    }

    #[test]
    fn recite_event_keeps_lines_untouched() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let p = Piece {
            kind: Kind::Gushi,
            title: "测试故事".into(),
            author: "".into(),
            dynasty: "".into(),
            lines: vec!["第一段。".into(), "第二段。".into()],
        };
        let ev = recite_event(&p, 7);
        assert_eq!(ev["seq"], 7);
        assert_eq!(ev["kind"], "gushi");
        assert_eq!(ev["label"], "故事");
        assert_eq!(ev["lines"].as_array().map(|a| a.len()), Some(2));
        assert_eq!(p.chars(), 8);
    }
}
