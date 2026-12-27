//! flux.plugin.json Manifest（§4.1 字段表 / §4.9 contributes / §4.10.4 包结构）。
//!
//! 校验分两层：serde 负责「类型与枚举」，[`validate`] 负责「语义」——
//! id 正则、entry 路径安全、slot 白名单与 key/priority、动作命名空间、
//! device slot 的权限对应、tampered 拒装。任一条不过即整包原子回滚。
use crate::kernel::error::KernelError;
use crate::kernel::slots::{is_core_action, SLOT_WHITELIST};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    /// §5 能力缝 category（十类之一）。
    pub category: Category,
    /// 包内入口（相对包根）。builtin 插件代码在宿主二进制内，可为空；
    /// 其余运行时（quickjs / process / resource）必填。
    #[serde(default)]
    pub entry: Option<String>,
    /// 生命周期钩子名（对应 §4.2 的 init / suspend / dispose）。
    pub lifecycle: Lifecycle,
    #[serde(default)]
    pub runtime: Runtime,
    #[serde(default)]
    pub trust_level: TrustLevel,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub optional_deps: Vec<String>,
    #[serde(default)]
    pub conflicts_with: Vec<String>,
    #[serde(default)]
    pub config_schema: Option<serde_json::Value>,
    #[serde(default)]
    pub contributes: Contributes,
}

/// §5 能力缝表：十类 category（`ui_extension` 覆盖主题/视图/面板等 UI 贡献）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    SourceProvider,
    PlayEngine,
    AsrProvider,
    TranslateProvider,
    TtsProvider,
    DownloadProvider,
    EpgProvider,
    InputProvider,
    StorageProvider,
    UiExtension,
}

impl Category {
    pub fn as_str(self) -> &'static str {
        match self {
            Category::SourceProvider => "source_provider",
            Category::PlayEngine => "play_engine",
            Category::AsrProvider => "asr_provider",
            Category::TranslateProvider => "translate_provider",
            Category::TtsProvider => "tts_provider",
            Category::DownloadProvider => "download_provider",
            Category::EpgProvider => "epg_provider",
            Category::InputProvider => "input_provider",
            Category::StorageProvider => "storage_provider",
            Category::UiExtension => "ui_extension",
        }
    }
}

/// §4.1 权限枚举（五类）。未列出的写法直接反序列化失败，不允许自由字符串。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Network,
    LocalFile,
    LocalConfig,
    Device,
    System,
}

impl Permission {
    pub fn as_str(self) -> &'static str {
        match self {
            Permission::Network => "network",
            Permission::LocalFile => "local_file",
            Permission::LocalConfig => "local_config",
            Permission::Device => "device",
            Permission::System => "system",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lifecycle {
    pub on_load: String,
    pub on_suspend: String,
    pub on_unload: String,
}

#[derive(Debug, Clone, Deserialize, Default, PartialEq, Eq)]
pub enum Runtime {
    #[default]
    #[serde(rename = "builtin")]
    Builtin,
    #[serde(rename = "quickjs")]
    QuickJs,
    #[serde(rename = "process")]
    Process,
    #[serde(rename = "resource")]
    Resource,
}

#[derive(Debug, Clone, Deserialize, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum TrustLevel {
    #[default]
    #[serde(rename = "official")]
    Official,
    #[serde(rename = "signed")]
    Signed,
    #[serde(rename = "unsigned")]
    Unsigned,
    /// 摘要不符：一律拒装（§4.10.2 步骤⑤）。
    #[serde(rename = "tampered")]
    Tampered,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Contributes {
    pub seams: Vec<String>,
    pub slots: Vec<SlotDecl>,
    pub actions: Vec<ActionDecl>,
    /// 主题预设贡献：theme_id + 全量 32 令牌（整包激活，禁单独覆写核心令牌）。
    pub themes: Vec<ThemeContribution>,
    /// 语义扩展令牌贡献（G1/G2/G3 护栏对象）：令牌名 -> [A, B, C] 三值。
    pub semantic_tokens: BTreeMap<String, [String; 3]>,
    pub device_profiles: Vec<serde_json::Value>,
    pub views: Vec<ViewDecl>,
    /// 仓库里 6 个 acme 插件把 schema 写在这里（扁平 map），顶层 `config_schema`
    /// 此前读不到它。P3 起两者都收，统一由 [`Manifest::config_schema`] 归一化。
    #[serde(default)]
    pub config_schema: Option<serde_json::Value>,
}

/// `contributes.slots[]`：既接受 `"view"` 简写，也接受
/// `{slot,key,priority,component,payload,when}` 完整对象（§4.1 schema）。
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum SlotDecl {
    Name(String),
    Full(SlotSpec),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SlotSpec {
    pub slot: String,
    pub key: String,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub component: Option<String>,
    #[serde(default)]
    pub payload: Option<serde_json::Value>,
    #[serde(default)]
    pub when: Option<serde_json::Value>,
}

impl SlotDecl {
    pub fn slot(&self) -> &str {
        match self {
            SlotDecl::Name(s) => s,
            SlotDecl::Full(f) => &f.slot,
        }
    }

    /// 简写形式的 key 取 slot 名，priority 按 0 处理。
    pub fn key(&self) -> &str {
        match self {
            SlotDecl::Name(s) => s,
            SlotDecl::Full(f) => &f.key,
        }
    }

    pub fn priority(&self) -> i32 {
        match self {
            SlotDecl::Name(_) => 0,
            SlotDecl::Full(f) => f.priority,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ActionDecl {
    pub name: String,
    pub handler: String,
    #[serde(default)]
    pub unbound: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ThemeContribution {
    /// 激活的预设主题 id（A/B/C）。整包激活，禁插件单独覆写核心 32 令牌。
    pub theme_id: String,
    /// 全量核心令牌值（激活预设时逐项下发；缺项拒绝加载）。
    pub tokens: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ViewDecl {
    pub id: String,
    pub slot: String,
}

fn bad(msg: impl Into<String>) -> KernelError {
    KernelError::ManifestInvalid(msg.into())
}

/// 插件 id：`^[a-z0-9]+(\.[a-z0-9-]+){2,}$`（至少三段、全小写、禁下划线）。
pub fn valid_plugin_id(id: &str) -> bool {
    let parts: Vec<&str> = id.split('.').collect();
    if parts.len() < 3 {
        return false;
    }
    parts.iter().all(|p| {
        !p.is_empty()
            && !p.starts_with('-')
            && !p.ends_with('-')
            && p.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    })
}

/// contributes 的 key：`^[a-z0-9][a-z0-9._-]*$`。
pub fn valid_slot_key(key: &str) -> bool {
    let mut it = key.chars();
    match it.next() {
        Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit() => {}
        _ => return false,
    }
    it.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

/// 动作名：核心 14 动作，或插件命名空间 `x.<ns>.*`。
pub fn valid_action_name(name: &str) -> bool {
    if is_core_action(name) {
        return true;
    }
    let Some(rest) = name.strip_prefix("x.") else {
        return false;
    };
    if rest.is_empty() || rest.ends_with('.') || rest.contains("..") {
        return false;
    }
    rest.chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

fn valid_entry_path(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('/')
        && !p.starts_with('\\')
        && !p.contains('\\')
        && !p.split('/').any(|seg| seg == ".." || seg == ".")
        && !p.contains(':')
}

/// 宿主表单能渲染的字段类型。内核不解释参数含义，但**类型**必须认识，
/// 否则表单画不出控件（`object` 这类嵌套形状留给插件自己的编辑器，P3 不支持）。
pub const CONFIG_FIELD_TYPES: &[&str] = &["string", "number", "boolean", "enum", "array"];

/// 一个字段声明：既接受 `"url": "string"` 简写，也接受
/// `"url": {"type":"string","title":"源地址","default":"..."}` 完整写法。
fn normalize_field(name: &str, spec: &Value) -> Result<Value, KernelError> {
    let (t, obj) = match spec {
        Value::String(t) => (t.as_str(), None),
        Value::Object(o) => (
            o.get("type").and_then(Value::as_str).unwrap_or("string"),
            Some(o),
        ),
        _ => {
            return Err(bad(format!(
                "config_schema.{name}: 字段声明必须是字符串或对象"
            )))
        }
    };
    if !CONFIG_FIELD_TYPES.contains(&t) {
        return Err(bad(format!("config_schema.{name}: unsupported type {t}")));
    }
    let mut field = serde_json::Map::new();
    field.insert("type".into(), Value::String(t.into()));
    if let Some(o) = obj {
        // 白名单拷贝：未知键不进 schema，免得前端拿到无法渲染的东西还以为支持。
        for k in [
            "title",
            "description",
            "default",
            "minimum",
            "maximum",
            "enum",
        ] {
            if let Some(v) = o.get(k) {
                field.insert(k.into(), v.clone());
            }
        }
        // `values` 是仓库里 enum 简写的写法，统一成 JSON-Schema 的 `enum`。
        if !field.contains_key("enum") {
            if let Some(v) = o.get("values") {
                field.insert("enum".into(), v.clone());
            }
        }
    }
    if t == "enum" && !field.contains_key("enum") {
        return Err(bad(format!(
            "config_schema.{name}: enum 必须给 enum/values"
        )));
    }
    Ok(Value::Object(field))
}

/// 把一处 schema 声明（顶层 JSON-Schema 风格 / 扁平 map）折进 `props` + `required`。
fn collect_schema(
    v: &Value,
    props: &mut serde_json::Map<String, Value>,
    required: &mut Vec<String>,
) -> Result<(), KernelError> {
    let obj = match v.as_object() {
        Some(o) => o,
        None => return Err(bad("config_schema 必须是对象")),
    };
    let (fields, meta) = match obj.get("properties").and_then(Value::as_object) {
        Some(p) => (p, Some(obj)),
        None => (obj, None),
    };
    for (name, spec) in fields {
        if name.is_empty() {
            return Err(bad("config_schema: 字段名不能为空"));
        }
        // `properties` 形态下的元数据键不是字段。
        if meta.is_some() && matches!(name.as_str(), "required" | "type" | "title" | "description")
        {
            continue;
        }
        props.insert(name.clone(), normalize_field(name, spec)?);
    }
    if let Some(req) = meta
        .and_then(|o| o.get("required"))
        .and_then(Value::as_array)
    {
        for r in req.iter().filter_map(Value::as_str) {
            if !required.iter().any(|x| x == r) {
                required.push(r.to_string());
            }
        }
    }
    Ok(())
}

/// 校验两处 schema 声明；注册表装载时会过这一关，坏 schema 直接拒装。
fn validate_config_schema(v: &Value) -> Result<(), KernelError> {
    let mut props = serde_json::Map::new();
    let mut required = Vec::new();
    collect_schema(v, &mut props, &mut required)?;
    Ok(())
}

impl Manifest {
    /// 宿主表单唯一读入口：把顶层 `config_schema` 与 `contributes.config_schema`
    /// 合成 `{properties, required}`，字段声明统一成完整对象。
    ///
    /// 顶层优先：两边同名时顶层的声明覆盖 contributes（顶层是规范位置）。
    /// 解析失败的 manifest 到不了这里——装载时 [`validate`] 已拒掉。
    pub fn config_schema(&self) -> Option<Value> {
        let mut props = serde_json::Map::new();
        let mut required = Vec::new();
        if let Some(s) = &self.contributes.config_schema {
            if collect_schema(s, &mut props, &mut required).is_err() {
                return None;
            }
        }
        if let Some(s) = &self.config_schema {
            if collect_schema(s, &mut props, &mut required).is_err() {
                return None;
            }
        }
        if props.is_empty() {
            return None;
        }
        required.retain(|r| props.contains_key(r));
        Some(json!({ "properties": Value::Object(props), "required": required }))
    }
}

pub fn validate(m: &Manifest) -> Result<(), KernelError> {
    if !valid_plugin_id(&m.id) {
        return Err(bad(format!("bad plugin id: {}", m.id)));
    }
    let sem: Vec<&str> = m.version.split('.').collect();
    if sem.len() != 3
        || !sem
            .iter()
            .all(|s| !s.is_empty() && s.parse::<u64>().is_ok())
    {
        return Err(bad(format!("bad version: {}", m.version)));
    }
    if m.name.trim().is_empty() {
        return Err(bad("empty name"));
    }
    if m.trust_level == TrustLevel::Tampered {
        return Err(bad(format!("tampered package refused: {}", m.id)));
    }
    // 生命周期三段钩子必须齐（§4.5 状态机 installed→…→unloaded）。
    for (field, v) in [
        ("on_load", &m.lifecycle.on_load),
        ("on_suspend", &m.lifecycle.on_suspend),
        ("on_unload", &m.lifecycle.on_unload),
    ] {
        if v.trim().is_empty() {
            return Err(bad(format!("lifecycle.{field} empty")));
        }
    }
    // entry：builtin 可空；其余运行时必填，且必须是包内相对路径。
    match (&m.runtime, &m.entry) {
        (Runtime::Builtin, Some(p)) => {
            if !valid_entry_path(p) {
                return Err(bad(format!("unsafe entry: {p}")));
            }
        }
        (Runtime::Builtin, None) => {}
        (_, None) => {
            return Err(bad(format!("runtime {:?} requires entry", m.runtime)));
        }
        (_, Some(p)) => {
            if !valid_entry_path(p) {
                return Err(bad(format!("unsafe entry: {p}")));
            }
        }
    }
    if let Some(schema) = &m.config_schema {
        validate_config_schema(schema)?;
    }
    if let Some(schema) = &m.contributes.config_schema {
        validate_config_schema(schema)?;
    }
    // slot 白名单 + key/priority/component 形态；device slot 必须带 device 权限（§4.9.5）。
    for s in &m.contributes.slots {
        let name = s.slot();
        if !SLOT_WHITELIST.contains(&name) {
            return Err(KernelError::SlotNotWhitelisted(format!("{}: {name}", m.id)));
        }
        if !(0..=200).contains(&s.priority()) {
            return Err(bad(format!(
                "slot priority out of 0..=200: {}",
                s.priority()
            )));
        }
        // 简写形式（`"view"`）的 key 由内核按 slot 名派生，不套 key 正则；
        // 完整对象才校验 contributors 自己写的 key / component。
        if let SlotDecl::Full(f) = s {
            if !valid_slot_key(&f.key) {
                return Err(bad(format!("bad slot key: {}", f.key)));
            }
            if let Some(c) = &f.component {
                let ok = !c.is_empty()
                    && c.chars()
                        .all(|ch| ch.is_alphanumeric() || matches!(ch, '/' | '_' | '-' | '.'));
                if !ok {
                    return Err(bad(format!("bad slot component: {c}")));
                }
            }
        }
        if name == "device" && !m.permissions.contains(&Permission::Device) {
            return Err(KernelError::PermissionDenied(format!(
                "{}: slot device requires permission device",
                m.id
            )));
        }
    }
    // 动作命名空间：核心 14 动作或 x.<ns>.*，禁止 vendor.core.* 旧写法。
    for a in &m.contributes.actions {
        if !valid_action_name(&a.name) {
            return Err(bad(format!("bad action name: {}", a.name)));
        }
        if a.handler.trim().is_empty() {
            return Err(bad(format!("action {} has empty handler", a.name)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod config_schema_tests {
    use super::*;

    const XTREAM: &str = include_str!("../../../plugins/acme.xtream/flux.plugin.json");

    #[test]
    fn contributes_flat_map_is_read() {
        // 仓库里真实存在的写法：contributes.config_schema = {"base":"string", ...}。
        // 以前 Contributes 没这个字段，serde(default) 静默丢掉，宿主拿到的永远是 None。
        let m: Manifest = serde_json::from_str(XTREAM).unwrap();
        assert!(m.config_schema.is_none(), "这份 manifest 没有顶层 schema");
        let s = m
            .config_schema()
            .expect("contributes 里的扁平 schema 必须读出来");
        let props = s["properties"].as_object().unwrap();
        assert_eq!(props.len(), 5);
        assert_eq!(props["base"]["type"], "string");
        assert_eq!(props["password"]["type"], "string");
        assert!(s["required"].as_array().unwrap().is_empty());
    }

    #[test]
    fn top_level_properties_and_flat_form_are_normalized() {
        let m: Manifest = serde_json::from_str(crate::plugins::core_mpv::MANIFEST_JSON).unwrap();
        let s = m.config_schema().unwrap();
        let props = s["properties"].as_object().unwrap();
        assert_eq!(props["hwdec"]["type"], "enum");
        assert_eq!(props["hwdec"]["enum"], json!(["auto", "yes", "no"]));
        assert_eq!(props["hwdec"]["title"], "硬解");
        assert_eq!(props["subtitleSize"]["minimum"], 8);
        assert_eq!(props["rememberPosition"]["default"], true);

        // 顶层扁平写法（简写字符串）也要能读。
        let flat = XTREAM.replace(
            "\"contributes\": {",
            "\"config_schema\": {\"mode\": \"enum\"}, \"contributes\": {",
        );
        // enum 没给候选值 → 拒装。
        assert!(validate(&serde_json::from_str::<Manifest>(&flat).unwrap()).is_err());
        let flat = XTREAM.replace(
            "\"contributes\": {",
            "\"config_schema\": {\"mode\": {\"type\":\"enum\",\"values\":[\"a\",\"b\"]}}, \"contributes\": {",
        );
        let m: Manifest = serde_json::from_str(&flat).unwrap();
        assert_eq!(
            m.config_schema().unwrap()["properties"]["mode"]["enum"],
            json!(["a", "b"])
        );
    }

    #[test]
    fn top_level_overrides_contributes_on_same_field() {
        let both = XTREAM.replace(
            "\"contributes\": {",
            "\"config_schema\": {\"properties\": {\"base\": {\"type\":\"number\",\"title\":\"顶层\"}}}, \"contributes\": {",
        );
        let m: Manifest = serde_json::from_str(&both).unwrap();
        let s = m.config_schema().unwrap();
        assert_eq!(s["properties"]["base"]["type"], "number");
        assert_eq!(s["properties"]["base"]["title"], "顶层");
        assert_eq!(
            s["properties"]["username"]["type"], "string",
            "未覆盖的字段仍在"
        );
    }
}
