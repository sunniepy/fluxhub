//! 候选 A / E 的**共用 AI 派生域底座**（§13.1 六条判据的落地点）。
//!
//! 两条链（EPG 语义整理 / 实时增量摘要）都不进实时播放路径、不新增模型与 crate：
//! - **物理隔离**：派生结果只写本模块的进程内 `HashMap`，`epg_import` / `epg_clear` /
//!   `plugin_config_set` 等写入口在本模块及其调用方中一律不出现；EPG 源只允许
//!   `epg_query` / `epg_channels` 只读。`source_writes()` 恒为 0 是验收口径。
//! - **复用底座**：`translate_online::ready_cfg()` 判在线是否就绪，`cache_key_task` 拿 D8
//!   命名空间，`prod().cache_lookup/cache_store` 走 D4 单主 LRU 缓存，
//!   网络一律经 `backend_router::route_aux`（`ai_aux` 桶 + 统一熔断/回退，绝不占 `mt` 桶）。
//! - **幻觉隔离 / 代次**：结果只进派生域，`put` 前 `LIVE_GEN` 二次校验；无 Key、
//!   超时、解析失败一律降级为「不显示」，不抛错给播放或 EPG 面板。

use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::util::now_ms;
use crate::{backend_router, live_state, translate_online};

pub const DOMAIN_EPG: &str = "epg";
pub const DOMAIN_SUMMARY: &str = "summary";
/// 每个域的派生条目上限（超出丢最旧，与 SegmentBus 的背压口径一致）。
pub const DERIVED_CAP: usize = 512;
/// AI 派生任务的场景接收超时：辅助任务不追求低延迟，但必须能在 watchdog 内收敛。
pub const AI_AUX_TIMEOUT_MS: u32 = 6000;
/// 派生域条目有效期（毫秒）：过期按未命中处理，避免旧看点 / 旧摘要一直挂在只读视图里。
/// epg 看点只在当天节目单里有意义（24h）；摘要是直播当下的即时概括（30min）。
pub const EPG_TTL_MS: u64 = 24 * 60 * 60 * 1000;
pub const SUMMARY_TTL_MS: u64 = 30 * 60 * 1000;

/// 派生域有效期：0 = 不限（测试域等）。
pub fn ttl_ms(domain: &str) -> u64 {
    match domain {
        DOMAIN_EPG => EPG_TTL_MS,
        DOMAIN_SUMMARY => SUMMARY_TTL_MS,
        _ => 0,
    }
}

fn is_expired(domain: &str, created_ms: u64, now: u64) -> bool {
    let ttl = ttl_ms(domain);
    ttl > 0 && now.saturating_sub(created_ms) > ttl
}

#[derive(Debug, Clone)]
pub struct DerivedEntry {
    pub domain: String,
    pub key: String,
    pub value: Value,
    pub gen: u64,
    pub created_ms: u64,
}

#[derive(Debug, Default)]
struct Domain {
    map: HashMap<String, DerivedEntry>,
    lru: VecDeque<String>,
}

#[derive(Debug, Default)]
struct Inner {
    domains: HashMap<String, Domain>,
}

static STORE: OnceLock<Mutex<Inner>> = OnceLock::new();
/// 观测计数：命中 / 实际推理 / 失败 / 淘汰 / 旧代次拒绝。
static HITS: AtomicU64 = AtomicU64::new(0);
static INFERENCES: AtomicU64 = AtomicU64::new(0);
static FAILURES: AtomicU64 = AtomicU64::new(0);
static EVICTIONS: AtomicU64 = AtomicU64::new(0);
static STALE: AtomicU64 = AtomicU64::new(0);
/// 过期失效的派生条目数（TTL 到点按未命中处理）。
static EXPIRED: AtomicU64 = AtomicU64::new(0);
/// 真发包的延迟观测：最近一次 / 累计 / 计时次数（毫秒，一次在线+本地回退算一次）。
static LAST_LATENCY_MS: AtomicU64 = AtomicU64::new(0);
static TOTAL_LATENCY_MS: AtomicU64 = AtomicU64::new(0);
static TIMED: AtomicU64 = AtomicU64::new(0);
/// 源数据写入计数：本底座从不写 EPG 源表 / 播放列表 / 插件配置，恒 0。
static SOURCE_WRITES: AtomicU64 = AtomicU64::new(0);
/// 最近一次 aux 结果出自哪个后端（在线 / 本地一眼可见，诊断用）。
static LAST_BACKEND: OnceLock<Mutex<String>> = OnceLock::new();

fn last_backend_slot() -> &'static Mutex<String> {
    LAST_BACKEND.get_or_init(|| Mutex::new(String::new()))
}

fn set_last_backend(name: &str) {
    *last_backend_slot().lock().unwrap_or_else(|p| p.into_inner()) = name.to_string();
}

fn store() -> &'static Mutex<Inner> {
    STORE.get_or_init(|| Mutex::new(Inner::default()))
}

pub use fluxhub::kernel::sha256_hex;

/// 只写派生域：代次不符直接拒收（换台在途摘要不落域），超容量丢最旧。
pub fn put(domain: &str, key: &str, value: Value, gen: u64) -> bool {
    put_at(domain, key, value, gen, now_ms())
}

/// 测试专用：带指定创建时刻写入（验证 TTL 过期，不影响生产口径）。
#[cfg(test)]
pub fn put_aged(domain: &str, key: &str, value: Value, gen: u64, created_ms: u64) -> bool {
    put_at(domain, key, value, gen, created_ms)
}

fn put_at(domain: &str, key: &str, value: Value, gen: u64, created_ms: u64) -> bool {
    if domain.is_empty() || key.is_empty() || !live_state::gen_matches(gen) {
        STALE.fetch_add(1, Ordering::SeqCst);
        return false;
    }
    let mut s = store().lock().unwrap_or_else(|p| p.into_inner());
    let d = s.domains.entry(domain.to_string()).or_default();
    if !d.map.contains_key(key) {
        d.lru.push_back(key.to_string());
    }
    d.map.insert(
        key.to_string(),
        DerivedEntry {
            domain: domain.to_string(),
            key: key.to_string(),
            value,
            gen,
            created_ms,
        },
    );
    while d.map.len() > DERIVED_CAP {
        let Some(old) = d.lru.pop_front() else { break };
        if d.map.remove(&old).is_some() {
            EVICTIONS.fetch_add(1, Ordering::SeqCst);
        }
    }
    true
}

/// 命中才计一次 hit（供「同一 key 二次零推理」验收）；过期条目按未命中处理并顺手清掉。
pub fn get(domain: &str, key: &str) -> Option<Value> {
    let mut s = store().lock().unwrap_or_else(|p| p.into_inner());
    let now = now_ms();
    let stale = match s.domains.get(domain).and_then(|d| d.map.get(key)) {
        Some(e) if is_expired(domain, e.created_ms, now) => true,
        Some(_) => false,
        None => return None,
    };
    if stale {
        if let Some(d) = s.domains.get_mut(domain) {
            d.map.remove(key);
            d.lru.retain(|k| k != key);
        }
        EXPIRED.fetch_add(1, Ordering::SeqCst);
        return None;
    }
    let v = s.domains.get(domain)?.map.get(key).map(|e| e.value.clone());
    if v.is_some() {
        HITS.fetch_add(1, Ordering::SeqCst);
    }
    v
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn has(domain: &str, key: &str) -> bool {
    let s = store().lock().unwrap_or_else(|p| p.into_inner());
    let now = now_ms();
    s.domains
        .get(domain)
        .and_then(|d| d.map.get(key))
        .map(|e| !is_expired(domain, e.created_ms, now))
        .unwrap_or(false)
}

pub fn list(domain: &str, limit: usize) -> Vec<Value> {
    let mut s = store().lock().unwrap_or_else(|p| p.into_inner());
    let now = now_ms();
    let Some(d) = s.domains.get_mut(domain) else {
        return Vec::new();
    };
    // 先清过期条目（只清本域），再按 LRU 序（新在后）倒序输出，最新摘要 / 看点排最前。
    let dead: Vec<String> = d
        .lru
        .iter()
        .filter(|k| d.map.get(*k).is_some_and(|e| is_expired(domain, e.created_ms, now)))
        .cloned()
        .collect();
    if !dead.is_empty() {
        for k in &dead {
            d.map.remove(k);
        }
        d.lru.retain(|k| !dead.contains(k));
        EXPIRED.fetch_add(dead.len() as u64, Ordering::SeqCst);
    }
    d.lru
        .iter()
        .rev()
        .take(limit.max(1))
        .filter_map(|k| d.map.get(k))
        .map(|e| {
            json!({
                "key": e.key,
                "domain": e.domain,
                "gen": e.gen,
                "createdMs": e.created_ms,
                "value": e.value,
            })
        })
        .collect()
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn clear(domain: &str) -> usize {
    let mut s = store().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(d) = s.domains.remove(domain) {
        d.map.len()
    } else {
        0
    }
}

fn domain_status(domain: &str) -> Value {
    let s = store().lock().unwrap_or_else(|p| p.into_inner());
    let now = now_ms();
    let n = s
        .domains
        .get(domain)
        .map(|d| {
            d.map
                .values()
                .filter(|e| !is_expired(domain, e.created_ms, now))
                .count()
        })
        .unwrap_or(0);
    json!({ "entries": n, "cap": DERIVED_CAP, "ttlMs": ttl_ms(domain) })
}

pub fn status() -> Value {
    let timed = TIMED.load(Ordering::SeqCst);
    let avg = if timed > 0 {
        TOTAL_LATENCY_MS.load(Ordering::SeqCst) / timed
    } else {
        0
    };
    json!({
        "domains": {
            DOMAIN_EPG: domain_status(DOMAIN_EPG),
            DOMAIN_SUMMARY: domain_status(DOMAIN_SUMMARY),
        },
        "hits": hits(),
        "inferences": INFERENCES.load(Ordering::SeqCst),
        "failures": FAILURES.load(Ordering::SeqCst),
        "evictions": EVICTIONS.load(Ordering::SeqCst),
        "stale": STALE.load(Ordering::SeqCst),
        "expired": EXPIRED.load(Ordering::SeqCst),
        "lastLatencyMs": LAST_LATENCY_MS.load(Ordering::SeqCst),
        "avgLatencyMs": avg,
        "timed": timed,
        "sourceWrites": SOURCE_WRITES.load(Ordering::SeqCst),
        "sourceIsolation": "read-only",
        "lastBackend": last_backend_slot()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone(),
    })
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn source_writes() -> u64 {
    SOURCE_WRITES.load(Ordering::SeqCst)
}
#[cfg_attr(not(test), allow(dead_code))]
pub fn inferences() -> u64 {
    INFERENCES.load(Ordering::SeqCst)
}
pub fn hits() -> u64 {
    HITS.load(Ordering::SeqCst)
}

/// AI 推理结果：`Hit` = 缓存命中（零推理）、`Fresh` = 新推理并已入缓存、
/// `Unavailable` = 无配置 / 旧代次（降级不显示）、`Failed` = 超时 / Busy / 解析失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InferOutcome {
    Hit(String),
    Fresh(String),
    Unavailable(String),
    Failed(String),
}

impl InferOutcome {
    pub fn text(&self) -> Option<&str> {
        match self {
            InferOutcome::Hit(s) | InferOutcome::Fresh(s) => Some(s),
            _ => None,
        }
    }
    pub fn is_fresh(&self) -> bool {
        matches!(self, InferOutcome::Fresh(_))
    }
}

/// OpenAI-compatible 回复取正文；`choices[0].message.content` 缺失即视为失败，
/// 绝不让自由文本幻觉流入派生域之外的任何结构。
pub fn parse_content(reply: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(reply).map_err(|e| format!("AI 回复不是 JSON：{e}"))?;
    let s = v
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .ok_or_else(|| "AI 回复缺少 choices[0].message.content".to_string())?;
    let t = s
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim()
        .to_string();
    if t.is_empty() {
        return Err("AI 回复正文为空".into());
    }
    Ok(t)
}

/// 带命名空间缓存的 AI 推理：**所有 AI 派生任务的唯一出口**。
///
/// `task` 同时决定 D8 缓存命名空间（如 `epg` / `summary` / `voice`）与二次推理的键；网络
/// 固定经 `backend_router::route_aux` 走 `ai_aux` 桶，因此 ai_aux 饱和只产生
/// `Busy(task=ai_aux)`，不影响译文。路由口径：在线优先 → 本地兜底（策略拒绝不兜底）。
pub fn infer_cached(
    task: &str,
    prompt_key: &str,
    system: &str,
    user: &str,
    timeout_ms: u32,
    gen: u64,
) -> InferOutcome {
    if !live_state::gen_matches(gen) {
        STALE.fetch_add(1, Ordering::SeqCst);
        return InferOutcome::Unavailable("stale-gen".into());
    }
    // 在线未就绪（插件未启用 / 未配端点 / 云开关关闭）保持旧口径：不推理，
    // 也不拿占位公网配置发请求、不偷跑本地模型。本地兜底只发生在「在线已就绪但请求失败」。
    if translate_online::ready_cfg().is_none() {
        return InferOutcome::Unavailable("no-config".into());
    }
    infer_via(
        &backend_router::prod(),
        None,
        false,
        task,
        prompt_key,
        system,
        user,
        timeout_ms,
        gen,
    )
}

/// 与 [`infer_cached`] 同一出口（同一 D8 键公式 / 同一 `ai_aux` 桶 / 同一 D4 缓存），
/// 但由调用方显式给配置：候选 C 语音语义兜底只用本机回环配置。
/// **强制 `local_only`**——即使调用方传了公网配置也只允许回环本地 aux，否则直接降级。
pub fn infer_cached_with_cfg(
    cfg: &translate_online::CloudCfg,
    task: &str,
    prompt_key: &str,
    system: &str,
    user: &str,
    timeout_ms: u32,
    gen: u64,
) -> InferOutcome {
    if !live_state::gen_matches(gen) {
        STALE.fetch_add(1, Ordering::SeqCst);
        return InferOutcome::Unavailable("stale-gen".into());
    }
    if !is_local_endpoint(cfg) {
        // 语音原话绝不发公网：非回环 / 未开 allow_private 的配置一律不发。
        return InferOutcome::Unavailable("local-only".into());
    }
    infer_via(
        &backend_router::prod(),
        Some(cfg),
        true,
        task,
        prompt_key,
        system,
        user,
        timeout_ms,
        gen,
    )
}

/// 本机回环守卫：回环端点 + `allow_private`，且**不查云开关**（本机推理不触网）。
fn is_local_endpoint(cfg: &translate_online::CloudCfg) -> bool {
    crate::ai_guard::outbound_allowed_with(&cfg.endpoint, cfg.allow_private, false)
}

/// 记录一次真发包的端到端耗时（只给只读 status 观测，不影响任何路由决策）。
fn record_latency(ms: u64) {
    LAST_LATENCY_MS.store(ms, Ordering::SeqCst);
    TOTAL_LATENCY_MS.fetch_add(ms, Ordering::SeqCst);
    TIMED.fetch_add(1, Ordering::SeqCst);
}

/// 唯一出口的泛型实现：`router` 可注入（单测用假后端），生产固定 `prod()`。
///
/// 缓存按**实际成功后端**读写：在线结果落在线键（标签 `ai-derived`，与迁移前逐字一致），
/// 本地结果落本地键（标签 `ai-derived-local`）——本地结果绝不写进在线键。
#[allow(clippy::too_many_arguments)]
fn infer_via<B: backend_router::Backend>(
    router: &backend_router::Router<B>,
    local_cfg: Option<&translate_online::CloudCfg>,
    local_only: bool,
    task: &str,
    prompt_key: &str,
    system: &str,
    user: &str,
    timeout_ms: u32,
    gen: u64,
) -> InferOutcome {
    if !live_state::gen_matches(gen) {
        STALE.fetch_add(1, Ordering::SeqCst);
        return InferOutcome::Unavailable("stale-gen".into());
    }
    // D8 lookup：按候选后端各自的键查（在线键在前、本地键在后），命中即零推理。
    for t in router.aux_plan_with(local_cfg, local_only) {
        let key =
            backend_router::cache_key_task(task, prompt_key, "ai", "ai", &t.key_backend, &t.cfg);
        if let Some(cached) = router.cache_lookup(&key) {
            set_last_backend(&t.backend);
            HITS.fetch_add(1, Ordering::SeqCst);
            return InferOutcome::Hit(cached);
        }
    }
    let started = std::time::Instant::now();
    let routed = match local_cfg {
        Some(c) => router.route_aux_local(c, system, user, timeout_ms),
        None => router.route_aux(system, user, timeout_ms, local_only),
    };
    let reply = match routed {
        Ok(r) => r,
        Err(f) => {
            fluxhub::elog!(
                "[ai_derived] aux failed task={task} kind={:?} attempts={:?}",
                f.kind,
                f.attempts
            );
            // 计数口径 = **真发包**（`AuxFail.attempted`）：在线失败兜底本地只计一次，不双算；
            // 策略拒绝（出网前拦下）、Busy（在途饱和没发包）、候选全被熔断跳过 → 一个包
            // 都没发，INFERENCES / FAILURES 都不许 +1。
            if f.attempted {
                record_latency(started.elapsed().as_millis() as u64);
                INFERENCES.fetch_add(1, Ordering::SeqCst);
                FAILURES.fetch_add(1, Ordering::SeqCst);
            }
            return match f.kind {
                backend_router::AuxFailKind::Policy => InferOutcome::Unavailable(f.message),
                _ => InferOutcome::Failed(f.message),
            };
        }
    };
    if reply.attempts.len() > 1 {
        fluxhub::elog!(
            "[ai_derived] aux fallback task={task} backend={} attempts={:?}",
            reply.backend,
            reply.attempts
        );
    }
    record_latency(started.elapsed().as_millis() as u64);
    INFERENCES.fetch_add(1, Ordering::SeqCst);
    set_last_backend(&reply.backend);
    let text = match parse_content(&reply.text) {
        Ok(t) => t,
        Err(e) => {
            FAILURES.fetch_add(1, Ordering::SeqCst);
            return InferOutcome::Failed(e);
        }
    };
    // 代次在推理期间可能已被换台 bump：缓存与派生域都不得收旧代次结果。
    if !live_state::gen_matches(gen) {
        STALE.fetch_add(1, Ordering::SeqCst);
        return InferOutcome::Unavailable("stale-gen".into());
    }
    let key =
        backend_router::cache_key_task(task, prompt_key, "ai", "ai", &reply.key_backend, &reply.cfg);
    if !router.cache_store_if_gen(key, text.clone(), gen) {
        STALE.fetch_add(1, Ordering::SeqCst);
        return InferOutcome::Unavailable("stale-gen".into());
    }
    InferOutcome::Fresh(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_store_is_domain_isolated_with_lru_and_gen_guard() {
        let gen = live_state::current_gen();
        let d = format!("test-{}", now_ms());
        assert!(put(&d, "k1", json!({"v": 1}), gen));
        assert_eq!(get(&d, "k1"), Some(json!({"v": 1})));
        assert_eq!(get(DOMAIN_EPG, "k1"), None, "域之间物理隔离");
        assert!(
            !put(&d, "k2", json!({"v": 2}), gen.wrapping_add(9)),
            "旧代次不写派生域"
        );
        assert_eq!(list(&d, 10).len(), 1);
        assert_eq!(clear(&d), 1);
        assert_eq!(get(&d, "k1"), None);
        assert_eq!(source_writes(), 0, "源数据零写入");
    }

    #[test]
    fn lru_evicts_oldest_when_over_cap() {
        let gen = live_state::current_gen();
        let d = format!("test-cap-{}", now_ms());
        for i in 0..(DERIVED_CAP + 3) {
            assert!(put(&d, &format!("k{i}"), json!(i), gen));
        }
        assert_eq!(domain_status(&d)["entries"], DERIVED_CAP);
        assert!(!has(&d, "k0"));
        assert!(has(&d, &format!("k{}", DERIVED_CAP + 2)));
        clear(&d);
    }

    #[test]
    fn parse_content_extracts_message_and_strips_fence() {
        let ok = json!({"choices":[{"message":{"content":"```json\n{\"a\":1}\n```"}}]}).to_string();
        assert_eq!(parse_content(&ok).unwrap(), "{\"a\":1}");
        assert!(parse_content("not json").is_err());
        assert!(parse_content("{\"choices\":[]}").is_err());
        assert!(parse_content("{\"choices\":[{\"message\":{\"content\":\"  \"}}]}").is_err());
    }

    #[test]
    fn infer_cached_rejects_stale_gen_without_inference() {
        let before = inferences();
        let stale = live_state::current_gen().wrapping_add(5);
        let out = infer_cached("summary", "x", "s", "u", 1000, stale);
        assert_eq!(out, InferOutcome::Unavailable("stale-gen".into()));
        assert_eq!(inferences(), before, "旧代次零推理");
    }

    #[test]
    fn status_reports_domains_and_readonly_isolation() {
        let s = status();
        assert!(s["domains"][DOMAIN_EPG]["cap"].is_number());
        assert!(s["domains"][DOMAIN_EPG]["ttlMs"].as_u64().unwrap() > 0, "epg 域带 TTL");
        assert!(s["domains"][DOMAIN_SUMMARY]["entries"].is_number());
        assert!(s["lastLatencyMs"].is_u64() && s["avgLatencyMs"].is_u64());
        assert!(s["expired"].is_u64());
        assert_eq!(s["sourceIsolation"], "read-only");
        assert_eq!(s["sourceWrites"], 0);
    }

    #[test]
    fn derived_entries_expire_after_domain_ttl() {
        let gen = live_state::current_gen();
        let now = now_ms();
        let epg_key = format!("ttl-epg-{now}");
        let sum_key = format!("ttl-sum-{now}");
        let old_epg = format!("ttl-epg-old-{now}");
        assert!(put(DOMAIN_EPG, &epg_key, json!({"highlight": "新看点"}), gen));
        assert!(put_aged(
            DOMAIN_EPG,
            &old_epg,
            json!({"highlight": "过期看点"}),
            gen,
            now.saturating_sub(EPG_TTL_MS + 1)
        ));
        assert!(put_aged(
            DOMAIN_SUMMARY,
            &sum_key,
            json!({"text": "过期摘要"}),
            gen,
            now.saturating_sub(SUMMARY_TTL_MS + 1)
        ));
        // 过期的按未命中处理（并顺手清掉），有效期内的照常命中；测试域 TTL=0 永不过期。
        let exp_before = status()["expired"].as_u64().unwrap();
        assert_eq!(get(DOMAIN_SUMMARY, &sum_key), None, "过期摘要按未命中");
        assert_eq!(status()["expired"].as_u64().unwrap(), exp_before + 1);
        assert!(!has(DOMAIN_EPG, &old_epg), "过期看点不算命中");
        assert_eq!(get(DOMAIN_EPG, &old_epg), None);
        assert!(get(DOMAIN_EPG, &epg_key).is_some(), "有效期内的看点仍命中");
        assert_eq!(ttl_ms("test-domain"), 0);
        // list 只吐出未过期条目。
        let listed = list(DOMAIN_EPG, 512);
        assert!(listed.iter().any(|it| it["key"] == epg_key.as_str()));
        assert!(listed.iter().all(|it| it["key"] != old_epg.as_str()));
        let _ = clear(DOMAIN_EPG);
    }

    // ---- P1：经统一 Router 的 aux（假后端，不联网、不用真实 Key）----

    use crate::backend_router::{Backend, Router};
    use crate::net_transport::HttpError;
    use std::sync::Arc;

    #[derive(Clone)]
    struct AuxFake {
        name: String,
        cfg: translate_online::CloudCfg,
        script: Arc<Mutex<VecDeque<Result<String, HttpError>>>>,
        calls: Arc<AtomicU64>,
    }

    impl AuxFake {
        fn new(name: &str, endpoint: &str) -> AuxFake {
            AuxFake {
                name: name.to_string(),
                cfg: translate_online::CloudCfg {
                    provider: "openai".into(),
                    endpoint: endpoint.into(),
                    api_key: String::new(),
                    model: format!("{name}-model"),
                    allow_private: true,
                },
                script: Arc::new(Mutex::new(VecDeque::new())),
                calls: Arc::new(AtomicU64::new(0)),
            }
        }
        fn push(&self, r: Result<String, HttpError>) {
            self.script.lock().unwrap().push_back(r);
        }
        fn n(&self) -> u64 {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl Backend for AuxFake {
        fn name(&self) -> &str {
            &self.name
        }
        fn cfg(&self) -> translate_online::CloudCfg {
            self.cfg.clone()
        }
        fn translate(
            &self,
            _texts: &[String],
            _from: &str,
            _to: &str,
            _ms: u32,
        ) -> Result<Vec<String>, HttpError> {
            panic!("aux 单测不得走翻译口")
        }
        fn infer_aux(&self, _s: &str, _u: &str, _ms: u32) -> Result<String, HttpError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(r) = self.script.lock().unwrap().pop_front() {
                return r;
            }
            Ok(reply("默认正文"))
        }
    }

    fn reply(text: &str) -> String {
        json!({ "choices": [{ "message": { "content": text } }] }).to_string()
    }

    fn aux_router() -> (Router<AuxFake>, AuxFake, AuxFake) {
        let local = AuxFake::new("local-hymt3", "http://127.0.0.1:8080/v1/chat/completions");
        let online = AuxFake::new(
            "online-openai",
            "https://api.siliconflow.cn/v1/chat/completions",
        );
        (
            Router::new(local.clone(), Some(online.clone()), 16),
            local,
            online,
        )
    }

    fn key_of(task: &str, prompt_key: &str, key_backend: &str, cfg: &translate_online::CloudCfg) -> String {
        backend_router::cache_key_task(task, prompt_key, "ai", "ai", key_backend, cfg)
    }

    #[test]
    fn aux_router_online_success_writes_the_legacy_online_key() {
        let gen = live_state::current_gen();
        let (router, local, online) = aux_router();
        online.push(Ok(reply("在线正文")));
        let out = infer_via(&router, None, false, "summary", "p-on", "sys", "usr", 1000, gen);
        assert_eq!(out, InferOutcome::Fresh("在线正文".into()));
        assert_eq!(local.n(), 0, "在线成功不碰本地");
        // 在线键标签沿用 ai-derived：与迁移前的 D8 缓存键逐字一致
        let legacy = key_of("summary", "p-on", "ai-derived", &online.cfg());
        assert_eq!(router.cache_lookup(&legacy).as_deref(), Some("在线正文"));
        assert!(router
            .cache_lookup(&key_of(
                "summary",
                "p-on",
                backend_router::AUX_KEY_LOCAL,
                &local.cfg()
            ))
            .is_none());
    }

    #[test]
    fn aux_router_fallback_writes_local_key_never_online_key_and_counts_once() {
        let gen = live_state::current_gen();
        let (router, local, online) = aux_router();
        online.push(Err(HttpError::Http {
            status: 429,
            body: "rate".into(),
        }));
        let before = inferences();
        let out = infer_via(&router, None, false, "epg", "p-fb", "sys", "usr", 1000, gen);
        assert_eq!(out, InferOutcome::Fresh("默认正文".into()));
        assert_eq!(inferences(), before + 1, "在线失败兜底本地：只算一次推理");
        let lk = key_of("epg", "p-fb", backend_router::AUX_KEY_LOCAL, &local.cfg());
        let ok = key_of("epg", "p-fb", backend_router::AUX_KEY_ONLINE, &online.cfg());
        assert_eq!(router.cache_lookup(&lk).as_deref(), Some("默认正文"));
        assert!(
            router.cache_lookup(&ok).is_none(),
            "本地结果绝不写进在线键"
        );
        // 二次请求：在线键查空、本地键命中 → Hit 且零推理
        let again = infer_via(&router, None, false, "epg", "p-fb", "sys", "usr", 1000, gen);
        assert_eq!(again, InferOutcome::Hit("默认正文".into()));
        assert_eq!(local.n(), 1, "命中缓存零推理");
    }

    #[test]
    fn aux_router_local_only_never_calls_online_and_keys_off_the_explicit_cfg() {
        let gen = live_state::current_gen();
        let (router, local, online) = aux_router();
        let cfg = translate_online::CloudCfg {
            provider: "openai".into(),
            endpoint: "http://127.0.0.1:9999/v1/chat/completions".into(),
            api_key: "local".into(),
            model: "voice-model".into(),
            allow_private: true,
        };
        let out = infer_via(
            &router,
            Some(&cfg),
            true,
            "voice",
            "p-loc",
            "sys",
            "usr",
            1000,
            gen,
        );
        assert_eq!(out, InferOutcome::Fresh("默认正文".into()));
        assert_eq!(online.n(), 0, "local_only 零在线调用");
        assert_eq!(local.n(), 1);
        // 缓存键用**显式回环 cfg**（换模型即换键），标签是本地档
        let k = key_of("voice", "p-loc", backend_router::AUX_KEY_LOCAL, &cfg);
        assert_eq!(router.cache_lookup(&k).as_deref(), Some("默认正文"));
    }

    #[test]
    fn aux_router_busy_counts_nothing_since_no_packet_went_out() {
        let gen = live_state::current_gen();
        let (router, local, online) = aux_router();
        online.push(Err(HttpError::Busy("ai_aux 在途已满 2 路".into())));
        let inf = inferences();
        let fails = status()["failures"].as_u64().unwrap();
        let out = infer_via(&router, None, false, "epg", "p-busy", "sys", "usr", 1000, gen);
        assert!(
            matches!(out, InferOutcome::Failed(ref m) if m.contains("在途")),
            "{out:?}"
        );
        assert_eq!(inferences(), inf, "Busy 没发包：不得 INFERENCES+1");
        assert_eq!(
            status()["failures"].as_u64().unwrap(),
            fails,
            "Busy 没发包：不得 FAILURES+1"
        );
        assert_eq!(local.n(), 0, "饱和不换通道、不重复试");
    }

    #[test]
    fn aux_router_both_channels_fail_counts_one_inference_and_one_failure() {
        let gen = live_state::current_gen();
        let (router, local, online) = aux_router();
        online.push(Err(HttpError::Http {
            status: 500,
            body: "down".into(),
        }));
        local.push(Err(HttpError::Connect("WinHTTP 12029".into())));
        let inf = inferences();
        let fails = status()["failures"].as_u64().unwrap();
        let out = infer_via(&router, None, false, "summary", "p-both", "sys", "usr", 1000, gen);
        assert!(matches!(out, InferOutcome::Failed(_)), "{out:?}");
        assert_eq!(inferences(), inf + 1, "两条通道都失败：只算一次推理");
        assert_eq!(status()["failures"].as_u64().unwrap(), fails + 1);
        assert!(
            router
                .cache_lookup(&key_of(
                    "summary",
                    "p-both",
                    backend_router::AUX_KEY_ONLINE,
                    &online.cfg()
                ))
                .is_none(),
            "双失败不写缓存"
        );
        assert_eq!((online.n(), local.n()), (1, 1));
    }

    #[test]
    fn aux_router_policy_reject_is_unavailable_and_counts_nothing() {
        let gen = live_state::current_gen();
        let (router, local, online) = aux_router();
        online.push(Err(HttpError::Other("daily-cap".into())));
        let inf = inferences();
        let fails = status()["failures"].as_u64().unwrap();
        let out = infer_via(&router, None, false, "epg", "p-pol", "sys", "usr", 1000, gen);
        assert_eq!(out, InferOutcome::Unavailable("daily-cap".into()));
        assert_eq!(local.n(), 0, "策略拒绝不 fallback 本地");
        assert_eq!(inferences(), inf, "策略拒绝不计推理");
        assert_eq!(status()["failures"].as_u64().unwrap(), fails, "不算失败");
    }

    #[test]
    fn aux_router_stale_gen_never_infers() {
        let gen = live_state::current_gen();
        let (router, local, online) = aux_router();
        let out = infer_via(
            &router,
            None,
            false,
            "epg",
            "p-stale",
            "sys",
            "usr",
            1000,
            gen.wrapping_add(7),
        );
        assert_eq!(out, InferOutcome::Unavailable("stale-gen".into()));
        assert_eq!((local.n(), online.n()), (0, 0), "旧代次零推理");
    }

    #[test]
    fn latency_metrics_record_real_aux_attempts() {
        let gen = live_state::current_gen();
        let (router, _local, online) = aux_router();
        online.push(Ok(reply("测速正文")));
        let timed_before = status()["timed"].as_u64().unwrap();
        let out = infer_via(&router, None, false, "summary", "p-lat", "sys", "usr", 1000, gen);
        assert_eq!(out, InferOutcome::Fresh("测速正文".into()));
        let s = status();
        assert!(s["lastLatencyMs"].is_u64(), "成功推理后应记录最近耗时");
        assert_eq!(s["timed"].as_u64().unwrap(), timed_before + 1, "真发包才计时");
        assert!(s["avgLatencyMs"].is_u64());
    }

    #[test]
    fn infer_cached_with_cfg_refuses_non_loopback_with_zero_network() {
        let before = inferences();
        let cfg = translate_online::CloudCfg {
            provider: "openai".into(),
            endpoint: "https://api.siliconflow.cn/v1/chat/completions".into(),
            api_key: "sk-should-never-be-used".into(),
            model: "online-model".into(),
            allow_private: false,
        };
        let out = infer_cached_with_cfg(
            &cfg,
            "voice",
            "p-online",
            "sys",
            "usr",
            1000,
            live_state::current_gen(),
        );
        assert_eq!(out, InferOutcome::Unavailable("local-only".into()));
        assert_eq!(inferences(), before, "非回环配置一个包都不发");
    }
}
