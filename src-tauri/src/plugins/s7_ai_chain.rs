//! S7 AI 链（规格 §4.10.1 / §7.5 / §7A.3 / §8.3 / WBS S7）。
//!
//! 三段能力，全部「契约优先 + 纯逻辑」，**不碰具体 IO / 网络 / 设备**：
//! - **S7-B 翻译/TTS provider 深化**：可替换 provider 链、前 2–3 句上下文、hint 区分
//!   歌词/字幕/普通文本、超时或语种对不支持自动降级、句级缓存；TTS 订阅
//!   `book:text_for_read` / 字幕朗读请求，语速/停顿/音色可调、系统语音兜底。
//! - **S7-C 双语字幕管线**：`Cue` → 译文对齐；任一 AI 失效只留原文、不阻塞播放；
//!   pill 几何数值冲突按 §7A.3 纠偏「以 §7.5 为准」且两套值都可审计。
//! - **S7-D 语音指令链**：ASR 文本 → 关键词归一化 → `CoreAction`/扩展动作；
//!   ASR 失效关闭语音指令但键盘/遥控可用；多 provider 并发按 `InputMode` + 元组
//!   仲裁取唯一。
//!
//! D0：内核不认识具体模型/厂商，全部经 seam 契约；密钥不落代码/日志（§8.3⑤）——
//! `CloudTranslateProvider` 的 `api_key` 是私有字段，绝不进入任何事件载荷或 Display。
//! 事件载荷统一含 `pluginId` / `time`（§8.3③），经 `to_payload()` 产出，是否 emit 由调用方决定。

use crate::kernel::device_profile::InputMode;
use crate::kernel::event_bus::EventBus;
use crate::kernel::input::action::{Action, CoreAction};
use crate::kernel::Storage;
use crate::seam::{Cue, Hint, TranslateCtx};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};

// ============================================================================
// S7-B · 翻译 provider 深化
// ============================================================================

/// 前 2–3 句上下文窗口（规格 §4.10.1「翻译输入单条文本 + 前 2–3 句上下文」）。
pub const CONTEXT_WINDOW: usize = 3;

/// 取最近 `CONTEXT_WINDOW` 句作为上下文；不足则取全部。
pub fn window_context(all: &[String]) -> &[String] {
    let n = all.len().min(CONTEXT_WINDOW);
    &all[all.len() - n..]
}

fn hint_str(h: Hint) -> &'static str {
    match h {
        Hint::Lyric => "lyric",
        Hint::Subtitle => "subtitle",
        Hint::Plain => "plain",
    }
}

/// 可替换的翻译 provider（D0）。`supports` 决定本轮是否参与；返回 `false` 与
/// `translate` 返回 `None` 都表示「降级 continue」，链不断、主播放不受影响（§8.3⑥）。
pub trait TranslateProvider {
    /// provider 身份，进入事件 `pluginId`。
    fn id(&self) -> &str;
    /// 语种对 / hint / 超时预算 → 是否参与本轮。
    fn supports(&self, ctx: &TranslateCtx, timeout_ms: u64) -> bool;
    /// 声明延迟（ms），用于确定性的「超时自动降级」验收。
    fn latency_ms(&self) -> u64 {
        0
    }
    /// 返回 `None` = 本轮产不出结果（引擎缺失/超时/不支持），链继续降级。
    fn translate(&self, text: &str, context: &[String], ctx: &TranslateCtx) -> Option<String>;
}

/// 本地词典 provider（离线兜底）。歌词不直译 → 交给下一 provider；字幕/普通文本查词典。
/// 本地词典 provider：词典正文唯一来源是 `plugins/acme.translate/dict.tsv`
/// （经 `plugins::translate::{lookup_en_zh, lookup_zh_en}` 查；此处不再内嵌第二份词表）。
pub struct LocalDictProvider {
    pairs: Vec<(String, String)>,
}

impl LocalDictProvider {
    pub fn new() -> Self {
        Self {
            pairs: vec![("en".into(), "zh".into()), ("zh".into(), "en".into())],
        }
    }
}

impl Default for LocalDictProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl TranslateProvider for LocalDictProvider {
    fn id(&self) -> &str {
        "com.acme.translate.local"
    }
    fn supports(&self, ctx: &TranslateCtx, timeout_ms: u64) -> bool {
        // 歌词需意译，本地词典不接（continue 到云端）。
        ctx.hint != Hint::Lyric
            && self
                .pairs
                .iter()
                .any(|(f, t)| *f == ctx.from && *t == ctx.to)
            && self.latency_ms() <= timeout_ms
    }
    fn translate(&self, text: &str, _context: &[String], ctx: &TranslateCtx) -> Option<String> {
        crate::plugins::translate::local_dictionary(text, ctx)
    }
}

/// 云端 provider：端点/密钥/译文表全部由配置注入。
/// - 未配置（无端点或无密钥）或引擎未就绪 → 不参与、`translate` 不伪造（返回 None）。
/// - `api_key` 私有：门禁会扫描所有 `to_payload()` 与 `Display` 确认密钥零命中。
pub struct CloudTranslateProvider {
    pub id: String,
    pub endpoint: String,
    api_key: Option<String>,
    pub supported_pairs: Vec<(String, String)>,
    pub latency_ms: u64,
    pub engine_ready: bool,
    /// 注入的确定性译文表（真实部署由壳体按 `network` 权限请求填充）。
    replies: HashMap<String, String>,
}

impl CloudTranslateProvider {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            id: "com.acme.translate.cloud".into(),
            endpoint: endpoint.into(),
            api_key: None,
            supported_pairs: vec![("en".into(), "zh".into())],
            latency_ms: 0,
            engine_ready: false,
            replies: HashMap::new(),
        }
    }
    /// 密钥来自配置注入；只暴露「是否存在」，绝不返回值。
    pub fn with_api_key(mut self, key: impl Into<String>) -> Self {
        self.api_key = Some(key.into());
        self
    }
    pub fn api_key_present(&self) -> bool {
        self.api_key.is_some()
    }
    pub fn with_latency(mut self, ms: u64) -> Self {
        self.latency_ms = ms;
        self
    }
    pub fn with_engine_ready(mut self, ready: bool) -> Self {
        self.engine_ready = ready;
        self
    }
    pub fn with_reply(mut self, src: impl Into<String>, dst: impl Into<String>) -> Self {
        self.replies.insert(src.into(), dst.into());
        self
    }
}

impl TranslateProvider for CloudTranslateProvider {
    fn id(&self) -> &str {
        &self.id
    }
    fn supports(&self, ctx: &TranslateCtx, timeout_ms: u64) -> bool {
        !self.endpoint.is_empty()
            && self.api_key_present()
            && self.engine_ready
            && self.latency_ms <= timeout_ms
            && self
                .supported_pairs
                .iter()
                .any(|(f, t)| *f == ctx.from && *t == ctx.to)
    }
    fn latency_ms(&self) -> u64 {
        self.latency_ms
    }
    fn translate(&self, text: &str, _context: &[String], _ctx: &TranslateCtx) -> Option<String> {
        self.replies.get(text).cloned()
    }
}

/// 一次翻译的结果。事件载荷含 `pluginId` / `time`；`attempts` 让降级链可审计，
/// 避免「全链失败只显示原文」和「真的翻译成功」在报告里长得一样。
#[derive(Debug, Clone, PartialEq)]
pub struct TranslationOutcome {
    pub plugin_id: String,
    pub time_ms: u64,
    pub text: String,
    pub translated: String,
    pub hint: String,
    /// 全链失败 → 只显示原文，不阻塞播放（§8.3⑥）。
    pub degraded: bool,
    pub from_cache: bool,
    pub attempts: Vec<String>,
}

impl TranslationOutcome {
    pub fn to_payload(&self) -> Value {
        json!({
            "pluginId": self.plugin_id,
            "time": self.time_ms,
            "text": self.text,
            "translated": self.translated,
            "hint": self.hint,
            "degraded": self.degraded,
            "fromCache": self.from_cache,
            "attempts": self.attempts,
        })
    }
    /// 是否真的产出了译文（degraded 不算）。
    pub fn has_translation(&self) -> bool {
        !self.degraded && self.translated != self.text
    }
}

/// 翻译链：句级缓存 → 依序尝试 provider（超时/不支持 continue 降级）→ 全失败只留原文。
pub struct TranslationChain {
    providers: Vec<Box<dyn TranslateProvider>>,
    pub timeout_ms: u64,
    memory_cache: HashMap<String, String>,
    pub cache_hits: u64,
}

impl TranslationChain {
    pub fn new(timeout_ms: u64) -> Self {
        Self {
            providers: Vec::new(),
            timeout_ms,
            memory_cache: HashMap::new(),
            cache_hits: 0,
        }
    }
    pub fn push(&mut self, p: Box<dyn TranslateProvider>) {
        self.providers.push(p);
    }
    pub fn provider_ids(&self) -> Vec<String> {
        self.providers.iter().map(|p| p.id().to_string()).collect()
    }

    fn cache_key(ctx: &TranslateCtx, text: &str) -> String {
        // 沿用 S3 头部版 `translate::cache_key` 的口径，保证缓存跨实现互通。
        crate::plugins::translate::cache_key(ctx, text)
    }

    /// `storage` 传 `None` 时只走内存缓存（纯逻辑可测）；传 `Some` 时持久化到
    /// 插件配置域（S3 头部版同款 `ns_get/ns_set`），跨实例命中。
    pub fn translate(
        &mut self,
        text: &str,
        context: &[String],
        ctx: &TranslateCtx,
        storage: Option<&Storage>,
        time_ms: u64,
    ) -> TranslationOutcome {
        let key = Self::cache_key(ctx, text);
        let hint = hint_str(ctx.hint).to_string();

        // ① 句级缓存（内存 → 持久化）。
        if let Some(v) = self.memory_cache.get(&key) {
            self.cache_hits += 1;
            return self.cached_outcome(text, v.clone(), hint, time_ms);
        }
        if let Some(s) = storage {
            if let Ok(Some(v)) = s.ns_get("com.acme.translate.s7", &key) {
                self.memory_cache.insert(key.clone(), v.clone());
                self.cache_hits += 1;
                return self.cached_outcome(text, v, hint, time_ms);
            }
        }

        // ② 依序尝试 provider，超时/不支持一律 continue，不中断。
        let window = window_context(context);
        let mut attempts = Vec::new();
        for p in &self.providers {
            if !p.supports(ctx, self.timeout_ms) {
                attempts.push(format!("skip:{}:unsupported-or-timeout", p.id()));
                continue;
            }
            match p.translate(text, window, ctx) {
                Some(v) if v != text => {
                    self.memory_cache.insert(key.clone(), v.clone());
                    if let Some(s) = storage {
                        let _ = s.ns_set("com.acme.translate.s7", &key, &v);
                    }
                    attempts.push(format!("hit:{}", p.id()));
                    return TranslationOutcome {
                        plugin_id: p.id().to_string(),
                        time_ms,
                        text: text.to_string(),
                        translated: v,
                        hint,
                        degraded: false,
                        from_cache: false,
                        attempts,
                    };
                }
                _ => attempts.push(format!("miss:{}:continue", p.id())),
            }
        }

        // ③ 全链失败：只显示原文，明确 degraded，不弹模态、不阻塞播放。
        attempts.push("exhausted:show-original".into());
        TranslationOutcome {
            plugin_id: "none".into(),
            time_ms,
            text: text.to_string(),
            translated: text.to_string(),
            hint,
            degraded: true,
            from_cache: false,
            attempts,
        }
    }

    fn cached_outcome(
        &self,
        text: &str,
        v: String,
        hint: String,
        time_ms: u64,
    ) -> TranslationOutcome {
        TranslationOutcome {
            plugin_id: "cache".into(),
            time_ms,
            text: text.to_string(),
            translated: v,
            hint,
            degraded: false,
            from_cache: true,
            attempts: vec!["hit:cache".into()],
        }
    }

    /// 把结果发到事件总线（`translate:result` 属低优，走独立 worker 队列）。
    pub fn emit(&self, bus: &EventBus, o: &TranslationOutcome) {
        bus.emit(&o.plugin_id, "translate:result", o.to_payload());
    }
}

// ============================================================================
// S7-B · TTS 深化
// ============================================================================

/// TTS 订阅的朗读主题（规格 §4.10.1）。
pub const TTS_READ_TOPICS: &[&str] = &["book:text_for_read", "subtitle:speak", "tts:read_request"];

/// 一条朗读指令：语速 / 停顿 / 音色可调，载荷含 pluginId / time。
#[derive(Debug, Clone, PartialEq)]
pub struct TtsDirective {
    pub topic: String,
    pub text: String,
    pub rate: f32,
    pub pause_ms: u32,
    pub voice: String,
    pub plugin_id: String,
    pub time_ms: u64,
}

impl TtsDirective {
    pub fn to_payload(&self) -> Value {
        json!({
            "pluginId": self.plugin_id,
            "time": self.time_ms,
            "topic": self.topic,
            "text": self.text,
            "rate": self.rate,
            "pauseMs": self.pause_ms,
            "voice": self.voice,
        })
    }
}

/// TTS 控制器：只接受订阅主题、参数钳制、本地引擎不可用时降级到系统语音兜底。
pub struct TtsController {
    pub rate: f32,
    pub pause_ms: u32,
    pub voice: String,
    pub local_available: bool,
    queue: VecDeque<TtsDirective>,
}

impl TtsController {
    pub fn new() -> Self {
        Self {
            rate: 1.0,
            pause_ms: 0,
            voice: "default".into(),
            local_available: true,
            queue: VecDeque::new(),
        }
    }
    pub fn set_rate(&mut self, rate: f32) {
        self.rate = rate.clamp(0.5, 3.0);
    }
    /// 停顿上限 5000ms，防误配把播放拖死。
    pub fn set_pause_ms(&mut self, ms: u32) {
        self.pause_ms = ms.min(5000);
    }
    pub fn set_voice(&mut self, voice: impl Into<String>) {
        self.voice = voice.into();
    }
    pub fn set_local_available(&mut self, ok: bool) {
        self.local_available = ok;
    }
    /// 系统语音兜底：本地引擎不可用即启用。
    pub fn engine(&self) -> &'static str {
        if self.local_available {
            "local"
        } else {
            "system"
        }
    }
    /// 订阅分发：非订阅主题返回 `None`（不误触发），订阅主题入队并返回指令。
    pub fn subscribe(
        &mut self,
        topic: &str,
        text: &str,
        plugin_id: &str,
        time_ms: u64,
    ) -> Option<TtsDirective> {
        if !TTS_READ_TOPICS.contains(&topic) || text.trim().is_empty() {
            return None;
        }
        let d = TtsDirective {
            topic: topic.to_string(),
            text: text.to_string(),
            rate: self.rate,
            pause_ms: self.pause_ms,
            voice: self.voice.clone(),
            plugin_id: plugin_id.to_string(),
            time_ms,
        };
        self.queue.push_back(d.clone());
        Some(d)
    }
    pub fn pending(&self) -> usize {
        self.queue.len()
    }
    pub fn tick(&mut self) -> Option<TtsDirective> {
        self.queue.pop_front()
    }
}

impl Default for TtsController {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// S7-C · 双语字幕管线
// ============================================================================

/// 双语字幕条目：`translated=None` = AI 失效，只显示原文（§8.3②/⑥）。
#[derive(Debug, Clone, PartialEq)]
pub struct BilingualCue {
    pub start_ms: i64,
    pub end_ms: i64,
    pub original: String,
    pub translated: Option<String>,
    pub plugin_id: String,
    pub time_ms: u64,
}

impl BilingualCue {
    pub fn to_payload(&self) -> Value {
        json!({
            "pluginId": self.plugin_id,
            "time": self.time_ms,
            "startMs": self.start_ms,
            "endMs": self.end_ms,
            "original": self.original,
            "translated": self.translated,
            "hasTranslation": self.translated.is_some(),
        })
    }
}

/// pill 几何。规格存在两处数值：§7A.3 #7（17/14px·黑70%·r4·距底84）与 §7.5
/// （26px@1080p·r6·≤60%洞宽·距控制条≥8）。§858 明确「数值冲突以 §7.5 为准」，
/// 因此两套值都保留供审计，`effective()` 只返回权威值。
#[derive(Debug, Clone, PartialEq)]
pub struct PillGeometry {
    pub legacy_7a3: Value,
    pub authoritative_7_5: Value,
}

pub fn pill_geometry() -> PillGeometry {
    PillGeometry {
        legacy_7a3: json!({
            "source": "§7A.3 #7 (superseded)",
            "originalPx": 17, "translatedPx": 14,
            "background": "rgba(0,0,0,.70)", "radius": 4, "bottom": 84,
        }),
        authoritative_7_5: json!({
            "source": "§7.5 (authoritative per §858)",
            "sizePxAt1080": 26, "radius": 6,
            "maxWidthPct": 60, "gapToControlsPx": 8,
            "brightBg": "rgba(0,0,0,.88)", "darkBg": "rgba(0,0,0,.64)",
            "padding": "12x8", "maxLines": 2,
        }),
    }
}

impl PillGeometry {
    pub fn effective(&self) -> &Value {
        &self.authoritative_7_5
    }
}

/// 把 `Cue` 逐条翻译成双语音轨：保持原时间轴对齐，前 2–3 句作为上下文传入。
/// 任一 AI 失效（链 degraded）只留原文，`translated=None`，绝不阻塞播放。
pub fn build_bilingual(
    cues: &[Cue],
    chain: &mut TranslationChain,
    ctx: &TranslateCtx,
    storage: Option<&Storage>,
    time_ms: u64,
) -> Vec<BilingualCue> {
    let mut history: Vec<String> = Vec::new();
    let mut out = Vec::with_capacity(cues.len());
    for cue in cues {
        let o = chain.translate(&cue.text, &history, ctx, storage, time_ms);
        let translated = if o.has_translation() {
            Some(o.translated.clone())
        } else {
            None
        };
        out.push(BilingualCue {
            start_ms: cue.start_ms,
            end_ms: cue.end_ms,
            original: cue.text.clone(),
            translated,
            plugin_id: o.plugin_id.clone(),
            time_ms,
        });
        history.push(cue.text.clone());
    }
    out
}

// ============================================================================
// S7-D · 语音指令链
// ============================================================================

/// 语音指令归一化结果。
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceIntent {
    pub text: String,
    pub action: Action,
    pub plugin_id: String,
    pub time_ms: u64,
}

impl VoiceIntent {
    pub fn to_payload(&self) -> Value {
        json!({
            "pluginId": self.plugin_id,
            "time": self.time_ms,
            "text": self.text,
            "action": self.action.as_id(),
        })
    }
}

/// ASR 文本 → 关键词/动作归一化。返回 `None` = 无法识别成动作（不猜、不误触发）。
/// 播放/暂停/全屏是扩展动作（§702 `x.fluxhub.player.*`），经 `Action::parse` 校验命名空间。
///
/// 匹配策略很关键：复合命令词按**长度降序** `contains` 匹配，纯方向词（上/下/左/右
/// 及其英文）只在**整句相等**时才匹配。否则「下一个」会被短词「下」抢先命中成
/// `NavDown`，"volume up" 会因含 "up" 被误判成 `NavUp`——短关键词 `contains` 的
/// 经典误伤。长词优先让「下一频道 / 音量加」这类具体指令压过方向单字。
pub fn normalize_voice(text: &str) -> Option<Action> {
    let s: String = text
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && !"请帮我，。！,.!?：:\"'`".contains(*c))
        .collect();
    if s.is_empty() {
        return None;
    }

    // P3c R5 / D11：语音检索（纯本地规则，零出网、不自动起播）。
    // R47 分两层：带「时间轴」字样的整句仍检索时间轴；通用「搜索 / 查找 / 帮我找 …」且除触发词外
    // 还带关键词的整句落到顶栏全局搜索 `x.fluxhub.search`（频道 / 收藏 / 播放列表 / 节目单 /
    // 点播 / 插件 / 设置项）。关键词抽取在前端做，两处触发词表逐字对齐。
    // 必须排在复合词表之前：旧表把「搜索」映射成 VoiceTrigger（只喊触发词时仍是它）。
    const TIMELINE_SEARCH_TRIGGERS: &[&str] = &[
        "时间轴里找", "时间轴检索", "时间轴搜索", "检索时间轴", "搜索时间轴",
    ];
    const SEARCH_TRIGGERS: &[&str] = &[
        "搜索一下", "查找一下", "帮我找", "帮我搜", "检索", "查找", "搜一下", "搜一搜",
        "找一下", "找找", "查一下", "搜索", "搜",
    ];
    const SEARCH_STOP_WORDS: &[&str] = &[
        "能不能", "可以", "想要", "帮我", "请", "一下", "时间轴", "里面", "有没有", "关于", "语音",
        "看看", "的", "里", "中", "吧", "呢", "啊", "找", "搜", "查",
    ];
    let search_keyword = |triggers: &[&str]| -> String {
        let mut rest = s.clone();
        for k in triggers {
            rest = rest.replace(k, "");
        }
        for w in SEARCH_STOP_WORDS {
            rest = rest.replace(w, "");
        }
        rest
    };
    if TIMELINE_SEARCH_TRIGGERS.iter().any(|k| s.contains(k))
        && !search_keyword(TIMELINE_SEARCH_TRIGGERS).is_empty()
    {
        return Action::parse("x.fluxhub.chrono.search").ok();
    }
    if SEARCH_TRIGGERS.iter().any(|k| s.contains(k))
        && !search_keyword(SEARCH_TRIGGERS).is_empty()
    {
        return Action::parse("x.fluxhub.search").ok();
    }

    // 复合命令词（≥2 字）：contains 匹配，按长度降序，具体指令优先。
    let compound: &[(&str, CoreAction)] = &[
        ("确认", CoreAction::Confirm),
        ("确定", CoreAction::Confirm),
        ("confirm", CoreAction::Confirm),
        ("返回", CoreAction::Back),
        ("后退", CoreAction::Back),
        ("back", CoreAction::Back),
        ("菜单", CoreAction::Menu),
        ("menu", CoreAction::Menu),
        ("主页", CoreAction::Home),
        ("首页", CoreAction::Home),
        ("home", CoreAction::Home),
        ("下一页", CoreAction::PageNext),
        ("下一个", CoreAction::PageNext),
        ("下一频道", CoreAction::PageNext),
        ("page_next", CoreAction::PageNext),
        ("next", CoreAction::PageNext),
        ("上一页", CoreAction::PagePrev),
        ("上一个", CoreAction::PagePrev),
        ("上一频道", CoreAction::PagePrev),
        ("page_prev", CoreAction::PagePrev),
        ("previous", CoreAction::PagePrev),
        ("大声", CoreAction::VolumeUp),
        ("音量加", CoreAction::VolumeUp),
        ("音量+", CoreAction::VolumeUp),
        ("volumeup", CoreAction::VolumeUp),
        ("vol_up", CoreAction::VolumeUp),
        ("小声", CoreAction::VolumeDown),
        ("音量减", CoreAction::VolumeDown),
        ("音量-", CoreAction::VolumeDown),
        ("volumedown", CoreAction::VolumeDown),
        ("vol_down", CoreAction::VolumeDown),
        ("语音", CoreAction::VoiceTrigger),
        ("搜索", CoreAction::VoiceTrigger),
        ("voice", CoreAction::VoiceTrigger),
        ("重置焦点", CoreAction::FocusReset),
        ("focus_reset", CoreAction::FocusReset),
    ];
    let mut pairs: Vec<(&str, CoreAction)> = compound.to_vec();
    pairs.sort_by(|a, b| b.0.chars().count().cmp(&a.0.chars().count()));
    for (kw, action) in &pairs {
        if s.contains(kw) {
            return Some(Action::Core(*action));
        }
    }

    // 扩展动作 → 已注册命名空间（不直改本地字段）。中文词 contains，
    // 英文单词要求整句相等，避免 "display" 因含 "play" 误触发播放。
    if ["播放", "暂停", "继续"].iter().any(|k| s.contains(k))
        || matches!(s.as_str(), "play" | "pause" | "resume")
    {
        return Action::parse("x.fluxhub.player.play_pause").ok();
    }
    if ["全屏", "fullscreen", "full_screen"]
        .iter()
        .any(|k| s.contains(k))
    {
        return Action::parse("x.fluxhub.player.fullscreen").ok();
    }

    // 纯方向词：仅整句相等，杜绝「下一个 → NavDown」这类前缀误伤。
    match s.as_str() {
        "上" | "向上" | "up" => Some(Action::Core(CoreAction::NavUp)),
        "下" | "向下" | "down" => Some(Action::Core(CoreAction::NavDown)),
        "左" | "向左" | "left" => Some(Action::Core(CoreAction::NavLeft)),
        "右" | "向右" | "right" => Some(Action::Core(CoreAction::NavRight)),
        "ok" => Some(Action::Core(CoreAction::Confirm)),
        _ => None,
    }
}

/// ASR 失效时的优雅降级结果：明确「语音指令已关闭」，键盘/遥控仍可用（§8.3②）。
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceDegraded {
    pub reason: String,
    pub voice_disabled: bool,
    pub keyboard_remote_available: bool,
}

/// 语音路由：ASR 不可用 → 关闭语音指令但不阻断其它输入；正常 → 归一化成动作。
pub struct VoiceRouter {
    pub asr_available: bool,
    pub mode: InputMode,
}

impl VoiceRouter {
    pub fn new(asr_available: bool, mode: InputMode) -> Self {
        Self {
            asr_available,
            mode,
        }
    }
    pub fn route(
        &self,
        text: &str,
        plugin_id: &str,
        time_ms: u64,
    ) -> Result<VoiceIntent, VoiceDegraded> {
        if !self.asr_available {
            return Err(VoiceDegraded {
                reason: "asr engine unavailable".into(),
                voice_disabled: true,
                keyboard_remote_available: true,
            });
        }
        match normalize_voice(text) {
            Some(action) => Ok(VoiceIntent {
                text: text.to_string(),
                action,
                plugin_id: plugin_id.to_string(),
                time_ms,
            }),
            None => Err(VoiceDegraded {
                reason: "unrecognized command".into(),
                voice_disabled: false,
                keyboard_remote_available: true,
            }),
        }
    }
}

/// 多 provider 并发候选（§8.3③）：同一请求只允许一条结果事件。
#[derive(Debug, Clone, PartialEq)]
pub struct AsrCandidate {
    pub plugin_id: String,
    pub text: String,
    pub confidence: u32,
    pub time_ms: u64,
    pub input_mode: InputMode,
}

/// 仲裁：先按 `InputMode`（`All` 匹配任意具体模式）过滤，再按
/// `(confidence ↓, time ↑, plugin_id ↑)` 取唯一胜出者；并列时 `plugin_id` 字典序兜底，
/// 保证确定性唯一，不会出现「两 provider 都发结果」。
pub fn arbitrate(candidates: &[AsrCandidate], mode: InputMode) -> Option<usize> {
    let mut indexed: Vec<(usize, &AsrCandidate)> = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            c.input_mode.matches(mode) || mode == InputMode::All || c.input_mode == InputMode::All
        })
        .collect();
    if indexed.is_empty() {
        return None;
    }
    indexed.sort_by(|(ia, a), (ib, b)| {
        b.confidence
            .cmp(&a.confidence)
            .then(a.time_ms.cmp(&b.time_ms))
            .then(a.plugin_id.cmp(&b.plugin_id))
            .then(ia.cmp(ib))
    });
    Some(indexed[0].0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> TranslateCtx {
        TranslateCtx {
            from: "en".into(),
            to: "zh".into(),
            hint: Hint::Subtitle,
        }
    }

    // ---- S7-B 翻译 ----
    #[test]
    fn context_window_caps_at_three() {
        let all: Vec<String> = (1..=6).map(|i| format!("s{i}")).collect();
        assert_eq!(window_context(&all), &["s4", "s5", "s6"]);
        assert!(window_context(&[]).is_empty());
    }

    #[test]
    fn chain_degrades_and_hits_cache() {
        let mut chain = TranslationChain::new(800);
        chain.push(Box::new(LocalDictProvider::new()));
        let o1 = chain.translate("hello", &[], &ctx(), None, 100);
        assert_eq!(o1.translated, "你好");
        assert!(!o1.degraded);
        assert_eq!(o1.plugin_id, "com.acme.translate.local");
        // 第二次命中句级缓存
        let o2 = chain.translate("hello", &[], &ctx(), None, 101);
        assert!(o2.from_cache);
        assert_eq!(chain.cache_hits, 1);
        // 未知词 → 全链失败，只显示原文
        let o3 = chain.translate("unknown-phrase", &[], &ctx(), None, 102);
        assert!(o3.degraded);
        assert_eq!(o3.translated, "unknown-phrase");
        assert!(!o3.to_payload().get("pluginId").is_none());
    }

    #[test]
    fn unsupported_pair_and_timeout_continue() {
        let mut chain = TranslationChain::new(50);
        // 云端延迟 200ms > 50ms 预算 → 超时自动降级
        chain.push(Box::new(
            CloudTranslateProvider::new("https://example.invalid")
                .with_api_key("SECRET-DO-NOT-LEAK")
                .with_engine_ready(true)
                .with_latency(200),
        ));
        chain.push(Box::new(LocalDictProvider::new()));
        let o = chain.translate("hello", &[], &ctx(), None, 100);
        assert!(
            o.attempts.iter().any(|a| a.contains("skip")),
            "超时 provider 必须被跳过"
        );
        assert_eq!(o.translated, "你好", "降级到本地词典");

        let fr = TranslateCtx {
            from: "fr".into(),
            to: "zh".into(),
            hint: Hint::Plain,
        };
        let o2 = chain.translate("bonjour", &[], &fr, None, 101);
        assert!(o2.degraded, "语种对不支持 → 全链降级只留原文");
    }

    #[test]
    fn hint_lyric_skips_local_dict() {
        let mut chain = TranslationChain::new(800);
        chain.push(Box::new(LocalDictProvider::new()));
        let lyric = TranslateCtx {
            from: "en".into(),
            to: "zh".into(),
            hint: Hint::Lyric,
        };
        let o = chain.translate("hello", &[], &lyric, None, 1);
        assert!(o
            .attempts
            .iter()
            .any(|a| a.contains("unsupported-or-timeout")));
        assert!(o.degraded, "歌词本地不直译且无云端 → 只留原文");
    }

    #[test]
    fn api_key_never_leaks_into_payload() {
        let secret = "sk-THIS-MUST-NOT-APPEAR-9f3a";
        let cloud = CloudTranslateProvider::new("https://api.example.invalid")
            .with_api_key(secret)
            .with_engine_ready(true)
            .with_reply("hello", "你好（云）");
        assert!(cloud.api_key_present());
        let mut chain = TranslationChain::new(800);
        chain.push(Box::new(cloud));
        let o = chain.translate("hello", &[], &ctx(), None, 7);
        let payload = o.to_payload().to_string();
        assert!(!payload.contains(secret), "密钥不得进入事件载荷");
        assert_eq!(o.translated, "你好（云）");
    }

    // ---- S7-B TTS ----
    #[test]
    fn tts_subscribes_only_known_topics_and_clamps() {
        let mut t = TtsController::new();
        t.set_rate(9.0);
        t.set_pause_ms(99999);
        assert!(t.rate <= 3.0);
        assert_eq!(t.pause_ms, 5000);
        assert!(
            t.subscribe("player:volume", "x", "p", 1).is_none(),
            "非订阅主题不误触发"
        );
        let d = t
            .subscribe("book:text_for_read", "第一段", "com.acme.tts", 2)
            .unwrap();
        assert_eq!(d.pause_ms, 5000);
        assert!(d.to_payload().get("pluginId").is_some());
        assert_eq!(t.pending(), 1);
        assert!(t.tick().is_some());
        t.set_local_available(false);
        assert_eq!(t.engine(), "system", "本地不可用 → 系统语音兜底");
    }

    // ---- S7-C 双语字幕 ----
    #[test]
    fn bilingual_aligns_and_degrades_gracefully() {
        let cues = vec![
            Cue {
                start_ms: 1000,
                end_ms: 3000,
                text: "hello".into(),
            },
            Cue {
                start_ms: 3000,
                end_ms: 5000,
                text: "mystery".into(),
            },
        ];
        let mut chain = TranslationChain::new(800);
        chain.push(Box::new(LocalDictProvider::new()));
        let b = build_bilingual(&cues, &mut chain, &ctx(), None, 42);
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].start_ms, 1000, "时间轴对齐");
        assert_eq!(b[0].translated.as_deref(), Some("你好"));
        assert!(b[1].translated.is_none(), "AI 失效只显示原文");
        assert_eq!(b[1].original, "mystery");
        assert!(b[1].to_payload()["hasTranslation"] == false);
    }

    #[test]
    fn pill_geometry_uses_authoritative_7_5() {
        let g = pill_geometry();
        // 冲突纠偏：effective() 必须是 §7.5 权威值，而不是被作废的 §7A.3
        assert_eq!(g.effective()["radius"], 6);
        assert_eq!(g.effective()["maxWidthPct"], 60);
        assert_eq!(g.legacy_7a3["radius"], 4, "旧值保留供审计但不生效");
    }

    // ---- S7-D 语音指令 ----
    #[test]
    fn voice_normalizes_keywords_and_ext_actions() {
        assert_eq!(
            normalize_voice("请 音量加 一点"),
            Some(Action::Core(CoreAction::VolumeUp))
        );
        assert_eq!(
            normalize_voice("返回"),
            Some(Action::Core(CoreAction::Back))
        );
        assert_eq!(
            normalize_voice("播放"),
            Action::parse("x.fluxhub.player.play_pause").ok()
        );
        assert!(normalize_voice("嗯……这个嘛").is_none(), "无法识别不猜");
    }

    #[test]
    fn voice_search_rule_splits_global_and_timeline() {
        let chrono = Action::parse("x.fluxhub.chrono.search").ok();
        let global = Action::parse("x.fluxhub.search").ok();
        assert_eq!(normalize_voice("搜索 CCTV"), global, "通用「搜索 关键词」走全局搜索");
        assert_eq!(normalize_voice("查找 新闻"), global);
        assert_eq!(normalize_voice("帮我搜一下 电影"), global);
        assert_eq!(normalize_voice("时间轴里找 纪录片"), chrono, "带「时间轴」的整句仍检索时间轴");
        assert_eq!(normalize_voice("时间轴搜索 电影"), chrono);
        assert_eq!(
            normalize_voice("搜索"),
            Some(Action::Core(CoreAction::VoiceTrigger)),
            "只喊触发词、没有关键词时保持原语音触发语义"
        );
        assert_eq!(
            normalize_voice("语音搜索"),
            Some(Action::Core(CoreAction::VoiceTrigger)),
            "「语音搜索」整句仍按语音触发，不误判成检索"
        );
    }

    #[test]
    fn asr_unavailable_disables_voice_but_keeps_keyboard() {
        let ok = VoiceRouter::new(true, InputMode::Remote);
        assert!(ok.route("下一个", "com.acme.asr", 1).is_ok());
        let down = VoiceRouter::new(false, InputMode::Remote);
        let err = down.route("下一个", "com.acme.asr", 2).unwrap_err();
        assert!(err.voice_disabled);
        assert!(err.keyboard_remote_available, "键盘/遥控仍可用");
    }

    #[test]
    fn concurrent_providers_arbitrate_to_single_winner() {
        let c = vec![
            AsrCandidate {
                plugin_id: "com.acme.asr.a".into(),
                text: "播放".into(),
                confidence: 70,
                time_ms: 10,
                input_mode: InputMode::Remote,
            },
            AsrCandidate {
                plugin_id: "com.acme.asr.b".into(),
                text: "播放".into(),
                confidence: 90,
                time_ms: 12,
                input_mode: InputMode::Remote,
            },
            AsrCandidate {
                plugin_id: "com.acme.asr.win".into(),
                text: "暂停".into(),
                confidence: 90,
                time_ms: 11,
                input_mode: InputMode::Remote,
            },
        ];
        let w = arbitrate(&c, InputMode::Remote).unwrap();
        assert_eq!(
            c[w].plugin_id, "com.acme.asr.win",
            "同置信度下 time 早者胜出且唯一"
        );
        assert!(
            arbitrate(&c, InputMode::AirMouse).is_none(),
            "不匹配 inputMode 全过滤"
        );
    }
}
