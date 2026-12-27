//! com.acme.translate —— translate_provider（§8.2 #8，S3 头部）。
//! 双语译文，句级缓存；降级链本地→云端（未配置则聚合错误、不阻塞播放）。
use crate::kernel::error::KernelError;
use crate::kernel::manifest::Manifest;
use crate::kernel::registry::{Host, Plugin};
use crate::seam::{Hint, TranslateCtx};
use std::any::Any;
use std::collections::HashMap;

pub const MANIFEST_JSON: &str = include_str!("../../../plugins/acme.translate/flux.plugin.json");

/// 句级缓存键：(from|to|hint, text)。
pub fn cache_key(ctx: &TranslateCtx, text: &str) -> String {
    let hint = match ctx.hint {
        Hint::Lyric => "lyric",
        Hint::Subtitle => "subtitle",
        Hint::Plain => "plain",
    };
    format!("{}|{}|{}|{}", ctx.from, ctx.to, hint, text)
}

/// 内置离线词典（en↔zh，TSV：`英文<TAB>中文`，`#` 注释）。放在插件自己的目录里，
/// 与清单/图标同处；`<=>` 反向由同一份表派生，不另维护一份。
pub const DICT_TSV: &str = include_str!("../../../plugins/acme.translate/dict.tsv");

/// 查词归一化：去首尾空白与常见标点、转小写、压缩内部空白。
fn norm_key(s: &str) -> String {
    let t = s
        .trim()
        .trim_matches(|c: char| c.is_whitespace() || ".,!?;:\"'“”‘’。，！？、".contains(c))
        .to_lowercase();
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn dict_en_zh() -> &'static HashMap<&'static str, &'static str> {
    static DICT: std::sync::OnceLock<HashMap<&'static str, &'static str>> =
        std::sync::OnceLock::new();
    DICT.get_or_init(|| {
        let mut m = HashMap::new();
        for line in DICT_TSV.lines() {
            let line = line.trim_end_matches('\r');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((en, zh)) = line.split_once('\t') {
                let (en, zh) = (en.trim(), zh.trim());
                if !en.is_empty() && !zh.is_empty() {
                    m.insert(en, zh);
                }
            }
        }
        m
    })
}

fn dict_zh_en() -> &'static HashMap<&'static str, &'static str> {
    static DICT: std::sync::OnceLock<HashMap<&'static str, &'static str>> =
        std::sync::OnceLock::new();
    DICT.get_or_init(|| {
        let mut m = HashMap::new();
        for (en, zh) in dict_en_zh().iter() {
            // 同一中文对应多个英文时保留先出现的（如「设置」→ settings）。
            m.entry(*zh).or_insert(*en);
        }
        m
    })
}

/// 英文 → 中文（整句/短语精确匹配，查不到返回 None）。
pub fn lookup_en_zh(text: &str) -> Option<String> {
    let k = norm_key(text);
    if k.is_empty() {
        return None;
    }
    dict_en_zh().get(k.as_str()).map(|v| v.to_string())
}

/// 中文 → 英文（反向表）。
pub fn lookup_zh_en(text: &str) -> Option<String> {
    let k = norm_key(text);
    if k.is_empty() {
        return None;
    }
    dict_zh_en().get(k.as_str()).map(|v| v.to_string())
}

/// 离线词典条目数（诊断/测试用）。
pub fn dict_size() -> usize {
    dict_en_zh().len()
}

/// 本地词典引擎（离线兜底；云端 provider 按 config 注入，密钥不落代码 §8.3⑤）。
/// 支持 en↔zh 双向，整句/短语命中才给出译文，查不到返回 None 让降级链继续。
pub fn local_dictionary(text: &str, ctx: &TranslateCtx) -> Option<String> {
    match (ctx.from.as_str(), ctx.to.as_str()) {
        ("en", "zh") => lookup_en_zh(text),
        ("zh", "en") => lookup_zh_en(text),
        _ => None, // 语种对不支持 → 降级链继续
    }
}

pub struct TranslatePlugin {
    manifest: Manifest,
    cache: HashMap<String, String>,
    hits: u64,
    misses: u64,
}

impl TranslatePlugin {
    pub fn new() -> Self {
        Self {
            manifest: serde_json::from_str(MANIFEST_JSON).expect("acme.translate manifest"),
            cache: HashMap::new(),
            hits: 0,
            misses: 0,
        }
    }

    pub fn support_langs(&self) -> Vec<(String, String)> {
        vec![("en".into(), "zh".into()), ("zh".into(), "en".into())]
    }

    /// 词典条目数（诊断用）。
    pub fn dict_len(&self) -> usize {
        dict_size()
    }

    /// 翻译：句级缓存 → 本地词典 → （云端未配置）聚合错误。
    /// 全链失败返回 Err 但**不弹模态、不阻塞播放**（§8.3⑥）。
    pub fn translate(
        &mut self,
        text: &str,
        ctx: &TranslateCtx,
        storage: &crate::kernel::Storage,
    ) -> Result<String, String> {
        let key = cache_key(ctx, text);
        if let Some(hit) = self.cache.get(&key) {
            self.hits += 1;
            return Ok(hit.clone());
        }
        if let Ok(Some(hit)) = storage.ns_get("com.acme.translate", &key) {
            self.cache.insert(key, hit.clone());
            self.hits += 1;
            return Ok(hit);
        }
        self.misses += 1;
        let mut errors: Vec<String> = Vec::new();
        // 降级链①：本地词典
        if let Some(v) = local_dictionary(text, ctx) {
            self.cache.insert(key.clone(), v.clone());
            let _ = storage.ns_set("com.acme.translate", &key, &v);
            return Ok(v);
        }
        // 降级链②：云端（未配置 → continue，不中断）
        errors.push("cloud provider not configured".into());
        Err(format!(
            "translate: all providers failed: {}",
            errors.join("; ")
        ))
    }

    pub fn cache_stats(&self) -> (u64, u64) {
        (self.hits, self.misses)
    }
}

impl Default for TranslatePlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for TranslatePlugin {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        host.events.emit(
            "com.acme.translate",
            "translate:ready",
            serde_json::json!({ "chain": ["local", "cloud?"] }),
        );
        Ok(())
    }

    fn on_disable(&mut self, _host: &mut Host) -> Result<(), KernelError> {
        // 缓存随插件禁用清空（配置域持久条目保留，禁用=保留配置 §4.10.3）
        self.cache.clear();
        Ok(())
    }

    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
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

    #[test]
    fn cache_and_dict_chain() {
        let reg = crate::kernel::Registry::new().unwrap();
        let mut p = TranslatePlugin::new();
        let c = ctx();
        let r1 = p.translate("hello", &c, reg.storage()).unwrap();
        assert_eq!(r1, "你好");
        let r2 = p.translate("hello", &c, reg.storage()).unwrap();
        assert_eq!(r2, "你好");
        assert_eq!(p.cache_stats(), (1, 1)); // 第二次命中缓存
                                             // 语种对不支持 → 聚合错误而非中断
        let c2 = TranslateCtx {
            from: "fr".into(),
            to: "zh".into(),
            hint: Hint::Plain,
        };
        assert!(p.translate("bonjour", &c2, reg.storage()).is_err());
    }

    #[test]
    fn persist_across_instances() {
        let reg = crate::kernel::Registry::new().unwrap();
        let c = ctx();
        let mut p1 = TranslatePlugin::new();
        p1.translate("world", &c, reg.storage()).unwrap();
        // 新实例从存储配置域恢复（句级缓存持久化）
        let mut p2 = TranslatePlugin::new();
        assert_eq!(p2.translate("world", &c, reg.storage()).unwrap(), "世界");
        assert_eq!(p2.cache_stats().0, 1);
    }
}
