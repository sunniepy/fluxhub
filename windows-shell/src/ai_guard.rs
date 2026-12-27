//! AI P0 安全底线：云端 AI 独立开关（默认 false）与最小成本账 / 日上限（§2.1 / §2.3）。
//!
//! 单一真值全在 `fluxhub.db`，本模块只读 `host_api` 命令，不自存开关或计数：
//! - `cloud_enabled()` 经 `settings_get` 读 `/settings/ai/cloudEnabled`，缺失 / DB 不可用 /
//!   类型非 bool 一律 `false`（fail-closed）。
//! - `outbound_allowed(endpoint, allow_private)` 只放行 `localhost` / `127.0.0.1` 且
//!   `allow_private=true` 的本机回环模型，其余非回环端点一律要求开关打开。
//! - `try_consume(task, endpoint)` 在真正外发前经 `ai_usage_consume` 扣当日账，
//!   超限 / 记账失败返回结构化 [`GuardError`]，绝不静默放行。
//!
//! 横切落点：`translate_online::load_cfg/ready_cfg`、`backend_router::HttpBackend::translate`
//! 与 `net_transport::post_json_deadline_task`（第二道闸）。非 AI 联网（EPG / 直播源 /
//! 下载）完全不经过本模块。

use fluxhub::shell::host_api::{self, HostShell};
use serde_json::{json, Value};
#[cfg(test)]
use std::sync::Mutex;

/// 结构化错误标签（供 `ai_derived` 降级为 `Unavailable`、调度层不熔断不重试）；
/// 日上限数值的唯一真值在 `host_api::AI_USAGE_CAP`。
pub const ERR_CLOUD_DISABLED: &str = "cloud-ai-disabled";
pub const ERR_DAILY_CAP: &str = "daily-cap";
pub const ERR_USAGE_UNAVAILABLE: &str = "ai-usage-unavailable";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardError {
    #[cfg_attr(not(test), allow(dead_code))] // 生产入口直接返回错误串，只有测试构造这个变体
    CloudDisabled,
    DailyCap,
    UsageUnavailable(String),
}

impl std::fmt::Display for GuardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GuardError::CloudDisabled => write!(f, "{ERR_CLOUD_DISABLED}"),
            GuardError::DailyCap => write!(f, "{ERR_DAILY_CAP}"),
            GuardError::UsageUnavailable(reason) => {
                write!(f, "{ERR_USAGE_UNAVAILABLE}: {reason}")
            }
        }
    }
}

/// 测试专用扣账注入（仅 `cfg(test)` 编译，生产二进制不含这个分支）。
/// `CLOUD_TEST_LOCK` 串行化注入钩子与计数器的用例；`TEST_USAGE_TASK` 限定钩子作用域，
/// 不串扰其它用例、不翻转全局开关真值。
#[cfg(test)]
pub(crate) static CLOUD_TEST_LOCK: Mutex<()> = Mutex::new(());
/// 测试专用任务标签：注入的扣账钩子与在途桶只对这个标签生效。
#[cfg(test)]
pub(crate) const TEST_USAGE_TASK: &str = "p0-usage-test";
/// 返回 `bool` = 本次是否真正扣了账，供重定向逐跳判定「同一次请求不重复扣账」。
#[cfg(test)]
pub(crate) type TestConsumeFn = fn(&str, &str) -> Result<bool, GuardError>;
#[cfg(test)]
static TEST_CONSUME: Mutex<Option<TestConsumeFn>> = Mutex::new(None);
#[cfg(test)]
pub(crate) fn set_test_consume(f: Option<TestConsumeFn>) {
    *TEST_CONSUME.lock().unwrap_or_else(|p| p.into_inner()) = f;
}

/// 从 `settings_get` 的完整回包读开关；任何缺失 / 非 bool / 错误一律 false。
pub fn cloud_enabled_from(reply: Option<&Value>) -> bool {
    reply
        .and_then(|v| v.get("settings"))
        .and_then(|s| s.get("ai"))
        .and_then(|a| a.get("cloudEnabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub fn cloud_enabled() -> bool {
    let reply = host_api::settings_get(&json!({}));
    if !reply.ok {
        return false;
    }
    cloud_enabled_from(Some(&reply.result))
}

/// 取 URL 的主机名（去端口 / 路径 / userinfo / IPv6 方括号），供日账 byHost 与回环判定。
pub fn endpoint_host(endpoint: &str) -> String {
    let trimmed = endpoint.trim();
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .unwrap_or(trimmed);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority);
    if let Some(inner) = authority.strip_prefix('[') {
        inner.split(']').next().unwrap_or("").to_string()
    } else {
        authority.split(':').next().unwrap_or("").to_string()
    }
}

/// 本机回环端点：`localhost` / `127.0.0.1` / `::1`。
pub fn is_loopback(endpoint: &str) -> bool {
    matches!(
        endpoint_host(endpoint).to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "::1"
    )
}

/// 纯判定：回环且 `allow_private=true` 恒放行；其余端点要求开关打开。
pub fn outbound_allowed_with(endpoint: &str, allow_private: bool, cloud: bool) -> bool {
    if allow_private && is_loopback(endpoint) {
        return true;
    }
    cloud
}

pub fn outbound_allowed(endpoint: &str, allow_private: bool) -> bool {
    outbound_allowed_with(endpoint, allow_private, cloud_enabled())
}

/// 可注入扣账器的纯判定，供单测覆盖日上限与记账失败而不碰真实用户库。
#[cfg(test)]
pub fn check_outbound_with(
    task: &str,
    endpoint: &str,
    allow_private: bool,
    cloud: bool,
    consume: impl FnOnce(&str, &str) -> Result<(), GuardError>,
) -> Result<(), GuardError> {
    if !outbound_allowed_with(endpoint, allow_private, cloud) {
        return Err(GuardError::CloudDisabled);
    }
    try_consume_with(task, endpoint, consume)
}

/// 回环请求不扣日账；非回环请求按 (task, host) 记账。
/// 返回 `bool` = 本次是否真正扣了账（回环短路为 false）。
pub fn try_consume_with_charged(
    task: &str,
    endpoint: &str,
    consume: impl FnOnce(&str, &str) -> Result<(), GuardError>,
) -> Result<bool, GuardError> {
    if is_loopback(endpoint) {
        return Ok(false);
    }
    consume(task, &endpoint_host(endpoint))?;
    Ok(true)
}

/// 回环请求不扣日账；非回环请求按 (task, host) 记账。
pub fn try_consume_with(
    task: &str,
    endpoint: &str,
    consume: impl FnOnce(&str, &str) -> Result<(), GuardError>,
) -> Result<(), GuardError> {
    try_consume_with_charged(task, endpoint, consume).map(|_| ())
}

/// 在真正外发前扣账，返回是否真正扣过（供重定向逐跳避免重复扣账）。
pub fn try_consume_charged(task: &str, endpoint: &str) -> Result<bool, GuardError> {
    // 注入点故意绕过回环短路，让本地 mock server 用例能验证「发送前才扣账」的位置；
    // 仅测试构建生效，生产仍走 `try_consume_with_charged`。
    #[cfg(test)]
    if task == TEST_USAGE_TASK {
        if let Some(f) = *TEST_CONSUME.lock().unwrap_or_else(|p| p.into_inner()) {
            return f(task, endpoint);
        }
    }
    try_consume_with_charged(task, endpoint, |t, host| {
        let Some(reply) = host_api::dispatch_shared(
            HostShell::WindowsTauri,
            "ai_usage_consume",
            &json!({ "task": t, "host": host }),
        ) else {
            return Err(GuardError::UsageUnavailable("unsupported".into()));
        };
        if !reply.ok {
            return Err(GuardError::UsageUnavailable(
                reply.error.unwrap_or_else(|| "storage".into()),
            ));
        }
        match reply.result.get("allowed").and_then(Value::as_bool) {
            Some(true) => Ok(()),
            Some(false) => Err(GuardError::DailyCap),
            None => Err(GuardError::UsageUnavailable("bad-reply".into())),
        }
    })
}

/// 只读当日用量视图（供 `ai_status`），宿主不支持或读失败返回 `None`。
pub fn usage_view() -> Option<Value> {
    let reply = host_api::dispatch_shared(
        HostShell::WindowsTauri,
        "ai_usage_get",
        &json!({}),
    )?;
    reply.ok.then_some(reply.result)
}

/// `ai_status` 的只读安全视图。
pub fn status_view() -> Value {
    let enabled = cloud_enabled();
    json!({
        "cloudAiEnabled": enabled,
        "cloudAiMode": if enabled { "cloud-enabled" } else { "local-only" },
        "usage": usage_view(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok_consume(_task: &str, _host: &str) -> Result<(), GuardError> {
        Ok(())
    }

    #[test]
    fn cloud_enabled_is_fail_closed_on_missing_or_invalid_settings() {
        assert!(!cloud_enabled_from(None));
        assert!(!cloud_enabled_from(Some(&json!({}))));
        assert!(!cloud_enabled_from(Some(&json!({ "settings": null }))));
        assert!(!cloud_enabled_from(Some(&json!({ "settings": {} }))));
        assert!(!cloud_enabled_from(Some(&json!({ "settings": { "ai": {} } }))));
        assert!(!cloud_enabled_from(Some(&json!({ "settings": { "ai": { "cloudEnabled": "true" } } }))));
        assert!(!cloud_enabled_from(Some(&json!({ "settings": { "ai": { "cloudEnabled": 1 } } }))));
        assert!(cloud_enabled_from(Some(&json!({ "settings": { "ai": { "cloudEnabled": true } } }))));
    }

    #[test]
    fn endpoint_host_and_loopback_are_exact() {
        assert_eq!(endpoint_host("https://api.siliconflow.cn/v1/chat/completions"), "api.siliconflow.cn");
        assert_eq!(endpoint_host("http://127.0.0.1:8080/v1/chat/completions"), "127.0.0.1");
        assert_eq!(endpoint_host("http://user:pw@localhost:11434/api/chat"), "localhost");
        assert_eq!(endpoint_host("http://[::1]:8080/v1"), "::1");
        assert!(is_loopback("http://localhost:11434/v1"));
        assert!(is_loopback("http://127.0.0.1:8080/v1/chat/completions"));
        assert!(!is_loopback("https://api.siliconflow.cn/v1/chat/completions"));
    }

    #[test]
    fn default_off_blocks_all_non_loopback_paths_and_keeps_loopback() {
        // 6 条外发路径涉及的端点（在线翻译/试译、EPG、摘要、语音、双语、调度兜底）。
        for endpoint in [
            "https://api.siliconflow.cn/v1/chat/completions",
            "https://api.openai.com/v1/chat/completions",
            "http://10.0.0.9:8000/v1/chat/completions",
        ] {
            assert!(!outbound_allowed_with(endpoint, false, false), "{endpoint}");
            assert_eq!(
                check_outbound_with("mt", endpoint, false, false, ok_consume),
                Err(GuardError::CloudDisabled),
                "{endpoint}"
            );
        }
        // 回环且允许私网：默认关闭下仍可用，且不扣日账。
        assert!(outbound_allowed_with("http://127.0.0.1:8080/v1/chat/completions", true, false));
        assert_eq!(
            check_outbound_with("mt", "http://127.0.0.1:8080/v1/chat/completions", true, false, |_, _| {
                panic!("回环请求不得扣日账")
            }),
            Ok(())
        );
        // 回环但未允许私网：按 SSRF 口径同样要求开关打开。
        assert!(!outbound_allowed_with("http://127.0.0.1:8080/v1/chat/completions", false, false));
    }

    #[test]
    fn cloud_on_restores_outbound_and_accounts_task_and_host() {
        let seen = std::sync::Mutex::new(Vec::new());
        let url = "https://api.siliconflow.cn/v1/chat/completions";
        let r = check_outbound_with("ai_aux", url, false, true, |task, host| {
            seen.lock().unwrap().push((task.to_string(), host.to_string()));
            Ok(())
        });
        assert_eq!(r, Ok(()));
        assert_eq!(
            *seen.lock().unwrap(),
            vec![("ai_aux".to_string(), "api.siliconflow.cn".to_string())]
        );
    }

    #[test]
    fn daily_cap_and_usage_failure_fail_closed() {
        let url = "https://api.siliconflow.cn/v1/chat/completions";
        assert_eq!(
            check_outbound_with("mt", url, false, true, |_, _| Err(GuardError::DailyCap)),
            Err(GuardError::DailyCap)
        );
        assert_eq!(
            check_outbound_with("mt", url, false, true, |_, _| {
                Err(GuardError::UsageUnavailable("db".into()))
            }),
            Err(GuardError::UsageUnavailable("db".into()))
        );
        assert!(format!("{}", GuardError::DailyCap).contains("daily-cap"));
        assert!(format!("{}", GuardError::CloudDisabled).contains("cloud-ai-disabled"));
    }

    #[test]
    fn daily_cap_allows_100_then_blocks_101() {
        let mut charged = 0u64;
        let endpoint = "https://api.siliconflow.cn/v1/chat/completions";
        for i in 1..=100 {
            let r = check_outbound_with("mt", endpoint, false, true, |_, _| {
                charged += 1;
                if charged > 100 {
                    Err(GuardError::DailyCap)
                } else {
                    Ok(())
                }
            });
            assert_eq!(r, Ok(()), "第 {i} 次应允许");
        }
        let r = check_outbound_with("mt", endpoint, false, true, |_, _| {
            charged += 1;
            if charged > 100 {
                Err(GuardError::DailyCap)
            } else {
                Ok(())
            }
        });
        assert_eq!(r, Err(GuardError::DailyCap), "第 101 次必须拦截");
        assert_eq!(charged, 101);
    }

    #[test]
    fn default_off_blocks_all_six_outbound_paths_with_zero_network() {
        use crate::backend_router::Backend;
        let _serial = CLOUD_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        // 单测进程未调用 storage_init：settings 为空，默认必须 fail-closed。
        assert!(!cloud_enabled());
        let public = "https://api.siliconflow.cn/v1/chat/completions";
        // ① 选中翻译 / 字幕在线回填 / AI 派生 / ASR→MT / 双语字幕 / 语音：均经 load_cfg / ready_cfg。
        assert!(crate::translate_online::load_cfg().is_none());
        assert!(crate::translate_online::ready_cfg().is_none());
        assert!(matches!(
            crate::ai_derived::infer_cached(
                "summary",
                "k",
                "s",
                "u",
                1000,
                crate::live_state::current_gen(),
            ),
            crate::ai_derived::InferOutcome::Unavailable(_)
        ));
        // ② 第二道闸（含 online_fallback_cfg 这条漏网点）：mt / ai_aux 两桶均不发。
        for task in ["mt", "ai_aux"] {
            let err = crate::net_transport::post_json_deadline_task(
                public,
                None,
                Some("{}"),
                "FluxHub/1.0",
                false,
                1024,
                1000,
                task,
            )
            .unwrap_err();
            assert_eq!(err.to_string(), "cloud-ai-disabled", "{task}");
        }
        // ③ 调度层在线后端（prod 的 online_fallback_cfg）同样被拦，不产生 Connect。
        let router = crate::backend_router::prod();
        let online = router.online.as_ref().expect("在线后端占位仍在");
        assert_eq!(online.cfg().endpoint, public);
        let err = online
            .translate(&["hi".into()], "en", "zh", 1000)
            .unwrap_err();
        assert!(err.to_string().contains("cloud-ai-disabled"), "{err}");
    }
}
