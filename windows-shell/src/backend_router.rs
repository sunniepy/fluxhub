//! 批 2：在线 + 本地双通道统一调度层（设计 §9.2 / §9.3，原型 7.16 `round6_dual.py`）。
//!
//! 前置改造已由 0.6.55（批 1.5）落地：`net_transport::post_json_deadline` 提供应用层
//! deadline 与结构化 `HttpError`，`translate_online::*_timed` 提供可配超时入口，
//! 因此本层可以按错误类型表达「仅超时重试 / 连接层立即熔断 / 429 计数熔断」。
//!
//! 规则（§9.2）：
//! 1. 缓存优先：两通道共享一个 LRU 缓存池，键含 provider/model/endpoint/backend 名，不串译文；
//! 2. 场景路由：live → 本地优先，movie → 在线优先，auto/local/online 可强制；
//! 3. 互为兜底：auto 才回退，双失败 `degraded` 保留原文，不伪造译文；
//! 4. 代次隔离：`gen != current_gen` 的在途响应丢弃且不写缓存；
//! 5. 部分成功：空串/纯空白原样保留、不送后端、不占缓存；逐句回填，一条失败不作废整批；
//! 6. F7：本机连接被拒约 2.0s 才失败 → 重试只对超时、连接层立即熔断、后台异步 `/health` 探活。
//!
//! 业务层（`bilingual.rs` / 未来的 `live_bilingual.rs`）不感知后端：只调 `route_batch`。
//!
//! 批 2.5 收口（F11/F13/F14）：gen 改为可注入的 `Arc<AtomicU64>`，生产实例统一用
//! `live_state::live_gen()`；在途上限归 `HttpError::Busy`（不重试/不熔断）；缓存通过
//! `cache_lookup`/`cache_store` 对外单主，淘汰 `asr::TR_CACHE`。

use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use crate::net_transport::HttpError;
use crate::translate_online::{self, CloudCfg, TranslateError};
use fluxhub::shell::host_api::{self, HostShell};

/// 场景：直播低延迟优先 / 电影质量优先。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scene {
    Live,
    Movie,
}

impl Scene {
    pub fn parse(s: &str) -> Scene {
        if s.eq_ignore_ascii_case("movie") || s == "file" || s == "offline" {
            Scene::Movie
        } else {
            Scene::Live
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Scene::Live => "live",
            Scene::Movie => "movie",
        }
    }
}

/// 后端选择：auto 才允许互为兜底；force 模式下失败直接 degraded。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Auto,
    Local,
    Online,
}

impl Choice {
    pub fn parse(s: &str) -> Choice {
        match s.to_ascii_lowercase().as_str() {
            "local" => Choice::Local,
            "online" => Choice::Online,
            _ => Choice::Auto,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Choice::Auto => "auto",
            Choice::Local => "local",
            Choice::Online => "online",
        }
    }
}

/// 后端抽象（§9.3）：本地/在线都实现同一份 `translate(req, deadline)`。
pub trait Backend: Send + Sync {
    fn name(&self) -> &str;
    /// 返回配置快照：在线后端支持运行时热更新（设置页保存 Key 后无需重启），
    /// 因此不能把内部引用借出去（`HttpBackend` 用 `RwLock` 包配置）。
    fn cfg(&self) -> CloudCfg;
    /// 覆盖配置快照（在线后端热刷新用，见 `Router::swap_online_cfg`）。
    /// 默认忽略：本地通道的配置由构造决定，不需要运行时改。
    fn set_cfg(&self, _cfg: CloudCfg) {}
    fn translate(
        &self,
        texts: &[String],
        from: &str,
        to: &str,
        timeout_ms: u32,
    ) -> Result<Vec<String>, TranslateError>;

    /// P1 / aux 固定口：AI 辅助单轮推理（EPG 整理 / 增量摘要 / 语音语义），
    /// `system` + `user` 两条消息、`temperature=0`，返回**原始 JSON 回复**——
    /// 解析仍归调用方（`ai_derived::parse_content`），本层不解释内容。
    /// 走 `TASK_AI_AUX` 桶，与译文（`mt` 桶）互不挤占；错误语义与 `translate` 一致。
    fn infer_aux(&self, system: &str, user: &str, timeout_ms: u32)
        -> Result<String, TranslateError>;

    /// 用显式配置覆盖自身配置的 aux 调用：候选 C 语音语义兜底允许用户自配本机回环
    /// 指令模型（端口 / 模型可能与调度层本地通道不同）。默认实现忽略覆盖直接走
    /// `infer_aux`，假后端只需实现上面那个口。
    fn infer_aux_with_cfg(
        &self,
        _cfg: &CloudCfg,
        system: &str,
        user: &str,
        timeout_ms: u32,
    ) -> Result<String, TranslateError> {
        self.infer_aux(system, user, timeout_ms)
    }
}

/// 真实后端：OpenAI 兼容 `/v1/chat/completions`，复用 0.6.55 的可配超时入口。
/// 单句直走单句接口（F1：Hy-MT3 收到长度 1 的数组会回裸译文）；多句走批量。
#[derive(Debug)]
pub struct HttpBackend {
    pub name: String,
    /// 允许运行期热更新（在线 Key/端点/model 保存后即时生效）；`cfg()` 给出克隆快照。
    cfg: RwLock<CloudCfg>,
}

impl Clone for HttpBackend {
    fn clone(&self) -> Self {
        HttpBackend {
            name: self.name.clone(),
            cfg: RwLock::new(self.cfg()),
        }
    }
}

impl HttpBackend {
    pub fn new(name: &str, cfg: CloudCfg) -> Self {
        HttpBackend {
            name: name.to_string(),
            cfg: RwLock::new(cfg),
        }
    }

    /// 热更新配置（在线后端）：只换配置，不换后端名——缓存键含 endpoint/model，旧译文不会误命中。
    pub fn update_cfg(&self, cfg: CloudCfg) {
        *self.cfg.write().unwrap_or_else(|p| p.into_inner()) = cfg;
    }

    /// aux 推理（迁移自 `ai_derived`）：body 与迁移前逐字一致（`model` / `temperature=0` /
    /// `system`+`user`），**不复制第二套 SSRF / 门禁 / 记账**：
    /// 传输、SSRF 逐跳校验、日账扣减都在 `net_transport::post_json_deadline_task` 里，
    /// 这里只贴一份 OpenAI 兼容 body 并指定 `ai_aux` 桶（不占 `mt` 桶）。
    /// 出网前的云端开关闸与 `translate` 同一处（P0-1），本机回环 `allow_private=true` 不受影响。
    fn aux_http(
        cfg: &CloudCfg,
        system: &str,
        user: &str,
        timeout_ms: u32,
    ) -> Result<String, TranslateError> {
        if !crate::ai_guard::outbound_allowed(&cfg.endpoint, cfg.allow_private) {
            return Err(HttpError::Other(
                crate::ai_guard::ERR_CLOUD_DISABLED.into(),
            ));
        }
        let body = json!({
            "model": cfg.model,
            "temperature": 0,
            "messages": [
                { "role": "system", "content": system },
                { "role": "user", "content": user },
            ]
        })
        .to_string();
        let bearer = if cfg.api_key.is_empty() {
            None
        } else {
            Some(cfg.api_key.as_str())
        };
        crate::net_transport::post_json_deadline_task(
            &cfg.endpoint,
            bearer,
            Some(&body),
            AUX_USER_AGENT,
            cfg.allow_private,
            MAX_AUX_REPLY_BYTES,
            timeout_ms.max(1000),
            crate::net_transport::TASK_AI_AUX,
        )
    }
}

impl Backend for HttpBackend {
    fn name(&self) -> &str {
        &self.name
    }
    fn cfg(&self) -> CloudCfg {
        self.cfg.read().unwrap_or_else(|p| p.into_inner()).clone()
    }
    fn set_cfg(&self, cfg: CloudCfg) {
        self.update_cfg(cfg);
    }
    fn translate(
        &self,
        texts: &[String],
        from: &str,
        to: &str,
        timeout_ms: u32,
    ) -> Result<Vec<String>, TranslateError> {
        let cfg = self.cfg();
        // P0-1：在线后端（含 `online_fallback_cfg`）出网前必过云端开关；
        // 本地回环后端 allow_private=true，不受影响。
        if !crate::ai_guard::outbound_allowed(&cfg.endpoint, cfg.allow_private) {
            return Err(HttpError::Other("cloud-ai-disabled".into()));
        }
        match texts.len() {
            0 => Ok(Vec::new()),
            1 => translate_online::translate_remote_timed(&cfg, &texts[0], from, to, timeout_ms)
                .map(|t| vec![t]),
            _ => translate_online::translate_batch_remote_timed(&cfg, texts, from, to, timeout_ms),
        }
    }
    fn infer_aux(
        &self,
        system: &str,
        user: &str,
        timeout_ms: u32,
    ) -> Result<String, TranslateError> {
        HttpBackend::aux_http(&self.cfg(), system, user, timeout_ms)
    }
    fn infer_aux_with_cfg(
        &self,
        cfg: &CloudCfg,
        system: &str,
        user: &str,
        timeout_ms: u32,
    ) -> Result<String, TranslateError> {
        HttpBackend::aux_http(cfg, system, user, timeout_ms)
    }
}

/// aux 单条回复上限与 UA：与迁移前的 `ai_derived` 取值一致，不引入新口径。
pub const MAX_AUX_REPLY_BYTES: usize = 1 << 20;
pub const AUX_USER_AGENT: &str = "FluxHub-AI-Derived/1.0";

/// 场景超时（ms）：本地 F3 6s；直播兜底走在线 2.5s（实测 SiliconFlow Hunyuan-MT 单句中位 ~0.5s、尾部长达 ~1.9s，
/// 原 1.4s 会把慢句打成 degraded）；电影在线预译放宽到 8s。
pub fn scene_timeout(scene: Scene, backend: &str) -> u32 {
    if backend.starts_with("local") {
        6000
    } else if scene == Scene::Live {
        2500
    } else {
        8000
    }
}

/// 直播在线兜底为批量合成：在单句超时基础上每多一句加 600ms（4 句上限 4500ms）。
pub const LIVE_ONLINE_BATCH_STEP_MS: u32 = 600;
pub const LIVE_ONLINE_BATCH_MAX_MS: u32 = 4500;

/// 单次请求超时：直播在线按本批句数放宽（一次 chat 请求生成 N 句译文耗时随 N 增长）；
/// 其它场景/本地通道沿用 `scene_timeout`。
pub fn request_timeout(scene: Scene, backend: &str, batch_len: usize) -> u32 {
    let base = scene_timeout(scene, backend);
    if scene == Scene::Live && !backend.starts_with("local") && batch_len > 1 {
        let extra = (batch_len as u32 - 1).min(8) * LIVE_ONLINE_BATCH_STEP_MS;
        (base + extra).min(LIVE_ONLINE_BATCH_MAX_MS)
    } else {
        base
    }
}

/// 熔断器：连接层失败立即打开；HTTP 429/5xx 累计 3 次打开；冷却后进入半开（只允许一次探测）。
#[derive(Debug, Clone)]
struct Breaker {
    failures: u32,
    open_until: Option<Instant>,
    healthy: bool,
    half_open_tried: bool,
}

impl Breaker {
    fn fresh() -> Breaker {
        Breaker {
            failures: 0,
            open_until: None,
            healthy: true,
            half_open_tried: false,
        }
    }
    fn is_open(&self, now: Instant) -> bool {
        self.open_until.map(|t| now < t).unwrap_or(false)
    }
}

pub const DEFAULT_CACHE_MAX: usize = 2048;
pub const FAIL_THRESHOLD: u32 = 3;
pub const CONNECT_COOLDOWN: Duration = Duration::from_secs(15);
pub const COUNT_COOLDOWN: Duration = Duration::from_secs(30);

/// 落盘记录（`CacheDisk` 的读写单位）：只做持久化镜像，不参与淘汰决策。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CacheRecord {
    pub key: String,
    pub source: String,
    pub from: String,
    pub to: String,
    pub result: String,
    pub backend: String,
    pub created_at: i64,
}

/// 译文缓存落盘 seam（D4 单主 LRU 的持久化侧）：生产接 `HostCacheDisk`（fluxhub.db
/// 的 `translation_cache` 表），单测接内存假盘；`Router` 默认不挂盘（纯内存）。
pub trait CacheDisk: Send + Sync {
    /// 取最近 `limit` 条，**旧→新**（调用方按序回放成 LRU）。
    fn load(&self, limit: usize) -> Vec<CacheRecord>;
    fn put(&self, rec: &CacheRecord);
    fn delete(&self, keys: &[String]);
    fn clear(&self);
    /// 只保留最新 `keep` 条（超出部分由盘侧删除）；启动回灌后调用，库与内存容量一致。
    fn trim(&self, keep: usize);
}

struct Inner {
    cache: HashMap<String, String>,
    /// LRU：最近使用的键在队尾；超出容量从队头淘汰。
    lru: VecDeque<String>,
    cache_max: usize,
    /// D8 / F17：按 task 的缓存分区计数（池仍只有一处，不重现 F14 双池）。
    cache_tasks: BTreeMap<String, usize>,
    breakers: HashMap<String, Breaker>,
    /// 写穿透落盘（None = 纯内存：单测默认 / 未挂载）。
    disk: Option<Arc<dyn CacheDisk>>,
}

/// 调度器：泛型 `B` 便于单测注入假后端，生产用 `HttpBackend`。
/// `gen` 是 D1 的单一代次源：生产注入 `live_state::live_gen()`，单测注入独立源。
pub struct Router<B: Backend> {
    /// 本地通道：8080 的 Qwen3-4B 单实例（`local-hymt3` 为历史通道名），翻译与 aux 共用。
    pub local: B,
    pub online: Option<B>,
    inner: Mutex<Inner>,
    gen: Arc<AtomicU64>,
}

#[derive(Debug, Clone)]
pub struct RouteRequest {
    pub texts: Vec<String>,
    pub from: String,
    pub to: String,
    pub scene: Scene,
    pub choice: Choice,
    /// 调用方开工时的代次；返回前若已 `bump_gen` 则整批丢弃。
    pub gen: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteOutcome {
    /// 与 `texts` 等长；未译出的项原样保留（degraded，绝不伪造）。
    pub texts: Vec<String>,
    /// 实际出译文的后端名（或 `cache` / `degraded` / `discarded`）。
    pub backend: String,
    pub cached: usize,
    pub degraded: bool,
    pub discarded: bool,
    pub attempts: Vec<String>,
}

/// 从 host_command 的 args 解析路由请求（未知字段一律取设计默认值）。
impl RouteRequest {
    pub fn from_args(args: &Value) -> RouteRequest {
        let texts: Vec<String> = args
            .get("texts")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .or_else(|| {
                args.get("text")
                    .and_then(Value::as_str)
                    .map(|s| vec![s.to_string()])
            })
            .unwrap_or_default();
        RouteRequest {
            texts,
            from: args
                .get("from")
                .and_then(Value::as_str)
                .unwrap_or("en")
                .to_string(),
            to: args
                .get("to")
                .and_then(Value::as_str)
                .unwrap_or("zh")
                .to_string(),
            scene: Scene::parse(args.get("scene").and_then(Value::as_str).unwrap_or("live")),
            choice: Choice::parse(
                args.get("backend")
                    .and_then(Value::as_str)
                    .unwrap_or("auto"),
            ),
            // D1：只认唯一代次源，忽略外部传入的 gen，避免换台时调用方拿到旧代次。
            gen: crate::live_state::current_gen(),
        }
    }
}

/// D8 / F17：缓存键的 **task 命名空间**。
///
/// `mt`（翻译主路径）为兼容默认值：hash 输入与输出都与 0.6.56 逐字一致（验收口径
/// 「`cache_key("mt",...)` 不破坏已落地缓存测试」）。其余任务（EPG 整理 / 摘要 / 意图）
/// 既把 task 加进 sha256 输入，也在输出加 `{task}:` 前缀，便于 `task_of_key` 反查分区。
/// 池仍只有一处，落盘 / LRU 只演进一次。
pub const TASK_MT: &str = crate::net_transport::TASK_MT;
pub const TASK_AI_AUX: &str = crate::net_transport::TASK_AI_AUX;

/// 从键反推 task：历史 mt 键是纯十六进制（无冒号）。
pub fn task_of_key(key: &str) -> &str {
    key.split_once(':').map(|(t, _)| t).unwrap_or(TASK_MT)
}

pub fn cache_key_task(
    task: &str,
    text: &str,
    from: &str,
    to: &str,
    backend: &str,
    cfg: &CloudCfg,
) -> String {
    use sha2::{Digest, Sha256};
    let task = if task.is_empty() || task.contains(':') {
        TASK_MT
    } else {
        task
    };
    let mut h = Sha256::new();
    if task != TASK_MT {
        h.update(task.as_bytes());
        h.update([0x1f]);
    }
    // 语种码先收敛成短码（ja-JP / KO_kr → ja / ko）：同一种语言不因标签写法不同而分裂缓存桶。
    let from_n = crate::live_bilingual::normalize_lang(from);
    let to_n = crate::live_bilingual::normalize_lang(to);
    for part in [
        crate::asr::norm_for_cache(text).as_str(),
        from_n.as_str(),
        to_n.as_str(),
        cfg.provider.as_str(),
        cfg.model.as_str(),
        cfg.endpoint.trim(),
        backend,
    ] {
        h.update(part.as_bytes());
        h.update([0x1f]);
    }
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if task == TASK_MT {
        hex
    } else {
        format!("{task}:{hex}")
    }
}

/// 缓存键：`sha256(norm(text) ‖ from ‖ to ‖ provider ‖ model ‖ endpoint ‖ backend 名)`。
/// 与 `asr::tr_cache_key` 共用同一把归一化尺（全角→半角、表意空格→空格、空白折叠）；
/// 额外带上 backend 名以对齐 7.16 T4「换 model/后端不串译文」。
pub fn cache_key(text: &str, from: &str, to: &str, backend: &str, cfg: &CloudCfg) -> String {
    cache_key_task(TASK_MT, text, from, to, backend, cfg)
}

/// 失败分类（F7 / §7.16 C）：只有 Timeout 值得重试；Connect 立即熔断；429/5xx 计数熔断。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailKind {
    Connect,
    Timeout,
    Counted,
    /// F13：在途上限满载，既非网络超时也不该计入熔断。
    Busy,
    Other,
}

fn fail_kind(e: &TranslateError) -> FailKind {
    match e {
        HttpError::Connect(_) => FailKind::Connect,
        HttpError::Timeout(_) => FailKind::Timeout,
        HttpError::Busy(_) => FailKind::Busy,
        HttpError::Http { status, .. } if *status == 429 || *status >= 500 => FailKind::Counted,
        _ => FailKind::Other,
    }
}

/// 策略拒绝码（云端开关关闭 / 日上限 / 记账不可用）：本地决策而非后端故障，
/// 因此不重试、不计熔断、**不**回退本地。返回值就是 `ai_guard` 的常量本身。
fn policy_reject_code(e: &TranslateError) -> Option<String> {
    let msg = e.to_string();
    [
        crate::ai_guard::ERR_CLOUD_DISABLED,
        crate::ai_guard::ERR_DAILY_CAP,
        crate::ai_guard::ERR_USAGE_UNAVAILABLE,
    ]
    .iter()
    .find(|c| msg.starts_with(**c))
    .map(|c| (*c).to_string())
}

/// aux 缓存键的后端标签（D8 task 之外的最后一档）：在线沿用既有 `ai-derived`
/// （老缓存键逐字不变），本地独占 `ai-derived-local`——**本地结果绝不写进在线键**。
pub const AUX_KEY_ONLINE: &str = "ai-derived";
pub const AUX_KEY_LOCAL: &str = "ai-derived-local";
/// AI 派生（aux）持久缓存保质期：超过就从回灌里丢掉并清库，旧看点/旧摘要不跨重启复活。
/// 只约束 aux 任务（EPG 看点 / 摘要 / 语音语义 / 桌宠对话），`mt` 译文缓存不受影响。
pub const AUX_CACHE_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// aux 通道（缓存键来源 / 诊断）：顺序即 [`Router::route_aux`] 的尝试顺序。
#[derive(Debug, Clone)]
pub struct AuxTarget {
    pub backend: String,
    pub cfg: CloudCfg,
    pub key_backend: String,
}

/// aux 成功回执：正文 + **实际成功后端**（缓存按它写，本地结果不写在线键）。
#[derive(Debug, Clone)]
pub struct AuxReply {
    pub text: String,
    pub backend: String,
    pub key_backend: String,
    pub cfg: CloudCfg,
    pub attempts: Vec<String>,
}

/// aux 失败分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuxFailKind {
    /// 策略拒绝：开关关闭 / 日上限 / 记账不可用（不 fallback、不熔断、不计数）
    Policy,
    /// `ai_aux` 在途饱和（本地资源，不是后端故障）
    Busy,
    /// 候选后端全失败（含被熔断跳过）
    Failed,
}

/// aux 失败回执：`attempted` = **是否真发出过请求**（供调用方统一 `INFERENCES` / `FAILURES`
/// 口径——在线失败兜底本地只计一次，不双算）。三种情况恒为 `false`：
/// 策略拒绝（出网前拦下）、`Busy`（在途饱和未发包）、候选全被熔断跳过（一个包都没发）。
#[derive(Debug, Clone)]
pub struct AuxFail {
    pub kind: AuxFailKind,
    pub message: String,
    pub attempts: Vec<String>,
    pub attempted: bool,
}

impl<B: Backend> Router<B> {
    // 以下四个构造/观测口当前只有单测在用（生产走 with_gen_source / cache_lookup 等）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(local: B, online: Option<B>, cache_max: usize) -> Self {
        Self::with_gen_source(local, online, cache_max, Arc::new(AtomicU64::new(0)))
    }

    /// 注入外部代次源（生产传 `live_state::live_gen()`，单测传独立源）。
    pub fn with_gen_source(
        local: B,
        online: Option<B>,
        cache_max: usize,
        gen: Arc<AtomicU64>,
    ) -> Self {
        let mut breakers = HashMap::new();
        breakers.insert(local.name().to_string(), Breaker::fresh());
        if let Some(o) = &online {
            breakers.insert(o.name().to_string(), Breaker::fresh());
        }
        Router {
            local,
            online,
            inner: Mutex::new(Inner {
                cache: HashMap::new(),
                lru: VecDeque::new(),
                cache_max: cache_max.max(1),
                cache_tasks: BTreeMap::new(),
                breakers,
                disk: None,
            }),
            gen,
        }
    }

    /// 换台/换片/停播：gen+1。正式路径由 `live_state::bump_live_gen()` 触发，
    /// 这里只作运维复位（与注入源是同一把原子量）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn bump_gen(&self) -> u64 {
        self.gen.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn current_gen(&self) -> u64 {
        self.gen.load(Ordering::SeqCst)
    }

    /// 清空内存 LRU 并同步清空落盘表（清缓存是用户显式动作，两处必须一致）。
    pub fn clear_cache(&self) {
        let disk = {
            let mut s = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            s.cache.clear();
            s.lru.clear();
            s.cache_tasks.clear();
            s.disk.clone()
        };
        if let Some(d) = disk {
            d.clear();
        }
    }

    /// 挂载落盘 seam 并回灌（启动时由壳调用一次；之后写入全部写穿透）。
    /// 只回灌最新 `cache_max` 条，多出的旧记录从库里删掉，保证内存与库容量一致。
    pub fn attach_disk(&self, disk: Arc<dyn CacheDisk>) -> usize {
        let max = {
            let mut s = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            s.disk = Some(disk.clone());
            s.cache_max
        };
        let rows = disk.load(max);
        // 盘里可能还有容量外的旧记录：启动即裁剪，保证重启前后容量口径一致。
        disk.trim(max);
        let now = crate::util::now_ms() as i64;
        let mut restored = 0usize;
        let mut evicted: Vec<String> = Vec::new();
        {
            let mut s = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            for r in rows {
                if r.key.is_empty() || r.result.is_empty() {
                    continue;
                }
                // aux 派生缓存带保质期：过期的直接丢掉并从库里删；mt 译文缓存不受此限。
                if task_of_key(&r.key) != TASK_MT
                    && r.created_at > 0
                    && now.saturating_sub(r.created_at) > AUX_CACHE_TTL_MS
                {
                    evicted.push(r.key);
                    continue;
                }
                if !s.cache.contains_key(&r.key) {
                    s.cache.insert(r.key.clone(), r.result);
                    s.lru.push_back(r.key.clone());
                    *s.cache_tasks
                        .entry(task_of_key(&r.key).to_string())
                        .or_insert(0) += 1;
                }
                restored += 1;
            }
            while s.cache.len() > s.cache_max {
                let Some(old) = s.lru.pop_front() else { break };
                if s.cache.remove(&old).is_some() {
                    let t = task_of_key(&old).to_string();
                    let zero = if let Some(c) = s.cache_tasks.get_mut(&t) {
                        *c = c.saturating_sub(1);
                        *c == 0
                    } else {
                        false
                    };
                    if zero {
                        s.cache_tasks.remove(&t);
                    }
                    evicted.push(old);
                }
            }
        }
        if !evicted.is_empty() {
            disk.delete(&evicted);
        }
        restored
    }

    /// 只复位一个后端的熔断（在线配置变更后调用：旧 Key 的 401/连接失败不该延续）。
    pub fn reset_breaker(&self, name: &str) {
        let mut s = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let b = s
            .breakers
            .entry(name.to_string())
            .or_insert_with(Breaker::fresh);
        *b = Breaker::fresh();
    }

    /// 换在线后端配置：`reset_breaker=false` 时**只换 cfg、不动熔断计数**。
    ///
    /// `settings_set` 里 `ai.cloudEnabled` 翻转走 `false`（见 `refresh_online_cfg_only`）：
    /// 门禁变了不代表后端已恢复，不能顺手把真实的在线故障计数清掉；插件配置真改了
    /// （换 Key / 换端点）才走 `true`（见 `refresh_online`）。返回是否存在在线后端。
    pub fn swap_online_cfg(&self, cfg: CloudCfg, reset_breaker: bool) -> bool {
        match &self.online {
            Some(o) => {
                o.set_cfg(cfg);
                if reset_breaker {
                    self.reset_breaker(o.name());
                }
                true
            }
            None => false,
        }
    }

    /// D4 缓存单主：外部（当前是 `asr_translate_file`）只经这两个口读写同一个 LRU 池，
    /// 键由 `cache_key` 统一生成；落盘 / 淘汰策略只在此处演进。
    pub fn cache_lookup(&self, key: &str) -> Option<String> {
        self.cache_get(key)
    }

    /// 按「写入那一刻的当前代次」落缓存（无外部捕获代次可比对，不因并发 bump 返回 false）。
    /// 需要按开工时捕获的代次做换台隔离（在途响应不得写新代次）时用 [`Self::cache_store_if_gen`]。
    pub fn cache_store(&self, key: String, val: String) -> bool {
        self.cache_insert_meta(key, val, None, "", "", "", "")
    }

    /// 带显式开工代次的写入：与写缓存同一把锁里校验 `gen == current_gen()`（换台在途返回 false）。
    pub(crate) fn cache_store_if_gen(&self, key: String, val: String, gen: u64) -> bool {
        self.cache_insert_meta(key, val, Some(gen), "", "", "", "")
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn cache_len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .cache
            .len()
    }

    /// 供外部生成与 router 一致的缓存键（免得把 `Backend` trait 引进调用方作用域）。
    pub fn local_name(&self) -> &str {
        self.local.name()
    }
    /// 本地通道配置快照（候选 C 语音语义兜底只走本机回环模型，不读/不写在线通道）。
    pub fn local_cfg(&self) -> CloudCfg {
        self.local.cfg()
    }

    pub fn reset_breakers(&self) {
        let mut s = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        for b in s.breakers.values_mut() {
            *b = Breaker::fresh();
        }
    }

    /// 后台 `/health` 探活只更新健康状态（不放在请求路径上同步探测，否则探活自己也要 ~2s）。
    /// 探到不健康时提前打开熔断，让后续句子跳过 `Connect` 的 ~2.0s 代价。
    pub fn mark_healthy(&self, name: &str, healthy: bool) {
        let mut s = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let b = s
            .breakers
            .entry(name.to_string())
            .or_insert_with(Breaker::fresh);
        b.healthy = healthy;
        if healthy {
            b.open_until = None;
            b.half_open_tried = false;
            b.failures = 0;
        } else {
            // 探活失败：无条件续期（原实现只在 open_until 为空时设置，过期后不再续，
            // 于是每 15s 冷却一过，下一批直播翻译又要白等一次 ~2s 连接拒绝才切在线）。
            b.open_until = Some(Instant::now() + CONNECT_COOLDOWN);
            b.half_open_tried = false;
        }
    }

    pub fn status(&self) -> Value {
        let s = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let breakers: Vec<Value> = s
            .breakers
            .iter()
            .map(|(name, b)| {
                json!({
                    "name": name,
                    "healthy": b.healthy,
                    "failures": b.failures,
                    "open": b.is_open(Instant::now()),
                })
            })
            .collect();
        json!({
            "gen": self.current_gen(),
            "cache": s.cache.len(),
            "cacheMax": s.cache_max,
            "inflight": crate::net_transport::deadline_inflight(),
            "inflightMax": crate::net_transport::deadline_max_inflight(),
            "inflightByTask": crate::net_transport::deadline_inflight_snapshot(),
            "inflightMaxByTask": crate::net_transport::deadline_max_snapshot(),
            "cacheByTask": s.cache_tasks,
            "tasks": [TASK_MT, TASK_AI_AUX],
            "breakers": breakers,
            "local": self.local.name(),
            "online": self.online.as_ref().map(|o| o.name()).unwrap_or(""),
            "persisted": s.disk.is_some(),
            // 在线后端脱敏摘要：只暴露是否已配 Key，绝不回传密钥本身。
            "onlineCfg": self.online.as_ref().map(|o| {
                let c = o.cfg();
                json!({
                    "provider": c.provider,
                    "endpoint": c.endpoint,
                    "model": c.model,
                    "apiKeySet": !c.api_key.trim().is_empty(),
                })
            }),
        })
    }

    /// 候选后端顺序：live=local→online，movie=online→local，force=单通道且失败不回退。
    fn candidates(&self, req: &RouteRequest) -> Vec<&B> {
        match req.choice {
            Choice::Local => vec![&self.local],
            Choice::Online => self.online.as_ref().map(|o| vec![o]).unwrap_or_default(),
            Choice::Auto => match req.scene {
                Scene::Live => {
                    let mut v = vec![&self.local];
                    if let Some(o) = &self.online {
                        v.push(o);
                    }
                    v
                }
                Scene::Movie => {
                    let mut v = Vec::new();
                    if let Some(o) = &self.online {
                        v.push(o);
                    }
                    v.push(&self.local);
                    v
                }
            },
        }
    }

    fn cache_get(&self, key: &str) -> Option<String> {
        let mut s = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(v) = s.cache.get(key).cloned() {
            if let Some(pos) = s.lru.iter().position(|k| k == key) {
                s.lru.remove(pos);
            }
            s.lru.push_back(key.to_string());
            return Some(v);
        }
        None
    }

    /// 代次校验放在写缓存的同一把锁里：换台后的在途响应既不写缓存也不污染后续句。
    #[cfg_attr(not(test), allow(dead_code))]
    fn cache_insert_if_gen(&self, key: String, val: String, gen: u64) -> bool {
        self.cache_insert_meta(key, val, Some(gen), "", "", "", "")
    }

    /// 写缓存 + 写穿透落盘：内存状态与淘汰在同一把锁内完成，DB 写入在锁外执行
    /// （避免慢 IO 卡住并发的缓存读取）；淘汰的旧键同步从库里删除，容量两处一致。
    #[allow(clippy::too_many_arguments)]
    fn cache_insert_meta(
        &self,
        key: String,
        val: String,
        expect_gen: Option<u64>,
        source: &str,
        from: &str,
        to: &str,
        backend: &str,
    ) -> bool {
        let mut evicted: Vec<String> = Vec::new();
        let (disk, created_at) = {
            let mut s = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(gen) = expect_gen {
                if self.current_gen() != gen {
                    return false;
                }
            }
            if s.cache.insert(key.clone(), val.clone()).is_none() {
                s.lru.push_back(key.clone());
                *s.cache_tasks
                    .entry(task_of_key(&key).to_string())
                    .or_insert(0) += 1;
            }
            while s.cache.len() > s.cache_max {
                let Some(old) = s.lru.pop_front() else { break };
                if s.cache.remove(&old).is_some() {
                    let t = task_of_key(&old).to_string();
                    let zero = if let Some(c) = s.cache_tasks.get_mut(&t) {
                        *c = c.saturating_sub(1);
                        *c == 0
                    } else {
                        false
                    };
                    if zero {
                        s.cache_tasks.remove(&t);
                    }
                    evicted.push(old);
                }
            }
            (s.disk.clone(), crate::util::now_ms() as i64)
        };
        if let Some(d) = disk {
            d.put(&CacheRecord {
                key,
                source: source.to_string(),
                from: from.to_string(),
                to: to.to_string(),
                result: val,
                backend: backend.to_string(),
                created_at,
            });
            if !evicted.is_empty() {
                d.delete(&evicted);
            }
        }
        true
    }

    fn breaker_open(&self, name: &str) -> bool {
        let mut s = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let b = s
            .breakers
            .entry(name.to_string())
            .or_insert_with(Breaker::fresh);
        let now = Instant::now();
        if !b.is_open(now) {
            if b.open_until.is_some() {
                // 冷却结束 → 半开：只放一次探测请求过去
                if b.half_open_tried {
                    return true;
                }
                b.half_open_tried = true;
            }
            return false;
        }
        true
    }

    fn record_failure(&self, name: &str, kind: FailKind) {
        let mut s = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let b = s
            .breakers
            .entry(name.to_string())
            .or_insert_with(Breaker::fresh);
        match kind {
            // F13：在途上限是本地资源饱和，不是后端故障，完全不动 breaker。
            FailKind::Busy => (),
            FailKind::Connect => {
                b.failures += 1;
                b.healthy = false;
                b.open_until = Some(Instant::now() + CONNECT_COOLDOWN);
                b.half_open_tried = false;
            }
            FailKind::Counted => {
                b.failures += 1;
                if b.failures >= FAIL_THRESHOLD {
                    b.healthy = false;
                    b.open_until = Some(Instant::now() + COUNT_COOLDOWN);
                    b.half_open_tried = false;
                }
            }
            FailKind::Timeout | FailKind::Other => {
                b.failures += 1;
            }
        }
    }

    fn record_success(&self, name: &str) {
        let mut s = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let b = s
            .breakers
            .entry(name.to_string())
            .or_insert_with(Breaker::fresh);
        b.failures = 0;
        b.healthy = true;
        b.open_until = None;
        b.half_open_tried = false;
    }

    /// 主入口：缓存 → 场景路由 → 失败切通道 → 双失败 degraded。
    pub fn route_batch(&self, req: &RouteRequest) -> RouteOutcome {
        let mut out = RouteOutcome {
            texts: req.texts.clone(), // 默认保留原文（degraded 语义）
            backend: "degraded".into(),
            cached: 0,
            degraded: true,
            discarded: false,
            attempts: Vec::new(),
        };
        // 代次隔离：开工即检查（换台期间发起的请求直接丢弃）
        if req.gen != self.current_gen() {
            out.backend = "discarded".into();
            out.discarded = true;
            out.attempts.push("discarded:gen".into());
            return out;
        }
        let candidates = self.candidates(req);
        if candidates.is_empty() {
            out.attempts.push("no_backend".into());
            return out;
        }
        // 有效项（空串/纯空白原样保留，不送后端、不占缓存）
        let mut pending: Vec<usize> = (0..req.texts.len())
            .filter(|i| !req.texts[*i].trim().is_empty())
            .collect();
        if pending.is_empty() {
            out.degraded = false;
            out.backend = "kept_empty".into();
            return out;
        }

        // 规则 1：共享缓存池，按候选后端各自的键查；任一候选命中即上屏（零推理）
        for b in &candidates {
            if pending.is_empty() {
                break;
            }
            let mut rest = Vec::new();
            for i in &pending {
                let key = cache_key(&req.texts[*i], &req.from, &req.to, b.name(), &b.cfg());
                if let Some(hit) = self.cache_get(&key) {
                    out.texts[*i] = hit;
                    out.cached += 1;
                    out.backend = "cache".into();
                    out.degraded = false;
                    out.attempts.push(format!("cache:{}", b.name()));
                } else {
                    rest.push(*i);
                }
            }
            pending = rest;
        }

        // 规则 2/3：按候选顺序请求；auto 才回退（candidates 已按 choice 收窄）
        let allow_retry = req.scene == Scene::Movie; // 直播首次超时即切在线；电影/离线才重试一次
        for b in &candidates {
            if pending.is_empty() {
                break;
            }
            if req.gen != self.current_gen() {
                out.backend = "discarded".into();
                out.discarded = true;
                out.attempts.push("discarded:gen".into());
                return out;
            }
            if self.breaker_open(b.name()) {
                out.attempts.push(format!("breaker_open:{}", b.name()));
                continue;
            }
            // 批量路径：一次 chat 请求翻译整批（直播攒批 4 句 → 1 次请求，不再 4 次串行）。
            // 仅 OpenAI 兼容通道支持（libre 等逐句接口保持原来的单句循环）。
            if pending.len() > 1 && b.cfg().provider == "openai" {
                let timeout = request_timeout(req.scene, b.name(), pending.len());
                let texts: Vec<String> = pending.iter().map(|i| req.texts[*i].clone()).collect();
                let mut tries = 0u32;
                let mut batch_out: Option<Vec<String>> = None;
                loop {
                    tries += 1;
                    match b.translate(&texts, &req.from, &req.to, timeout) {
                        Ok(v) if v.len() == texts.len() => {
                            batch_out = Some(v);
                            break;
                        }
                        Ok(_) => {
                            self.record_failure(b.name(), FailKind::Other);
                            out.attempts.push(format!("batch_len:{}", b.name()));
                            break;
                        }
                        Err(e) => {
                            let kind = fail_kind(&e);
                            out.attempts.push(format!("{:?}:{}:{}", kind, b.name(), e));
                            self.record_failure(b.name(), kind);
                            if kind == FailKind::Timeout && allow_retry && tries < 2 {
                                continue;
                            }
                            break;
                        }
                    }
                }
                if let Some(translated) = batch_out {
                    for (slot, i) in pending.iter().enumerate() {
                        let text = &req.texts[*i];
                        let key = cache_key(text, &req.from, &req.to, b.name(), &b.cfg());
                        let t = translated[slot].clone();
                        // 代次校验与写缓存同一把锁：换台后的在途响应丢弃且不写缓存
                        if !self.cache_insert_meta(
                            key,
                            t.clone(),
                            Some(req.gen),
                            text,
                            &req.from,
                            &req.to,
                            b.name(),
                        ) {
                            out.backend = "discarded".into();
                            out.discarded = true;
                            out.attempts.push("discarded:gen".into());
                            return out;
                        }
                        out.texts[*i] = t;
                        out.attempts.push(format!("hit:{}", b.name()));
                    }
                    out.backend = b.name().to_string();
                    out.degraded = false;
                    self.record_success(b.name());
                    pending.clear();
                }
                continue;
            }
            let timeout = request_timeout(req.scene, b.name(), pending.len());
            let mut rest = Vec::new();
            for i in &pending {
                let text = &req.texts[*i];
                let key = cache_key(text, &req.from, &req.to, b.name(), &b.cfg());
                let mut tries = 0u32;
                let mut translated: Option<()> = None;
                loop {
                    tries += 1;
                    match b.translate(std::slice::from_ref(text), &req.from, &req.to, timeout) {
                        Ok(v) => {
                            if let Some(t) = v.into_iter().next() {
                                // 代次校验与写缓存同一把锁：换台后的在途响应丢弃且不写缓存
                                if !self.cache_insert_meta(
                                    key.clone(),
                                    t.clone(),
                                    Some(req.gen),
                                    text,
                                    &req.from,
                                    &req.to,
                                    b.name(),
                                ) {
                                    out.backend = "discarded".into();
                                    out.discarded = true;
                                    out.attempts.push("discarded:gen".into());
                                    return out;
                                }
                                out.texts[*i] = t;
                                out.backend = b.name().to_string();
                                out.degraded = false;
                                out.attempts.push(format!("hit:{}", b.name()));
                                self.record_success(b.name());
                                translated = Some(());
                            } else {
                                self.record_failure(b.name(), FailKind::Other);
                                out.attempts.push(format!("empty_reply:{}", b.name()));
                            }
                            break;
                        }
                        Err(e) => {
                            let kind = fail_kind(&e);
                            out.attempts.push(format!("{:?}:{}:{}", kind, b.name(), e));
                            self.record_failure(b.name(), kind);
                            // 仅超时且电影/离线场景在同一后端重试一次（F3）
                            if kind == FailKind::Timeout && allow_retry && tries < 2 {
                                continue;
                            }
                            break;
                        }
                    }
                }
                if translated.is_none() {
                    rest.push(*i);
                }
            }
            pending = rest;
        }
        if pending.is_empty() {
            out.degraded = false;
        } else {
            out.attempts.push(format!("degraded:{}", pending.len()));
        }
        out
    }

    // ---- P1：`ai_derived` 接入统一 Router（aux 固定接口）----
    //
    // `route_batch` 只认 from/to 文本与 `mt` 缓存键，表达不了「system + user 两条消息」，
    // 所以 aux（EPG 整理 / 增量摘要 / 语音语义）走这里的固定口：复用同一套熔断器、
    // 同一把代次源与同一个 D4 缓存池，但缓存键按 `TASK_AI_AUX` 命名空间走（见 `ai_derived`）。

    /// aux 通道计划（缓存键 / 诊断用）：顺序与 [`Self::route_aux`] 实际尝试顺序一致。
    /// `local_only=true` **不读在线配置**（候选只有本地一项）。
    #[cfg(test)]
    pub fn aux_plan(&self, local_only: bool) -> Vec<AuxTarget> {
        self.aux_plan_with(None, local_only)
    }

    /// 同 [`Self::aux_plan`]，但允许覆盖本地通道配置（候选 C：用户自配的回环指令模型）。
    pub fn aux_plan_with(
        &self,
        local_cfg: Option<&CloudCfg>,
        local_only: bool,
    ) -> Vec<AuxTarget> {
        let mut plan = Vec::new();
        if !local_only {
            if let Some(o) = &self.online {
                plan.push(AuxTarget {
                    backend: o.name().to_string(),
                    cfg: o.cfg(),
                    key_backend: AUX_KEY_ONLINE.to_string(),
                });
            }
        }
        plan.push(AuxTarget {
            backend: self.local.name().to_string(),
            cfg: local_cfg.cloned().unwrap_or_else(|| self.local.cfg()),
            key_backend: AUX_KEY_LOCAL.to_string(),
        });
        plan
    }

    /// aux 主入口：在线优先 → 本地兜底（调用方须先确认在线已就绪，见 `ai_derived`）。
    /// - 策略拒绝（开关关闭 / 日上限 / 记账不可用）：**不** fallback、不重试、不动熔断；
    /// - `Busy`（`ai_aux` 在途饱和）：不重试、不计故障、不熔断（两条通道共用同一个
    ///   `ai_aux` 桶，换通道也拿不到配额，所以直接判饱和）；
    /// - 其它在线失败（Connect / Timeout / 429 / 5xx / 其它）：计故障后回落本地；
    /// - `local_only=true`：永不触网、不读在线配置。
    pub fn route_aux(
        &self,
        system: &str,
        user: &str,
        timeout_ms: u32,
        local_only: bool,
    ) -> Result<AuxReply, AuxFail> {
        self.route_aux_inner(system, user, timeout_ms, local_only, None)
    }

    /// 本地唯一通道 + 显式回环配置（候选 C）：等价 `local_only` 且不读在线配置。
    pub fn route_aux_local(
        &self,
        cfg: &CloudCfg,
        system: &str,
        user: &str,
        timeout_ms: u32,
    ) -> Result<AuxReply, AuxFail> {
        self.route_aux_inner(system, user, timeout_ms, true, Some(cfg))
    }

    fn route_aux_inner(
        &self,
        system: &str,
        user: &str,
        timeout_ms: u32,
        local_only: bool,
        local_cfg: Option<&CloudCfg>,
    ) -> Result<AuxReply, AuxFail> {
        let mut attempts: Vec<String> = Vec::new();
        let mut attempted = false;
        let mut last: Option<(FailKind, String)> = None;
        // 顺序与 `aux_plan_with` 一致：在线（可用且非 local_only）→ 本地。
        let mut order: Vec<(&B, &'static str, CloudCfg)> = Vec::new();
        if !local_only {
            if let Some(o) = &self.online {
                order.push((o, AUX_KEY_ONLINE, o.cfg()));
            }
        }
        order.push((
            &self.local,
            AUX_KEY_LOCAL,
            local_cfg.cloned().unwrap_or_else(|| self.local.cfg()),
        ));
        for (b, key_backend, cfg) in order {
            let name = b.name().to_string();
            if self.breaker_open(&name) {
                attempts.push(format!("breaker_open:{name}"));
                continue;
            }
            attempted = true;
            let r = if local_cfg.is_some() {
                b.infer_aux_with_cfg(&cfg, system, user, timeout_ms)
            } else {
                b.infer_aux(system, user, timeout_ms)
            };
            match r {
                Ok(text) => {
                    attempts.push(format!("hit:{name}"));
                    self.record_success(&name);
                    return Ok(AuxReply {
                        text,
                        backend: name,
                        key_backend: key_backend.to_string(),
                        cfg,
                        attempts,
                    });
                }
                Err(e) => {
                    if let Some(code) = policy_reject_code(&e) {
                        attempts.push(format!("policy:{name}:{code}"));
                        // 策略拒绝发生在出网之前：不计故障、不熔断、不回退本地，也不计推理。
                        return Err(AuxFail {
                            kind: AuxFailKind::Policy,
                            message: code,
                            attempts,
                            attempted: false,
                        });
                    }
                    let kind = fail_kind(&e);
                    attempts.push(format!("{kind:?}:{name}:{e}"));
                    // Busy 在 `record_failure` 内是 no-op：不计故障、不熔断。
                    self.record_failure(&name, kind);
                    if kind == FailKind::Busy {
                        // Busy = 在途配额饱和，`acquire` 在真正发送前就拦下了 → **没发包**，
                        // 因此 `attempted` 记 false（调用方不因它涨 INFERENCES / FAILURES）。
                        return Err(AuxFail {
                            kind: AuxFailKind::Busy,
                            message: e.to_string(),
                            attempts,
                            attempted: false,
                        });
                    }
                    last = Some((kind, e.to_string()));
                }
            }
        }
        match last {
            Some((_, msg)) => Err(AuxFail {
                kind: AuxFailKind::Failed,
                message: msg,
                attempts,
                attempted,
            }),
            None => Err(AuxFail {
                kind: AuxFailKind::Failed,
                message: "no-aux-backend".into(),
                attempts,
                attempted,
            }),
        }
    }
}

// ---------------------------------------------------------------------------
// 生产实例与后台探活
// ---------------------------------------------------------------------------

pub type ProdRouter = Router<HttpBackend>;

fn env_port(name: &str, default: u16) -> u16 {
    std::env::var(name)
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|p| *p > 0)
        .unwrap_or(default)
}

/// 本地通道：本机 llama-server 的 8080（`local_translate.rs` 自启的 Qwen3-4B 单实例）。
/// 翻译（`local-hymt3` 通道名沿用历史）、AI 摘要 / EPG / 桌宠对话 / 语音语义都走它；
/// 在线后端读插件配置做兜底。之前的 8081 Hy-MT3 并行方案已按用户「双击桌面图标拉起单模型」撤下。
pub fn default_local_cfg() -> CloudCfg {
    CloudCfg {
        provider: "openai".into(),
        endpoint: format!(
            "http://127.0.0.1:{}/v1/chat/completions",
            env_port("FLUXHUB_LLAMA_PORT", 8080)
        ),
        api_key: "local".into(),
        model: "Qwen3-4B-Instruct-2507-Q5_K_M".into(),
        allow_private: true,
    }
}

static PROD: OnceLock<Arc<ProdRouter>> = OnceLock::new();

/// 公网兜底配置（空 Key）。开关关闭时仅作为占位，实际出网由
/// `HttpBackend::translate` 与 `net_transport::post_json_deadline_task` 两道闸拦截。
fn online_fallback_cfg() -> CloudCfg {
    CloudCfg {
        provider: "openai".into(),
        endpoint: "https://api.siliconflow.cn/v1/chat/completions".into(),
        api_key: String::new(),
        model: "tencent/Hunyuan-MT-7B".into(),
        allow_private: false,
    }
}

pub fn prod() -> Arc<ProdRouter> {
    PROD.get_or_init(|| {
        let local = HttpBackend::new("local-hymt3", default_local_cfg());
        let online = HttpBackend::new(
            "online-openai",
            translate_online::ready_cfg().unwrap_or_else(online_fallback_cfg),
        );
        // D1：生产实例与 `live_state::LIVE_GEN` 共用同一把原子量。
        Arc::new(Router::with_gen_source(
            local,
            Some(online),
            DEFAULT_CACHE_MAX,
            crate::live_state::live_gen(),
        ))
    })
    .clone()
}

/// 在线配置热刷新（设置页保存 / 插件配置变更后调用）：重读 `com.acme.translate`
/// 并更新在线后端配置；未启用或未配置端点时回落空白 Key 的兜底配置（不沿用旧 Key）。
/// 返回在线后端当前是否已具备可用配置（插件启用且有 endpoint）。
pub fn refresh_online() -> bool {
    let ready = translate_online::ready_cfg();
    let ok = ready.is_some();
    let cfg = ready.unwrap_or_else(online_fallback_cfg);
    // 旧 Key 引发的 401/连接失败不该延续到新配置上：换配置即复位在线熔断。
    prod().swap_online_cfg(cfg, true);
    ok
}

/// 只换在线配置、**不复位在线熔断**：给「`settings_set` 里 `ai.cloudEnabled` 翻转」用。
///
/// 为什么单独一个口：`refresh_online` 会 `reset_breaker`，把真实的在线故障计数清掉。
/// 开关翻转只说明门禁变了，不代表后端已经恢复；而且 settings 里主题 / 音量等无关键
/// 的保存绝不能走复位熔断的路径。配置取值与 `refresh_online` 完全同源（都读
/// `ready_cfg()`），所以 `ai_derived::infer_cached` 的放行闸与这里的在线 cfg 永远一致。
pub fn refresh_online_cfg_only() -> bool {
    let ready = translate_online::ready_cfg();
    let ok = ready.is_some();
    let cfg = ready.unwrap_or_else(online_fallback_cfg);
    prod().swap_online_cfg(cfg, false);
    ok
}

/// 生产落盘：把单主 LRU 写穿透到 `fluxhub.db` 的 `translation_cache` 表。
/// 走共享宿主命令（同进程同库单例），不额外开 SQLite 连接、不碰用户数据表。
struct HostCacheDisk;

static CACHE_DISK_ERRS: AtomicU64 = AtomicU64::new(0);

fn cache_disk_call(name: &str, args: Value) -> Option<fluxhub::shell::host_api::HostReply> {
    host_api::dispatch_shared(HostShell::WindowsTauri, name, &args)
}

impl CacheDisk for HostCacheDisk {
    fn load(&self, limit: usize) -> Vec<CacheRecord> {
        let Some(reply) = cache_disk_call("translation_cache_list", json!({ "limit": limit }))
        else {
            fluxhub::elog!("[cache] 落盘缓存命令未注册（translation_cache_list）");
            return Vec::new();
        };
        if !reply.ok {
            fluxhub::elog!(
                "[cache] 读取落盘缓存失败：{}",
                reply.error.unwrap_or_default()
            );
            return Vec::new();
        }
        let items = reply
            .result
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        items
            .into_iter()
            .filter_map(|it| {
                let key = it.get("key").and_then(Value::as_str)?.to_string();
                let result = it.get("result").and_then(Value::as_str)?.to_string();
                Some(CacheRecord {
                    key,
                    source: it
                        .get("source")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    from: it
                        .get("from")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    to: it
                        .get("to")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    result,
                    backend: it
                        .get("backend")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    created_at: it.get("createdAt").and_then(Value::as_i64).unwrap_or(0),
                })
            })
            .collect()
    }

    fn put(&self, rec: &CacheRecord) {
        let reply = cache_disk_call(
            "translation_cache_put",
            json!({
                "key": rec.key, "source": rec.source, "from": rec.from, "to": rec.to,
                "result": rec.result, "backend": rec.backend, "createdAt": rec.created_at,
            }),
        );
        let ok = reply.as_ref().map(|r| r.ok).unwrap_or(false);
        if !ok {
            let n = CACHE_DISK_ERRS.fetch_add(1, Ordering::SeqCst);
            if n < 3 {
                let err = reply
                    .and_then(|r| r.error)
                    .unwrap_or_else(|| "命令未注册".into());
                fluxhub::elog!("[cache] 写落盘缓存失败（第 {} 次）：{err}", n + 1);
            }
        }
    }

    fn delete(&self, keys: &[String]) {
        if keys.is_empty() {
            return;
        }
        let _ = cache_disk_call("translation_cache_delete", json!({ "keys": keys }));
    }

    fn clear(&self) {
        let _ = cache_disk_call("translation_cache_clear", json!({}));
    }

    fn trim(&self, keep: usize) {
        let _ = cache_disk_call("translation_cache_trim", json!({ "keep": keep }));
    }
}

/// 启动时挂载落盘并回灌（在 `storage_init` 之后、窗口起来之前调用一次）。
/// 返回回灌条数；挂载后 `status().persisted = true`。
pub fn attach_cache_disk() -> usize {
    let n = prod().attach_disk(Arc::new(HostCacheDisk));
    fluxhub::elog!("[cache] 译文缓存落盘已挂载 · 回灌 {n} 条 · 上限 {DEFAULT_CACHE_MAX}");
    n
}

/// `/health` 探活（llama-server 提供）：GET，短 deadline，不占请求路径。
/// 只对 loopback 端点做；在线真实 API 无 `/health`，靠请求路径的 429/5xx 计数熔断。
pub fn probe_health_once<B: Backend>(b: &B, timeout_ms: u32) -> bool {
    let cfg = b.cfg();
    if !crate::net_transport::parse_http_url(&cfg.endpoint)
        .map(|u| {
            u.host
                .parse::<std::net::IpAddr>()
                .map(|ip| ip.is_loopback())
                .unwrap_or(false)
        })
        .unwrap_or(false)
    {
        return true; // 非本机端点不探活，保持 healthy=true
    }
    let url = if let Some(base) = cfg.endpoint.strip_suffix("/v1/chat/completions") {
        format!("{base}/health")
    } else {
        format!("{}/health", cfg.endpoint.trim_end_matches('/'))
    };
    crate::net_transport::post_json_deadline(
        &url,
        None,
        None,
        "FluxHub/1.0",
        cfg.allow_private,
        4096,
        timeout_ms,
    )
    .is_ok()
}

pub struct HealthProbe {
    stop: Arc<AtomicBool>,
}

impl HealthProbe {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Drop for HealthProbe {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 后台异步探活：每 `interval` 探一次本机 `/health`，只更新 breaker 健康状态。
/// 返回句柄，调用方持有；drop 即停止线程（线程按 100ms 粒度检查停止标志）。
pub fn spawn_health_probe<B: Backend + 'static>(
    router: Arc<Router<B>>,
    interval: Duration,
) -> HealthProbe {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::spawn(move || loop {
        if flag.load(Ordering::SeqCst) {
            break;
        }
        let healthy = probe_health_once(&router.local, 800);
        router.mark_healthy(router.local.name(), healthy);
        if flag.load(Ordering::SeqCst) {
            break;
        }
        let mut waited = Duration::ZERO;
        while waited < interval {
            if flag.load(Ordering::SeqCst) {
                return;
            }
            let step = (interval - waited).min(Duration::from_millis(100));
            std::thread::sleep(step);
            waited += step;
        }
    });
    HealthProbe { stop }
}

/// 候选 B / 13.5「3-pre」：**AI 统一状态视图**。
/// 把 `translation_status` / `live_state_status` / `tts_queue_status` 与 D7/D8 的
/// 分桶在途、缓存分区收敛为一个只读回包，供设置面板一次拉取（不新增真值）。
pub fn ai_status() -> Value {
    json!({
        "gen": crate::live_state::current_gen(),
        "tasks": [TASK_MT, TASK_AI_AUX],
        "translation": prod().status(),
        "live": crate::live_state::status(),
        "voice": crate::tts_queue::status(),
    })
}

/// host_command 入口：把调度结果折成前端可直接读的 JSON。
pub fn translate_route(args: &Value) -> Result<Value, String> {
    let req = RouteRequest::from_args(args);
    let router = prod();
    if args
        .get("bumpGen")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        // 运维入口也走唯一源，避免 router 内部代次与 live_state 分叉。
        let _ = crate::live_state::bump_live_gen();
    }
    let started = Instant::now();
    let out = router.route_batch(&req);
    Ok(json!({
        "texts": out.texts,
        "backend": out.backend,
        "cached": out.cached,
        "degraded": out.degraded,
        "discarded": out.discarded,
        "attempts": out.attempts,
        "gen": router.current_gen(),
        "scene": req.scene.as_str(),
        "choice": req.choice.as_str(),
        "time": started.elapsed().as_millis() as u64,
    }))
}

// ---------------------------------------------------------------------------
// 单测：对齐 7.16 原型 T1–T13（只用假后端，不联网、不起模型）
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct Fake {
        name: String,
        cfg: Arc<Mutex<CloudCfg>>,
        calls: Arc<Mutex<Vec<String>>>,
        /// 每次调用按顺序弹出一个结果；用完后默认成功返回 `〔name〕+原文`。
        script: Arc<Mutex<VecDeque<Result<Vec<String>, TranslateError>>>>,
        /// 测试钩子：在 `translate` 内触发，用于模拟「在途响应返回前换台」。
        hooks: Arc<Mutex<Vec<Arc<dyn Fn() + Send + Sync>>>>,
        /// aux（`infer_aux`）脚本与调用记录：每次调用弹一个结果，用完默认返回合法 OpenAI 回复。
        aux_script: Arc<Mutex<VecDeque<Result<String, TranslateError>>>>,
        aux_calls: Arc<Mutex<Vec<String>>>,
    }

    impl Fake {
        fn new(name: &str, endpoint: &str, model: &str) -> Fake {
            Fake {
                name: name.to_string(),
                cfg: Arc::new(Mutex::new(CloudCfg {
                    provider: "openai".into(),
                    endpoint: endpoint.into(),
                    api_key: String::new(),
                    model: model.into(),
                    allow_private: true,
                })),
                calls: Arc::new(Mutex::new(Vec::new())),
                script: Arc::new(Mutex::new(VecDeque::new())),
                hooks: Arc::new(Mutex::new(Vec::new())),
                aux_script: Arc::new(Mutex::new(VecDeque::new())),
                aux_calls: Arc::new(Mutex::new(Vec::new())),
            }
        }
        fn push(&self, r: Result<Vec<String>, TranslateError>) {
            self.script.lock().unwrap().push_back(r);
        }
        fn push_aux(&self, r: Result<String, TranslateError>) {
            self.aux_script.lock().unwrap().push_back(r);
        }
        fn n_aux_calls(&self) -> usize {
            self.aux_calls.lock().unwrap().len()
        }
        fn on_call(&self, f: impl Fn() + Send + Sync + 'static) {
            self.hooks.lock().unwrap().push(Arc::new(f));
        }
        fn n_calls(&self) -> usize {
            self.calls.lock().unwrap().len()
        }
    }

    impl Backend for Fake {
        fn name(&self) -> &str {
            &self.name
        }
        fn cfg(&self) -> CloudCfg {
            self.cfg.lock().unwrap_or_else(|p| p.into_inner()).clone()
        }
        fn set_cfg(&self, cfg: CloudCfg) {
            *self.cfg.lock().unwrap_or_else(|p| p.into_inner()) = cfg;
        }
        fn translate(
            &self,
            texts: &[String],
            _f: &str,
            _t: &str,
            _ms: u32,
        ) -> Result<Vec<String>, TranslateError> {
            self.calls.lock().unwrap().push(texts[0].clone());
            for h in self.hooks.lock().unwrap().iter() {
                h();
            }
            if let Some(r) = self.script.lock().unwrap().pop_front() {
                return r;
            }
            Ok(texts
                .iter()
                .map(|s| format!("〔{}〕{s}", self.name))
                .collect())
        }
        fn infer_aux(
            &self,
            system: &str,
            user: &str,
            _ms: u32,
        ) -> Result<String, TranslateError> {
            self.aux_calls
                .lock()
                .unwrap()
                .push(format!("{system}|{user}"));
            if let Some(r) = self.aux_script.lock().unwrap().pop_front() {
                return r;
            }
            Ok(aux_reply(&format!("〔{}〕{user}", self.name)))
        }
    }

    /// 合法 OpenAI 兼容回复（`ai_derived::parse_content` 可直接解析）。
    fn aux_reply(text: &str) -> String {
        json!({ "choices": [{ "message": { "content": text } }] }).to_string()
    }

    fn req(texts: &[&str], scene: Scene, choice: Choice) -> RouteRequest {
        RouteRequest {
            texts: texts.iter().map(|s| s.to_string()).collect(),
            from: "en".into(),
            to: "zh".into(),
            scene,
            choice,
            gen: 0,
        }
    }
    fn ok(t: &str) -> Result<Vec<String>, TranslateError> {
        Ok(vec![t.to_string()])
    }
    fn err(e: HttpError) -> Result<Vec<String>, TranslateError> {
        Err(e)
    }

    fn router() -> (Router<Fake>, Fake, Fake) {
        let local = Fake::new(
            "local-hymt3",
            "http://127.0.0.1:8080/v1/chat/completions",
            "Hy-MT3-1.8B",
        );
        let online = Fake::new(
            "online-mock",
            "http://127.0.0.1:8090/v1/chat/completions",
            "Hunyuan-MT-7B",
        );
        let r = Router::new(local.clone(), Some(online.clone()), 64);
        (r, local, online)
    }

    #[test]
    fn t1_live_routes_local_and_t2_cache_hit() {
        let (r, local, _online) = router();
        let q = req(&["Good morning, everyone."], Scene::Live, Choice::Auto);
        let a = r.route_batch(&q);
        assert_eq!(a.backend, "local-hymt3");
        assert_eq!(a.texts, ["〔local-hymt3〕Good morning, everyone."]);
        assert_eq!(local.n_calls(), 1);
        let b = r.route_batch(&q);
        assert_eq!(b.backend, "cache");
        assert_eq!(b.cached, 1);
        assert_eq!(local.n_calls(), 1, "缓存命中零推理");
    }

    #[test]
    fn t3_movie_routes_online() {
        let (r, _, online) = router();
        let a = r.route_batch(&req(&["Good evening."], Scene::Movie, Choice::Auto));
        assert_eq!(a.backend, "online-mock");
        assert_eq!(online.n_calls(), 1);
    }

    #[test]
    fn t4_model_or_endpoint_change_does_not_cross_hit_cache() {
        let (r, local, online) = router();
        let q = req(&["Hello world."], Scene::Live, Choice::Auto);
        assert_eq!(r.route_batch(&q).backend, "local-hymt3");
        assert_eq!(r.route_batch(&q).backend, "cache", "同后端同模型命中");
        let mut c = local.cfg();
        c.model = "Hy-MT3-1.8B-v2".into();
        let other = HttpBackend::new("local-hymt3", c);
        assert_ne!(
            cache_key("Hello world.", "en", "zh", local.name(), &local.cfg()),
            cache_key("Hello world.", "en", "zh", other.name(), &other.cfg()),
            "换 model 名必须重新推理"
        );
        assert_ne!(
            cache_key("Hello world.", "en", "zh", local.name(), &local.cfg()),
            cache_key("Hello world.", "en", "zh", online.name(), &online.cfg()),
            "两通道共享缓存池但不能误命中"
        );
    }

    #[test]
    fn t5_http500_falls_back_without_retry() {
        let (r, local, online) = router();
        online.push(err(HttpError::Http {
            status: 500,
            body: "oops".into(),
        }));
        let a = r.route_batch(&req(&["Thanks for watching."], Scene::Movie, Choice::Auto));
        assert_eq!(a.backend, "local-hymt3");
        assert_eq!(online.n_calls(), 1, "5xx 立即换通道、不重试");
        assert_eq!(local.n_calls(), 1);
    }

    #[test]
    fn t6_429_counts_to_three_then_breaker() {
        let (r, _local, online) = router();
        for _ in 0..3 {
            online.push(err(HttpError::Http {
                status: 429,
                body: "rate".into(),
            }));
        }
        for n in 0..4 {
            let t = format!("Sentence {n}.");
            let a = r.route_batch(&req(&[&t], Scene::Movie, Choice::Auto));
            assert_eq!(a.backend, "local-hymt3", "429 期间回落到本地");
        }
        assert_eq!(
            online.n_calls(),
            3,
            "第 3 次失败后熔断，第 4 次 breaker_open 直接本地"
        );
        let st = r.status();
        let b = st["breakers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == "online-mock")
            .unwrap();
        assert_eq!(b["open"], true);
    }

    #[test]
    fn t7_connect_error_opens_breaker_immediately_and_no_retry() {
        let (r, local, online) = router();
        local.push(err(HttpError::Connect("WinHTTP 错误 12029".into())));
        let a = r.route_batch(&req(&["fallback please"], Scene::Live, Choice::Auto));
        assert_eq!(a.backend, "online-mock");
        assert_eq!(local.n_calls(), 1, "连接层失败不重试");
        assert_eq!(online.n_calls(), 1);
        // 冷却期内后续句直接在线，不再付 ~2s 的连接拒绝代价
        let b = r.route_batch(&req(&["second line"], Scene::Live, Choice::Auto));
        assert_eq!(b.backend, "online-mock");
        assert_eq!(local.n_calls(), 1, "熔断期内本地不再被调用");
    }

    #[test]
    fn t8_both_fail_degrades_keeping_original() {
        let (r, local, online) = router();
        local.push(err(HttpError::Connect("refused".into())));
        online.push(err(HttpError::Timeout("deadline".into())));
        let a = r.route_batch(&req(&["keep me"], Scene::Live, Choice::Auto));
        assert_eq!(a.texts, ["keep me"], "双失败保留原文，不伪造译文");
        assert!(a.degraded);
    }

    #[test]
    fn t9_movie_online_timeout_retries_once_then_switches_local() {
        let (r, local, online) = router();
        online.push(err(HttpError::Timeout("slow1".into())));
        online.push(err(HttpError::Timeout("slow2".into())));
        let a = r.route_batch(&req(&["switch"], Scene::Movie, Choice::Auto));
        assert_eq!(a.backend, "local-hymt3", "电影在线两次超时后切本地");
        assert_eq!(online.n_calls(), 2, "电影/离线才在同一后端重试一次");
        assert_eq!(local.n_calls(), 1);
        assert!(a.attempts.iter().any(|s| s.starts_with("Timeout:")));
    }

    #[test]
    fn t9b_live_timeout_switches_on_first_attempt() {
        let (r, local, online) = router();
        local.push(err(HttpError::Timeout("slow".into())));
        let a = r.route_batch(&req(&["switch fast"], Scene::Live, Choice::Auto));
        assert_eq!(a.backend, "online-mock", "直播首次超时即切在线");
        assert_eq!(local.n_calls(), 1, "直播不重试");
        assert_eq!(online.n_calls(), 1);
    }

    #[test]
    fn t10_movie_timeout_retries_same_backend_once() {
        let (r, local, online) = router();
        online.push(err(HttpError::Timeout("slow1".into())));
        online.push(ok("〔online-mock〕late but fine"));
        let a = r.route_batch(&req(&["retry me"], Scene::Movie, Choice::Auto));
        assert_eq!(a.backend, "online-mock");
        assert_eq!(a.texts, ["〔online-mock〕late but fine"]);
        assert_eq!(online.n_calls(), 2, "movie 超时在同一后端重试一次");
        assert_eq!(local.n_calls(), 0);
    }

    #[test]
    fn t11_gen_change_discards_inflight_and_does_not_write_cache() {
        let (plain, local, online) = router();
        // 模拟在途：本地后端返回译文前把 gen 从 0 拨到 1（换台）
        let slot: Arc<Mutex<Option<Arc<Router<Fake>>>>> = Arc::new(Mutex::new(None));
        let slot2 = slot.clone();
        local.on_call(move || {
            if let Some(r) = slot2.lock().unwrap().as_ref() {
                r.bump_gen();
            }
        });
        let r = Arc::new(Router::new(local.clone(), Some(online), 64));
        *slot.lock().unwrap() = Some(r.clone());
        let mut q = req(&["inflight"], Scene::Live, Choice::Auto);
        q.gen = r.current_gen();
        let a = r.route_batch(&q);
        assert!(a.discarded, "在途响应返回时 gen 已变，一律丢弃");
        assert_eq!(a.backend, "discarded");
        assert_eq!(r.status()["cache"], 0, "丢弃的响应不写缓存");
        // 开工前 gen 已变的请求也不应触后端
        let b = r.route_batch(&req(&["old gen"], Scene::Live, Choice::Auto));
        assert!(b.discarded);
        let _ = (plain, local);
    }

    #[test]
    fn t12_empty_items_are_kept_and_not_cached() {
        let (r, local, _online) = router();
        let a = r.route_batch(&req(
            &["Hello world.", "", "   ", "Good night."],
            Scene::Live,
            Choice::Auto,
        ));
        assert_eq!(a.texts[1], "");
        assert_eq!(a.texts[2], "   ");
        assert_eq!(local.n_calls(), 1, "空项不送后端；两个非空句合成一次批量请求");
        assert_eq!(r.status()["cache"], 2, "空项不占缓存");
        assert!(!a.degraded);
    }

    #[test]
    fn multi_sentence_live_batch_is_one_request_and_maps_in_order() {
        // 直播攒批（≤4 句）走一次批量请求：本地连接失败（1 次）→ 在线批量命中（1 次）。
        let (r, local, online) = router();
        local.push(err(HttpError::Connect("refused".into())));
        online.push(Ok(vec!["你好。".into(), "晚安。".into()]));
        let req_multi = RouteRequest {
            texts: vec!["Hello.".into(), "Good night.".into()],
            from: "en".into(),
            to: "zh".into(),
            scene: Scene::Live,
            choice: Choice::Auto,
            gen: r.current_gen(),
        };
        let out = r.route_batch(&req_multi);
        assert!(!out.degraded);
        assert_eq!(out.backend, "online-mock");
        assert_eq!(out.texts, ["你好。", "晚安。"], "批量结果按批内顺序回填");
        assert_eq!(local.n_calls(), 1, "本地只发一次批量请求");
        assert_eq!(online.n_calls(), 1, "在线一次请求译完整批（不再逐句 4 次）");
        assert!(out.attempts.iter().any(|a| a == "hit:online-mock"));
        // 逐句写缓存：再次请求同一批全部命中缓存，零后端调用。
        let again = r.route_batch(&RouteRequest { gen: r.current_gen(), ..req_multi });
        assert_eq!(again.backend, "cache");
        assert_eq!(again.cached, 2);
        assert_eq!((local.n_calls(), online.n_calls()), (1, 1));
    }

    #[test]
    fn batch_length_mismatch_degrades_and_caches_nothing() {
        let (r, local, _online) = router();
        local.push(Ok(vec!["only one".into()]));
        let req_multi = RouteRequest {
            texts: vec!["First.".into(), "Second.".into()],
            from: "en".into(),
            to: "zh".into(),
            scene: Scene::Live,
            choice: Choice::Local,
            gen: r.current_gen(),
        };
        let out = r.route_batch(&req_multi);
        assert!(out.degraded, "条数不符的批量回包不可信 → 整批降级");
        assert_eq!(out.texts, ["First.", "Second."], "降级保留原文");
        assert!(out.attempts.iter().any(|a| a.starts_with("batch_len:")));
        assert_eq!(r.status()["cache"], 0, "坏回包不写缓存");
    }

    #[test]
    fn t13_force_online_does_not_fall_back() {
        let (r, local, online) = router();
        online.push(err(HttpError::Http {
            status: 500,
            body: "oops".into(),
        }));
        let a = r.route_batch(&req(&["forced"], Scene::Live, Choice::Online));
        assert!(a.degraded);
        assert_eq!(a.texts, ["forced"]);
        assert_eq!(
            local.n_calls(),
            0,
            "force 模式失败直接 degraded，不偷偷换通道"
        );
    }

    #[test]
    fn cache_key_normalizes_whitespace_and_fullwidth() {
        let (_r, local, _o) = router();
        let k1 = cache_key("  Hello   world ", "en", "zh", local.name(), &local.cfg());
        let k2 = cache_key("Ｈｅｌｌｏ　world", "en", "zh", local.name(), &local.cfg());
        assert_eq!(k1, k2);
        assert_ne!(
            k1,
            cache_key("Hello world", "en", "ja", local.name(), &local.cfg())
        );
    }

    #[test]
    fn lru_evicts_oldest_entry() {
        let local = Fake::new(
            "local-hymt3",
            "http://127.0.0.1:8080/v1/chat/completions",
            "M",
        );
        let r = Router::new(local.clone(), None, 2);
        for t in ["a", "b", "c"] {
            r.route_batch(&req(&[t], Scene::Live, Choice::Auto));
        }
        assert_eq!(r.status()["cache"], 2, "超出 cacheMax 淘汰最久未用");
    }

    #[test]
    fn scene_timeouts_match_design() {
        assert_eq!(scene_timeout(Scene::Live, "local-hymt3"), 6000);
        assert_eq!(scene_timeout(Scene::Live, "online-openai"), 2500);
        assert_eq!(scene_timeout(Scene::Movie, "online-openai"), 8000);
    }

    #[test]
    fn live_online_batch_timeout_scales_with_sentence_count() {
        // 单句 2.5s；2/3/4 句分别 3.1s / 3.7s / 4.3s；超过 8 句封顶 4.5s；本地与电影场景不放宽。
        assert_eq!(request_timeout(Scene::Live, "online-openai", 1), 2500);
        assert_eq!(request_timeout(Scene::Live, "online-openai", 2), 3100);
        assert_eq!(request_timeout(Scene::Live, "online-openai", 3), 3700);
        assert_eq!(request_timeout(Scene::Live, "online-openai", 4), 4300);
        assert_eq!(request_timeout(Scene::Live, "online-openai", 12), 4500);
        assert_eq!(request_timeout(Scene::Live, "local-hymt3", 4), 6000);
        assert_eq!(request_timeout(Scene::Movie, "online-openai", 4), 8000);
    }

    /// 真机链路自检（`#[ignore]`，需本机 llama-server 在 127.0.0.1:8080 跑 Qwen3-4B 单实例）：
    /// 本地通道走真实 WinHTTP + 真实模型，在线通道走本地 mock（可注入 500/429）。
    /// 运行：`cargo test --bin fluxhub --offline backend_router_real_dual_channel -- --ignored --nocapture`
    #[test]
    #[ignore = "live: 需要本机 llama-server 在 127.0.0.1:8080 运行（Qwen3-4B）"]
    fn backend_router_real_dual_channel() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mode = Arc::new(AtomicU32::new(0)); // 0=200 / 1=500 / 2=429
        let calls = Arc::new(AtomicU32::new(0));
        let done = Arc::new(AtomicBool::new(false));
        let (m, c, d) = (mode.clone(), calls.clone(), done.clone());
        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            let deadline = Instant::now() + Duration::from_secs(60);
            while !d.load(Ordering::SeqCst) && Instant::now() < deadline {
                let (mut stream, _) = match listener.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(_) => break,
                };
                let mut buf = [0u8; 8192];
                let _ = stream.read(&mut buf);
                c.fetch_add(1, Ordering::SeqCst);
                let (status, reply) = match m.load(Ordering::SeqCst) {
                    1 => ("500 Internal Server Error", "{\"error\":\"fail\"}".to_string()),
                    2 => ("429 Too Many Requests", "{\"error\":\"rate\"}".to_string()),
                    _ => ("200 OK", json!({
                        "choices": [{ "message": { "content": "〔在线〕Good morning, everyone." } }]
                    }).to_string()),
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        let local = HttpBackend::new("local-hymt3", default_local_cfg());
        let online = HttpBackend::new(
            "online-mock",
            CloudCfg {
                provider: "openai".into(),
                endpoint: format!("http://127.0.0.1:{port}/v1/chat/completions"),
                api_key: "sk-test".into(),
                model: "mock-mt".into(),
                allow_private: true,
            },
        );
        let r = Router::new(local.clone(), Some(online), 64);
        let q = req(&["Good morning, everyone."], Scene::Live, Choice::Auto);
        let a = r.route_batch(&q);
        assert_eq!(
            a.backend, "local-hymt3",
            "直播应命中本机真实模型：{:?}",
            a.attempts
        );
        assert!(!a.degraded && !a.texts[0].is_empty());
        let b = r.route_batch(&q);
        assert_eq!(b.backend, "cache", "同句二次请求零推理");
        let m = req(&["Good evening, everyone."], Scene::Movie, Choice::Auto);
        let c = r.route_batch(&m);
        assert_eq!(c.backend, "online-mock", "电影应路由在线：{:?}", c.attempts);
        mode.store(1, Ordering::SeqCst);
        let d = r.route_batch(&req(&["Thanks for watching."], Scene::Movie, Choice::Auto));
        assert_eq!(
            d.backend, "local-hymt3",
            "在线 500 应回落本地：{:?}",
            d.attempts
        );
        mode.store(2, Ordering::SeqCst);
        for n in 0..4 {
            let t = format!("Sentence {n}.");
            let e = r.route_batch(&req(&[&t], Scene::Movie, Choice::Auto));
            assert_eq!(
                e.backend, "local-hymt3",
                "429 熔断期间直接本地：{:?}",
                e.attempts
            );
        }
        assert_eq!(calls.load(Ordering::SeqCst), 4, "429 只调 3 次后熔断");
        done.store(true, Ordering::SeqCst);
        let _ = server.join();
    }

    #[test]
    fn single_local_endpoint_defaults_to_qwen3_on_8080_for_aux_and_translation() {
        let cfg = default_local_cfg();
        assert_eq!(cfg.endpoint, "http://127.0.0.1:8080/v1/chat/completions");
        assert_eq!(cfg.model, "Qwen3-4B-Instruct-2507-Q5_K_M");
        assert!(cfg.allow_private);
        // 单模型：aux 与翻译共用同一个本地后端（8080 Qwen3），不再有独立的 8081 / local-qwen3。
        let local = Fake::new(
            "local-hymt3",
            "http://127.0.0.1:8080/v1/chat/completions",
            "Qwen3-4B-Instruct-2507-Q5_K_M",
        );
        let r = Router::new(local.clone(), None, 32);
        let out = r.route_aux("sys", "你好", 1000, true);
        assert!(out.is_ok(), "aux 应命中本地 Qwen3: {out:?}");
        assert_eq!(local.n_aux_calls(), 1);
        let a = r.route_batch(&req(&["Good morning."], Scene::Live, Choice::Local));
        assert_eq!(a.backend, "local-hymt3");
        assert_eq!(local.n_calls(), 1, "翻译与 aux 同走单实例");
        let st = r.status();
        assert_eq!(st["local"], "local-hymt3");
        assert!(st.get("auxLocal").is_none(), "单模型模式不再暴露 auxLocal");
        assert_eq!(r.local_cfg().endpoint, "http://127.0.0.1:8080/v1/chat/completions");
    }

    #[test]
    fn health_probe_marks_unhealthy_loopback_without_listener() {
        let local = HttpBackend::new(
            "local-hymt3",
            CloudCfg {
                provider: "openai".into(),
                endpoint: "http://127.0.0.1:65530/v1/chat/completions".into(),
                api_key: String::new(),
                model: "M".into(),
                allow_private: true,
            },
        );
        let r = Router::new(local.clone(), None, 8);
        assert!(!probe_health_once(&local, 300), "无监听端口探活应失败");
        r.mark_healthy(local.name(), false);
        let st = r.status();
        assert_eq!(st["breakers"][0]["open"], true);
        // 5s 探活反复失败时冷却窗必须续期：否则 15s 一到就有一次半开探测（直播每批白等 ~2s）。
        {
            let mut g = r.inner.lock().unwrap();
            let b = g.breakers.get_mut(local.name()).unwrap();
            b.open_until = Some(Instant::now() - Duration::from_secs(1));
            assert!(!b.is_open(Instant::now()));
        }
        r.mark_healthy(local.name(), false);
        let st = r.status();
        assert_eq!(st["breakers"][0]["open"], true, "再次探活失败会重新打开冷却窗");
    }

    // ---- 批 2.5 / D1、D3、D4 验收口径 ----

    #[test]
    fn d1_prod_shares_the_single_live_gen_source() {
        let r = prod();
        assert_eq!(
            r.current_gen(),
            crate::live_state::current_gen(),
            "生产 router 与 live_state 同源"
        );
        let g = crate::live_state::bump_live_gen();
        assert_eq!(r.current_gen(), g, "任一侧 bump 立刻对另一侧可见");
    }

    #[test]
    fn d1_from_args_ignores_foreign_gen() {
        let q = RouteRequest::from_args(&json!({ "text": "x", "gen": 999 }));
        assert_eq!(q.gen, crate::live_state::current_gen());
    }

    #[test]
    fn d3_busy_switches_channel_without_retry_or_breaker() {
        let (r, local, _online) = router();
        local.push(err(HttpError::Busy("在途翻译请求已达 8 路上限".into())));
        let a = r.route_batch(&req(&["busy"], Scene::Live, Choice::Auto));
        assert_eq!(local.n_calls(), 1, "Busy 不重试");
        assert!(a.attempts.iter().any(|s| s.starts_with("Busy:")));
        assert_eq!(a.backend, "online-mock", "直接换通道而非重试");
        let st = r.status();
        let lb = st["breakers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["name"] == "local-hymt3")
            .unwrap();
        assert_eq!(lb["failures"], 0, "Busy 不计入 failures");
        assert_eq!(lb["open"], false, "Busy 不开熔断");
    }

    #[test]
    fn d3_busy_does_not_trigger_movie_retry() {
        let (r, local, _online) = router();
        local.push(err(HttpError::Busy("cap".into())));
        local.push(ok("〔local〕should-not-be-used"));
        let a = r.route_batch(&req(&["busy-movie"], Scene::Movie, Choice::Local));
        assert_eq!(local.n_calls(), 1, "movie 的重试只针对 Timeout");
        assert!(a.degraded);
    }

    #[test]
    fn d3_status_exposes_inflight() {
        let (r, _, _) = router();
        let st = r.status();
        assert!(st["inflight"].is_number());
        assert_eq!(st["inflightMax"], 8);
        assert_eq!(st["gen"], r.current_gen());
    }

    #[test]
    fn d4_cache_lookup_and_store_share_one_pool() {
        let (r, _local, _online) = router();
        let cfg = default_local_cfg();
        let k = cache_key("Hello", "en", "zh", "local-hymt3", &cfg);
        assert!(r.cache_lookup(&k).is_none());
        assert!(r.cache_store(k.clone(), "你好".into()));
        assert_eq!(r.cache_lookup(&k).as_deref(), Some("你好"));
        assert_eq!(r.cache_len(), 1);
        assert_eq!(r.status()["cache"], 1);
        let k2 = cache_key("Other", "en", "zh", "local-hymt3", &cfg);
        let old_gen = r.current_gen();
        r.bump_gen();
        // 在途响应带着开工时的旧代次回来：与写缓存同一把锁里判掉。
        assert!(
            !r.cache_insert_if_gen(k2, "不该写".into(), old_gen),
            "旧代次不写缓存"
        );
        assert_eq!(r.cache_len(), 1);
    }

    #[test]
    fn cache_store_without_captured_gen_never_flakes_on_concurrent_bump() {
        let (r, _local, _online) = router();
        let g0 = r.current_gen();
        r.bump_gen(); // 模拟并发单测推动了全局代次
        assert!(
            r.cache_store("k-cur".into(), "v".into()),
            "写入时按当前代次落库，不因 bump 返回 false"
        );
        assert_eq!(r.cache_lookup("k-cur").as_deref(), Some("v"));
        assert!(
            !r.cache_store_if_gen("k-old".into(), "v".into(), g0),
            "显式旧代次仍必须拒写"
        );
        assert!(
            r.cache_store_if_gen("k-new".into(), "v".into(), r.current_gen()),
            "显式当前代次可写"
        );
        assert!(r.cache_lookup("k-old").is_none());
    }

    /// 0.6.56 的键公式（复现以做「逐字一致」的硬机检）。
    fn legacy_key(text: &str, from: &str, to: &str, backend: &str, cfg: &CloudCfg) -> String {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        for part in [
            crate::asr::norm_for_cache(text).as_str(),
            from,
            to,
            cfg.provider.as_str(),
            cfg.model.as_str(),
            cfg.endpoint.trim(),
            backend,
        ] {
            h.update(part.as_bytes());
            h.update([0x1f]);
        }
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn d8_mt_key_is_byte_identical_to_legacy() {
        let cfg = default_local_cfg();
        let k = cache_key("Hello world.", "en", "zh", "local-hymt3", &cfg);
        assert_eq!(
            k,
            legacy_key("Hello world.", "en", "zh", "local-hymt3", &cfg),
            "mt 不破坏既有缓存"
        );
        assert_eq!(
            cache_key_task(TASK_MT, "Hello world.", "en", "zh", "local-hymt3", &cfg),
            k
        );
        assert!(!k.contains(':'), "历史 mt 键是纯十六进制");
        assert_eq!(task_of_key(&k), TASK_MT);
    }

    #[test]
    fn d8_non_mt_tasks_get_own_namespace() {
        let cfg = default_local_cfg();
        let mt = cache_key("Hello world.", "en", "zh", "local-hymt3", &cfg);
        let aux = cache_key_task(TASK_AI_AUX, "Hello world.", "en", "zh", "local-hymt3", &cfg);
        let epg = cache_key_task("epg", "Hello world.", "en", "zh", "local-hymt3", &cfg);
        assert_ne!(aux, mt);
        assert_ne!(epg, aux);
        assert_ne!(
            aux.trim_start_matches("ai_aux:"),
            mt,
            "task 也进 hash 输入，不是只换前缀"
        );
        assert!(aux.starts_with("ai_aux:"));
        assert_eq!(task_of_key(&aux), TASK_AI_AUX);
        assert_eq!(task_of_key(&epg), "epg");
        assert_eq!(
            task_of_key(&cache_key_task("bad:task", "x", "en", "zh", "b", &cfg)),
            TASK_MT,
            "含冒号的 task 归一到 mt，不破坏前缀解析"
        );
    }

    #[test]
    fn d8_cache_by_task_counts_and_eviction_updates_partitions() {
        let local = Fake::new(
            "local-hymt3",
            "http://127.0.0.1:8080/v1/chat/completions",
            "Hy-MT3-1.8B",
        );
        let r = Router::new(local, None, 2);
        let cfg = default_local_cfg();
        let k1 = cache_key_task("epg", "A", "en", "zh", "b", &cfg);
        let k2 = cache_key("B", "en", "zh", "b", &cfg);
        let k3 = cache_key_task(TASK_AI_AUX, "C", "en", "zh", "b", &cfg);
        assert!(r.cache_store(k1, "x".into()));
        assert!(r.cache_store(k2, "y".into()));
        let st = r.status();
        assert_eq!(st["cacheByTask"]["mt"], 1);
        assert_eq!(st["cacheByTask"]["epg"], 1);
        assert_eq!(st["inflightByTask"]["mt"].as_u64().is_some(), true);
        assert_eq!(st["inflightMaxByTask"]["ai_aux"], 2);
        assert!(r.cache_store(k3, "z".into()), "触发 LRU 淘汰最旧的 epg 键");
        assert_eq!(r.cache_len(), 2);
        let st2 = r.status();
        assert!(
            st2["cacheByTask"].get("epg").is_none(),
            "淘汰后该分区归零并移除"
        );
        assert_eq!(st2["cacheByTask"]["mt"], 1);
        assert_eq!(st2["cacheByTask"]["ai_aux"], 1);
        r.clear_cache();
        assert_eq!(r.status()["cacheByTask"].as_object().unwrap().len(), 0);
    }

    #[test]
    fn ai_status_aggregates_translation_live_and_voice() {
        let v = ai_status();
        assert!(v["translation"]["inflightByTask"].is_object());
        assert!(v["translation"]["cacheByTask"].is_object());
        assert_eq!(v["translation"]["inflightMaxByTask"]["ai_aux"], 2);
        assert_eq!(v["live"]["segmentCap"], 64);
        assert!(v["voice"]["phase"].is_string());
        assert_eq!(v["tasks"][0], TASK_MT);
        // gen 可能被并发的 live_state 单测 bump，只断言它是当前代次之一的数值。
        assert!(v["gen"].is_number());
    }

    // ---- D4 缓存落盘（假盘，不起库/不联网）----

    #[derive(Default)]
    struct MockDisk {
        rows: Arc<Mutex<Vec<CacheRecord>>>,
        deletes: Arc<Mutex<Vec<String>>>,
        clears: Arc<AtomicU64>,
    }

    impl CacheDisk for MockDisk {
        fn load(&self, limit: usize) -> Vec<CacheRecord> {
            let rows = self.rows.lock().unwrap();
            let skip = rows.len().saturating_sub(limit);
            rows[skip..].to_vec()
        }
        fn put(&self, rec: &CacheRecord) {
            let mut rows = self.rows.lock().unwrap();
            if let Some(slot) = rows.iter_mut().find(|r| r.key == rec.key) {
                *slot = rec.clone();
            } else {
                rows.push(rec.clone());
            }
        }
        fn delete(&self, keys: &[String]) {
            let mut rows = self.rows.lock().unwrap();
            rows.retain(|r| !keys.contains(&r.key));
            self.deletes.lock().unwrap().extend(keys.iter().cloned());
        }
        fn clear(&self) {
            self.rows.lock().unwrap().clear();
            self.clears.fetch_add(1, Ordering::SeqCst);
        }
        fn trim(&self, keep: usize) {
            let extra: Vec<String> = {
                let mut rows = self.rows.lock().unwrap();
                if rows.len() > keep {
                    let cut = rows.len() - keep;
                    let extra: Vec<String> = rows[..cut].iter().map(|r| r.key.clone()).collect();
                    rows.drain(..cut);
                    extra
                } else {
                    Vec::new()
                }
            };
            if !extra.is_empty() {
                self.delete(&extra);
            }
        }
    }

    fn disk_request(texts: &[&str], gen: u64) -> RouteRequest {
        RouteRequest {
            texts: texts.iter().map(|s| s.to_string()).collect(),
            from: "en".into(),
            to: "zh".into(),
            scene: Scene::Live,
            choice: Choice::Local,
            gen,
        }
    }

    #[test]
    fn disk_write_through_then_reload_hits_without_backend_call() {
        let disk = Arc::new(MockDisk::default());
        let local = Fake::new(
            "local-hymt3",
            "http://127.0.0.1:8080/v1/chat/completions",
            "Hy-MT3",
        );
        let calls = local.calls.clone();
        let r1 = Router::new(local.clone(), None, 8);
        assert_eq!(r1.attach_disk(disk.clone()), 0, "空盘启动回灌 0 条");
        assert!(r1.status()["persisted"].as_bool().unwrap());
        let gen = r1.current_gen();
        let out = r1.route_batch(&disk_request(&["Hello", "World"], gen));
        assert!(!out.degraded);
        assert_eq!(calls.lock().unwrap().len(), 1, "两句合成一次批量请求");
        let rows = disk.rows.lock().unwrap().clone();
        assert_eq!(rows.len(), 2, "写穿透：两条都落盘");
        assert!(rows
            .iter()
            .all(|r| r.backend == "local-hymt3" && r.from == "en" && r.to == "zh"));
        assert!(rows
            .iter()
            .any(|r| r.source == "Hello" && r.result == "〔local-hymt3〕Hello"));
        assert!(rows.iter().all(|r| r.created_at > 0));

        // 模拟重启：新 Router 挂同一块盘 → 回灌 2 条，再请求零后端调用
        let r2 = Router::new(local.clone(), None, 8);
        assert_eq!(r2.attach_disk(disk.clone()), 2);
        assert_eq!(r2.cache_len(), 2);
        let before = calls.lock().unwrap().len();
        let out2 = r2.route_batch(&disk_request(&["Hello", "World"], r2.current_gen()));
        assert_eq!(out2.cached, 2);
        assert_eq!(out2.backend, "cache");
        assert_eq!(
            calls.lock().unwrap().len(),
            before,
            "重启后命中落盘缓存零推理"
        );
        let st = r2.status();
        assert_eq!(st["cacheByTask"]["mt"], 2, "落盘回灌后 D8 分区计数同样恢复");
    }

    #[test]
    fn attach_disk_drops_expired_aux_rows_and_keeps_fresh_or_mt() {
        let disk = Arc::new(MockDisk::default());
        let now = crate::util::now_ms() as i64;
        let old_aux = format!("epg:{}", "a".repeat(8));
        let fresh_aux = format!("summary:{}", "b".repeat(8));
        let old_mt = "c".repeat(16);
        for (key, created_at) in [
            (old_aux.clone(), now - AUX_CACHE_TTL_MS - 1_000),
            (fresh_aux.clone(), now - 1_000),
            (old_mt.clone(), now - AUX_CACHE_TTL_MS * 10),
        ] {
            disk.rows.lock().unwrap().push(CacheRecord {
                key,
                result: "v".into(),
                created_at,
                ..Default::default()
            });
        }
        let local = Fake::new(
            "local-hymt3",
            "http://127.0.0.1:8080/v1/chat/completions",
            "Hy-MT3",
        );
        let r = Router::new(local, None, 8);
        assert_eq!(r.attach_disk(disk.clone()), 2, "过期 aux 不回灌，其余照常");
        assert!(r.cache_lookup(&old_aux).is_none(), "过期 aux 不复活");
        assert_eq!(r.cache_lookup(&fresh_aux).as_deref(), Some("v"));
        assert_eq!(r.cache_lookup(&old_mt).as_deref(), Some("v"), "mt 缓存不受 aux 保质期限制");
        let keys: Vec<String> = disk.rows.lock().unwrap().iter().map(|x| x.key.clone()).collect();
        assert!(!keys.contains(&old_aux), "过期 aux 同步从库里删掉");
        assert!(keys.contains(&fresh_aux) && keys.contains(&old_mt));
    }

    #[test]
    fn disk_eviction_and_clear_stay_in_sync_with_db() {
        let disk = Arc::new(MockDisk::default());
        // 预置 4 条，容量 2：只回灌最新 2 条，旧 2 条从盘里删掉
        for i in 0..4 {
            disk.rows.lock().unwrap().push(CacheRecord {
                key: format!("k{i}"),
                result: format!("v{i}"),
                created_at: i,
                ..Default::default()
            });
        }
        let local = Fake::new(
            "local-hymt3",
            "http://127.0.0.1:8080/v1/chat/completions",
            "Hy-MT3",
        );
        let r = Router::new(local, None, 2);
        assert_eq!(r.attach_disk(disk.clone()), 2, "只回灌容量内的最新记录");
        assert_eq!(r.cache_len(), 2);
        {
            let rows = disk.rows.lock().unwrap();
            assert_eq!(rows.len(), 2);
            assert!(
                rows.iter().all(|x| x.key == "k2" || x.key == "k3"),
                "最旧的 k0/k1 被裁剪"
            );
        }
        let dels = disk.deletes.lock().unwrap().clone();
        assert_eq!(dels, vec!["k0".to_string(), "k1".to_string()]);

        // 写穿透触发 LRU 淘汰：k2 被命中后移到队尾，新键插入时淘汰 k3，且同步从盘里删除
        assert_eq!(r.cache_lookup("k2").as_deref(), Some("v2"));
        assert!(r.cache_store("k-new".into(), "vn".into()));
        assert_eq!(r.cache_len(), 2);
        {
            let rows = disk.rows.lock().unwrap();
            let keys: Vec<&str> = rows.iter().map(|x| x.key.as_str()).collect();
            assert!(
                keys.contains(&"k-new") && keys.contains(&"k2"),
                "k2 被命中移到队尾，k3 应被淘汰：{keys:?}"
            );
            assert!(!keys.contains(&"k3"), "淘汰键必须从落盘同步删除");
        }
        // 清缓存同步清表
        r.clear_cache();
        assert_eq!(disk.rows.lock().unwrap().len(), 0);
        assert_eq!(disk.clears.load(Ordering::SeqCst), 1);
        assert_eq!(r.cache_len(), 0);
    }

    #[test]
    fn disk_write_respects_gen_isolation() {
        let disk = Arc::new(MockDisk::default());
        let local = Fake::new(
            "local-hymt3",
            "http://127.0.0.1:8080/v1/chat/completions",
            "Hy-MT3",
        );
        let r = Router::new(local, None, 4);
        r.attach_disk(disk.clone());
        let stale_gen = r.current_gen();
        r.bump_gen();
        assert!(!r.cache_insert_if_gen("k".into(), "v".into(), stale_gen));
        assert_eq!(disk.rows.lock().unwrap().len(), 0, "旧代次不写内存也不落盘");
    }

    /// 真机在线端到端（`#[ignore]`）：需要用户提供硅基流动 Key。
    ///
    /// 运行：
    /// ```
    /// FLUXHUB_ONLINE_API_KEY=sk-xxx cargo test --bin fluxhub --offline -- --ignored online_real_siliconflow_end_to_end
    /// ```
    #[test]
    #[ignore = "真机在线：需设置 FLUXHUB_ONLINE_API_KEY（硅基流动 tencent/Hunyuan-MT-7B）"]
    fn online_real_siliconflow_end_to_end() {
        let key = std::env::var("FLUXHUB_ONLINE_API_KEY")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .expect("需要环境变量 FLUXHUB_ONLINE_API_KEY（硅基流动 sk-…）");
        let endpoint = std::env::var("FLUXHUB_ONLINE_ENDPOINT")
            .unwrap_or_else(|_| translate_online::PRESET_ENDPOINT.to_string());
        let model = std::env::var("FLUXHUB_ONLINE_MODEL")
            .unwrap_or_else(|_| translate_online::PRESET_MODEL.to_string());
        let cfg = CloudCfg {
            provider: "openai".into(),
            endpoint,
            api_key: key,
            model,
            allow_private: false,
        };
        // 走与生产一致的调度层（force online，单句 + 4 句批量）+ 真实 WinHTTP 栈
        let local = HttpBackend::new("local-hymt3", default_local_cfg());
        let r = Router::new(local, Some(HttpBackend::new("online-openai", cfg)), 32);
        let gen = r.current_gen();
        let started = Instant::now();
        let req = RouteRequest {
            texts: vec![
                "Good morning, everyone.".into(),
                "The train leaves at nine o'clock.".into(),
                "Please keep your ticket ready.".into(),
                "Thank you for watching.".into(),
            ],
            from: "en".into(),
            to: "zh".into(),
            scene: Scene::Movie,
            choice: Choice::Online,
            gen,
        };
        let out = r.route_batch(&req);
        assert!(!out.degraded, "真实在线调用失败：{:?}", out.attempts);
        assert_eq!(out.backend, "online-openai");
        assert_eq!(out.texts.len(), 4);
        for (src, dst) in req.texts.iter().zip(out.texts.iter()) {
            assert!(!dst.trim().is_empty(), "空译文：{src}");
            assert_ne!(dst, src, "译文不能等于英文原文：{src}");
            assert!(
                dst.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
                "应含中文：{dst}"
            );
        }
        // 同句二次请求命中缓存（0 推理）；必须用同一通道（Choice::Online）才会查 online 键
        let again_req = RouteRequest {
            texts: vec!["Good morning, everyone.".into()],
            from: "en".into(),
            to: "zh".into(),
            scene: Scene::Movie,
            choice: Choice::Online,
            gen,
        };
        let again = r.route_batch(&again_req);
        assert_eq!(again.cached, 1);
        assert_eq!(again.backend, "cache");
        eprintln!(
            "online real e2e ok: {} 句 {:?}ms → {:?}",
            out.texts.len(),
            started.elapsed().as_millis(),
            out.texts
        );
    }

    // ---- P1：aux 固定接口（ai_derived 接入）----

    #[test]
    fn aux_online_first_then_local_on_5xx_and_429() {
        let (r, local, online) = router();
        let a = r.route_aux("sys", "u1", 1000, false).unwrap();
        assert_eq!(a.backend, "online-mock");
        assert_eq!(a.key_backend, AUX_KEY_ONLINE);
        assert!(a.text.contains("〔online-mock〕"));
        assert_eq!((online.n_aux_calls(), local.n_aux_calls()), (1, 0));

        for status in [500u32, 429] {
            online.push_aux(Err(HttpError::Http {
                status,
                body: "boom".into(),
            }));
            let f = r.route_aux("sys", &format!("u{status}"), 1000, false).unwrap();
            assert_eq!(f.backend, "local-hymt3", "{status} 应回落本地");
            assert_eq!(f.key_backend, AUX_KEY_LOCAL, "本地结果用本地键标签");
            assert!(
                f.attempts.iter().any(|s| s.starts_with("Counted:online-mock")),
                "{:?}",
                f.attempts
            );
        }
        assert_eq!(local.n_aux_calls(), 2);
    }

    #[test]
    fn aux_connect_error_opens_online_breaker_immediately() {
        let (r, local, online) = router();
        online.push_aux(Err(HttpError::Connect("WinHTTP 12029".into())));
        let a = r.route_aux("sys", "u", 1000, false).unwrap();
        assert_eq!(a.backend, "local-hymt3", "连接层失败立即回落本地");
        let b = r.route_aux("sys", "u2", 1000, false).unwrap();
        assert_eq!(b.backend, "local-hymt3");
        assert_eq!(online.n_aux_calls(), 1, "熔断期内不再调在线");
        assert!(
            b.attempts.iter().any(|s| s == "breaker_open:online-mock"),
            "{:?}",
            b.attempts
        );
        assert_eq!(local.n_aux_calls(), 2);
        let st = r.status();
        let ob = st["breakers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == "online-mock")
            .unwrap();
        assert_eq!(ob["open"], true);
    }

    #[test]
    fn aux_busy_is_not_a_failure_and_does_not_open_breaker() {
        let (r, local, online) = router();
        online.push_aux(Err(HttpError::Busy("ai_aux 在途已满 2 路".into())));
        let f = r.route_aux("sys", "u", 1000, false).unwrap_err();
        assert_eq!(f.kind, AuxFailKind::Busy);
        assert_eq!(f.attempts.len(), 1, "Busy 不重试、不换通道：{:?}", f.attempts);
        assert_eq!(local.n_aux_calls(), 0, "同一个 ai_aux 桶，换通道也拿不到配额");
        assert!(!f.attempted, "在途饱和没真发包：INFERENCES / FAILURES 都不许计");
        let st = r.status();
        let ob = st["breakers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == "online-mock")
            .unwrap();
        assert_eq!(ob["failures"], 0, "Busy 不计故障");
        assert_eq!(ob["open"], false, "Busy 不熔断");
        assert_eq!(online.n_aux_calls(), 1);
    }

    #[test]
    fn aux_local_only_never_reads_or_calls_online() {
        let (r, local, online) = router();
        assert_eq!(r.aux_plan(true).len(), 1, "local_only 计划里只有本地");
        assert_eq!(r.aux_plan(true)[0].key_backend, AUX_KEY_LOCAL);
        let a = r.route_aux("sys", "u", 1000, true).unwrap();
        assert_eq!(a.backend, "local-hymt3");
        assert_eq!(online.n_aux_calls(), 0, "local_only 永不触网");
        assert_eq!(local.n_aux_calls(), 1);
        assert!(!a.attempts.iter().any(|s| s.contains("online")));
    }

    #[test]
    fn aux_policy_reject_does_not_fall_back_or_count_breaker() {
        let (r, local, online) = router();
        for code in [
            crate::ai_guard::ERR_CLOUD_DISABLED,
            crate::ai_guard::ERR_DAILY_CAP,
            crate::ai_guard::ERR_USAGE_UNAVAILABLE,
        ] {
            online.push_aux(Err(HttpError::Other(code.into())));
            let f = match r.route_aux("sys", &format!("u-{code}"), 1000, false) {
                Ok(_) => panic!("{code} 必须拒绝"),
                Err(f) => f,
            };
            assert_eq!(f.kind, AuxFailKind::Policy, "{code}");
            assert_eq!(f.message, code);
            assert!(!f.attempted, "策略拒绝发生在出网前，不计推理");
        }
        assert_eq!(local.n_aux_calls(), 0, "策略拒绝绝不回退本地");
        let st = r.status();
        let ob = st["breakers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == "online-mock")
            .unwrap();
        assert_eq!(ob["failures"], 0, "策略拒绝不算后端故障");
        assert_eq!(ob["open"], false);
    }

    #[test]
    fn aux_both_channels_fail_is_failed_and_both_breakers_count() {
        let (r, local, online) = router();
        online.push_aux(Err(HttpError::Http {
            status: 503,
            body: "down".into(),
        }));
        local.push_aux(Err(HttpError::Connect("WinHTTP 12029".into())));
        let f = match r.route_aux("sys", "u", 1000, false) {
            Ok(_) => panic!("双通道失败必须报错"),
            Err(f) => f,
        };
        assert_eq!(f.kind, AuxFailKind::Failed);
        assert!(f.attempted, "两条通道都真发过包");
        assert!(
            f.attempts.iter().any(|s| s.starts_with("Counted:online-mock")),
            "{:?}",
            f.attempts
        );
        assert!(
            f.attempts
                .iter()
                .any(|s| s.starts_with("Connect:local-hymt3")),
            "{:?}",
            f.attempts
        );
        assert_eq!((online.n_aux_calls(), local.n_aux_calls()), (1, 1));
        let st = r.status();
        for name in ["online-mock", "local-hymt3"] {
            let b = st["breakers"]
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["name"] == name)
                .unwrap();
            assert!(b["failures"].as_u64().unwrap() >= 1, "{name} 应记故障");
        }
    }

    #[test]
    fn swap_online_cfg_keeps_breaker_unless_explicitly_reset() {
        let (r, _local, online) = router();
        online.push_aux(Err(HttpError::Connect("WinHTTP 12029".into())));
        let _ = r.route_aux("sys", "u", 1000, false); // 在线 Connect → 熔断打开
        assert!(r.breaker_open("online-mock"));
        let new_cfg = CloudCfg {
            model: "swapped-model".into(),
            ..online.cfg()
        };
        // settings 里 AI 开关翻转：只换 cfg，不复位熔断
        assert!(r.swap_online_cfg(new_cfg.clone(), false));
        assert_eq!(online.cfg(), new_cfg, "配置已换新");
        assert!(r.breaker_open("online-mock"), "只换配置绝不清在线熔断");
        // 插件配置真改了（换 Key / 端点）才允许复位
        assert!(r.swap_online_cfg(new_cfg, true));
        assert!(!r.breaker_open("online-mock"), "显式复位才清熔断");
    }

    #[test]
    fn online_cfg_after_refresh_shares_the_ready_cfg_source() {
        // `infer_cached` 的放行闸与调度层在线 cfg 必须同源：两边都只认 `ready_cfg()`。
        // 单测进程云开关 fail-closed → ready_cfg() 恒 None → 刷新后应恰好是占位兜底配置。
        let ready = translate_online::ready_cfg();
        assert_eq!(
            refresh_online_cfg_only(),
            ready.is_some(),
            "返回值与放行闸同源"
        );
        let cfg = prod().online.as_ref().unwrap().cfg();
        assert_eq!(
            cfg,
            ready.unwrap_or_else(online_fallback_cfg),
            "在线 cfg 与 ready_cfg() 同源（开关翻转后自动跟上真实端点）"
        );
    }

    #[test]
    fn aux_cache_key_is_isolated_per_backend() {
        let (_r, local, online) = router();
        let lo = cache_key_task(
            TASK_AI_AUX,
            "prompt",
            "ai",
            "ai",
            AUX_KEY_ONLINE,
            &online.cfg(),
        );
        let lc = cache_key_task(
            TASK_AI_AUX,
            "prompt",
            "ai",
            "ai",
            AUX_KEY_LOCAL,
            &local.cfg(),
        );
        assert_ne!(lo, lc, "在线键与本地键必须分开");
        assert!(lo.starts_with("ai_aux:") && lc.starts_with("ai_aux:"));
        // 在线标签沿用老值：同一 cfg 下与迁移前逐字一致（老缓存不被破坏）
        assert_eq!(
            lo,
            cache_key_task(TASK_AI_AUX, "prompt", "ai", "ai", "ai-derived", &online.cfg())
        );
        // 万一在线端点被配成与本机相同：cfg 相同但标签不同，仍不串键
        assert_ne!(
            cache_key_task(TASK_AI_AUX, "prompt", "ai", "ai", AUX_KEY_ONLINE, &local.cfg()),
            cache_key_task(TASK_AI_AUX, "prompt", "ai", "ai", AUX_KEY_LOCAL, &local.cfg())
        );
    }
}
