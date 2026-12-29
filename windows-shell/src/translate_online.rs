//! com.acme.translate 的在线翻译实现（Windows 壳侧）。
//!
//! 内核 `LocalDictProvider`（`plugins/acme.translate/dict.tsv` 内置词典）负责离线兜底；
//! 真要对任意句子翻译，需要一个可配置的在线引擎。配置走 **插件自己的 config**
//! （`plugin_config` 表，键名来自清单 `contributes.config_schema`，在市场详情页「配置」里填）：
//!
//! - `provider`: `openai`（OpenAI 兼容 `/chat/completions`，含本地 Ollama / vLLM）或
//!   `libre`（LibreTranslate `/translate`）；
//! - `endpoint`: 完整 URL；`api_key`: 密钥（只读来发 `Authorization`，不写日志、不回传）；
//! - `model`: openai 的模型名，默认 `gpt-4o-mini`；
//! - `allow_private`: 是否允许本机/内网端点（本地大模型要开；默认 false 走 SSRF 公网校验）。
//!
//! 未启用 `com.acme.translate`、未配置端点、网络失败或返回无法解析时**一律回落到共享层
//! 的本地降级链**（`host_api::translate_selection` / `subtitle_query`），绝不把译文伪造
//! 成原文，也不因为云端挂了就让选中翻译报错。

use fluxhub::shell::host_api::{self, HostShell};
use serde_json::{json, Value};
use std::time::Instant;

pub const PLUGIN_ID: &str = "com.acme.translate";
pub const CLOUD_PROVIDER_ID: &str = "com.acme.translate.cloud";
pub const DEFAULT_MODEL: &str = "gpt-4o-mini";
/// 单次请求正文上限：云端响应应远小于此；防止异常响应吃内存。
const MAX_REPLY_BYTES: usize = 1 << 20;
/// 双语字幕一次最多在线翻译多少条（超出部分保留原文，避免一页字幕打成百次请求）。
const MAX_BATCH_CUES: usize = 80;

/// 批 1.5：调度层用的结构化错误别名（`net_transport::HttpError`）。
/// `Connect` 立即熔断 / `Timeout` 才重试 / `Http{429}` 计入熔断 / 其余换通道。
pub type TranslateError = crate::net_transport::HttpError;

#[derive(Debug, Clone, PartialEq)]
pub struct CloudCfg {
    pub provider: String,
    pub endpoint: String,
    pub api_key: String,
    pub model: String,
    pub allow_private: bool,
}

/// 语种短码 → 英文全称（给模型提示词用）：大小写不敏感，并兼容带地区后缀
/// 的标签（`ja-JP` / `en-US` / `zh-CN` 等，ASR 段事件里常见）；未收录的原样返回。
fn lang_name(code: &str) -> &str {
    let norm = code.trim();
    let lower = norm.to_ascii_lowercase();
    match lower.as_str() {
        "zh" | "zh-cn" | "zh-hans" => "Simplified Chinese",
        "zh-tw" | "zh-hant" => "Traditional Chinese",
        "en" => "English",
        "ja" => "Japanese",
        "ko" => "Korean",
        "fr" => "French",
        "de" => "German",
        "es" => "Spanish",
        _ => match lower.split(['-', '_']).next().unwrap_or("") {
            "zh" => "Simplified Chinese",
            "en" => "English",
            "ja" => "Japanese",
            "ko" => "Korean",
            "fr" => "French",
            "de" => "German",
            "es" => "Spanish",
            _ => norm,
        },
    }
}

/// 从插件配置对象解析在线翻译配置；端点为空返回 `None`（= 未配置，走本地）。
pub fn parse_cfg(cfg: &Value) -> Option<CloudCfg> {
    let endpoint = cfg
        .get("endpoint")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if endpoint.is_empty() {
        return None;
    }
    let provider = cfg
        .get("provider")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|p| !p.is_empty() && *p != "none")
        .unwrap_or("openai")
        .to_lowercase();
    let api_key = cfg
        .get("api_key")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let model = cfg
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or(DEFAULT_MODEL)
        .to_string();
    let allow_private = cfg
        .get("allow_private")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(CloudCfg {
        provider,
        endpoint,
        api_key,
        model,
        allow_private,
    })
}

/// 读 `com.acme.translate` 的插件配置（未配置/存储不可用 → `None`）。
pub fn load_cfg() -> Option<CloudCfg> {
    let reply = host_api::plugin_config_get(&json!({ "pluginId": PLUGIN_ID }));
    if !reply.ok {
        return None;
    }
    let cfg = reply.result.get("config")?;
    if !cfg.is_object() {
        return None;
    }
    let parsed = parse_cfg(cfg)?;
    // P0-1：云端 AI 独立开关默认 false；非回环端点一律要求显式开启。
    if !crate::ai_guard::outbound_allowed(&parsed.endpoint, parsed.allow_private) {
        return None;
    }
    Some(parsed)
}

/// 端点校验：必须 http/https 且有主机名（具体 SSRF 判定在发请求时按 allow_private 做）。
pub fn validate_endpoint(endpoint: &str) -> Result<(), String> {
    let e = endpoint.trim();
    if e.is_empty() {
        return Err("在线翻译：未配置 endpoint".into());
    }
    if !(e.starts_with("http://") || e.starts_with("https://")) {
        return Err("在线翻译：endpoint 必须以 http:// 或 https:// 开头".into());
    }
    if e.starts_with("http://") && e.len() <= "http://".len()
        || e.starts_with("https://") && e.len() <= "https://".len()
    {
        return Err("在线翻译：endpoint 缺少主机名".into());
    }
    Ok(())
}

fn openai_body(text: &str, model: &str, from: &str, to: &str) -> String {
    json!({
        "model": model,
        // 流式重译一致性（F5）：同文多次请求必须给出同一译文，禁止采样抖动。
        "temperature": 0,
        "messages": [
            {
                "role": "system",
                "content": format!(
                    "You are a translation engine. Translate the user's text from {} to {}. Reply with only the translation, no explanations, no quotes.",
                    lang_name(from), lang_name(to)
                )
            },
            { "role": "user", "content": text }
        ]
    })
    .to_string()
}

fn openai_batch_body(texts: &[String], model: &str, from: &str, to: &str) -> String {
    json!({
        "model": model,
        // 流式重译一致性（F5）：同文多次请求必须给出同一译文，禁止采样抖动。
        "temperature": 0,
        "messages": [
            {
                "role": "system",
                "content": format!(
                    "You are a translation engine. The user sends a JSON array of strings. Translate every string from {} to {}. Reply with ONLY a JSON array of the same length and order, containing only translated strings.",
                    lang_name(from), lang_name(to)
                )
            },
            { "role": "user", "content": serde_json::to_string(texts).unwrap_or_else(|_| "[]".into()) }
        ]
    })
    .to_string()
}

fn libre_body(text: &str, from: &str, to: &str, api_key: &str) -> String {
    let mut v = json!({ "q": text, "source": from, "target": to, "format": "text" });
    if !api_key.is_empty() {
        v["api_key"] = json!(api_key);
    }
    v.to_string()
}

/// 去掉模型偶尔裹上的成对引号 / 空白。
fn tidy_reply(s: &str) -> String {
    let t = s.trim();
    let inner = t
        .strip_prefix('"')
        .and_then(|x| x.strip_suffix('"'))
        .or_else(|| t.strip_prefix('“').and_then(|x| x.strip_suffix('”')))
        .or_else(|| t.strip_prefix("'").and_then(|x| x.strip_suffix("'")))
        .unwrap_or(t);
    inner.trim().to_string()
}

/// 解析 OpenAI 兼容响应：`choices[0].message.content`。
pub fn parse_openai_reply(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let content = v
        .get("choices")?
        .get(0)?
        .get("message")?
        .get("content")?
        .as_str()?;
    let out = tidy_reply(content);
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// 解析 LibreTranslate 响应：`translatedText`。
pub fn parse_libre_reply(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let s = v.get("translatedText")?.as_str()?;
    let out = tidy_reply(s);
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// 解析批量翻译回复：容忍 ```json 围栏与前后废话，取出 JSON 字符串数组。
pub fn parse_batch_reply(body: &str, expect_len: usize) -> Option<Vec<String>> {
    let v: Value = serde_json::from_str(body).ok()?;
    let content = v
        .get("choices")?
        .get(0)?
        .get("message")?
        .get("content")?
        .as_str()?;
    let start = content.find('[')?;
    let end = content.rfind(']')?;
    if end <= start {
        return None;
    }
    let arr: Vec<Value> = serde_json::from_str(&content[start..=end]).ok()?;
    let out: Vec<String> = arr
        .into_iter()
        .map(|x| x.as_str().map(str::trim).unwrap_or("").to_string())
        .collect();
    if out.len() != expect_len || out.iter().any(|s| s.is_empty()) {
        return None;
    }
    Some(out)
}

// ---- 在线翻译配置入口（§9.4 / 设置页「翻译与 AI」）----
//
// 密钥只存本机 `plugin_config(com.acme.translate)`；任何回包/日志/状态只给
// `apiKeySet` 与脱敏预览，绝不把 `api_key` 原文送进前端。保存后由壳调用
// `backend_router::refresh_online()` 热更新在线后端配置，无需重启。

/// 硅基流动免费翻译模型（§8.1 首选）默认值。
pub const PRESET_PROVIDER: &str = "openai";
pub const PRESET_ENDPOINT: &str = "https://api.siliconflow.cn/v1/chat/completions";
pub const PRESET_MODEL: &str = "tencent/Hunyuan-MT-7B";

/// 密钥脱敏预览：长密钥显示前 3 位 + 末 4 位，短密钥一律圆点（不泄露长度）。
pub fn mask_key(key: &str) -> String {
    let k = key.trim();
    if k.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = k.chars().collect();
    if chars.len() >= 10 {
        let head: String = chars[..3].iter().collect();
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("{head}…{tail}")
    } else {
        "••••".into()
    }
}

/// 给前端的配置只读视图：永不含 `api_key` 原文。未配置过时给硅基流动预设作为占位。
pub fn backend_public(cfg_obj: Option<&Value>) -> Value {
    let obj = cfg_obj.filter(|v| v.is_object());
    let s = |k: &str| {
        obj.and_then(|o| o.get(k))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
    };
    let configured = obj.is_some();
    let provider = if s("provider").is_empty() {
        PRESET_PROVIDER
    } else {
        s("provider")
    };
    let endpoint = if configured {
        s("endpoint")
    } else {
        PRESET_ENDPOINT
    };
    let model_raw = s("model");
    let model = if !configured {
        PRESET_MODEL
    } else if model_raw.is_empty() {
        DEFAULT_MODEL
    } else {
        model_raw
    };
    let raw_key = s("api_key");
    let allow_private = obj
        .and_then(|o| o.get("allow_private"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    json!({
        "provider": provider,
        "endpoint": endpoint,
        "model": model,
        "allowPrivate": allow_private,
        "apiKeySet": !raw_key.is_empty(),
        "apiKeyMasked": mask_key(raw_key),
        "configured": configured,
        "preset": {
            "provider": PRESET_PROVIDER,
            "endpoint": PRESET_ENDPOINT,
            "model": PRESET_MODEL,
            "allowPrivate": false,
        },
    })
}

/// 合并并校验一次配置保存（纯函数，便于单测；不读写库）。
///
/// 语义：
/// - 未传/传空白 `api_key` → **保留库里的旧密钥**（界面不回显密钥却能改其它字段）；
/// - `clearKey: true` → 显式清空密钥（删除 Key 的唯一入口）；
/// - 其余字段以 `args` 为准，缺省保留旧值；`provider=openai` 时 `model` 必填。
pub fn merge_backend_config(existing: &Value, args: &Value) -> Result<Value, String> {
    let mut out = existing.as_object().cloned().unwrap_or_default();
    let cur_str = |o: &serde_json::Map<String, Value>, k: &str| -> String {
        o.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string()
    };
    let arg_str = |k: &str| {
        args.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .map(str::to_string)
    };
    let arg_has = |k: &str| args.get(k).is_some_and(|v| !v.is_null());

    let provider = match arg_str("provider") {
        Some(p) => p.to_ascii_lowercase(),
        None => {
            let old = cur_str(&out, "provider").to_ascii_lowercase();
            if old.is_empty() {
                PRESET_PROVIDER.to_string()
            } else {
                old
            }
        }
    };
    if !matches!(provider.as_str(), "openai" | "libre" | "none") {
        return Err(format!(
            "不支持的 provider「{provider}」（只允许 openai / libre / none）"
        ));
    }

    let endpoint = match arg_str("endpoint") {
        Some(e) => e,
        None => cur_str(&out, "endpoint"),
    };
    if endpoint.chars().count() > 512 {
        return Err("endpoint 过长（上限 512 字符）".into());
    }
    if provider != "none" || !endpoint.is_empty() {
        validate_endpoint(&endpoint)?;
    }

    let mut model = match arg_str("model") {
        Some(m) => m,
        None => {
            let old = cur_str(&out, "model");
            if old.is_empty() && provider == "openai" {
                PRESET_MODEL.to_string()
            } else {
                old
            }
        }
    };
    if provider == "openai" && model.is_empty() {
        return Err("model 不能为空（openai 兼容接口必须指定模型名）".into());
    }
    if model.is_empty() {
        model = DEFAULT_MODEL.to_string();
    }
    if model.chars().count() > 128 {
        return Err("model 过长（上限 128 字符）".into());
    }

    let allow_private = match args.get("allow_private").and_then(Value::as_bool) {
        Some(b) => b,
        None => out
            .get("allow_private")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    };

    let mut api_key = cur_str(&out, "api_key");
    if args
        .get("clearKey")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        api_key.clear();
    } else if arg_has("api_key") {
        let k = args
            .get("api_key")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if !k.is_empty() {
            if k.chars().any(|c| c.is_whitespace()) {
                return Err("API 密钥不能包含空白或换行".into());
            }
            if k.len() > 512 {
                return Err("API 密钥过长（上限 512 字节）".into());
            }
            api_key = k.to_string();
        }
    }
    out.insert("provider".into(), json!(provider));
    out.insert("endpoint".into(), json!(endpoint));
    out.insert("model".into(), json!(model));
    out.insert("allow_private".into(), json!(allow_private));
    out.insert("api_key".into(), json!(api_key));
    Ok(Value::Object(out))
}

/// 给壳内其它模块（播放器实时双语字幕）用：插件启用且配置了端点才返回 `Some`。
pub fn ready_cfg() -> Option<CloudCfg> {
    if !host_api::plugin_enabled(PLUGIN_ID) {
        return None;
    }
    load_cfg().filter(|cfg| crate::ai_guard::outbound_allowed(&cfg.endpoint, cfg.allow_private))
}

/// 调一次在线引擎；返回译文（失败带原因，由调用方决定回落本地）。
pub fn translate_remote(
    cfg: &CloudCfg,
    text: &str,
    from: &str,
    to: &str,
) -> Result<String, String> {
    translate_remote_timed(cfg, text, from, to, 0).map_err(|e| e.to_string())
}

/// 批 1.5：可配接收超时的单句翻译（`receive_ms=0` 表示沿用默认 20s）。
/// 返回结构化 `TranslateError`，供 `backend_router.rs` 按类型熔断/重试。
pub fn translate_remote_timed(
    cfg: &CloudCfg,
    text: &str,
    from: &str,
    to: &str,
    receive_ms: u32,
) -> Result<String, TranslateError> {
    validate_endpoint(&cfg.endpoint).map_err(TranslateError::Other)?;
    let (body, bearer) = match cfg.provider.as_str() {
        "libre" => (libre_body(text, from, to, &cfg.api_key), None),
        "openai" => (
            openai_body(text, &cfg.model, from, to),
            Some(cfg.api_key.as_str()),
        ),
        other => {
            return Err(TranslateError::Other(format!(
                "在线翻译：不支持的 provider「{other}」"
            )))
        }
    };
    let started = Instant::now();
    let reply = match crate::net_transport::post_json_deadline(
        &cfg.endpoint,
        bearer,
        Some(&body),
        "FluxHub/1.0",
        cfg.allow_private,
        MAX_REPLY_BYTES,
        receive_ms,
    ) {
        Ok(r) => r,
        Err(e) => {
            fluxhub::elog!(
                "[translate] online fail provider={} chars={} elapsedMs={} err={}",
                cfg.provider,
                text.chars().count(),
                started.elapsed().as_millis(),
                e
            );
            return Err(e);
        }
    };
    let parsed = match cfg.provider.as_str() {
        "libre" => parse_libre_reply(&reply),
        _ => parse_openai_reply(&reply),
    };
    match parsed {
        Some(t) => {
            fluxhub::elog!(
                "[translate] online hit provider={} chars={} elapsedMs={}",
                cfg.provider,
                t.chars().count(),
                started.elapsed().as_millis()
            );
            Ok(t)
        }
        None => {
            fluxhub::elog!(
                "[translate] online fail provider={} chars={} elapsedMs={} err=unparsable",
                cfg.provider,
                text.chars().count(),
                started.elapsed().as_millis()
            );
            Err(TranslateError::Other("在线翻译：响应无法解析为译文".into()))
        }
    }
}

pub fn translate_batch_remote(
    cfg: &CloudCfg,
    texts: &[String],
    from: &str,
    to: &str,
) -> Result<Vec<String>, String> {
    translate_batch_remote_timed(cfg, texts, from, to, 0).map_err(|e| e.to_string())
}

/// 批 1.5：可配接收超时的批量翻译（`receive_ms=0` 表示沿用默认 20s）。
pub fn translate_batch_remote_timed(
    cfg: &CloudCfg,
    texts: &[String],
    from: &str,
    to: &str,
    receive_ms: u32,
) -> Result<Vec<String>, TranslateError> {
    validate_endpoint(&cfg.endpoint).map_err(TranslateError::Other)?;
    let (body, bearer) = match cfg.provider.as_str() {
        "openai" => (
            openai_batch_body(texts, &cfg.model, from, to),
            Some(cfg.api_key.as_str()),
        ),
        other => {
            return Err(TranslateError::Other(format!(
                "批量翻译只支持 openai 兼容接口（当前 {other}）"
            )))
        }
    };
    let started = Instant::now();
    let reply = match crate::net_transport::post_json_deadline(
        &cfg.endpoint,
        bearer,
        Some(&body),
        "FluxHub/1.0",
        cfg.allow_private,
        MAX_REPLY_BYTES,
        receive_ms,
    ) {
        Ok(r) => r,
        Err(e) => {
            fluxhub::elog!(
                "[translate] online batch fail provider={} n={} chars={} elapsedMs={} err={}",
                cfg.provider,
                texts.len(),
                texts.iter().map(|t| t.chars().count()).sum::<usize>(),
                started.elapsed().as_millis(),
                e
            );
            return Err(e);
        }
    };
    match parse_batch_reply(&reply, texts.len()) {
        Some(v) => {
            fluxhub::elog!(
                "[translate] online batch hit provider={} n={} chars={} elapsedMs={}",
                cfg.provider,
                v.len(),
                v.iter().map(|t| t.chars().count()).sum::<usize>(),
                started.elapsed().as_millis()
            );
            Ok(v)
        }
        None => {
            fluxhub::elog!(
                "[translate] online batch fail provider={} n={} elapsedMs={} err=unparsable",
                cfg.provider,
                texts.len(),
                started.elapsed().as_millis()
            );
            Err(TranslateError::Other(
                "在线翻译：批量响应长度或格式不符".into(),
            ))
        }
    }
}

/// 批量翻译入口（F1 修正）：只有 1 句时直走单句接口——Hy-MT3 收到长度 1 的 JSON 数组
/// 会回裸译文而非数组，走批量必然解析失败再兜底，白丢一次请求（7.10 实测 5/5 复现）。
pub fn translate_batch_auto(
    cfg: &CloudCfg,
    texts: &[String],
    from: &str,
    to: &str,
) -> Result<Vec<String>, String> {
    match texts.len() {
        0 => Ok(Vec::new()),
        1 => translate_remote(cfg, &texts[0], from, to).map(|t| vec![t]),
        _ => translate_batch_remote(cfg, texts, from, to),
    }
}

/// Windows 壳对 `translate_selection` 的拦截：在线命中才返回 `Some`；未配置/失败返回 `None`
/// 由调用方继续走共享层的本地降级链（绝不让云端故障阻断选中翻译）。
pub fn translate_selection(args: &Value) -> Option<Result<Value, String>> {
    if !host_api::plugin_enabled(PLUGIN_ID) {
        return None;
    }
    let text = args.get("text").and_then(Value::as_str)?;
    if text.trim().is_empty() {
        return None; // 交由共享层按原语义处理
    }
    let cfg = load_cfg()?;
    let from = args.get("from").and_then(Value::as_str).unwrap_or("en");
    let to = args.get("to").and_then(Value::as_str).unwrap_or("zh");
    let started = Instant::now();
    match translate_remote(&cfg, text, from, to) {
        Ok(translated) => Some(Ok(json!({
            "text": text,
            "translated": translated,
            "hasTranslation": true,
            "degraded": false,
            "hint": "plain",
            "pluginId": CLOUD_PROVIDER_ID,
            "time": started.elapsed().as_millis() as u64,
            "attempts": ["hit:com.acme.translate.cloud"],
            "chain": ["com.acme.translate.local", "com.acme.translate.cloud"],
            "originalOnly": false,
            "engine": cfg.provider,
        }))),
        Err(e) => {
            fluxhub::elog!("[translate] online miss → 本地降级：{e}");
            None
        }
    }
}

/// Windows 壳对 `subtitle_query` 的增强：先取共享层结果（解析 SRT/VTT/ASS + 本地词典），
/// 若配置了在线引擎，再把未命中的整句交给云端批量翻译后回填；任何失败保留本地结果。
pub fn subtitle_query(args: &Value) -> Option<Result<Value, String>> {
    if !host_api::plugin_enabled(PLUGIN_ID) {
        return None;
    }
    let cfg = load_cfg()?;
    let local = host_api::dispatch_shared(HostShell::WindowsTauri, "subtitle_query", args)?;
    if !local.ok {
        return Some(Err(local
            .error
            .unwrap_or_else(|| "subtitle_query 失败".into())));
    }
    let mut result = local.result;
    let from = args
        .get("from")
        .and_then(Value::as_str)
        .unwrap_or("en")
        .to_string();
    let to = args
        .get("to")
        .and_then(Value::as_str)
        .unwrap_or("zh")
        .to_string();
    let pending: Vec<(usize, String)> = result
        .get("cues")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .enumerate()
                .filter(|(_, c)| {
                    !c.get("hasTranslation")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                })
                .take(MAX_BATCH_CUES)
                .filter_map(|(i, c)| {
                    c.get("original")
                        .and_then(Value::as_str)
                        .map(|s| (i, s.to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    if pending.is_empty() {
        return Some(Ok(result));
    }
    let texts: Vec<String> = pending.iter().map(|(_, s)| s.clone()).collect();
    let started = Instant::now();
    match translate_batch_remote(&cfg, &texts, &from, &to) {
        Ok(translated) => {
            if let Some(arr) = result.get_mut("cues").and_then(Value::as_array_mut) {
                for ((idx, _), tr) in pending.iter().zip(translated) {
                    if let Some(cue) = arr.get_mut(*idx) {
                        cue["translated"] = json!(tr);
                        cue["hasTranslation"] = json!(true);
                    }
                }
            }
            let total = result
                .get("cues")
                .and_then(Value::as_array)
                .map(|a| a.len())
                .unwrap_or(0);
            let translated = result
                .get("cues")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter(|c| c["hasTranslation"] == json!(true))
                        .count()
                })
                .unwrap_or(0);
            result["count"] = json!(total);
            result["translated"] = json!(translated);
            result["originalOnly"] = json!(total.saturating_sub(translated));
            result["degraded"] = json!(translated == 0);
            if let Some(chain) = result.get_mut("chain").and_then(Value::as_array_mut) {
                if !chain.iter().any(|x| x == &json!(CLOUD_PROVIDER_ID)) {
                    chain.push(json!(CLOUD_PROVIDER_ID));
                }
            }
            result["engine"] = json!(cfg.provider);
            fluxhub::elog!(
                "[translate] subtitle online translated={translated}/{total} elapsedMs={}",
                started.elapsed().as_millis()
            );
            Some(Ok(result))
        }
        Err(e) => {
            fluxhub::elog!("[translate] subtitle online miss → 保留本地：{e}");
            Some(Ok(result))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lang_name_handles_case_and_region_suffix() {
        assert_eq!(lang_name("ja-JP"), "Japanese");
        assert_eq!(lang_name("KO_kr"), "Korean");
        assert_eq!(lang_name("en-US"), "English");
        assert_eq!(lang_name("zh-CN"), "Simplified Chinese");
        assert_eq!(lang_name("zh-TW"), "Traditional Chinese");
        assert_eq!(lang_name("pt-BR"), "pt-BR");
    }

    /// 测试 mock 用：完整读一个 HTTP 请求（头部 + Content-Length 正文）。
    /// WinHTTP 常把头部与正文分两段发；只 read 一次会在并发负载下偶发读到半截，
    /// 造成与本次改动无关的测试抖动（0.6.57 首轮全量已偶发过一次）。
    fn read_http_request(stream: &mut std::net::TcpStream) -> String {
        use std::io::Read;
        use std::time::{Duration, Instant};
        let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
        let mut req: Vec<u8> = Vec::new();
        let mut buf = [0u8; 4096];
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut want: Option<usize> = None;
        while Instant::now() < deadline {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    req.extend_from_slice(&buf[..n]);
                    if want.is_none() {
                        if let Some(pos) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                            let header = String::from_utf8_lossy(&req[..pos]).to_ascii_lowercase();
                            let cl = header
                                .lines()
                                .find_map(|l| {
                                    l.strip_prefix("content-length:")
                                        .and_then(|v| v.trim().parse::<usize>().ok())
                                })
                                .unwrap_or(0);
                            want = Some(pos + 4 + cl);
                        }
                    }
                    if let Some(w) = want {
                        if req.len() >= w {
                            break;
                        }
                    }
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    break
                }
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&req).to_string()
    }

    fn cfg(provider: &str, endpoint: &str, allow_private: bool) -> CloudCfg {
        CloudCfg {
            provider: provider.into(),
            endpoint: endpoint.into(),
            api_key: "sk-test".into(),
            model: DEFAULT_MODEL.into(),
            allow_private,
        }
    }

    #[test]
    fn parse_cfg_requires_endpoint_and_defaults_provider() {
        assert!(parse_cfg(&json!({})).is_none());
        assert!(parse_cfg(&json!({ "endpoint": "  " })).is_none());
        assert!(parse_cfg(&json!({ "provider": "none", "endpoint": "" })).is_none());
        let c = parse_cfg(&json!({ "endpoint": "https://api.example.com/v1/chat/completions" }))
            .unwrap();
        assert_eq!(c.provider, "openai");
        assert_eq!(c.model, DEFAULT_MODEL);
        assert!(!c.allow_private);
        let c2 = parse_cfg(&json!({
            "provider": "Libre", "endpoint": "http://127.0.0.1:5000/translate",
            "api_key": "k", "model": "qwen2.5", "allow_private": true
        }))
        .unwrap();
        assert_eq!(c2.provider, "libre");
        assert_eq!(c2.model, "qwen2.5");
        assert!(c2.allow_private);
    }

    #[test]
    fn endpoint_validation_rejects_bad_schemes() {
        assert!(validate_endpoint("ftp://x/y").is_err());
        assert!(validate_endpoint("file:///c:/x").is_err());
        assert!(validate_endpoint("http://").is_err());
        assert!(validate_endpoint("https://").is_err());
        assert!(validate_endpoint("https://api.example.com/v1").is_ok());
        assert!(validate_endpoint("http://127.0.0.1:11434/v1/chat/completions").is_ok());
    }

    #[test]
    fn openai_request_carries_model_and_langs_but_no_secret() {
        let body = openai_body("hello world", "qwen2.5", "en", "zh");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["model"], "qwen2.5");
        assert_eq!(v["temperature"], 0, "流式重译一致性：temperature=0（F5）");
        assert_eq!(v["messages"][1]["content"], "hello world");
        assert!(v["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("English"));
        assert!(v["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("Simplified Chinese"));
        assert!(!body.contains("sk-"), "密钥不进请求正文");
        let batch = openai_batch_body(&["a".into(), "b".into()], "qwen2.5", "en", "zh");
        let bv: Value = serde_json::from_str(&batch).unwrap();
        assert_eq!(bv["temperature"], 0, "批量请求同样禁用采样抖动");
    }

    #[test]
    fn openai_reply_parser_handles_quotes_and_rejects_junk() {
        let ok =
            json!({ "choices": [{ "message": { "content": "  \"你好，世界\"  " } }] }).to_string();
        assert_eq!(parse_openai_reply(&ok).unwrap(), "你好，世界");
        let empty = json!({ "choices": [{ "message": { "content": "   " } }] }).to_string();
        assert!(parse_openai_reply(&empty).is_none());
        assert!(parse_openai_reply("not json").is_none());
        assert!(parse_openai_reply(&json!({ "error": "bad key" }).to_string()).is_none());
    }

    #[test]
    fn libre_body_includes_key_only_when_present() {
        let with = libre_body("hi", "en", "zh", "k1");
        assert!(with.contains("\"api_key\":\"k1\""));
        let without = libre_body("hi", "en", "zh", "");
        assert!(!without.contains("api_key"));
        let reply = json!({ "translatedText": "你好" }).to_string();
        assert_eq!(parse_libre_reply(&reply).unwrap(), "你好");
        assert!(parse_libre_reply(&json!({ "error": "x" }).to_string()).is_none());
    }

    #[test]
    fn backend_public_never_leaks_key_and_offers_preset() {
        let none = backend_public(None);
        assert_eq!(none["apiKeySet"], false);
        assert_eq!(none["endpoint"], PRESET_ENDPOINT);
        assert_eq!(none["model"], PRESET_MODEL);
        assert_eq!(none["configured"], false);

        let secret = "sk-super-secret-1234567890";
        let cfg = json!({
            "provider": "openai", "endpoint": PRESET_ENDPOINT, "api_key": secret,
            "model": PRESET_MODEL, "allow_private": false
        });
        let view = backend_public(Some(&cfg));
        let text = view.to_string();
        assert!(!text.contains(secret), "回包绝不能含密钥原文");
        assert_eq!(view["apiKeySet"], true);
        assert_eq!(view["apiKeyMasked"], "sk-…7890");
        assert_eq!(view["configured"], true);
        // 短 key 一律圆点，不泄露长度
        assert_eq!(mask_key("local"), "••••");
        assert_eq!(mask_key(""), "");
    }

    #[test]
    fn merge_backend_config_preserves_updates_and_clears_key() {
        let old = json!({
            "provider": "openai", "endpoint": PRESET_ENDPOINT, "api_key": "sk-old-key-0001",
            "model": "tencent/Hunyuan-MT-7B", "allow_private": false
        });
        // 只改 model / endpoint：空白 api_key 保留旧密钥（界面不回显也能保存其它字段）
        let merged = merge_backend_config(
            &old,
            &json!({
                "endpoint": "https://api.example.com/v1/chat/completions",
                "model": "my-model", "api_key": "   "
            }),
        )
        .unwrap();
        assert_eq!(merged["api_key"], "sk-old-key-0001");
        assert_eq!(
            merged["endpoint"],
            "https://api.example.com/v1/chat/completions"
        );
        assert_eq!(merged["model"], "my-model");
        assert_eq!(merged["allow_private"], false);
        // 新密钥覆盖并 trim
        let merged =
            merge_backend_config(&merged, &json!({ "api_key": "  sk-new-key-0002  " })).unwrap();
        assert_eq!(merged["api_key"], "sk-new-key-0002");
        // clearKey 显式清空
        let cleared = merge_backend_config(&merged, &json!({ "clearKey": true })).unwrap();
        assert_eq!(cleared["api_key"], "");
        // 允许本机/内网开关
        let p = merge_backend_config(&cleared, &json!({ "allow_private": true })).unwrap();
        assert_eq!(p["allow_private"], true);
        // 未配置过时用预设补齐
        let fresh = merge_backend_config(&json!({}), &json!({
            "endpoint": "https://api.siliconflow.cn/v1/chat/completions", "api_key": "sk-x-1234567890"
        }))
        .unwrap();
        assert_eq!(fresh["provider"], "openai");
        assert_eq!(fresh["model"], PRESET_MODEL);
        assert_eq!(fresh["api_key"], "sk-x-1234567890");
    }

    #[test]
    fn merge_backend_config_rejects_bad_values() {
        let base =
            json!({ "provider": "openai", "endpoint": PRESET_ENDPOINT, "model": PRESET_MODEL });
        assert!(merge_backend_config(&base, &json!({ "provider": "ftp" })).is_err());
        assert!(merge_backend_config(&base, &json!({ "endpoint": "ftp://x" })).is_err());
        assert!(merge_backend_config(&base, &json!({ "endpoint": "https://" })).is_err());
        assert!(
            merge_backend_config(
                &json!({ "provider": "openai", "endpoint": PRESET_ENDPOINT }),
                &json!({ "model": "" })
            )
            .is_err(),
            "openai 空 model 拒绝"
        );
        assert!(
            merge_backend_config(&base, &json!({ "api_key": "sk-a b" })).is_err(),
            "密钥含空白拒绝"
        );
        // provider=none 允许空 endpoint
        let off = merge_backend_config(&json!({}), &json!({ "provider": "none", "endpoint": "" }))
            .unwrap();
        assert_eq!(off["provider"], "none");
    }

    #[test]
    fn batch_reply_parser_takes_array_from_fenced_reply_and_checks_len() {
        let content = "```json\n[\"你好\", \"世界\"]\n```";
        let body = json!({ "choices": [{ "message": { "content": content } }] }).to_string();
        let out = parse_batch_reply(&body, 2).unwrap();
        assert_eq!(out, vec!["你好".to_string(), "世界".to_string()]);
        assert!(parse_batch_reply(&body, 3).is_none(), "长度不符不接");
        let empty_item =
            json!({ "choices": [{ "message": { "content": "[\"ok\", \"\"]" } }] }).to_string();
        assert!(parse_batch_reply(&empty_item, 2).is_none(), "空串不接");
    }

    /// 真实 WinHTTP 链路重放：本地 OpenAI 兼容 mock → post_json → parse_openai_reply。
    /// 注入 cfg 走与生产 translate_selection 同一条网络栈（不依赖插件启用态/存储）。
    #[test]
    fn translate_remote_real_winhttp_openai_compatible_roundtrip() {
        use std::io::Write;
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定本地回环端口");
        let port = listener.local_addr().unwrap().port();
        let seen: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let seen_srv = seen.clone();
        let done = Arc::new(AtomicBool::new(false));
        let done_srv = done.clone();

        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            let deadline = Instant::now() + Duration::from_secs(6);
            while !done_srv.load(Ordering::SeqCst) && Instant::now() < deadline {
                let (mut stream, _) = match listener.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(_) => break,
                };
                *seen_srv.lock().unwrap() = Some(read_http_request(&mut stream));
                let reply =
                    json!({ "choices": [{ "message": { "content": "你好，世界" } }] }).to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });

        let cfg = cfg(
            "openai",
            &format!("http://127.0.0.1:{port}/v1/chat/completions"),
            true,
        );
        let translated =
            translate_remote(&cfg, "hello world", "en", "zh").expect("真实 WinHTTP 链路应命中");
        assert_eq!(translated, "你好，世界");

        let req = seen.lock().unwrap().clone().expect("mock 应收到请求");
        assert!(
            req.starts_with("POST /v1/chat/completions "),
            "请求方法与路径：{req}"
        );
        assert!(
            req.contains("Authorization: Bearer sk-test"),
            "密钥走 Authorization 头：{req}"
        );
        assert!(
            req.contains("Content-Type: application/json"),
            "请求 Content-Type：{req}"
        );
        assert!(
            req.contains("\"model\":\"gpt-4o-mini\""),
            "请求带模型名：{req}"
        );
        assert!(req.contains("hello world"), "请求带原文：{req}");

        done.store(true, Ordering::SeqCst);
        let _ = server.join();
    }

    /// F1：`translate_batch_auto` 单句走单文本 body，两句才走 JSON 数组 body。
    #[test]
    fn translate_batch_auto_single_vs_array_body() {
        use std::io::Write;
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_srv = seen.clone();
        let done = Arc::new(AtomicBool::new(false));
        let done_srv = done.clone();
        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            let deadline = Instant::now() + Duration::from_secs(6);
            let mut n = 0usize;
            while !done_srv.load(Ordering::SeqCst) && Instant::now() < deadline {
                let (mut stream, _) = match listener.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(_) => break,
                };
                seen_srv
                    .lock()
                    .unwrap()
                    .push(read_http_request(&mut stream));
                let reply = if n == 0 {
                    json!({ "choices": [{ "message": { "content": "ok" } }] }).to_string()
                } else {
                    json!({ "choices": [{ "message": { "content": "[\"ok\",\"ok\"]" } }] })
                        .to_string()
                };
                n += 1;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    reply.len(),
                    reply
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });

        let endpoint = format!("http://127.0.0.1:{port}/v1/chat/completions");
        let c = cfg("openai", &endpoint, true);
        let one = translate_batch_auto(&c, &["Hello".to_string()], "en", "zh").expect("single");
        assert_eq!(one, vec!["ok".to_string()]);
        let two =
            translate_batch_auto(&c, &["A".to_string(), "B".to_string()], "en", "zh").expect("two");
        assert_eq!(two, vec!["ok".to_string(), "ok".to_string()]);

        let reqs = seen.lock().unwrap().clone();
        assert_eq!(reqs.len(), 2);
        assert!(
            reqs[0].contains("\"content\":\"Hello\""),
            "single uses plain content: {}",
            reqs[0]
        );
        assert!(
            !reqs[0].contains("\\\"Hello\\\""),
            "single must not be array-wrapped: {}",
            reqs[0]
        );
        assert!(
            reqs[1].contains("\\\"A\\\",\\\"B\\\""),
            "two items use JSON array: {}",
            reqs[1]
        );

        done.store(true, Ordering::SeqCst);
        let _ = server.join();
    }

    /// 真机链路自检（`#[ignore]`，需要本机 llama-server 监听 127.0.0.1:8080）：
    /// 走生产 WinHTTP 栈直连本地 OpenAI 兼容端点，验证单句翻译 + JSON 数组批量翻译。
    /// 运行：`cargo test --bin fluxhub --offline translate_remote_live_local_llama -- --ignored --nocapture`
    #[test]
    #[ignore = "live: 需要本机 llama-server 在 127.0.0.1:8080 运行"]
    fn translate_remote_live_local_llama() {
        let mut c = cfg("openai", "http://127.0.0.1:8080/v1/chat/completions", true);
        c.model = "Qwen3-4B-Instruct-2507".into();

        let out = translate_remote(
            &c,
            "The quick brown fox jumps over the lazy dog.",
            "en",
            "zh",
        )
        .expect("单句翻译应命中本地 llama-server");
        assert!(out.contains('狐'), "译文应为中文：{out}");

        let texts: Vec<String> = vec![
            "Hello world".into(),
            "Pause playback".into(),
            "Settings".into(),
        ];
        let arr = translate_batch_remote(&c, &texts, "en", "zh")
            .expect("JSON 数组批量翻译应命中本地 llama-server");
        assert_eq!(arr.len(), 3, "批量返回长度必须等于请求条数：{arr:?}");
        assert!(
            arr.iter().all(|s| !s.is_empty()),
            "批量译文不得为空：{arr:?}"
        );
    }

    /// 批 1.5：慢后端在场景接收超时内失败 → `Timeout`（唯一可重试类型），不是 20s 硬等。
    #[test]
    fn timed_remote_slow_reply_is_timeout() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 8192];
            let _ = stream.read(&mut buf);
            std::thread::sleep(Duration::from_millis(2500));
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        });
        let c = cfg(
            "openai",
            &format!("http://127.0.0.1:{port}/v1/chat/completions"),
            true,
        );
        let t0 = Instant::now();
        let err = translate_remote_timed(&c, "Hello", "en", "zh", 1000).unwrap_err();
        let wall = t0.elapsed().as_millis();
        assert!(
            matches!(&err, TranslateError::Timeout(_)),
            "应为 Timeout，实际 {err:?}"
        );
        assert!(err.is_retryable(), "只有超时值得重试");
        assert!(
            wall < 2000,
            "应用层 deadline 必须在 1s 附近返回，而不是等慢后端：{wall}ms"
        );
        let _ = server.join();
    }

    /// 批 1.5：非 2xx 保留状态码，429/5xx 可被调度层计数熔断。
    #[test]
    fn timed_remote_http_500_keeps_status() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 8192];
            let _ = stream.read(&mut buf);
            let _ =
                stream.write_all(b"HTTP/1.1 500 Server Error\r\nContent-Length: 5\r\n\r\noops!");
        });
        let c = cfg(
            "openai",
            &format!("http://127.0.0.1:{port}/v1/chat/completions"),
            true,
        );
        let err = translate_remote_timed(&c, "Hello", "en", "zh", 0).unwrap_err();
        match err {
            TranslateError::Http { status, .. } => assert_eq!(status, 500),
            other => panic!("应为 Http{{status}}，实际 {other:?}"),
        }
        let _ = server.join();
    }

    /// 批 1.5：本机无监听端口（F7 约 2.0s 才失败）判为 `Connect` 且不可重试 → 立即熔断。
    #[test]
    fn timed_remote_closed_port_is_connect() {
        use std::net::TcpListener;
        use std::time::Instant;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let c = cfg(
            "openai",
            &format!("http://127.0.0.1:{port}/v1/chat/completions"),
            true,
        );
        let t0 = Instant::now();
        let err = translate_remote_timed(&c, "Hello", "en", "zh", 1200).unwrap_err();
        assert!(
            matches!(&err, TranslateError::Connect(_)),
            "应为 Connect，实际 {err:?}"
        );
        assert!(!err.is_retryable(), "连接失败不得重试");
        assert!(t0.elapsed().as_millis() < 5000, "不应叠加多次连接拒绝");
    }
}
