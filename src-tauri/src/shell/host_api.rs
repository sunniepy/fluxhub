//! 宿主命令语义：与 GUI 工具包无关的单一入口。
//!
//! 三个壳（WebKitGTK / Qt6 QtWebEngine / Windows Tauri2）要做的事完全一样：
//! 把前端 `HostBridge.sendCommand(name, args)` 翻成一次 `dispatch`，再把
//! `HostReply` 原样送回。**语义只在这里定义一次**，否则三个壳的命令名、
//! 参数校验、错误码会各写一套，最后没人知道哪份是对的。
//!
//! 分工：
//! - 本模块：`host_info` / `plugin_scan_all` / `set_hit_regions` / `ping`，纯逻辑；
//! - 各壳：`play_open`（必须自己起视频面，平台差异太大，不进共享层）。
//!
//! `HostShell::platform()` 的字符串必须与 `src/lib/bridge/types.ts` 的
//! `Platform` 联合类型逐字一致——`tests/host_contract_gate.rs` 会盯着这一点。
use crate::kernel::installer::{self, GenericResourcePlugin, TrustedVerifier};
use crate::kernel::manifest::{Manifest, Permission, Runtime};
use crate::kernel::now_ms;
use crate::kernel::storage::Storage;
use crate::plugins;
use crate::plugins::epg_xmltv::EpgData;
use crate::seam::{Hint, TranslateCtx};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// 承载壳。名字是跨语言契约的一部分，不要随手改。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostShell {
    LinuxWebKit,
    LinuxQt6,
    WindowsTauri,
}

impl HostShell {
    /// 与前端 `Platform` 联合类型一致的标识。
    pub fn platform(self) -> &'static str {
        match self {
            Self::LinuxWebKit => "linux-webkit",
            Self::LinuxQt6 => "linux-qt",
            Self::WindowsTauri => "windows-tauri",
        }
    }

    /// 实际渲染引擎名，用于诊断，不参与前端逻辑。
    pub fn renderer(self) -> &'static str {
        match self {
            Self::LinuxWebKit => "WebKitGTK",
            Self::LinuxQt6 => "QtWebEngine",
            Self::WindowsTauri => "WebView2",
        }
    }

    /// C ABI 传入的字符串 → 壳。大小写与连字符都必须精确匹配。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "linux-webkit" => Some(Self::LinuxWebKit),
            "linux-qt" => Some(Self::LinuxQt6),
            "windows-tauri" => Some(Self::WindowsTauri),
            _ => None,
        }
    }
}

/// 所有壳共享、可直接由本模块回答的命令。
pub const SHARED_COMMANDS: &[&str] = &[
    "host_info",
    "plugin_scan_all",
    // 插槽解析：三壳共用同一份插槽仲裁，前端按结果渲染（控制条动作、视图）。
    "slots_resolve",
    "set_hit_regions",
    "ping",
    // L1 持久化：设置读写。三壳共用同一份库（`<data_dir>/fluxhub.db`），
    // 前端拿到 `storage: "ephemeral"` 时应当提示「本次未落盘」而不是假装成功。
    "settings_get",
    "settings_set",
    // L2 插件配置：每插件一份 JSON（`plugin_config` 表）。与设置域分开——
    // 卸载插件要连配置一起消失，用户设置不能被带走。
    "plugin_config_get",
    "plugin_config_set",
    "plugin_config_list",
    "plugin_config_delete",
    // P3：整份 config.json 备份/恢复（导出正文、导入按 schema 之外的形态校验）。
    "plugin_config_export",
    "plugin_config_import",
    // D4 译文缓存落盘：单主 LRU 的持久化底座（`translation_cache` 表，v1 已建）。
    // 只被壳侧 `backend_router` 的 CacheDisk 调用；不暴露给前端业务逻辑。
    "translation_cache_put",
    "translation_cache_list",
    "translation_cache_delete",
    "translation_cache_clear",
    "translation_cache_trim",
    // 插件启停：改的是**进程级注册表单例**，并把停用名单落 `kv(ns = app.plugins)`。
    // 早先没有这条命令，`plugin_scan_all` 每次现建注册表 → 启停没有任何落点。
    "plugin_set_enabled",
    // 市场安装链（§4.10.2）：本地仓库列目录 → inspect（步骤 1–6）→ commit（步骤 7–9）。
    // 三壳共用同一份九步语义，落盘复用 `kernel::installer`，不另造安装器。
    "plugin_repo_list",
    "plugin_install_inspect",
    "plugin_install_commit",
    // 卸载侧载插件（§4.10.3 零残留）：只认 app.plugins/installed 有记录的 .fxp 侧载包，
    // 随宿主发行的内置插件无卸载语义（拒绝）。复用内核 Registry::uninstall 清配置/插槽，
    // 宿主再清 installed / disabled / market.catalog 三处落库，重启不复活。
    "plugin_uninstall",
    // 遥控器：按键 → 动作 id。键表来自已启用插件的 `device_profiles`，
    // 所以「停用遥控插件」对按键立即生效，不需要重启壳。
    "input_key",
    "input_commit",
    "input_state",
    "epg_import",
    "epg_clear",
    "epg_query",
    "epg_channels",
    // S11 补：播放列表导入。解析复用 core.m3u，宿主只负责读盘与编码判定。
    "m3u_import",
    "subtitle_query",
    // S8-C 阅读器：三壳共享的纯函数命令（book/comic 源 + 渲染 + 翻译 + 朗读）。
    "book_open",
    "book_chapter",
    // P3a R1 / R4：跨书最近阅读（只读）与意图到期独立轻量提醒（不入 P0 播报通道）。
    "book_progress_recent",
    "chrono_intent_due",
    // P3b R2 / D8：播放会话落盘（kv/ns = audio_session）的只读查询。
    "audio_session_recent",
    // P1 观看记录（kv/ns = watch_history，只存点播；D2′/D6′/D12）：
    // upsert 进度 + 只读最近列表 + 删单条/清空。三壳经 dispatch_shared 共享同一实现。
    "watch_progress_save",
    "watch_history_recent",
    "watch_history_remove",
    "translate_selection",
    "read_chapter",
    // 直播源爬取（内核层：纯配置/快照/标志/确认，零网络 I/O）。
    // 联网的两条（source_discover / source_refresh）在各壳 match 分支、注入 transport。
    "source_config_get",
    "source_config_set",
    "source_candidate_dismiss",
    "source_rollback",
    "source_refresh_pause",
    "source_refresh_resume",
    "source_alert_ack",
    // P0-3：最小成本账与日上限（kv/ns=ai_usage，三壳共享同一份当日账）。
    // `ai_usage_consume` 由壳侧 AI 出入口在真正外发前调用；`ai_usage_get` 供只读视图。
    "ai_usage_get",
    "ai_usage_consume",
];

/// 必须由各壳自己实现的命令（视频面平台差异大，不能下沉）。
pub const PLAY_COMMAND: &str = "play_open";

/// 完整命令表：共享 + 播放。门禁用它对比前端与各壳源码。
pub fn all_commands() -> Vec<&'static str> {
    let mut v = SHARED_COMMANDS.to_vec();
    v.push(PLAY_COMMAND);
    v
}

/// 一次命令的结果。三个壳都把它序列化成 `{ok, result, error}`。
#[derive(Debug, Clone, PartialEq)]
pub struct HostReply {
    pub ok: bool,
    pub result: Value,
    pub error: Option<String>,
    /// 可选结构化错误码（`E_SOURCE_*` 等）。缺省 `None` 时线上格式保持原样
    /// （`{ok, result, error}`），旧三壳 / 旧前端不受影响。
    pub code: Option<String>,
}

impl HostReply {
    pub fn ok(result: Value) -> Self {
        Self {
            ok: true,
            result,
            error: None,
            code: None,
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            result: Value::Null,
            error: Some(message.into()),
            code: None,
        }
    }

    pub fn err_code(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            result: Value::Null,
            error: Some(message.into()),
            code: Some(code.into()),
        }
    }

    /// 线上格式（WebKit shim / C ABI / Qt slot 共用）。
    pub fn to_json(&self) -> Value {
        let mut v = json!({ "ok": self.ok, "result": self.result, "error": self.error });
        if let Some(code) = &self.code {
            v["code"] = json!(code);
        }
        v
    }

    /// 从线上格式还原。字段缺失视为畸形响应，返回 `None` 而不是猜默认值。
    /// `code` 是可选字段：旧格式没有它，按 `None` 兼容。
    pub fn from_json(v: &Value) -> Option<Self> {
        let ok = v.get("ok")?.as_bool()?;
        let error = match v.get("error") {
            Some(Value::String(s)) => Some(s.clone()),
            _ => None,
        };
        let code = match v.get("code") {
            Some(Value::String(s)) => Some(s.clone()),
            _ => None,
        };
        Some(Self {
            ok,
            result: v.get("result").cloned().unwrap_or(Value::Null),
            error,
            code,
        })
    }
}

/// 壳身份 + 版本。`svelte` 字段用于前端确认 bundle 与宿主同代。
pub fn host_info(shell: HostShell) -> Value {
    json!({
        "version": env!("FLUXHUB_VERSION"),
        "platform": shell.platform(),
        "renderer": shell.renderer(),
        "svelte": "5",
    })
}

/// 真实扫描常用插件。失败要带原因，不能返回空数组糊过去。
///
/// 读的是进程级单例（见 [`ensure_registry`]），所以这里看到的 `enabled` 与
/// `plugin_set_enabled` 改的是**同一份**状态，而不是每次新建回全启用。
pub fn plugin_scan_all() -> HostReply {
    // 来源（内置 / 侧载 .fxp）：只读已打开的库，不能为了「看一眼插件清单」造临时库
    // （否则 `fh_host_shutdown` 的 closed 会变得不可解释）。侧载记录同时带回真实
    // 包摘要与体积——宿主详情据此区分「随宿主发行」与「从文件安装」。
    let installed = installed_map();
    match with_registry(|reg| {
        reg.manifests()
            .into_iter()
            .map(|m| {
                let record = installed
                    .get(&m.id)
                    .and_then(|v| serde_json::from_value::<InstalledRecord>(v.clone()).ok());
                let origin = if record.is_some() { "sideload" } else { "builtin" };
                json!({
                    "id": m.id,
                    "name": m.name,
                    "version": m.version,
                    "category": format!("{:?}", m.category),
                    "enabled": reg.is_enabled(&m.id),
                    // 播放驱动标记：贡献 `play_engine` seam 的插件。前端据此给设置页的
                    // 那一行加醒目标记、停用前预警——结构性判断，不硬编码 core.mpv 的 id，
                    // 换一个同样实现该 seam 的驱动也能被识别（D0）。判据仍是 manifest，
                    // 与 playback_admission/enabled_playback_driver 同源。
                    "playDriver": m.contributes.seams.iter().any(|s| s == "play_engine"),
                    // P3：宿主按这份 schema 渲染配置表单；无 schema 的插件拿到 null，
                    // 前端不画「配置」按钮。schema 来自 manifest（数据），内核不硬编码字段。
                    "configSchema": m.config_schema(),
                    // 索引元数据（本机未上架的内置插件也要有）：全部来自 manifest 事实，
                    // 前端据此画权限/信任/依赖，不另写一份清单。
                    "permissions": m.permissions.iter().map(|p| p.as_str()).collect::<Vec<_>>(),
                    "trust": crate::shell::market_repo::trust_str(&m.trust_level),
                    "dependsOn": m.depends_on,
                    "conflictsWith": m.conflicts_with,
                    // 卸载影响面（§578）：该插件贡献的插槽与能力缝名，卸载确认据此列出
                    // 「影响哪些服务/插槽」。来自 manifest 事实，不另写清单。
                    "slots": m.contributes.slots.iter().map(|s| s.slot().to_string()).collect::<Vec<_>>(),
                    "seams": m.contributes.seams.clone(),
                    // 来源与已装包事实：builtin = 随宿主发行（无 .fxp、无摘要/体积）；
                    // sideload = app.plugins/installed 有记录（从 .fxp 安装/更新而来）。
                    "origin": origin,
                    "sha256": record.as_ref().map(|r| r.sha256.clone()),
                    "size": record.as_ref().map(|r| r.size),
                })
            })
            .collect::<Vec<Value>>()
    }) {
        Ok(items) => HostReply::ok(Value::Array(items)),
        Err(e) => HostReply::err(e),
    }
}

// ---- 插件市场安装（§4.10.2 九步 · 本地仓库 .fxp） ----
//
// 两段式：`plugin_install_inspect` 跑步骤 ①–⑥ 并把 PendingInstall 留在进程级暂存，
// 回 ticket + 安装计划；`plugin_install_commit` 凭 ticket 跑步骤 ⑦–⑨。
// 包字节只在宿主侧流转，前端拿不到也不改签名/摘要；未签名或含危险权限必须显式 confirm=true。
const PLUGIN_INSTALLED_KEY: &str = "installed";
const MARKET_CATALOG_NS: &str = "market.catalog";

/// 宿主侧持久化的「已安装 .fxp」记录：清单是唯一恢复依据（重启后重建注册表）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct InstalledRecord {
    manifest: Value,
    trust: String,
    sha256: String,
    size: u64,
    /// runtime=quickjs 包安装时随包落库的入口脚本（重启重建 BoxSource / ScriptAdapter 用）。
    #[serde(default)]
    entry_script: Option<String>,
}

struct StagedInstall {
    ticket: String,
    pending: installer::PendingInstall,
    mode: String,
    replaces: Option<String>,
    sha256: String,
    size: u64,
    source: String,
}

static STAGED_INSTALL: OnceLock<Mutex<Option<StagedInstall>>> = OnceLock::new();
static INSTALL_TICKET: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn staged_install_lock() -> &'static Mutex<Option<StagedInstall>> {
    STAGED_INSTALL.get_or_init(|| Mutex::new(None))
}

fn next_install_ticket() -> String {
    format!(
        "fxp-{}-{}",
        std::process::id(),
        INSTALL_TICKET.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

/// 只读已打开句柄里的 `app.plugins/installed`：**不在读路径上 `ensure_db`**，
/// 免得「扫一眼清单」凭空造出一个临时库。句柄没开或行不存在都按空清单处理。
fn installed_map() -> serde_json::Map<String, Value> {
    let raw = {
        let Ok(guard) = db_lock().lock() else {
            return serde_json::Map::new();
        };
        let Some(handle) = guard.as_ref() else {
            return serde_json::Map::new();
        };
        match handle.storage.ns_get(PLUGIN_STATE_NS, PLUGIN_INSTALLED_KEY) {
            Ok(Some(raw)) => raw,
            _ => return serde_json::Map::new(),
        }
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(map)) => map,
        _ => {
            crate::elog!("[plugins] installed 清单解析失败，按空处理");
            serde_json::Map::new()
        }
    }
}

/// 只在持久库存在时读：注册表构建过程中不能被 `ensure_db` 顺手造出一个临时句柄。
fn persisted_installed_records() -> Vec<InstalledRecord> {
    if !storage_is_persistent() {
        return Vec::new();
    }
    installed_map()
        .values()
        .filter_map(|v| serde_json::from_value::<InstalledRecord>(v.clone()).ok())
        .collect()
}

fn save_installed_record(id: &str, record: &InstalledRecord) -> Result<(), String> {
    let mut map = installed_map();
    map.insert(id.to_string(), json!(record));
    let raw = Value::Object(map).to_string();
    with_db(|db| db.ns_set(PLUGIN_STATE_NS, PLUGIN_INSTALLED_KEY, &raw))
}

fn persist_disabled_list(disabled: &[String]) -> Result<(), String> {
    with_db(|db| {
        if disabled.is_empty() {
            db.ns_del(PLUGIN_STATE_NS, PLUGIN_STATE_KEY).map(|_| ())
        } else {
            db.ns_set(
                PLUGIN_STATE_NS,
                PLUGIN_STATE_KEY,
                &json!(disabled).to_string(),
            )
        }
    })
}

fn persist_catalog_version(id: &str, version: &str) -> Result<(), String> {
    with_db(|db| db.ns_set(MARKET_CATALOG_NS, &format!("{id}.version"), version))
}

/// 从 `app.plugins/installed` 删一条已装记录（卸载用）。整张 map 读出来删 key 再写回，
/// 与 `save_installed_record` 对称；key 不存在时是幂等 no-op，仍写回以抹掉可能的坏条目。
fn drop_installed_record(id: &str) -> Result<(), String> {
    let mut map = installed_map();
    if map.remove(id).is_none() {
        return Ok(());
    }
    let raw = Value::Object(map).to_string();
    with_db(|db| db.ns_set(PLUGIN_STATE_NS, PLUGIN_INSTALLED_KEY, &raw))
}

/// 从 `market.catalog` 删某插件的版本缓存（卸载用）。id 不存在不算错。
fn drop_catalog_version(id: &str) -> Result<(), String> {
    with_db(|db| {
        db.ns_del(MARKET_CATALOG_NS, &format!("{id}.version"))
            .map(|_| ())
    })
}

/// 当前随宿主发行的内置插件 id：在注册表里、但不在 `app.plugins/installed` 已装记录里。
///
/// 本机目录源只服务侧载插件——这些 id 的版本跟宿主一起升级，不从本机目录更新（也不让
/// 同名 `.fxp` 在市场里冒充「可安装的未上架新插件」）。注册表拿不到时返回空，不拖垮列表。
fn host_builtin_ids() -> Vec<String> {
    let installed = installed_map();
    match with_registry(|reg| {
        reg.manifests()
            .into_iter()
            .filter(|m| !installed.contains_key(&m.id))
            .map(|m| m.id.clone())
            .collect::<Vec<_>>()
    }) {
        Ok(ids) => ids,
        Err(e) => {
            crate::elog!("[plugins] 本机目录源排除内置插件时拿不到注册表（{e}）");
            Vec::new()
        }
    }
}

/// 本机目录源的统一排除名单：编译期仓库 id + 随宿主发行的内置插件 id。
///
/// 列表（`plugin_repo_list`）与按 `entryId` 取包（`resolve_install_bytes`）必须用**同一份**
/// 名单：否则有人可把同 id 的 `.fxp` 放进目录，绕开列表过滤、从安装入口把仓库条目或
/// 宿主内置插件顶替掉。
fn local_source_excluded_ids(repo: &[crate::shell::market_repo::RepoPackageInfo]) -> Vec<String> {
    let mut excluded: Vec<String> = repo.iter().map(|p| p.id.clone()).collect();
    excluded.extend(host_builtin_ids());
    excluded
}

/// 本地仓库（+ 可选本机目录源）上架列表：每项都是真实 `.fxp` 派生出的清单事实 + 真实摘要/体积。
///
/// `source` 字段区分来源：`"repo"` = 编译期嵌入的 `build/fxp/*.fxp`；`"local"` =
/// `FLUXHUB_LOCAL_REPO_DIR` 第一层的侧载包（未上架：同 id 取最高版本、与仓库重复 id 以仓库为准、
/// 随宿主发行的内置插件 id 跳过）。
pub fn plugin_repo_list() -> HostReply {
    let repo = crate::shell::market_repo::list();
    let excluded = local_source_excluded_ids(&repo);
    let mut items: Vec<Value> = repo
        .into_iter()
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "version": p.version,
                "category": p.category,
                "runtime": p.runtime,
                "permissions": p.permissions,
                "dependsOn": p.depends_on,
                "conflictsWith": p.conflicts_with,
                "trust": p.trust,
                "sha256": p.sha256,
                "size": p.size,
                "source": "repo",
            })
        })
        .collect();
    for lp in crate::shell::local_repo::list(&excluded) {
        items.push(json!({
            "id": lp.id,
            "name": lp.name,
            "version": lp.version,
            "category": lp.category,
            "runtime": lp.runtime,
            "permissions": lp.permissions,
            "dependsOn": lp.depends_on,
            "conflictsWith": lp.conflicts_with,
            "trust": lp.trust,
            "sha256": lp.sha256,
            "size": lp.size,
            "source": "local",
            "path": lp.path,
        }));
    }
    HostReply::ok(Value::Array(items))
}

/// 读一个本机 `.fxp` 路径：后缀必须 `.fxp`、体积 ≤ 64MB。路径入口与本机目录源共用。
fn read_fxp_file(path: &str) -> Result<Vec<u8>, String> {
    if !path.to_ascii_lowercase().ends_with(".fxp") {
        return Err(format!("E_PACKAGE_READ: 只接受 .fxp 文件：{path}"));
    }
    let meta =
        std::fs::metadata(path).map_err(|e| format!("E_PACKAGE_READ: 读不到 {path}：{e}"))?;
    if meta.len() > crate::shell::market::MAX_PACKAGE_BYTES {
        return Err(format!(
            "E_PACKAGE_READ: 包超过上限（{} > {} 字节）",
            meta.len(),
            crate::shell::market::MAX_PACKAGE_BYTES
        ));
    }
    std::fs::read(path).map_err(|e| format!("E_PACKAGE_READ: 读不到 {path}：{e}"))
}

/// 解码前端传入的 base64（可带 `data:...;base64,` 前缀）；`err_prefix` 保留各入口既有错误前缀。
fn decode_base64_payload(b64: &str, err_prefix: &str) -> Result<Vec<u8>, String> {
    let raw = if b64.starts_with("data:") {
        b64.split_once(',').map(|(_, body)| body).unwrap_or(b64)
    } else {
        b64
    };
    crate::shell::playlist::decode_base64(raw)
        .map_err(|e| format!("{err_prefix}: base64 解码失败：{e}"))
}

/// 从入参取 `.fxp` 字节：entryId（本地仓库 / 本机目录源）/ path（本地文件）/ base64（文件选择/拖拽）。
fn resolve_install_bytes(args: &Value) -> Result<(Vec<u8>, String), String> {
    if let Some(id) = args
        .get("entryId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(bytes) = crate::shell::market_repo::package(id) {
            return Ok((bytes.to_vec(), format!("repo:{id}")));
        }
        // 本机目录源：只补本地仓库没有的 id（侧载包）；取目录时仍是最高版本的那一份，
        // 若列表后文件被换掉，前端带来的 expectSha256/expectSize 闸会在进九步前拦下。
        // 排除名单必须与 plugin_repo_list 同源（仓库 id + 随宿主发行的内置 id）：否则可拿
        // 同 id 的 .fxp 从 entryId 绕过列表过滤，把宿主插件/仓库条目顶替成侧载包。
        let excluded = local_source_excluded_ids(&crate::shell::market_repo::list());
        if let Some(pkg) = crate::shell::local_repo::find(id, &excluded) {
            let bytes = read_fxp_file(&pkg.path)?;
            return Ok((bytes, format!("local:{id}")));
        }
        return Err(format!("E_NO_PACKAGE: 本地仓库与本机目录源都没有可安装的 {id} 的 .fxp（仓库/内置 id 不从本机目录安装）"));
    }
    if let Some(path) = args
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let bytes = read_fxp_file(path)?;
        return Ok((bytes, format!("file:{path}")));
    }
    if let Some(b64) = args
        .get("base64")
        .and_then(Value::as_str)
        .or_else(|| args.get("data").and_then(Value::as_str))
    {
        let bytes = decode_base64_payload(b64, "E_PACKAGE_READ")?;
        let name = args
            .get("fileName")
            .and_then(Value::as_str)
            .unwrap_or("picked.fxp");
        return Ok((bytes, format!("file:{name}")));
    }
    Err("需要 entryId（本地仓库）/ path / base64 之一".into())
}

/// 轻量预读包内清单（只为决定「这是新装还是升级」；完整校验仍由 `installer::inspect` 做）。
fn sniff_fxp_manifest(bytes: &[u8]) -> Option<Manifest> {
    crate::shell::market_repo::parse_manifest(bytes)
}

/// 步骤 ①–⑥：取包 → 按索引复核体积/sha256 → 临时解压/校验清单/冲突/验签/静态预检。
/// 成功返回可确认的安装计划（含 ticket）；失败零副作用、不触碰注册表。
pub fn plugin_install_inspect(args: &Value) -> HostReply {
    let (bytes, source) = match resolve_install_bytes(args) {
        Ok(v) => v,
        Err(e) => return HostReply::err(e),
    };
    if bytes.is_empty() {
        return HostReply::err("E_PACKAGE_READ: 安装包为空");
    }
    if bytes.len() as u64 > crate::shell::market::MAX_PACKAGE_BYTES {
        return HostReply::err(format!(
            "E_PACKAGE_READ: 包超过上限（{} > {} 字节）",
            bytes.len(),
            crate::shell::market::MAX_PACKAGE_BYTES
        ));
    }
    // 下载完整性闸（进入九步之前）：索引声称的体积与 sha256 必须与真实字节一致。
    if let Some(exp_size) = args.get("expectSize").and_then(Value::as_u64) {
        if bytes.len() as u64 != exp_size {
            return HostReply::err(format!(
                "E_SIZE_MISMATCH: 索引声称 {exp_size} B，实际 {} B",
                bytes.len()
            ));
        }
    }
    let actual_sha = crate::shell::market::sha256_hex(&bytes);
    if let Some(exp_sha) = args.get("expectSha256").and_then(Value::as_str) {
        if !exp_sha.eq_ignore_ascii_case(&actual_sha) {
            return HostReply::err(format!(
                "E_HASH_MISMATCH: 索引 sha256 {exp_sha} 与包字节摘要 {actual_sha} 不符"
            ));
        }
    }

    // ④ 冲突检查的输入：新装带全量已装 id；同 id 升级先按「严格更高版本」判定，
    // 再把目标 id 从冲突集合里拿掉（由 update 路径替换，而不是当作重复安装拒掉）。
    let req_mode = args.get("mode").and_then(Value::as_str).unwrap_or("auto");
    let sniff = sniff_fxp_manifest(&bytes);
    let (existing_ids, mode, replaces): (Vec<String>, String, Option<String>) = {
        let guard = match registry_guard() {
            Ok(g) => g,
            Err(e) => return HostReply::err(format!("plugin_install_inspect: {e}")),
        };
        let Some(reg) = guard.as_ref() else {
            return HostReply::err("plugin_install_inspect: plugins: 未初始化");
        };
        let mut ids = reg.ids();
        match sniff.as_ref() {
            Some(m) => {
                let current = reg
                    .manifests()
                    .iter()
                    .find(|x| x.id == m.id)
                    .map(|x| x.version.clone());
                match current {
                    Some(cur) => {
                        if req_mode == "install" {
                            return HostReply::err(format!(
                                "E_CONFLICT: 已安装 {} v{cur}；请走更新（mode=update）",
                                m.id
                            ));
                        }
                        let cand = crate::shell::market::Semver::parse(&m.version);
                        let old = crate::shell::market::Semver::parse(&cur);
                        if let (Some(c), Some(o)) = (&cand, &old) {
                            if c <= o {
                                return HostReply::err(format!(
                                    "E_CONFLICT: {} 已安装 v{cur}，候选 v{} 不是更高版本（市场不降级/不重装）",
                                    m.id, m.version
                                ));
                            }
                        }
                        ids.retain(|x| x != &m.id);
                        (ids, "update".to_string(), Some(cur))
                    }
                    None => {
                        if req_mode == "update" {
                            return HostReply::err(format!(
                                "E_NOT_INSTALLED: 未安装 {}，无法更新",
                                m.id
                            ));
                        }
                        (ids, "install".to_string(), None)
                    }
                }
            }
            None => (ids, "install".to_string(), None),
        }
    };

    // ①–⑥ 内核九步前半段：完整校验/验签/预检都在这里，失败零副作用。
    let pending = match installer::inspect(&bytes, &TrustedVerifier, &existing_ids) {
        Ok(p) => p,
        Err(e) => return HostReply::err(format!("{e}")),
    };

    // 依赖/互斥防御：判定在前端由 marketModel 算，但宿主是安全边界，不能只信界面。
    let installed_now = match with_registry(|reg| reg.ids()) {
        Ok(v) => v,
        Err(e) => return HostReply::err(format!("plugin_install_inspect: {e}")),
    };
    let conflicts: Vec<String> = pending
        .manifest
        .conflicts_with
        .iter()
        .filter(|c| {
            replaces.as_deref() != Some(c.as_str()) && installed_now.iter().any(|i| i == *c)
        })
        .cloned()
        .collect();
    if !conflicts.is_empty() {
        return HostReply::err(format!(
            "E_CONFLICT: 与已装插件互斥：{}",
            conflicts.join("、")
        ));
    }
    let missing: Vec<String> = pending
        .manifest
        .depends_on
        .iter()
        .filter(|d| !installed_now.iter().any(|i| i == *d))
        .cloned()
        .collect();
    if !missing.is_empty() {
        return HostReply::err(format!("E_DEPS_MISSING: 缺少依赖：{}", missing.join("、")));
    }

    let ticket = next_install_ticket();
    let trust = crate::shell::market_repo::trust_str(&pending.trust).to_string();
    let permissions: Vec<String> = pending
        .manifest
        .permissions
        .iter()
        .map(|p| p.as_str().to_string())
        .collect();
    let dangerous: Vec<String> = permissions
        .iter()
        .filter(|p| matches!(p.as_str(), "device" | "system"))
        .cloned()
        .collect();
    let needs_user_confirm = pending.needs_second_confirm || !dangerous.is_empty();
    let plan = json!({
        "ticket": ticket,
        "id": pending.manifest.id,
        "name": pending.manifest.name,
        "version": pending.manifest.version,
        "category": pending.manifest.category.as_str(),
        "runtime": format!("{:?}", pending.manifest.runtime),
        "permissions": permissions,
        "dangerousPermissions": dangerous,
        "trust": trust,
        "needsSecondConfirm": pending.needs_second_confirm,
        "needsUserConfirm": needs_user_confirm,
        "mode": mode,
        "replaces": replaces,
        "sha256": actual_sha,
        "size": bytes.len(),
        "source": source,
        // 步骤 ①–⑥ 已在上面全部通过：界面按这个固定清单显示进度。
        "steps": [
            "SelectPackage", "TempExtract", "ValidateManifest",
            "ConflictCheck", "SignatureCheck", "StaticPrecheck"
        ],
    });

    match staged_install_lock().lock() {
        Ok(mut guard) => {
            *guard = Some(StagedInstall {
                ticket,
                pending,
                mode,
                replaces,
                sha256: actual_sha,
                size: bytes.len() as u64,
                source,
            });
        }
        Err(_) => return HostReply::err("plugin_install_inspect: 安装暂存锁已污染"),
    }
    HostReply::ok(plan)
}

/// 步骤 ⑦–⑨：用户确认 → 写注册表/清单缓存（默认禁用；升级保留启停）→ 清临时暂存。
/// 同时把已安装记录 / 停用名单 / `market.catalog` 落库，重启后能恢复。
pub fn plugin_install_commit(args: &Value) -> HostReply {
    let Some(ticket) = args
        .get("ticket")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return HostReply::err(
            "plugin_install_commit: 缺少 ticket（先调用 plugin_install_inspect）",
        );
    };
    let confirm = args
        .get("confirm")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let staged = {
        let mut guard = match staged_install_lock().lock() {
            Ok(g) => g,
            Err(_) => return HostReply::err("plugin_install_commit: 安装暂存锁已污染"),
        };
        let Some(st) = guard.take() else {
            return HostReply::err("E_NO_PLAN: 没有待安装计划（先调用 plugin_install_inspect）");
        };
        if st.ticket != ticket {
            *guard = Some(st);
            return HostReply::err("E_TICKET: 安装计划已过期或不匹配，请重新预检");
        }
        let dangerous = st
            .pending
            .manifest
            .permissions
            .iter()
            .any(|p| matches!(p, Permission::Device | Permission::System));
        if (st.pending.needs_second_confirm || dangerous) && !confirm {
            *guard = Some(st);
            return HostReply::err(
                "E_NEED_CONFIRM: 未签名包或含危险权限，需要用户二次确认（confirm=true）",
            );
        }
        st
    };

    let manifest = staged.pending.manifest.clone();
    // runtime=quickjs：安装时把入口脚本随安装记录落库，重启后据此重建脚本宿主插件
    // （包内文件随九步安装提交后释放，库里只留清单 + 入口脚本，不落整个包）。
    let entry_script = if manifest.runtime == Runtime::QuickJs {
        match plugins::entry_script_of(&manifest, &staged.pending.files) {
            Ok(src) => Some(src),
            Err(e) => return HostReply::err(format!("plugin_install_commit: {e}")),
        }
    } else {
        None
    };
    // 存包内原始 flux.plugin.json 字节（Manifest 本身不派生 Serialize；原样保留也能跨重启还原）。
    let manifest_value = staged
        .pending
        .files
        .iter()
        .find(|(n, _)| n == "flux.plugin.json")
        .and_then(|(_, data)| serde_json::from_slice::<Value>(data).ok())
        .unwrap_or(Value::Null);
    let id = manifest.id.clone();
    let StagedInstall {
        pending,
        mode,
        replaces,
        sha256,
        size,
        source,
        ..
    } = staged;

    // ⑦–⑨ 内核九步后半段（升级走 commit_replace：同 id 替换并保留原启停状态）。
    let (report, disabled_after) = {
        let mut guard = match registry_guard() {
            Ok(g) => g,
            Err(e) => return HostReply::err(format!("plugin_install_commit: {e}")),
        };
        let Some(reg) = guard.as_mut() else {
            return HostReply::err("plugin_install_commit: plugins: 未初始化");
        };
        let result = if mode == "update" {
            installer::commit_replace(reg, pending, confirm, &TrustedVerifier)
        } else {
            installer::commit(reg, pending, confirm, &TrustedVerifier)
        };
        match result {
            Ok(r) => (r, reg.disabled_ids()),
            Err(e) => return HostReply::err(format!("{e}")),
        }
    };

    // 落库：已安装清单 + 停用名单（新装默认禁用写进名单，重启后保持停用）+ 清单缓存。
    let (kind, path, status_problem) = storage_status();
    let record = InstalledRecord {
        manifest: manifest_value,
        trust: crate::shell::market_repo::trust_str(&report.trust).to_string(),
        sha256,
        size,
        entry_script,
    };
    let mut write_problem: Option<String> = None;
    let mut note = |r: Result<(), String>| {
        if let Err(e) = r {
            if write_problem.is_none() {
                write_problem = Some(e);
            }
        }
    };
    note(save_installed_record(&id, &record));
    note(persist_disabled_list(&disabled_after));
    note(persist_catalog_version(&id, &report.version));
    let problem = status_problem.or(write_problem);

    HostReply::ok(json!({
        "id": report.id,
        "name": manifest.name,
        "version": report.version,
        "trust": crate::shell::market_repo::trust_str(&report.trust),
        "enabled": report.enabled,
        "mode": mode,
        "replaced": replaces,
        "sha256": record.sha256,
        "size": record.size,
        "source": source,
        "storage": kind,
        "path": path,
        "problem": problem,
    }))
}

/// 卸载侧载插件 `{pluginId}`（§4.10.3 零残留）。
///
/// 边界（写在回包/错误里，不写进文档）：
/// - 只认 `app.plugins/installed` 有记录的 `.fxp` 侧载包；随宿主发行的内置插件无卸载语义，
///   拒绝 `E_BUILTIN`——它们跟宿主一起升降级，没有可删的安装记录，也不该被目录/命令顶掉。
/// - 不在注册表也不在 installed → `E_NOT_INSTALLED`（不是静默 no-op）。
/// - 内核 `Registry::uninstall` 做禁用 + 撤插槽 + 移出注册表，返回内存库残留条数；
///   残留 ≠ 0 视为失败并回报（零残留是不可让步的不变量）。注意内核注册表用的是内存库，
///   它清的那份配置域不是宿主持久库——持久库里的配置必须由宿主另外清。
/// - 宿主再清五处落库：installed 记录、disabled 名单（摘掉该 id）、
///   `market.catalog/<id>.version`、`kv(ns = plugin_id)` 配置域、`plugin_config(plugin_id)`——
///   漏一处，重启就会从库里把插件复活，或读回上一轮的配置（零残留要防的正是这个）。
/// - 回包带 `storage/path/problem`：`storage: ephemeral` 时只清了内存+当前临时库，界面要说清。
pub fn plugin_uninstall(args: &Value) -> HostReply {
    let plugin_id = match plugin_id_of(args) {
        Ok(id) => id,
        Err(e) => return HostReply::err(format!("plugin_uninstall: {e}")),
    };

    // 只看侧载：随宿主发行的内置插件没有 installed 记录，不给卸载语义。
    let installed = installed_map();
    if !installed.contains_key(&plugin_id) {
        let is_builtin =
            with_registry(|reg| reg.ids().iter().any(|id| id == &plugin_id)).unwrap_or(false);
        if is_builtin {
            return HostReply::err(
                "E_BUILTIN: 随宿主发行的插件不能卸载（只能停用）；只有从 .fxp 安装的侧载插件可卸载",
            );
        }
        return HostReply::err(format!(
            "E_NOT_INSTALLED: 没有 {plugin_id} 的已安装记录，无从卸载"
        ));
    }

    // 内核卸载：禁用 + 清配置两处落点 + 撤插槽贡献 + 移出注册表，返回残留条数。
    let residue = match with_registry_mut(|reg| reg.uninstall(&plugin_id)) {
        Ok(n) => n,
        Err(e) => return HostReply::err(format!("plugin_uninstall: {e}")),
    };
    if residue != 0 {
        return HostReply::err(format!(
            "E_RESIDUE: 卸载 {plugin_id} 后仍有 {residue} 条残留（配置/插槽未清干净）"
        ));
    }

    // 卸载后重读 disabled 名单（内核已摘掉该 id 的启用位），落库。
    let disabled = with_registry(|reg| reg.disabled_ids()).unwrap_or_default();
    let (kind, path, status_problem) = storage_status();
    let mut write_problem: Option<String> = None;
    let mut note = |r: Result<(), String>| {
        if let Err(e) = r {
            if write_problem.is_none() {
                write_problem = Some(e);
            }
        }
    };
    note(drop_installed_record(&plugin_id));
    note(persist_disabled_list(&disabled));
    note(drop_catalog_version(&plugin_id));
    // 持久库配置域：注册表那份是内存库，这里才是用户配置和插件缓存真正的落点。
    note(with_db(|db| db.wipe_namespace(&plugin_id).map(|_| ())));
    note(with_db(|db| {
        db.plugin_config_delete(&plugin_id).map(|_| ())
    }));
    let problem = status_problem.or(write_problem);

    HostReply::ok(json!({
        "id": plugin_id,
        "residue": residue,
        "storage": kind,
        "path": path,
        "problem": problem,
    }))
}

/// 进程级启停开关：`{pluginId, enabled}` → 改注册表 + 落库停用名单。
///
/// 三条边界写在回包里而不是文档里：
/// - 未知 id → 明确报错（不是静默 no-op，否则用户点了没反应却查不出原因）；
/// - `enabled` 必须是 bool（`"false"` 字符串一律拒绝：三壳 JSON 序列化链路很长，
///   静默强转只会让「点了没变」变成常态）；
/// - 回包带 `storage`：临时库时状态只活到本次进程退出，界面要说得出来。
pub fn plugin_set_enabled(args: &Value) -> HostReply {
    let plugin_id = match plugin_id_of(args) {
        Ok(id) => id,
        Err(e) => return HostReply::err(format!("plugin_set_enabled: {e}")),
    };
    let Some(on) = args.get("enabled").and_then(Value::as_bool) else {
        return HostReply::err("plugin_set_enabled: enabled 必须是布尔值");
    };

    let tenant = |reg: &mut crate::kernel::Registry| -> Result<(bool, Vec<String>), crate::kernel::KernelError> {
        if !reg.ids().iter().any(|id| id == &plugin_id) {
            return Err(crate::kernel::KernelError::PluginNotFound(plugin_id.clone()));
        }
        let changed = reg.set_enabled(&plugin_id, on)?;
        Ok((changed, reg.disabled_ids()))
    };
    let (changed, disabled) = match with_registry_mut(tenant) {
        Ok(v) => v,
        Err(e) => return HostReply::err(format!("plugin_set_enabled: {e}")),
    };

    // 落库。写失败不回滚内存状态：本次会话里开关是生效的，回滚反而让用户看到
    // 「点了弹回原样」；把 storage/problem 带回去，界面自己说清楚「本次不落盘」。
    let (kind, path, problem) = storage_status();
    let stored = with_db(|db| {
        if disabled.is_empty() {
            // 全启用 = 默认态。删掉整行而不是写 `[]`：读侧两者等价，但库表里少一行
            // 「看起来像有人配过」的垃圾，卸载/诊断时也少一处要解释的东西。
            db.ns_del(PLUGIN_STATE_NS, PLUGIN_STATE_KEY).map(|_| ())
        } else {
            db.ns_set(
                PLUGIN_STATE_NS,
                PLUGIN_STATE_KEY,
                &json!(disabled).to_string(),
            )
        }
    });

    let note = stored.err();
    HostReply::ok(json!({
        "pluginId": plugin_id,
        "enabled": on,
        "changed": changed,
        "disabled": disabled,
        "storage": kind,
        "path": path,
        "problem": problem.or(note),
    }))
}

/// 当前进程级停用名单：壳侧构造 `PlayerSession::with_engine_and_disabled` 时读同一份
/// 启用集（与 `playback_admission` 同源），播放链路上的启停判据不另造一份。
pub fn disabled_plugin_ids() -> Vec<String> {
    with_registry(|reg| reg.disabled_ids()).unwrap_or_default()
}

/// 取 `view` 插槽里某条贡献的 `(component, plugin_id)`。
///
/// 播放页的归属由插件的 manifest 说了算：宿主不认「播放页 = PlayerView」，
/// 只按 `key` 去插槽里问「谁提供了这条视图、组件 id 是什么」。
/// 没有贡献时返回 `None`——调用方决定回落还是报错，本函数不替调用方猜。
pub fn view_contribution(key: &str) -> Option<(String, String)> {
    with_registry(|reg| reg.view_contribution(key))
        .ok()
        .flatten()
}

/// 播放准入结果。壳在起视频面前问一次，停用了播放驱动就必须拒绝。
#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackAdmission {
    /// 是否允许播放：存在已启用的 `play_engine` 贡献者才为真。
    pub admissible: bool,
    /// 当前启用的播放驱动 id（准入时必为 `Some`）。
    pub driver: Option<String>,
    /// 该驱动贡献的 view 组件（用来下发 `player:opened` 的归属，不硬编码）。
    pub component: Option<String>,
    /// 拒绝原因（`admissible=false` 时给出，壳可直接回给前端）。
    pub reason: Option<String>,
}

/// 播放链的**唯一启用集判据**：读进程级注册表，回答「现在能不能播、由谁播」。
///
/// 为什么不是壳自己查 manifest / 查 local storage：启用集只有一份，就是
/// [`PLUGINS`] 单例里那份 `enabled`（从 `kv(app.plugins, disabled)` 恢复）。
/// `play_open` 是各壳自己的命令，但「能不能播」的裁决必须回到共享层，
/// 否则三个壳各写一套判据，总有一个会忘记查停用名单而照旧起引擎。
///
/// 判据落在 `play_engine` seam 而不是硬编码 `com.fluxhub.core.mpv`：
/// 换一个实现同样 seam 的播放插件即可接管，宿主不认具体 id（D0）。
pub fn playback_admission() -> PlaybackAdmission {
    let checked = with_registry(|reg| {
        let driver = reg.enabled_playback_driver();
        let component = driver
            .as_ref()
            .and_then(|id| {
                reg.view_contribution("player")
                    .filter(|(_, plugin)| plugin == id)
            })
            .map(|(component, _)| component);
        (driver, component)
    });
    match checked {
        Ok((Some(driver), component)) => PlaybackAdmission {
            admissible: true,
            driver: Some(driver),
            component,
            reason: None,
        },
        Ok((None, _)) => PlaybackAdmission {
            admissible: false,
            driver: None,
            component: None,
            reason: Some("播放引擎已停用：请在 设置 → 插件 中重新启用播放驱动".into()),
        },
        Err(e) => PlaybackAdmission {
            admissible: false,
            driver: None,
            component: None,
            reason: Some(format!("播放准入检查失败：{e}")),
        },
    }
}

/// 插槽解析：把内核 `SlotRegistry` 的仲裁结果交给前端渲染。
///
/// 前端只拿到「哪个组件、属于哪个插件、优先级多少、是否被用户置顶」，
/// 不拿插件对象本身。`slot` 必须是 `SLOT_WHITELIST` 里的名字——拼错立刻报错，
/// 不返回空数组（空数组会让前端静默渲染成空控制条，排查成本远高于直接报错）。
///
/// `ctx` 允许前端带上断点 / 输入模式 / 平台 / 视频洞矩形，`when` 才会按上下文求值。
pub fn slots_resolve(args: &Value) -> HostReply {
    use crate::kernel::slots::{is_known_slot, SlotContext};

    let slot = args
        .get("slot")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if slot.is_empty() {
        return HostReply::err("slots_resolve: slot is required");
    }
    if !is_known_slot(slot) {
        return HostReply::err(format!("slots_resolve: unknown slot `{slot}`"));
    }

    let ctx_in = args.get("ctx");
    let str_of = |key: &str, dflt: &str| -> String {
        ctx_in
            .and_then(|c| c.get(key))
            .and_then(Value::as_str)
            .unwrap_or(dflt)
            .to_string()
    };
    let hole_rect = ctx_in
        .and_then(|c| c.get("holeRect"))
        .and_then(Value::as_array)
        .and_then(|a| {
            let v: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
            (v.len() == 4).then(|| (v[0], v[1], v[2], v[3]))
        });
    let ctx = SlotContext {
        breakpoint: str_of("breakpoint", "md"),
        input_mode: match str_of("inputMode", "remote").as_str() {
            "airmouse" => crate::kernel::device_profile::InputMode::AirMouse,
            "windows" => crate::kernel::device_profile::InputMode::Windows,
            "all" => crate::kernel::device_profile::InputMode::All,
            _ => crate::kernel::device_profile::InputMode::Remote,
        },
        platform: str_of("platform", "linux"),
        hole_rect,
    };

    match with_registry(|reg| {
        // 按启用集过滤：停用的插件声明仍留在注册表里（便于再启用/诊断），但不许下发。
        let (items, overflow) = reg.resolve_slot(slot, &ctx);
        // `control_action` 第 6 条起进「更多」浮层（§4.9.4 / §9.7.3）；其余 slot 恒空。
        json!({
            "slot": slot,
            "items": items,
            "overflow": overflow,
        })
    }) {
        Ok(v) => HostReply::ok(v),
        Err(e) => HostReply::err(format!("slots_resolve: {e}")),
    }
}

/// 命中区域上报（共享兜底实现）。
///
/// 解析与几何口径在 [`super::hit_regions`]，实现窗口形状的壳（Windows Tauri
/// 用窗口 region、Linux WebKit 用 GTK input shape）会在自己入口拦截并真正应用；
/// 走到这里的壳（Qt6 等）没有输入形状能力，**不谎报已应用**：`applied` 为
/// `false`、`input_capture` 仍为 `webview`，`accepted` 只表示参数合法已收下。
pub fn set_hit_regions(args: &Value) -> HostReply {
    match super::hit_regions::parse(args) {
        Ok(regions) => HostReply::ok(json!({
            "ok": true,
            "accepted": regions.len(),
            "applied": false,
            "input_capture": "webview",
        })),
        Err(e) => HostReply::err(e),
    }
}

/// `set_subtitle { index: number }` → 播放器轨道命令。
///
/// `index` 是 mpv subtitle track id；`0` 表示关闭字幕。桥、Windows 壳、Linux
/// WebKit 壳共用这一份参数校验，避免三处各写一套（Qt6 没有播放器，会由
/// `dispatch_or_unsupported` 如实回未实现）。
pub fn subtitle_track_args(args: &Value) -> Result<Value, String> {
    let index = args
        .get("index")
        .and_then(Value::as_i64)
        .ok_or_else(|| "set_subtitle: index 必须是整数".to_string())?;
    if index < 0 {
        return Err("set_subtitle: index 不能为负数".to_string());
    }
    Ok(json!({ "action": "track", "kind": "sub", "id": index }))
}

// ---- L1 持久化：三壳共用的库单例 ----
//
// 为什么是进程内单例、而不是每次命令开一次连接：`Storage::open` 要建目录、跑迁移、
// 设 WAL，一次几毫秒；而播放页 100ms 快照、设置页每次改动都要碰库。开一次复用
// 与下面的 EPG 单例同构（`OnceLock` + `Mutex`），也避免多连接同时写时的锁竞争。
//
// 打开失败**不 panic、不阻断启动**：退回内存库，命令照常应答，但结果里的
// `storage` 字段会明说 `ephemeral`。静默丢数据和「敢说没存」是两回事——
// 这正是 L1 要修的那个坑（`epg_import` 早先每次新建内存库，界面显示导入成功，
// 进程退出就没了）。
struct DbHandle {
    storage: Storage,
    /// `None` = 落盘失败，走的是内存兜底。
    path: Option<std::path::PathBuf>,
    problem: Option<String>,
}

static DB: OnceLock<Mutex<Option<DbHandle>>> = OnceLock::new();

fn db_lock() -> &'static Mutex<Option<DbHandle>> {
    DB.get_or_init(|| Mutex::new(None))
}

/// 打开持久库（幂等）。**只有壳显式调用才会落盘**：命令侧不会替壳打开磁盘库，
/// 漏调的结果是「全进程用临时库，回包 `storage: ephemeral`」，不是静默写盘。
///
/// 返回 `Ok(path)` = 真落盘；`Err(reason)` = 已降级为内存库（命令仍可用，
/// 但这次启动写的东西不会活过进程）。
pub fn storage_init() -> Result<std::path::PathBuf, String> {
    let mut guard = db_lock()
        .lock()
        .map_err(|_| "storage: lock poisoned".to_string())?;
    if let Some(handle) = guard.as_ref() {
        if let Some(p) = &handle.path {
            return Ok(p.clone());
        }
        // 句柄已存在但没落盘：两种来路（上次打开失败降级 / 壳还没调 init、命令先用
        // 了临时库）。这里再试一次——壳 2 会在 `fh_host_shutdown` 之后可能重新
        // `fh_host_init`（同进程重开窗口），不重试就永远回不到持久库。
        // 临时库里本次写的东西会随换库丢掉，所以明说一句，不静默替换。
        crate::elog!("[storage] 当前是临时库，重试持久库（临时库内本次写入不保留）");
    }
    let path = crate::kernel::storage::default_db_path();
    match Storage::open(&path) {
        Ok(storage) => {
            // 回灌在读锁内完成：此刻还没有任何命令能拿到库，不存在并发看到半份投影。
            let (channels, programmes) = epg_rehydrate(&storage);
            crate::elog!(
                "[storage] 持久库 {} · 回灌 EPG {channels} 频道/{programmes} 节目",
                path.display()
            );
            *guard = Some(DbHandle {
                storage,
                path: Some(path.clone()),
                problem: None,
            });
            Ok(path)
        }
        Err(e) => {
            crate::elog!("[storage] 持久库打开失败（{e}），回退临时库：设置/节目单本次不落盘");
            let storage = Storage::open_in_memory()
                .map_err(|e2| format!("storage: 持久库 {e}；临时库也不可用 {e2}"))?;
            *guard = Some(DbHandle {
                storage,
                path: None,
                problem: Some(e.to_string()),
            });
            Err(e.to_string())
        }
    }
}

/// 关库（幂等）。返回 `true` = 真的关掉了一个句柄。
///
/// 为什么要显式关：SQLite 在**最后一个连接正常关闭**时才把 WAL 收尾（checkpoint +
/// 删 `-wal`/`-shm`）。进程被强杀 / 直接 `exit` 时 WAL 会留到下次打开再恢复——
/// 数据不丢，但下次启动多一步恢复，而且「有没有干净退出」就看不出来了。
///
/// 没调也不会坏：只是把收尾推迟到进程退出时。所以壳可以放心省略。
pub fn storage_shutdown() -> bool {
    // 先放注册表再关库：注册表的启用集是从这个库读出来的，锁序必须是
    // 「注册表 → 库」（与 `ensure_registry` 一致），反了就是死锁。
    let dropped_plugins = plugins_shutdown();
    let mut guard = match db_lock().lock() {
        Ok(g) => g,
        Err(_) => return dropped_plugins,
    };
    match guard.take() {
        Some(handle) => {
            crate::elog!(
                "[storage] 关库（{}）",
                handle
                    .path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "临时库".into())
            );
            true
        }
        None => false,
    }
}

/// 当前存储形态，给命令回包用：`("persistent"|"ephemeral", 路径, 降级原因)`。
///
/// 第三个值只在 `ephemeral` 时有意义：前端要能说清「为什么不保存」，
/// 而不是丢一句「未落盘」让用户猜。
///
/// 注意这里**不**去开持久库：形态只反映「壳有没有调过 `storage_init`」。
/// 命令自己偷偷把库开到用户目录，会让单测/门禁往真实用户数据里写东西，
/// 这是「测试污染」这类问题最常见的来源。
fn storage_status() -> (String, Option<String>, Option<String>) {
    let _ = ensure_db();
    let guard = match db_lock().lock() {
        Ok(g) => g,
        Err(_) => {
            return (
                "ephemeral".into(),
                None,
                Some("storage: lock poisoned".into()),
            )
        }
    };
    match guard.as_ref() {
        Some(h) => match &h.path {
            Some(p) => ("persistent".into(), Some(p.display().to_string()), None),
            None => ("ephemeral".into(), None, h.problem.clone()),
        },
        None => ("ephemeral".into(), None, Some("storage: 未初始化".into())),
    }
}

/// 保证句柄存在：壳没调 `storage_init` 时给一个内存库，命令照样能用，
/// 但 `storage` 字段会明说 `ephemeral`。**不在这里尝试打开磁盘库**——
/// 落盘必须由壳显式请求（见 [`storage_init`]），否则测试与门禁会写到用户目录。
fn ensure_db() -> Result<(), String> {
    let mut guard = db_lock()
        .lock()
        .map_err(|_| "storage: lock poisoned".to_string())?;
    if guard.is_none() {
        let storage =
            Storage::open_in_memory().map_err(|e| format!("storage: 临时库不可用 {e}"))?;
        crate::elog!("[storage] 未初始化持久库，使用临时库（本次写入不落盘）");
        *guard = Some(DbHandle {
            storage,
            path: None,
            problem: Some("未调用 storage_init，本次为临时库".into()),
        });
    }
    Ok(())
}

/// 借一次库。调用方拿到的 `storage` 只保证「本次调用期间」有效。
fn with_db<T>(
    f: impl FnOnce(&Storage) -> Result<T, crate::kernel::KernelError>,
) -> Result<T, String> {
    ensure_db()?;
    let guard = db_lock()
        .lock()
        .map_err(|_| "storage: lock poisoned".to_string())?;
    let Some(handle) = guard.as_ref() else {
        return Err("storage: 未初始化".into());
    };
    f(&handle.storage).map_err(|e| format!("storage: {e}"))
}

// ---- 插件注册表的进程级单例 ----
//
// 为什么必须是单例：`plugin_scan_all` / `slots_resolve` / `view_contribution` 原来
// **每条命令都 `load_common_plugins()` 现建一份**。新建的注册表里 `enabled` 是
// 「全部启用」，于是「停用」无处可存——这条命令停用了，下一条命令又读回全启用，
// 界面上看起来像开关没生效。事实上连「存了」都不可能：取消启用只改内存里那份
// 即将被丢弃的对象。
//
// 与 `DbHandle` 同构（`OnceLock<Mutex<Option<_>>>`），但**状态来源不同**：
// 注册表本身不碰磁盘，`enabled` 集合落 `kv(ns = app.plugins, key = disabled)`
// （存停用名单而非启用名单：默认全启用，新插件不必补记录，名单空了还能删整行）。
// 分层上这也是对的——内核只认「启用集」，持久化是宿主的事。
//
// 锁序固定为 **注册表 → 库**：`ensure_registry` 在持注册表锁时读库，
// `storage_shutdown` 因此必须**先**放注册表再关库，反过来就会死锁。
const PLUGIN_STATE_NS: &str = "app.plugins";
const PLUGIN_STATE_KEY: &str = "disabled";

static PLUGINS: OnceLock<Mutex<Option<crate::kernel::Registry>>> = OnceLock::new();

fn plugins_lock() -> &'static Mutex<Option<crate::kernel::Registry>> {
    PLUGINS.get_or_init(|| Mutex::new(None))
}

/// 只读形态判定：**不创建句柄**。
///
/// 插件扫描/插槽解析不该顺手把库开起来——`storage_status()` 会 `ensure_db()`，
/// 那样「看一眼插件清单」就凭空造出一个句柄，连 `fh_host_shutdown` 的 `closed`
/// 都会因为「有人刚又建了个临时库」而变得不可解释。形状只反映壳的选择，
/// 命令不该有副作用。
fn storage_is_persistent() -> bool {
    match db_lock().lock() {
        Ok(g) => g.as_ref().is_some_and(|h| h.path.is_some()),
        Err(_) => false,
    }
}

/// 读库里的停用名单。`None` = 目前没有持久库可读（临时库/未初始化）。
///
/// 键不存在返回 `Some(vec![])`（「问过了，没人被停用」）而不是 `None`——两者在
/// 调用侧的处理完全不同，混成一个会让「库是空的」被当成「库读不到」。
///
/// 解析失败按空名单处理并留一条日志：这是宿主自己写的 JSON，坏了只可能是外部改动，
/// 让整个插件系统起不来远不如「全部按默认启用」+ 一行日志。
fn persisted_disabled() -> Option<Vec<String>> {
    if !storage_is_persistent() {
        return None;
    }
    let raw = match with_db(|db| db.ns_get(PLUGIN_STATE_NS, PLUGIN_STATE_KEY)) {
        Ok(v) => v,
        Err(e) => {
            crate::elog!("[plugins] 读停用名单失败（{e}），按全部启用处理");
            return Some(Vec::new());
        }
    };
    let Some(raw) = raw else {
        return Some(Vec::new());
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(v) => Some(
            v.as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
        ),
        Err(e) => {
            crate::elog!("[plugins] 停用名单解析失败（{e}），按全部启用处理：{raw}");
            Some(Vec::new())
        }
    }
}

/// 保证注册表存在。**只在创建时**与库对一次账。
///
/// 为什么不在每次命令前都对：库从临时变持久时重读，会把用户本次刚做（且界面已经
/// 明说「不落盘」）的启停悄悄改回去。库换了就走 `plugins_shutdown` 重建——
/// `storage_shutdown` 已经这么做了，Qt6 壳重开窗口也覆盖得到。
/// 新建一份注册表并按库里的停用名单对齐。**不碰锁**——由调用方持锁调用。
fn build_registry() -> Result<crate::kernel::Registry, String> {
    // 宿主运行集由 `plugins::load_host_plugins()` 单点定义（常用 12 项 + 设备 profile），
    // 不在这里再拼一次——否则宿主与常用集会各写一份、逐渐分叉。
    let mut registry =
        plugins::load_host_plugins().map_err(|e| format!("plugins: 装载失败（{e}）"))?;
    // 市场 `.fxp` 安装过的插件：按库里的 installed 记录重建为通用资源插件。
    // 新装默认禁用；若停用名单里没有它，说明用户安装后启用过，稍后恢复启用。
    let mut installed_ids: Vec<String> = Vec::new();
    for rec in persisted_installed_records() {
        let Ok(manifest) = serde_json::from_value::<Manifest>(rec.manifest.clone()) else {
            crate::elog!("[plugins] installed 记录的清单无法解析，跳过");
            continue;
        };
        let id = manifest.id.clone();
        // 与九步安装第 ⑧ 步同一份工厂：quickjs 包重建真实脚本宿主（TVBox → BoxSource，
        // 其余 → ScriptAdapter），已知 S4 源 id 重建真源适配器，其余为通用资源壳。
        let plugin: Box<dyn crate::kernel::Plugin> = match &manifest.runtime {
            Runtime::QuickJs => match rec.entry_script.clone() {
                Some(script) => match plugins::quickjs_plugin(&manifest, &script) {
                    Ok(p) => p,
                    Err(e) => {
                        crate::elog!("[plugins] 已安装脚本插件 {id} 重建失败（{e}），跳过");
                        continue;
                    }
                },
                None => {
                    crate::elog!("[plugins] 已安装脚本插件 {id} 缺少入口脚本记录，跳过");
                    continue;
                }
            },
            _ => match plugins::s4_source_plugin(&manifest, None) {
                Some(p) => p,
                None => Box::new(GenericResourcePlugin::new(manifest)),
            },
        };
        let loaded = if registry.ids().iter().any(|x| x == &id) {
            registry.replace_disabled(plugin).map(|_| ())
        } else {
            registry.load_disabled(plugin)
        };
        match loaded {
            Ok(()) => installed_ids.push(id),
            Err(e) => crate::elog!("[plugins] 恢复已安装插件 {id} 失败（{e}），跳过"),
        }
    }
    let disabled = persisted_disabled().unwrap_or_default();
    if !disabled.is_empty() {
        let applied = registry
            .apply_disabled(&disabled)
            .map_err(|e| format!("plugins: 应用停用名单失败（{e}）"))?;
        crate::elog!(
            "[plugins] 从库恢复停用状态：名单 {} 条 / 实际停用 {} 个",
            disabled.len(),
            applied.len()
        );
    }
    for id in installed_ids {
        if !disabled.iter().any(|d| d == &id) {
            if let Err(e) = registry.set_enabled(&id, true) {
                crate::elog!("[plugins] 恢复已安装插件 {id} 的启用状态失败（{e}）");
            }
        }
    }
    Ok(registry)
}

/// 取到注册表（必要时在**同一次持锁内**构建）。
///
/// 这里必须「检查 + 构建 + 使用」一次拿锁完成：`ensure_registry()` 之后再取锁的写法
/// 留了一个空窗——另一个线程（壳关库、Qt6 重开窗口）正好 `plugins_shutdown()`，
/// 使用者就会拿到「plugins: 未初始化」。这不是测试专有的竞态，真机上命令与关库并发时同样会中。
fn registry_guard(
) -> Result<std::sync::MutexGuard<'static, Option<crate::kernel::Registry>>, String> {
    let mut guard = plugins_lock()
        .lock()
        .map_err(|_| "plugins: lock poisoned".to_string())?;
    if guard.is_none() {
        *guard = Some(build_registry()?);
    }
    Ok(guard)
}

/// 借一次注册表（只读）。调用方拿到的引用只保证本次调用期间有效。
fn with_registry<T>(f: impl FnOnce(&crate::kernel::Registry) -> T) -> Result<T, String> {
    let guard = registry_guard()?;
    let reg = guard.as_ref().ok_or("plugins: 未初始化")?;
    Ok(f(reg))
}

/// 借一次注册表（可写）。
fn with_registry_mut<T>(
    f: impl FnOnce(&mut crate::kernel::Registry) -> Result<T, crate::kernel::KernelError>,
) -> Result<T, String> {
    let mut guard = registry_guard()?;
    let reg = guard.as_mut().ok_or("plugins: 未初始化")?;
    f(reg).map_err(|e| format!("plugins: {e}"))
}

/// 插件当前是否启用（给壳侧平台能力查「市场里那个开关」：TTS 发声、本地目录扫描、
/// 直链下载、在线翻译都以插件启用为前提；停用后能力明确关闭，而不是悄悄照常工作）。
///
/// 走进程级单例（必要时首次建表）；注册表异常时按未启用处理。
pub fn plugin_enabled(id: &str) -> bool {
    matches!(with_registry(|reg| reg.is_enabled(id)), Ok(true))
}
/// 丢弃注册表（幂等）。返回 `true` = 真的丢掉了一份。
///
/// 为什么要能丢：注册表里的启用集是从**那个库**读出来的，关库后两者就对不上了。
/// 下次用到时重建并重读，比留一份不知道跟谁对齐的状态安全。
pub fn plugins_shutdown() -> bool {
    let mut guard = match plugins_lock().lock() {
        Ok(g) => g,
        Err(_) => return false,
    };
    guard.take().is_some()
}

// ---- L1 设置：用户意图的唯一持久化落点 ----
//
// 命名空间与方案文档 §2 一致（`app.settings` / key `v1`），与插件配置域
// （`ns = plugin_id`）严格分开：卸载插件绝不能带走用户设置，反之亦然。
const SETTINGS_NS: &str = "app.settings";
const SETTINGS_KEY: &str = "v1";
/// 上限 64 KiB。设置是几十个布尔/枚举，正常只有几 KB；给上限是为了不让
/// 一次畸形写入把库撑坏（前端 bug 塞进来一个巨大的对象时能明确报错）。
const SETTINGS_MAX_BYTES: usize = 64 * 1024;

// ---- 遥控器：进程级会话（键表来自已启用插件）----
//
// 为什么是进程级单例：短按/长按要跨事件结算（按下时不知道会按多久），
// 去抖要记住上一次放行时刻。每次命令重建一份状态 = 长按永远判不出来。
static REMOTE: OnceLock<Mutex<crate::shell::remote::Remote>> = OnceLock::new();
static REMOTE_START: OnceLock<std::time::Instant> = OnceLock::new();

fn remote_lock() -> &'static Mutex<crate::shell::remote::Remote> {
    REMOTE.get_or_init(|| Mutex::new(crate::shell::remote::Remote::new()))
}

/// 单调时基（毫秒）。用宿主自己的时钟，不用页面传的 `performance.now()`：
/// 手势/去抖比的是**跨调用**差值，只有同一时基才有意义。
fn remote_now_ms() -> u64 {
    REMOTE_START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// 遥控按键：`{ key, state: "down"|"up" }` → 动作 id 列表。
///
/// `key` 是 DOM `KeyboardEvent.key`。宿主自己查键表，**不接受前端传动作名**——
/// 否则页面就能凭一个命令伪造任意插件动作，信任边界就没了。
pub fn input_key(args: &Value) -> HostReply {
    let key = args.get("key").and_then(Value::as_str).unwrap_or("");
    if key.is_empty() {
        return HostReply::err("input_key: key 不能为空");
    }
    let state = match args.get("state").and_then(Value::as_str).unwrap_or("down") {
        "down" => crate::shell::remote::KeyState::Down,
        "up" => crate::shell::remote::KeyState::Up,
        other => return HostReply::err(format!("input_key: state 只能是 down/up（收到 {other}）")),
    };
    let at = args
        .get("t_ms")
        .and_then(Value::as_u64)
        .unwrap_or_else(remote_now_ms);

    // 键表现取（不缓存）：插件刚被停用时，这里必须立刻取不到 profile。
    let tables = match with_registry(|reg| {
        (
            crate::shell::remote::active_profile(&reg.device_profiles()),
            reg.is_enabled(crate::plugins::core_keyboard::PLUGIN_ID),
        )
    }) {
        Ok(t) => t,
        Err(e) => return HostReply::err(format!("input_key: {e}")),
    };
    let (profile, keyboard) = tables;

    let mut guard = match remote_lock().lock() {
        Ok(g) => g,
        Err(_) => return HostReply::err("input_key: lock poisoned"),
    };
    let out = guard.feed(key, state, at, profile.as_ref().map(|(_, p)| p), keyboard);
    if !out.actions.is_empty() {
        crate::elog!(
            "[remote] {key:?} {} → {:?}{}",
            match state {
                crate::shell::remote::KeyState::Down => "down",
                crate::shell::remote::KeyState::Up => "up",
            },
            out.actions
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            match &out.reason {
                Some(r) => format!("（{r}）"),
                None => String::new(),
            }
        );
    }
    HostReply::ok(out.to_json())
}

/// 提交累计的频道号（页面在最后一次数字键 1.5s 后调用）。
pub fn input_commit(_args: &Value) -> HostReply {
    let mut guard = match remote_lock().lock() {
        Ok(g) => g,
        Err(_) => return HostReply::err("input_commit: lock poisoned"),
    };
    match guard.commit_channel() {
        Some(n) => {
            crate::elog!("[remote] 频道号提交 {n}");
            HostReply::ok(json!({ "channel": n }))
        }
        None => HostReply::ok(json!({ "channel": null })),
    }
}

/// 遥控诊断：当前模式、累计数字、本机可用的设备 profile。
pub fn input_state(_args: &Value) -> HostReply {
    let profiles: Vec<Value> = with_registry(|reg| {
        reg.device_profiles()
            .into_iter()
            .map(|(id, v)| {
                json!({
                    "plugin": id,
                    "model": v.get("model").and_then(Value::as_str).unwrap_or(""),
                    "profile_id": v.get("profile_id").and_then(Value::as_str).unwrap_or(""),
                })
            })
            .collect()
    })
    .unwrap_or_default();
    let (mode, pending) = match remote_lock().lock() {
        Ok(g) => (
            match g.mode() {
                crate::kernel::device_profile::InputMode::Remote => "remote",
                crate::kernel::device_profile::InputMode::AirMouse => "airmouse",
                crate::kernel::device_profile::InputMode::Windows => "windows",
                crate::kernel::device_profile::InputMode::All => "all",
            },
            g.pending(),
        ),
        Err(_) => ("remote", String::new()),
    };
    HostReply::ok(json!({
        "mode": mode,
        "pending": pending,
        // 空数组 = 没有启用的遥控键表：此时只剩键盘快捷键与核心键表兜底。
        "profiles": profiles,
        // 核心键表是否还在（停用它 = 遥控兜底映射一起失效）。
        "keyboard": with_registry(|reg| reg.is_enabled(crate::plugins::core_keyboard::PLUGIN_ID))
            .unwrap_or(false),
    }))
}

/// 读整份设置。从未写过 → `settings: null`（前端用 DEFAULTS 兜底，后端不猜）。
pub fn settings_get(_args: &Value) -> HostReply {
    let (kind, path, problem) = storage_status();
    match with_db(settings_read) {
        Ok(settings) => HostReply::ok(json!({
            "settings": settings,
            "storage": kind,
            "path": path,
            "problem": problem,
        })),
        Err(e) => HostReply::err(format!("settings_get: {e}")),
    }
}

/// 纯读：给定库句柄 → 已解析的设置（或 `None`）。与 [`settings_write`] 一起
/// 把「读写语义」和「库从哪来」拆开，命令层只管后者，测试可以直接喂内存库
/// 而不碰全局单例（否则跑测试会写到真实用户数据目录）。
fn settings_read(db: &Storage) -> Result<Option<Value>, crate::kernel::KernelError> {
    Ok(db
        .ns_get(SETTINGS_NS, SETTINGS_KEY)?
        .as_deref()
        .and_then(|text| serde_json::from_str::<Value>(text).ok()))
}

/// 设置页「硬解」的唯一读端：`playback.hwdec` → mpv `--hwdec` 参数值。
///
/// 为什么由宿主读：设置页只往 `app.settings` 写 `'auto' | 'software'`，壳原来把
/// `--hwdec=auto-safe` 写死在启动参数里，用户在设置里关掉硬解并不生效。库不可用
/// （未初始化/坏库）时回落到 mpv 的安全默认值，不阻塞起播。
pub fn playback_hwdec_arg() -> &'static str {
    match with_db(settings_read) {
        Ok(settings) => hwdec_arg_of(settings.as_ref()),
        Err(_) => "auto-safe",
    }
}

/// 纯函数（便于单测）：`software` → `"no"`（mpv 语义即关闭硬解）；
/// `auto`、缺省、未知值一律 `"auto-safe"`——不认识的值不猜，交回 mpv 的安全策略。
pub fn hwdec_arg_of(settings: Option<&Value>) -> &'static str {
    match settings
        .and_then(|s| s.pointer("/playback/hwdec"))
        .and_then(Value::as_str)
    {
        Some("software") => "no",
        _ => "auto-safe",
    }
}

/// 给壳用：把已落盘的设置包成一段 `<script>`，让前端首帧就能拿到。
///
/// 为什么需要这段：`settingsStore` 是**同步**读的（首帧就要定主题），而宿主命令是
/// 异步的。清掉 localStorage 之后（换壳、清缓存、隐私模式），首帧只能先画默认主题，
/// 等 `settings_get` 回来再翻一次——真机实测软渲染下是 **0.6s** 的「先黑一下再变白」。
/// 壳在加载页面前把库里的值注进 `<head>`，前端 `read()` 在 localStorage 为空时直接用它，
/// 于是这一帧就是对的。
///
/// 库里没有落盘时返回 `None`（不注入空对象）：否则前端会把默认值当成「库里的真值」，
/// 下次对账就分不清是用户设的还是我们填的。
pub fn boot_settings_script() -> Option<String> {
    let text = with_db(|db| db.ns_get(SETTINGS_NS, SETTINGS_KEY)).ok()??;
    // 嵌进 JS 字符串：先按 JSON 规则转义，再把 `<` 写成 \u003c，
    // 免得 JSON 里出现 `</script>` 提前闭合标签（`<` 在 JSON 串里是合法字符）。
    let literal = serde_json::to_string(&text).ok()?.replace('<', "\\u003c");
    Some(format!(
        "<script>window.__FLUXHUB_BOOT__=JSON.parse({literal})</script>"
    ))
}

/// 纯写：校验 + 序列化 + 落库，返回写入字节数。
fn settings_write(db: &Storage, settings: &Value) -> Result<usize, String> {
    if !settings.is_object() {
        return Err("settings 必须是对象".into());
    }
    let text = settings.to_string();
    if text.len() > SETTINGS_MAX_BYTES {
        return Err(format!(
            "超过上限（{} > {SETTINGS_MAX_BYTES} 字节）",
            text.len()
        ));
    }
    db.ns_set(SETTINGS_NS, SETTINGS_KEY, &text)
        .map_err(|e| e.to_string())?;
    Ok(text.len())
}

/// 整份写设置（前端负责深合并与默认值补齐，后端只做校验与落盘）。
///
/// 为什么不在 Rust 再合并一次：合并规则（默认值、迁移、未知字段保留）是前端
/// `settingsStore` 的单一职责，两边各写一份必然漂——这正是 `skeleton_panel`
/// 与 `SLOT_WHITELIST` 当年踩过的坑。后端只守两条线：必须是对象、不能超上限。
pub fn settings_set(args: &Value) -> HostReply {
    let Some(settings) = args.get("settings") else {
        return HostReply::err("settings_set: 缺少 settings");
    };
    let (kind, path, problem) = storage_status();
    match with_db(|db| settings_write(db, settings).map_err(from_string_error)) {
        Ok(bytes) => HostReply::ok(json!({
            "saved": true,
            "bytes": bytes,
            "storage": kind,
            "path": path,
            "problem": problem,
        })),
        Err(e) => HostReply::err(format!("settings_set: {e}")),
    }
}

/// `settings_write` 的错误是给人看的字符串，塞回 `KernelError` 只为穿过
/// `with_db` 的签名；外层只取 `Display`，不区分变体。
fn from_string_error(message: String) -> crate::kernel::KernelError {
    crate::kernel::KernelError::Storage(message)
}

// ---- P0-3：最小成本账与日上限（kv(ns="ai_usage", key="YYYY-MM-DD")）----
//
// 只记「本地自然日实际向非回环端点发起的 AI 请求次数」，按 task / host 分列；
// 缓存命中、拒绝与失败不计。不估 token、不估金额，定位为防滥用闸而非精确账单。
// 账本统一落 `kv`，不经 `settings_set` 整份覆盖，避免高频写设置。

const AI_USAGE_NS: &str = "ai_usage";
/// 默认每日非回环 AI 外发上限（用户已确认）。
pub const AI_USAGE_CAP: u64 = 100;

#[derive(Debug, Clone)]
struct AiUsageDay {
    date: String,
    requests: u64,
    blocked: u64,
    cap: u64,
    by_task: std::collections::BTreeMap<String, u64>,
    by_host: std::collections::BTreeMap<String, u64>,
}

impl AiUsageDay {
    fn new(date: &str) -> Self {
        Self {
            date: date.to_string(),
            requests: 0,
            blocked: 0,
            cap: AI_USAGE_CAP,
            by_task: std::collections::BTreeMap::new(),
            by_host: std::collections::BTreeMap::new(),
        }
    }

    /// 只认同日期账；坏 JSON / 跨日 / 缺容量一律回零值默认，不猜。
    fn from_value(date: &str, raw: Option<&Value>) -> Self {
        let mut day = Self::new(date);
        let Some(obj) = raw.and_then(Value::as_object) else {
            return day;
        };
        if obj.get("date").and_then(Value::as_str) != Some(date) {
            return day;
        }
        day.requests = obj.get("requests").and_then(Value::as_u64).unwrap_or(0);
        day.blocked = obj.get("blocked").and_then(Value::as_u64).unwrap_or(0);
        day.cap = obj
            .get("cap")
            .and_then(Value::as_u64)
            .filter(|c| *c > 0)
            .unwrap_or(AI_USAGE_CAP);
        for (k, v) in obj.get("byTask").and_then(Value::as_object).into_iter().flatten() {
            if let Some(n) = v.as_u64() {
                day.by_task.insert(k.clone(), n);
            }
        }
        for (k, v) in obj.get("byHost").and_then(Value::as_object).into_iter().flatten() {
            if let Some(n) = v.as_u64() {
                day.by_host.insert(k.clone(), n);
            }
        }
        day
    }

    fn to_value(&self) -> Value {
        json!({
            "date": self.date,
            "requests": self.requests,
            "blocked": self.blocked,
            "cap": self.cap,
            "byTask": self.by_task,
            "byHost": self.by_host,
        })
    }

    /// 允许则 `requests+1` 并分列计数；已达上限则 `blocked+1` 并返回 false。
    fn consume(&mut self, task: &str, host: &str) -> bool {
        if self.requests >= self.cap {
            self.blocked += 1;
            return false;
        }
        self.requests += 1;
        *self.by_task.entry(task.to_string()).or_insert(0) += 1;
        if !host.is_empty() {
            *self.by_host.entry(host.to_string()).or_insert(0) += 1;
        }
        true
    }
}

/// 纯 UTC 自然日（1970 起算的 civil-from-days，供无本地时区接口的兜底与单测）。
#[cfg(any(not(windows), test))]
fn utc_day_string(epoch_secs: i64) -> String {
    let z = epoch_secs.div_euclid(86_400) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// 本地自然日 `YYYY-MM-DD`（跨日切键用；不给外部时区库新增依赖）。
fn local_day_string() -> String {
    #[cfg(windows)]
    {
        #[repr(C)]
        #[derive(Default)]
        struct SystemTime {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            milliseconds: u16,
        }
        extern "system" {
            fn GetLocalTime(st: *mut SystemTime);
        }
        let mut st = SystemTime::default();
        unsafe { GetLocalTime(&mut st) };
        format!("{:04}-{:02}-{:02}", st.year, st.month, st.day)
    }
    #[cfg(not(windows))]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        let t = secs as libc::time_t;
        if unsafe { !libc::localtime_r(&t, &mut tm).is_null() } {
            format!("{:04}-{:02}-{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday)
        } else {
            utc_day_string(secs)
        }
    }
}

fn usage_read_db(db: &Storage, date: &str) -> Result<AiUsageDay, crate::kernel::KernelError> {
    let raw = db.ns_get(AI_USAGE_NS, date)?;
    let parsed = raw
        .as_deref()
        .and_then(|text| serde_json::from_str::<Value>(text).ok());
    Ok(AiUsageDay::from_value(date, parsed.as_ref()))
}

/// 只读：当日账，不存在返回零值默认；不产生写副作用。
/// 直读 DB，不保留进程内缓存，确保多开时读到其它进程刚写的实时账。
pub fn ai_usage_get(_args: &Value) -> HostReply {
    let date = local_day_string();
    match with_db(|db| usage_read_db(db, &date)) {
        Ok(day) => HostReply::ok(day.to_value()),
        Err(e) => HostReply::err(format!("ai_usage_get: {e}")),
    }
}

/// 事务内读-改-写 +1 或超限时 `blocked+1`，落 `kv/ai_usage/YYYY-MM-DD`。
/// 不再依赖进程内缓存 + `ns_set` 全量覆盖（那会让多开互相覆盖计数，把 100 次/日
/// 放大 N 倍）；写库失败一律 fail-closed（回 `ok:false`），由壳侧 `ai_guard` 拒绝外发。
pub fn ai_usage_consume(args: &Value) -> HostReply {
    let task = args.get("task").and_then(Value::as_str).unwrap_or("unknown");
    let host = args.get("host").and_then(Value::as_str).unwrap_or("");
    let date = local_day_string();
    let mut allowed = false;
    let mut requests = 0u64;
    let mut blocked = 0u64;
    let mut cap = AI_USAGE_CAP;
    let saved = with_db(|db| {
        db.ns_consume(AI_USAGE_NS, &date, |raw| {
            let parsed = raw.and_then(|text| serde_json::from_str::<Value>(text).ok());
            let mut day = AiUsageDay::from_value(&date, parsed.as_ref());
            allowed = day.consume(task, host);
            requests = day.requests;
            blocked = day.blocked;
            cap = day.cap;
            Ok(day.to_value().to_string())
        })
        .map_err(|e| crate::kernel::KernelError::Storage(e.to_string()))
    });
    if let Err(e) = saved {
        return HostReply::err(format!(
            "ai_usage_consume: 记账写库失败，按已达上限处理：{e}"
        ));
    }
    HostReply::ok(json!({
        "allowed": allowed,
        "requests": requests,
        "blocked": blocked,
        "cap": cap,
        "date": date,
        "dailyCap": !allowed,
    }))
}

// ---- L2 插件配置：每插件一份 JSON，落 `plugin_config` 表 ----
//
// 与设置域的分界：`app.settings` 是**用户对宿主的意图**（主题、音量），卸载任何插件
// 都不该动它；插件配置是**某个插件自己的参数**（列表尺寸、源地址…），卸载该插件必须
// 连它一起消失。所以两者不共表：设置的 key 是固定的 `v1`，插件配置按 `plugin_id` 一行。
//
// 后端只做三件事：校验 id、限制大小、原样存取。**不校验 JSON 的形状**——形状由插件的
// `config_schema` 定义（那是数据，P3 才由宿主渲染表单），内核替插件解释参数，等于把
// 每个插件的 schema 抄一遍，抄漏一处就丢用户数据。
const PLUGIN_CONFIG_MAX_BYTES: usize = 32 * 1024;
/// id 长度上限：够长的反域名（`com.fluxhub.core.mpv` 21 字节），远大于实际。
const PLUGIN_ID_MAX_LEN: usize = 128;

/// 取并校验 `pluginId`。
///
/// 为什么连字符集都管：`plugin_id` 是卸载时清域的唯一线索（`wipe_namespace` /
/// `plugin_config_delete` 都拿它当条件）。允许空格或空串进来，就会出现「存得进去、
/// 删不掉」的行——那正是零残留门禁要防的东西。
fn plugin_id_of(args: &Value) -> Result<String, String> {
    let raw = args
        .get("pluginId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if raw.is_empty() {
        return Err("缺少 pluginId".into());
    }
    if raw.len() > PLUGIN_ID_MAX_LEN {
        return Err(format!(
            "pluginId 过长（{} > {PLUGIN_ID_MAX_LEN}）",
            raw.len()
        ));
    }
    if !raw
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return Err(format!("pluginId 含非法字符：{raw}"));
    }
    Ok(raw.to_string())
}

/// 读一个插件的配置。从未配过 → `config: null`（前端/插件自己决定默认值，
/// 内核不伪造一份空对象，否则「没配过」与「配成空」就分不开了）。
pub fn plugin_config_get(args: &Value) -> HostReply {
    let plugin_id = match plugin_id_of(args) {
        Ok(id) => id,
        Err(e) => return HostReply::err(format!("plugin_config_get: {e}")),
    };
    let (kind, path, problem) = storage_status();
    match with_db(|db| db.plugin_config_load(&plugin_id)) {
        Ok(row) => HostReply::ok(json!({
            "pluginId": plugin_id,
            // 解析失败按「没配过」回 null：配置是插件写的，坏 JSON 不该让设置页报错。
            "config": row.as_ref().and_then(|r| serde_json::from_str::<Value>(&r.config).ok()),
            "updatedAt": row.as_ref().map(|r| r.updated_at),
            "storage": kind,
            "path": path,
            "problem": problem,
        })),
        Err(e) => HostReply::err(format!("plugin_config_get: {e}")),
    }
}

/// 整份覆盖写一个插件的配置。
pub fn plugin_config_set(args: &Value) -> HostReply {
    let plugin_id = match plugin_id_of(args) {
        Ok(id) => id,
        Err(e) => return HostReply::err(format!("plugin_config_set: {e}")),
    };
    let Some(config) = args.get("config") else {
        return HostReply::err("plugin_config_set: 缺少 config");
    };
    if !config.is_object() {
        return HostReply::err("plugin_config_set: config 必须是对象");
    }
    let text = config.to_string();
    if text.len() > PLUGIN_CONFIG_MAX_BYTES {
        return HostReply::err(format!(
            "plugin_config_set: 超过上限（{} > {PLUGIN_CONFIG_MAX_BYTES} 字节）",
            text.len()
        ));
    }
    let (kind, path, problem) = storage_status();
    let updated_at = now_ms() as i64;
    let res = with_db(|db| db.plugin_config_save(&plugin_id, &text, updated_at));
    match res {
        Ok(()) => HostReply::ok(json!({
            "pluginId": plugin_id,
            "saved": true,
            "bytes": text.len(),
            "updatedAt": updated_at,
            "storage": kind,
            "path": path,
            "problem": problem,
        })),
        Err(e) => HostReply::err(format!("plugin_config_set: {e}")),
    }
}

/// 列出「配过配置的插件」及体积/时间。**不回配置正文**：调用方要正文就按 id 取，
/// 免得一次把几十个插件的 JSON 全塞进首屏。
pub fn plugin_config_list(_args: &Value) -> HostReply {
    let (kind, path, problem) = storage_status();
    match with_db(|db| db.plugin_config_all()) {
        Ok(rows) => {
            let items: Vec<Value> = rows
                .iter()
                .map(|r| {
                    json!({
                        "pluginId": r.plugin_id,
                        "bytes": r.config.len(),
                        "updatedAt": r.updated_at,
                    })
                })
                .collect();
            HostReply::ok(json!({
                "items": items,
                "count": items.len(),
                "storage": kind,
                "path": path,
                "problem": problem,
            }))
        }
        Err(e) => HostReply::err(format!("plugin_config_list: {e}")),
    }
}

/// 删一个插件的配置（「清除该插件设置」/ 卸载的零残留）。不存在不算错。
pub fn plugin_config_delete(args: &Value) -> HostReply {
    let plugin_id = match plugin_id_of(args) {
        Ok(id) => id,
        Err(e) => return HostReply::err(format!("plugin_config_delete: {e}")),
    };
    let (kind, path, problem) = storage_status();
    match with_db(|db| db.plugin_config_delete(&plugin_id)) {
        Ok(deleted) => HostReply::ok(json!({
            "pluginId": plugin_id,
            "deleted": deleted,
            "storage": kind,
            "path": path,
            "problem": problem,
        })),
        Err(e) => HostReply::err(format!("plugin_config_delete: {e}")),
    }
}

// ---- D4 译文缓存落盘（translation_cache 表；壳侧 CacheDisk 专用）----
//
// 这些命令只做「持久化 CRUD」，不做 LRU / 淘汰 / 代次判断：那些规则唯一在
// `backend_router` 里，落盘只是它的写穿透镜像。回包统一带 `storage`，
// 临时库（单测/壳未初始化）时读写仍可用，只是不跨进程。

/// 写一条译文缓存（INSERT OR REPLACE）。`createdAt` 由调用方给，用于重启后回放 LRU 顺序。
pub fn translation_cache_put(args: &Value) -> HostReply {
    let key = match args
        .get("key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(k) if k.len() <= 512 => k,
        Some(_) => return HostReply::err("translation_cache_put: key 过长"),
        None => return HostReply::err("translation_cache_put: 缺少 key"),
    };
    let text = |name: &str| {
        args.get(name)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let row = crate::kernel::storage::TranslationCacheRow {
        key: key.to_string(),
        source: text("source"),
        src_lang: text("from"),
        target_lang: text("to"),
        result: text("result"),
        hint: text("backend"),
        created_at: args
            .get("createdAt")
            .and_then(Value::as_i64)
            .or_else(|| {
                args.get("createdAt")
                    .and_then(Value::as_u64)
                    .map(|v| v as i64)
            })
            .unwrap_or(0),
    };
    if row.result.len() > 1 << 20 {
        return HostReply::err("translation_cache_put: result 过大");
    }
    let (kind, path, problem) = storage_status();
    match with_db(|db| db.translation_cache_put(&row)) {
        Ok(()) => HostReply::ok(json!({
            "saved": true,
            "storage": kind,
            "path": path,
            "problem": problem,
        })),
        Err(e) => HostReply::err(format!("translation_cache_put: {e}")),
    }
}

/// 取最近 `limit` 条（旧→新），供启动回灌 LRU。
pub fn translation_cache_list(args: &Value) -> HostReply {
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or(2048)
        .clamp(1, 8192);
    let (kind, path, problem) = storage_status();
    match with_db(|db| {
        let rows = db.translation_cache_recent(limit)?;
        let count = db.translation_cache_count()?;
        Ok((rows, count))
    }) {
        Ok((rows, count)) => {
            let items: Vec<Value> = rows.iter().map(|r| r.to_json()).collect();
            HostReply::ok(json!({
                "items": items,
                "limit": limit,
                "total": count,
                "storage": kind,
                "path": path,
                "problem": problem,
            }))
        }
        Err(e) => HostReply::err(format!("translation_cache_list: {e}")),
    }
}

/// 删一个或多个键：`{ key }` 或 `{ keys: [...] }`。不存在不算错。
pub fn translation_cache_delete(args: &Value) -> HostReply {
    let mut keys: Vec<String> = Vec::new();
    if let Some(k) = args
        .get("key")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        keys.push(k.to_string());
    }
    if let Some(arr) = args.get("keys").and_then(Value::as_array) {
        keys.extend(
            arr.iter()
                .filter_map(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        );
    }
    if keys.is_empty() {
        return HostReply::err("translation_cache_delete: 缺少 key 或 keys");
    }
    let (kind, path, problem) = storage_status();
    match with_db(|db| {
        let mut removed = 0usize;
        for k in &keys {
            if db.translation_cache_delete(k)? {
                removed += 1;
            }
        }
        Ok(removed)
    }) {
        Ok(removed) => HostReply::ok(json!({
            "removed": removed,
            "requested": keys.len(),
            "storage": kind,
            "path": path,
            "problem": problem,
        })),
        Err(e) => HostReply::err(format!("translation_cache_delete: {e}")),
    }
}

/// 只保留最新 `keep` 条（容量与内存 LRU 对齐）。
pub fn translation_cache_trim(args: &Value) -> HostReply {
    let keep = args
        .get("keep")
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or(2048)
        .clamp(1, 8192);
    let (kind, path, problem) = storage_status();
    match with_db(|db| db.translation_cache_trim(keep)) {
        Ok(trimmed) => HostReply::ok(json!({
            "keep": keep,
            "trimmed": trimmed,
            "storage": kind,
            "path": path,
            "problem": problem,
        })),
        Err(e) => HostReply::err(format!("translation_cache_trim: {e}")),
    }
}

/// 清空整张译文缓存表（与内存 `clear_cache` 同步调用）。
pub fn translation_cache_clear(_args: &Value) -> HostReply {
    let (kind, path, problem) = storage_status();
    match with_db(|db| db.translation_cache_clear()) {
        Ok(cleared) => HostReply::ok(json!({
            "cleared": cleared,
            "storage": kind,
            "path": path,
            "problem": problem,
        })),
        Err(e) => HostReply::err(format!("translation_cache_clear: {e}")),
    }
}

// ---- P3 config.json 备份/恢复 ----
//
// 格式是宿主自己的容器（`fluxhub.plugin-config` v1），不是把 `plugin_config` 表原样倒出来：
// - 表里存 JSON 字符串，导出要还原成对象，否则用户拿到的是一层转义过的字符串；
// - 容器带 format/v/exportedAt，以后换格式能明确拒绝，而不是把旧文件按新格式写进库。
//
// 导入**不按 schema 校验字段**：schema 是插件自己声明的数据，内核抄一份就会随插件版本漂移。
// 这里只守「容器形态 / id 合法且已装载 / config 是对象 / 体积上限」，字段级的解释交给渲染表单。
const CONFIG_EXPORT_FORMAT: &str = "fluxhub.plugin-config";
const CONFIG_EXPORT_VERSION: i64 = 1;
const CONFIG_IMPORT_MAX_ENTRIES: usize = 256;

/// 导出全部插件配置（正文 + 原始时间戳）。坏 JSON 的行跳过并在 `skipped` 报数，
/// 不因为一条脏数据让整份备份失败。
pub fn plugin_config_export(_args: &Value) -> HostReply {
    let (kind, path, problem) = storage_status();
    match with_db(|db| db.plugin_config_all()) {
        Ok(rows) => {
            let mut configs = Vec::new();
            let mut skipped = 0usize;
            for r in &rows {
                match serde_json::from_str::<Value>(&r.config) {
                    Ok(config) => configs.push(json!({
                        "pluginId": r.plugin_id,
                        "config": config,
                        "updatedAt": r.updated_at,
                    })),
                    Err(_) => skipped += 1,
                }
            }
            HostReply::ok(json!({
                "format": CONFIG_EXPORT_FORMAT,
                "v": CONFIG_EXPORT_VERSION,
                "exportedAt": now_ms(),
                "configs": configs,
                "skipped": skipped,
                "storage": kind,
                "path": path,
                "problem": problem,
            }))
        }
        Err(e) => HostReply::err(format!("plugin_config_export: {e}")),
    }
}

/// 恢复整份 `config.json`。`payload` 是 [`plugin_config_export`] 回包里的对象。
///
/// `skipUnknown: true` 时跳过当前未装载的插件（跨版本恢复备份），回包里逐条列出；
/// 默认严格——悄悄丢弃用户备份里的配置比报错更糟。
pub fn plugin_config_import(args: &Value) -> HostReply {
    let Some(payload) = args.get("payload") else {
        return HostReply::err("plugin_config_import: 缺少 payload");
    };
    let Some(obj) = payload.as_object() else {
        return HostReply::err("plugin_config_import: payload 必须是对象");
    };
    if obj.get("v").and_then(Value::as_i64) != Some(CONFIG_EXPORT_VERSION) {
        return HostReply::err(format!(
            "plugin_config_import: 不支持的备份版本（需要 v={CONFIG_EXPORT_VERSION}）"
        ));
    }
    let Some(entries) = obj.get("configs").and_then(Value::as_array) else {
        return HostReply::err("plugin_config_import: configs 必须是数组");
    };
    if entries.len() > CONFIG_IMPORT_MAX_ENTRIES {
        return HostReply::err(format!(
            "plugin_config_import: 条目过多（{} > {CONFIG_IMPORT_MAX_ENTRIES}）",
            entries.len()
        ));
    }
    let skip_unknown = args
        .get("skipUnknown")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let known = match with_registry(|reg| reg.ids().clone()) {
        Ok(ids) => ids,
        Err(e) => return HostReply::err(format!("plugin_config_import: {e}")),
    };

    // 先全量校验再写库：校验失败时不能留半份数据。
    let mut pending: Vec<crate::kernel::storage::PluginConfigRow> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        let at = || format!("plugin_config_import: configs[{i}]");
        let Some(id) = e.get("pluginId").and_then(Value::as_str) else {
            return HostReply::err(format!("{}: 缺少 pluginId", at()));
        };
        if let Err(msg) = plugin_id_of(&json!({ "pluginId": id })) {
            return HostReply::err(format!("{}: {msg}", at()));
        }
        if !known.iter().any(|k| k == id) {
            if skip_unknown {
                skipped.push(json!({ "pluginId": id, "reason": "插件未装载" }));
                continue;
            }
            return HostReply::err(format!("{}: 插件未装载（{id}）", at()));
        }
        let Some(config) = e.get("config") else {
            return HostReply::err(format!("{}: 缺少 config", at()));
        };
        if !config.is_object() {
            return HostReply::err(format!("{}: config 必须是对象", at()));
        }
        let text = config.to_string();
        if text.len() > PLUGIN_CONFIG_MAX_BYTES {
            return HostReply::err(format!(
                "{}: 超过上限（{} > {PLUGIN_CONFIG_MAX_BYTES} 字节）",
                at(),
                text.len()
            ));
        }
        let ts = e
            .get("updatedAt")
            .and_then(Value::as_i64)
            .filter(|t| *t > 0)
            .unwrap_or_else(|| now_ms() as i64);
        // 同一 id 在备份里重复：后者胜出，且只写一次。
        pending.retain(|r| r.plugin_id != id);
        pending.push(crate::kernel::storage::PluginConfigRow::new(id, text, ts));
    }

    let (kind, path, problem) = storage_status();
    match with_db(|db| {
        db.plugin_config_upsert_many(&pending)?;
        Ok(pending
            .iter()
            .map(|r| {
                json!({
                    "pluginId": r.plugin_id,
                    "bytes": r.config.len(),
                    "updatedAt": r.updated_at,
                })
            })
            .collect::<Vec<_>>())
    }) {
        Ok(written) => HostReply::ok(json!({
            "applied": written.len(),
            "skipped": skipped,
            "items": written,
            "storage": kind,
            "path": path,
            "problem": problem,
        })),
        Err(e) => HostReply::err(format!("plugin_config_import: {e}")),
    }
}

// ---- S6 EPG：三壳共享的节目单运行时 ----
//
// 一份 XMLTV 通常几 MB，全局单例足够。用 `Option` 而不是在 OnceLock 初始化里
// 直接构造：`Storage` 打开可能失败，错误要能返回给前端，不能 panic。
//
// 内存投影（`data`）与库里的 `epg` 表是同一份数据的两个视图：导入时两边同写，
// 启动时由 [`epg_rehydrate`] 从库里重建投影。**投影不再自带一份 Storage**——
// 早先那个 `storage` 字段是每次导入新建的内存库，看着「存了」，进程退出即丢。
struct EpgRuntime {
    data: EpgData,
}

static EPG: OnceLock<Mutex<Option<EpgRuntime>>> = OnceLock::new();

fn epg_lock() -> &'static Mutex<Option<EpgRuntime>> {
    EPG.get_or_init(|| Mutex::new(None))
}

/// 从库里读出投影（纯函数，不碰全局）。`None` = 库里没有节目。
///
/// 与 [`epg_rehydrate`] 拆开纯粹为了可测：回灌的真实逻辑（行 → 投影）不该
/// 为了断言而先污染进程级单例，否则并行跑的节目单用例会互相覆盖。
fn epg_projection_from(storage: &Storage) -> Result<Option<EpgData>, crate::kernel::KernelError> {
    let rows = storage.all_epg()?;
    if rows.is_empty() {
        return Ok(None);
    }
    Ok(Some(EpgData::from_rows(rows)))
}

/// 启动时从库里回灌节目单投影，返回（频道数, 节目数）。
///
/// 只读、不写；库里没有节目就保持空投影（不是错误）。失败只告警不阻断——
/// 节目单读不出来不该让整个应用起不来。
fn epg_rehydrate(storage: &Storage) -> (usize, usize) {
    let data = match epg_projection_from(storage) {
        Ok(Some(data)) => data,
        Ok(None) => return (0, 0),
        Err(e) => {
            crate::elog!("[storage] EPG 回灌失败：{e}");
            return (0, 0);
        }
    };
    let counts = (data.channels.len(), data.programmes.len());
    match epg_lock().lock() {
        Ok(mut guard) => *guard = Some(EpgRuntime { data }),
        Err(_) => crate::elog!("[storage] EPG 回灌：投影锁已污染，跳过"),
    }
    counts
}

/// M3U 解析准入：`m3u_import` 入口按注册表启用集判定解析器是否可用。
///
/// 解析器 id 只在 `core_m3u::PLUGIN_ID` 声明一次（与 manifest 同文件），
/// 命令层不写死字面量；`with_registry` 与 `playback_admission()` 同源，
/// 读的是同一份进程级启用集，停用后重启也保持。
pub fn m3u_admission() -> Result<(), String> {
    match with_registry(|reg| reg.is_enabled(crate::plugins::core_m3u::PLUGIN_ID)) {
        Ok(true) => Ok(()),
        Ok(false) => Err("M3U 解析器已停用：请在 设置 → 插件 中重新启用「M3U 源提供器」".into()),
        Err(e) => Err(format!("M3U 准入检查失败：{e}")),
    }
}

/// 导入本地 m3u/m3u8 播放列表，返回分组与条目（前端「播放列表」视图用）。
///
/// 三壳共享：读文件、判编码、解析都与 GUI 工具包无关。真正起播仍走各壳的
/// `play_open`——前端拿条目 URL 再发一次命令，播放链不在这里分叉。
pub fn m3u_import(args: &Value) -> HostReply {
    if let Err(reason) = m3u_admission() {
        return HostReply::err(reason);
    }
    // 两条入参通路，同一份解析结果：
    // - `path`（手输/最近列表）：宿主读盘；
    // - `base64` + `fileName`（拖拽）：WebKit 的 File 对象拿不到真路径，但能读字节。
    //   前端用 FileReader.readAsDataURL 取 base64，这里解回原始字节再交给
    //   playlist::from_bytes——GBK 判定、编码警告、条目上限全部复用，不另写解析。
    // 两者都给时优先 base64（浏览器/预览环境没有可读的 path）。
    if let Some(b64) = args.get("base64").and_then(Value::as_str) {
        let file_name = args
            .get("fileName")
            .and_then(Value::as_str)
            .unwrap_or("拖拽列表.m3u");
        let bytes = match decode_base64_payload(b64, "m3u_import") {
            Ok(b) => b,
            Err(e) => return HostReply::err(e),
        };
        if bytes.is_empty() {
            return HostReply::err("m3u_import: 拖入的文件为空");
        }
        return match crate::shell::playlist::from_bytes(file_name, &bytes) {
            Ok(list) => HostReply::ok(list.to_json()),
            Err(e) => HostReply::err(format!("m3u_import: {e}")),
        };
    }
    let Some(path) = args.get("path").and_then(Value::as_str) else {
        return HostReply::err("m3u_import: 需要 path 或 base64+fileName");
    };
    match crate::shell::playlist::import_path(path) {
        Ok(list) => HostReply::ok(list.to_json()),
        Err(e) => HostReply::err(format!("m3u_import: {e}")),
    }
}

/// `local_scan { path, recursive?, maxDepth? }`：扫描本地媒体目录（com.acme.local-file）。
///
/// 回包与 `m3u_import` **同形**（path/encoding/gbkDetected/warning/count/total/truncated/
/// groups/items），前端播放列表视图不需要任何分支就能直接展示、搜索、排序、起播——
/// 本地文件的 `url` 就是绝对路径，mpv 直接读盘，不走网络也不进中继。
///
/// 只收能被 mpv 播放的音视频（视频 mp4/mkv/…、音频 mp3/flac/…）；epub/pdf/txt 书籍条目
/// 不进播放队列（书要进阅读器，不是播放列表），但会在错误/提示里说明数量，不装作没看见。
pub fn local_scan(args: &Value) -> HostReply {
    if !plugin_enabled(crate::plugins::local_file::PLUGIN_ID) {
        return HostReply::err("com.acme.local-file 未启用：请先到「插件市场 → 本地文件源」启用");
    }
    let raw = args
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    // 从资源管理器「复制文件地址」粘贴常带一对引号，顺手剥掉。
    let raw = raw.trim_matches('"').trim();
    if raw.is_empty() {
        return HostReply::err("local_scan: 缺少本地目录路径（例如 D:////Movies）");
    }
    let root = std::path::Path::new(raw);
    if !root.exists() {
        return HostReply::err(format!("local_scan: 目录不存在：{raw}"));
    }
    if !root.is_dir() {
        if !root.is_file() {
            return HostReply::err(format!("local_scan: 路径不存在：{raw}"));
        }
        // 单个媒体文件（下载完成后「入库」）：与目录扫描回包同形，只含这一条。
        let item = match crate::plugins::local_file::single_item(root) {
            Ok(it) => it,
            Err(e) => return HostReply::err(e),
        };
        let group = item.group.clone().unwrap_or_else(|| "本地文件".into());
        let list = json!({
            "path": root.to_string_lossy(),
            "encoding": "local",
            "gbkDetected": false,
            "warning": null,
            "count": 1,
            "total": 1,
            "truncated": false,
            "groups": [{ "name": group, "count": 1 }],
            "items": [{
                "index": 0,
                "id": item.id,
                "title": item.title,
                "url": item.url,
                "group": group,
                "logo": null,
            }],
            "source": "local-file",
            "booksSkipped": 0,
            "dirsVisited": 0,
        });
        crate::elog!("[local_scan] file={} item={}", raw, item.id);
        return HostReply::ok(list);
    }
    let recursive = args
        .get("recursive")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let max_depth = args
        .get("maxDepth")
        .and_then(Value::as_u64)
        .map(|v| (v as usize).min(8))
        .unwrap_or(crate::plugins::local_file::MAX_DEPTH);
    let opts = crate::plugins::local_file::ScanOptions {
        recursive,
        max_depth,
        limit: crate::plugins::local_file::MAX_ITEMS,
    };
    let mut items = Vec::new();
    let report = crate::plugins::local_file::scan_with(root, &opts, &mut items);
    if items.is_empty() {
        let mut reason = format!("local_scan: 目录里没有可播放的媒体文件：{raw}");
        if report.books_seen > 0 {
            reason.push_str(&format!(
                "（发现 {} 个电子书文件，书籍不进播放列表）",
                report.books_seen
            ));
        } else {
            reason.push_str(
                "（支持视频 mp4/mkv/avi/ts/flv/webm/mov 等，音频 mp3/flac/wav/aac/m4a 等）",
            );
        }
        return HostReply::err(reason);
    }
    // 分组统计：与 m3u 列表同形（降序 + 同名升序稳定）。
    let mut counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for it in &items {
        *counts
            .entry(it.group.clone().unwrap_or_else(|| "本地文件".into()))
            .or_insert(0) += 1;
    }
    let mut groups: Vec<(String, usize)> = counts.into_iter().collect();
    groups.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let warning = if report.truncated {
        Some(format!(
            "目录条目超过上限 {}，已截断：请缩小扫描目录或减少层级",
            crate::plugins::local_file::MAX_ITEMS
        ))
    } else {
        None
    };
    let list = json!({
        "path": root.to_string_lossy(),
        "encoding": "local",
        "gbkDetected": false,
        "warning": warning,
        "count": items.len(),
        "total": items.len(),
        "truncated": report.truncated,
        "groups": groups.iter().map(|(name, count)| json!({ "name": name, "count": count })).collect::<Vec<_>>(),
        "items": items.iter().enumerate().map(|(index, it)| json!({
            "index": index,
            "id": it.id,
            "title": it.title,
            "url": it.url,
            "group": it.group.clone().unwrap_or_else(|| "本地文件".into()),
            "logo": it.logo,
        })).collect::<Vec<_>>(),
        "source": "local-file",
        "booksSkipped": report.books_seen,
        "dirsVisited": report.dirs_visited,
    });
    crate::elog!(
        "[local_scan] root={} items={} groups={} dirs={} truncated={} booksSkipped={}",
        raw,
        items.len(),
        list["groups"].as_array().map(|a| a.len()).unwrap_or(0),
        report.dirs_visited,
        report.truncated,
        report.books_seen
    );
    HostReply::ok(list)
}

/// EPG 载荷上限：原始 32 MiB / 解压后 64 MiB。e1.xml 解压约 8.9 MiB，
/// 给其它源留余量，同时挡住误选的大文件与 gzip 炸弹。
const EPG_MAX_RAW_BYTES: usize = 32 * 1024 * 1024;
const EPG_MAX_XML_BYTES: usize = 64 * 1024 * 1024;

/// 导入 XMLTV（S6）。全量替换语义：一份 XMLTV 是一整天节目单，
/// 重复导入同一份幂等，换一份不留旧节目；去重事务保证内存与磁盘不分叉。
///
/// 入参三条来源共用同一份解析/落库：
/// - `xml`（粘贴文本）；
/// - `path`（本地文件路径，宿主读盘，支持 gzip 压缩的 `.xml.gz`）；
/// - `base64` + `fileName`（WebView2 选文件 / 拖拽拿不到真路径，只能读字节）。
pub fn epg_import(args: &Value) -> HostReply {
    if let Some(xml) = args.get("xml").and_then(Value::as_str) {
        return epg_import_xml(xml);
    }
    if let Some(b64) = args.get("base64").and_then(Value::as_str) {
        let label = args
            .get("fileName")
            .and_then(Value::as_str)
            .unwrap_or("XMLTV 文件");
        let bytes = match decode_base64_payload(b64, "epg_import") {
            Ok(b) => b,
            Err(e) => return HostReply::err(e),
        };
        return epg_import_bytes(&bytes, label);
    }
    if let Some(path) = args.get("path").and_then(Value::as_str) {
        let p = path.trim();
        if p.is_empty() {
            return HostReply::err("epg_import: path 为空");
        }
        match std::fs::metadata(p) {
            Ok(m) if m.len() as usize > EPG_MAX_RAW_BYTES => {
                return HostReply::err(format!(
                    "epg_import: {p} 大小 {} MiB，超过上限 {} MiB",
                    m.len() / (1024 * 1024),
                    EPG_MAX_RAW_BYTES / (1024 * 1024)
                ));
            }
            Ok(_) => {}
            Err(e) => return HostReply::err(format!("epg_import: 读不了 {p}：{e}")),
        }
        return match std::fs::read(p) {
            Ok(bytes) => epg_import_bytes(&bytes, p),
            Err(e) => HostReply::err(format!("epg_import: 读不了 {p}：{e}")),
        };
    }
    HostReply::err("epg_import: 需要 xml / path / base64+fileName")
}

/// 原始 XMLTV 字节（可以是 gzip）→ 自动解压、编码判定 → [`epg_import_xml`]。
///
/// 为什么放在内核：Windows 壳只负责把地址下载成字节（WinHTTP），解压（flate2）与
/// GB18030 回退（encoding_rs）三壳共用同一份实现，不在各壳各写一遍。
pub fn epg_import_bytes(bytes: &[u8], label: &str) -> HostReply {
    if bytes.is_empty() {
        return HostReply::err(format!("epg_import: {label} 为空"));
    }
    if bytes.len() > EPG_MAX_RAW_BYTES {
        return HostReply::err(format!(
            "epg_import: {label} 大小 {} MiB，超过上限 {} MiB",
            bytes.len() / (1024 * 1024),
            EPG_MAX_RAW_BYTES / (1024 * 1024)
        ));
    }
    // gzip 只看魔数 1f 8b，不靠扩展名——下载地址常带查询串、名字也未必是 .gz。
    let raw: std::borrow::Cow<'_, [u8]> = if bytes.starts_with(&[0x1f, 0x8b]) {
        use std::io::Read;
        let mut out = Vec::new();
        let mut dec = flate2::read::GzDecoder::new(bytes).take((EPG_MAX_XML_BYTES + 1) as u64);
        if let Err(e) = dec.read_to_end(&mut out) {
            return HostReply::err(format!("epg_import: {label} gzip 解压失败：{e}"));
        }
        if out.len() > EPG_MAX_XML_BYTES {
            return HostReply::err(format!(
                "epg_import: {label} 解压后超过 {} MiB 上限",
                EPG_MAX_XML_BYTES / (1024 * 1024)
            ));
        }
        std::borrow::Cow::Owned(out)
    } else {
        std::borrow::Cow::Borrowed(bytes)
    };
    let text = decode_epg_text(&raw);
    epg_import_xml(&text)
}

/// XMLTV 文本编码：UTF-8（可带 BOM）优先，非法字节按 GB18030 解码
/// （国内节目单源仍有 GBK/GB2312 的，与播放列表同一套兜底）。
fn decode_epg_text(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => {
            let (cow, _, _) = encoding_rs::GB18030.decode(bytes);
            cow.into_owned()
        }
    }
}

/// 真正的导入：解析 → 去重 → 单事务落库 → 换内存投影。三壳与所有入口共用这一份。
fn epg_import_xml(xml: &str) -> HostReply {
    let mut data = EpgData::default();
    let parsed = data.import(xml);
    let rows = data.dedup_rows();
    // 落库走持久单例（L1）：早先这里每次 `open_in_memory` 新建内存库，
    // 界面显示「导入成功」、进程一退就没了。
    let (kind, _, _) = storage_status();
    if let Err(e) = with_db(|s| s.import_epg_batch(&rows)) {
        return HostReply::err(format!("epg_import: {e}"));
    }
    let channels = data.channels.len();
    match epg_lock().lock() {
        Ok(mut guard) => *guard = Some(EpgRuntime { data }),
        Err(_) => return HostReply::err("epg_import: runtime lock poisoned"),
    }
    HostReply::ok(json!({
        "parsed": parsed,
        "stored": rows.len(),
        "channels": channels,
        "storage": kind,
    }))
}

/// 清空整份节目单：`epg` 表与内存投影一起清掉，界面下一次查询就是空态。
/// 与 `epg_import` 的全量替换语义配套——替换能换节目，但不能换到「没有」。
pub fn epg_clear(_args: &Value) -> HostReply {
    let deleted = match with_db(|s| s.clear_epg()) {
        Ok(n) => n,
        Err(e) => return HostReply::err(format!("epg_clear: {e}")),
    };
    match epg_lock().lock() {
        Ok(mut guard) => *guard = None,
        Err(_) => return HostReply::err("epg_clear: runtime lock poisoned"),
    }
    HostReply::ok(json!({ "deleted": deleted }))
}

/// 按网格日查询节目块。`day_start_ms` 是本地零点的 epoch 毫秒，由前端计算；
/// 后端不猜时区，跨零点裁剪只认相对 24h 的半开区间 `[day, day+24h)`。
pub fn epg_query(args: &Value) -> HostReply {
    let Some(day_start) = args.get("day_start_ms").and_then(Value::as_i64) else {
        return HostReply::err("epg_query: day_start_ms must be an integer");
    };
    let guard = match epg_lock().lock() {
        Ok(g) => g,
        Err(_) => return HostReply::err("epg_query: runtime lock poisoned"),
    };
    let Some(rt) = guard.as_ref() else {
        return HostReply::ok(json!({ "day_start_ms": day_start, "programmes": [] }));
    };
    let items: Vec<Value> = rt
        .data
        .grid_for_day(day_start)
        .iter()
        .map(|p| {
            json!({
                "channel_id": &p.channel_id,
                "title": &p.title,
                "start_ms": p.start_ms,
                "stop_ms": p.stop_ms,
                "continues_prev": p.continues_prev,
                "continues_next": p.continues_next,
            })
        })
        .collect();
    HostReply::ok(json!({ "day_start_ms": day_start, "programmes": items }))
}

/// 频道列表（tvg-id → 显示名），网格左列用。按 id 排序，避免 HashMap
/// 迭代顺序让前端每次重绘都跳动。
pub fn epg_channels(_args: &Value) -> HostReply {
    let guard = match epg_lock().lock() {
        Ok(g) => g,
        Err(_) => return HostReply::err("epg_channels: runtime lock poisoned"),
    };
    let Some(rt) = guard.as_ref() else {
        return HostReply::ok(json!({ "channels": [] }));
    };
    let mut items: Vec<Value> = rt
        .data
        .channels
        .iter()
        .map(|(id, name)| json!({ "id": id, "name": name }))
        .collect();
    items.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    HostReply::ok(json!({ "channels": items }))
}

/// S7-C 双语字幕查询：把一份字幕文本（SRT/VTT/ASS）走完整管线——
/// `subtitle_parser::parse_auto` → `TranslationChain`（降级链 + 句级缓存）→
/// `build_bilingual` 对齐。任一 AI provider 失效只留原文，绝不阻塞播放。
///
/// 入参：`{ text, filename?, hint?, from?, to?, timeout_ms? }`。
/// 返回双语音轨 + §7.5 权威 pill 几何 + 降级审计，供前端 pill 呈现。
pub fn subtitle_query(args: &Value) -> HostReply {
    let Some(text) = args.get("text").and_then(Value::as_str) else {
        return HostReply::err("subtitle_query: text must be a string");
    };
    let filename = args
        .get("filename")
        .and_then(Value::as_str)
        .unwrap_or("subtitle.srt");
    let cues = match plugins::subtitle_parser::parse_auto(filename, text) {
        Ok(c) => c,
        Err(e) => return HostReply::err(format!("subtitle_query: {e}")),
    };
    let hint = match args.get("hint").and_then(Value::as_str) {
        Some("lyric") => Hint::Lyric,
        Some("plain") => Hint::Plain,
        _ => Hint::Subtitle,
    };
    let ctx = TranslateCtx {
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
        hint,
    };
    let timeout = args
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(800);
    let mut chain = plugins::s7_ai_chain::TranslationChain::new(timeout);
    chain.push(Box::new(plugins::s7_ai_chain::LocalDictProvider::new()));
    let bilingual = plugins::s7_ai_chain::build_bilingual(&cues, &mut chain, &ctx, None, 0);
    let items: Vec<Value> = bilingual
        .iter()
        .map(|b| {
            json!({
                "start_ms": b.start_ms,
                "end_ms": b.end_ms,
                "original": &b.original,
                "translated": &b.translated,
                "hasTranslation": b.translated.is_some(),
            })
        })
        .collect();
    let translated = bilingual.iter().filter(|b| b.translated.is_some()).count();
    HostReply::ok(json!({
        "cues": items,
        "count": items.len(),
        "translated": translated,
        "originalOnly": items.len() - translated,
        "pill": plugins::s7_ai_chain::pill_geometry().effective().clone(),
        "chain": chain.provider_ids(),
        "degraded": translated == 0,
    }))
}

// ---- S8-C 阅读器：三壳共享的纯函数命令（book/comic 源 + 渲染 + 翻译 + 朗读）----
//
// 与 `subtitle_query` 同款：无全局状态、按 args 现算现回，不落库、不碰 `std::fs`。
// 演示目录 / 漫画目录由 `s8_reader` 的「注入式快照」提供；阅读进度是独立域，
// 命令只回显 `offset` 与域名 / 表名标记，绝不写 history（播放历史）/ epg（节目单）——
// 真正的结构化落库在 `Storage::book_progress_*`，由门禁单独验收。

/// BookMeta → 前端书卡形状（camelCase；封面 44×60）。
fn book_meta_json(m: &crate::seam::BookMeta) -> Value {
    json!({
        "bookId": m.book_id,
        "title": m.title,
        "author": m.author,
        "cover": m.cover,
        "kind": m.kind.as_str(),
        "language": m.language,
        "chapterCount": m.chapter_count,
    })
}

fn catalog_json(catalog: &[crate::seam::CatalogEntry]) -> Vec<Value> {
    catalog
        .iter()
        .map(|c| json!({ "chapterId": c.chapter_id, "index": c.index, "title": c.title }))
        .collect()
}

/// 渲染节点 → 前端可消费的 `{kind, ...}` 结构（正文段落 / 标题 / 富文本 / 图片页）。
fn render_blocks_json(blocks: &[crate::seam::RenderBlock]) -> Vec<Value> {
    use crate::seam::RenderBlock;
    blocks
        .iter()
        .map(|b| match b {
            RenderBlock::Heading(text) => json!({ "kind": "heading", "text": text }),
            RenderBlock::Paragraph { text, indent } => {
                json!({ "kind": "paragraph", "text": text, "indent": indent })
            }
            RenderBlock::Rich(nodes) => json!({ "kind": "rich", "nodes": nodes }),
            RenderBlock::Image(p) => json!({
                "kind": "image", "src": p.src, "alt": p.alt,
                "width": p.width, "height": p.height,
            }),
        })
        .collect()
}

/// `book_open`：搜索 / 打开一本书，返回书卡 + 有序目录 + 阅读进度独立域标记。
///
/// 入参 `{ book_id?, query?, kind? }`；`kind="comic"` 走漫画源（图片页序列复用同一契约）。
/// 缺书明确报错，不伪造占位书卡。
pub fn book_open(args: &Value) -> HostReply {
    use crate::plugins::s8_reader::{demo_comic, demo_library};
    use crate::seam::BookSourceProvider;
    let comic = args.get("kind").and_then(Value::as_str) == Some("comic");
    let book_id = args.get("book_id").and_then(Value::as_str);
    let query = args.get("query").and_then(Value::as_str).unwrap_or("");

    // 统一到 (meta, catalog) —— 两类 provider 使用完全相同的四方法契约。
    let picked: Result<_, String> = if comic {
        let src = demo_comic();
        let meta = match book_id {
            Some(id) => src.get_book_meta(id),
            None => src.search(query).and_then(|v| {
                v.into_iter().next().ok_or_else(|| {
                    crate::seam::BookSourceError::BookNotFound("no comic matched".into())
                })
            }),
        };
        match meta {
            Ok(m) => match src.list_catalog(&m.book_id) {
                Ok(c) => Ok((m, c)),
                Err(e) => Err(e.to_string()),
            },
            Err(e) => Err(e.to_string()),
        }
    } else {
        let src = demo_library();
        let meta = match book_id {
            Some(id) => src.get_book_meta(id),
            None => src.search(query).and_then(|v| {
                v.into_iter().next().ok_or_else(|| {
                    crate::seam::BookSourceError::BookNotFound("no book matched".into())
                })
            }),
        };
        match meta {
            Ok(m) => match src.list_catalog(&m.book_id) {
                Ok(c) => Ok((m, c)),
                Err(e) => Err(e.to_string()),
            },
            Err(e) => Err(e.to_string()),
        }
    };
    let (meta, catalog) = match picked {
        Ok(v) => v,
        Err(e) => return HostReply::err(format!("book_open: {e}")),
    };
    HostReply::ok(json!({
        "book": book_meta_json(&meta),
        "catalog": catalog_json(&catalog),
        "source": "local_file",
        "progressDomain": crate::plugins::s8_reader::BOOK_PROGRESS_DOMAIN,
        "progressTable": crate::kernel::storage::BOOK_PROGRESS_TABLE,
        "theme": "warm",
    }))
}

/// `book_chapter`：取一章 + 用可替换渲染器产出结构化节点 + 回显独立域进度。
///
/// 入参 `{ book_id, chapter_id, renderer?, offset? }`，`renderer` 为 `plain` / `epub-rich`。
/// 缺章节 / 渲染器不支持明确报错；`offset` 只回显，不写播放历史。
pub fn book_chapter(args: &Value) -> HostReply {
    use crate::plugins::s8_reader::{
        demo_comic, demo_library, render_with, BookProgressStore, EpubRichRenderer,
        PlainTextRenderer,
    };
    use crate::seam::BookSourceProvider;
    let Some(book_id) = args.get("book_id").and_then(Value::as_str) else {
        return HostReply::err("book_chapter: book_id must be a string");
    };
    let Some(chapter_id) = args.get("chapter_id").and_then(Value::as_str) else {
        return HostReply::err("book_chapter: chapter_id must be a string");
    };
    // 漫画源与文本源复用同一四方法契约；按 book_id 前缀路由到注入式目录。
    let chapter = if book_id.starts_with("comic-") {
        demo_comic().get_chapter(book_id, chapter_id)
    } else {
        demo_library().get_chapter(book_id, chapter_id)
    };
    let chapter = match chapter {
        Ok(c) => c,
        Err(e) => return HostReply::err(format!("book_chapter: {e}")),
    };
    let renderer = args
        .get("renderer")
        .and_then(Value::as_str)
        .unwrap_or("plain");
    let doc = match renderer {
        "plain" | "text" => render_with(&PlainTextRenderer, &chapter),
        "epub-rich" | "rich" | "epub" => render_with(&EpubRichRenderer, &chapter),
        other => return HostReply::err(format!("book_chapter: unknown renderer `{other}`")),
    };
    let doc = match doc {
        Ok(d) => d,
        Err(e) => return HostReply::err(format!("book_chapter: render: {e}")),
    };

    // P3a R1：阅读进度写独立域表 `book_progress`（绝不碰 history / epg）；落库失败时
    // 退回内存域回显并标 `persisted:false`，阅读本身不因落库失败而中断。
    let mut store = BookProgressStore::new();
    let time = args
        .get("time_ms")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| now_ms() as i64);
    let progress = args.get("offset").and_then(Value::as_i64).map(|offset| {
        let saved = with_db(|db| {
            db.book_progress_save(&crate::kernel::storage::BookProgressRow::new(
                book_id, chapter_id, offset, time,
            ))?;
            db.book_progress_load(book_id, chapter_id)
        });
        match saved {
            Ok(Some(p)) => json!({
                "bookId": p.book_id, "chapterId": p.chapter_id,
                "offset": p.offset, "updatedAt": p.updated_at, "persisted": true,
            }),
            _ => {
                store.save(book_id, chapter_id, offset, time);
                let p = store.load(book_id, chapter_id).unwrap();
                json!({
                    "bookId": p.book_id, "chapterId": p.chapter_id,
                    "offset": p.offset, "updatedAt": p.updated_at, "persisted": false,
                })
            }
        }
    });
    HostReply::ok(json!({
        "chapter": { "bookId": chapter.book_id, "chapterId": chapter.chapter_id, "title": chapter.title },
        "rendererId": doc.renderer_id,
        "blocks": render_blocks_json(&doc.blocks),
        "count": doc.blocks.len(),
        "progress": progress,
        "progressDomain": crate::plugins::s8_reader::BOOK_PROGRESS_DOMAIN,
        "ttsTopic": crate::plugins::s8_reader::BOOK_READ_TOPIC,
    }))
}

/// `book_progress_recent`：跨书最近阅读（每本书最近一章），只读、不写库。
///
/// 入参 `{ limit? }`（默认 8，钳制 1..20）；返回 `{ table:"book_progress", items:[…] }`，
/// 每项 `{ bookId, chapterId, offset, updatedAt, title?, chapterTitle? }`。
/// `title` / `chapterTitle` 只从 `book_open` 同源书卡读取，未知 `book_id` 给 `null`，
/// 由前端回填 `bookId`——不猜书名。
pub fn book_progress_recent(args: &Value) -> HostReply {
    let raw = args.get("limit").and_then(Value::as_i64).unwrap_or(8);
    let limit = raw.clamp(1, 20) as usize;
    let rows = match with_db(|db| db.book_progress_recent(limit)) {
        Ok(v) => v,
        Err(e) => return HostReply::err(format!("book_progress_recent: {e}")),
    };
    use crate::plugins::s8_reader::{demo_comic, demo_library};
    use crate::seam::BookSourceProvider;
    let items: Vec<Value> = rows
        .iter()
        .map(|r| {
            let (title, chapter_title) = if r.book_id.starts_with("comic-") {
                let src = demo_comic();
                let t = src.get_book_meta(&r.book_id).ok().map(|m| m.title);
                let c = src
                    .list_catalog(&r.book_id)
                    .ok()
                    .and_then(|list| list.into_iter().find(|e| e.chapter_id == r.chapter_id))
                    .map(|e| e.title);
                (t, c)
            } else {
                let src = demo_library();
                let t = src.get_book_meta(&r.book_id).ok().map(|m| m.title);
                let c = src
                    .list_catalog(&r.book_id)
                    .ok()
                    .and_then(|list| list.into_iter().find(|e| e.chapter_id == r.chapter_id))
                    .map(|e| e.title);
                (t, c)
            };
            json!({
                "bookId": r.book_id,
                "chapterId": r.chapter_id,
                "offset": r.offset,
                "updatedAt": r.updated_at,
                "title": title,
                "chapterTitle": chapter_title,
            })
        })
        .collect();
    HostReply::ok(json!({
        "table": crate::kernel::storage::BOOK_PROGRESS_TABLE,
        "items": items,
    }))
}

/// `chrono_intent_due`：前端在意图从待办/临期跨入 `due` 时调用一次（会话内去重在前端）。
///
/// P3a R4 / D10：独立轻量通道——不入播报队列、不占去重/限流槽、不写库、不自动播/删（D4）。
/// 主窗口 OSD 由前端 `showOsdLevel` 渲染；Windows 壳收到 `ok` 后再转桌宠 `intent.due`。
pub fn chrono_intent_due(args: &Value) -> HostReply {
    let id = args.get("id").and_then(Value::as_str).unwrap_or("").trim();
    if id.is_empty() {
        return HostReply::err("chrono_intent_due: id must be a non-empty string");
    }
    let Some(time_ms) = args.get("time_ms").and_then(Value::as_i64).filter(|t| *t > 0) else {
        return HostReply::err("chrono_intent_due: time_ms must be a positive integer");
    };
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("安排");
    let count = args.get("count").and_then(Value::as_i64).unwrap_or(1).max(0);
    let at = args.get("at").and_then(Value::as_i64).unwrap_or(0);
    HostReply::ok(json!({
        "dispatched": true,
        "payload": { "id": id, "time_ms": time_ms, "action": action, "count": count, "at": at },
    }))
}

// ---- P3b R2 / D8：播放会话落盘（kv ns = audio_session，单键 recent 存 JSON 数组）----
//
// 写入口只有 Windows 壳的 player 边沿（play_open / player:eof / player:error / stop /
// 外置结束），经 [`audio_session_begin`] / [`audio_session_end`] 事务内读-改-写；
// 只读出口是共享命令 `audio_session_recent`。与 `ai_usage` 同构，不另建表。

/// 播放会话命名空间（kv）。
pub const AUDIO_SESSION_NS: &str = "audio_session";
/// 会话列表键：值为 JSON 数组（旧 → 新）。
pub const AUDIO_SESSION_KEY: &str = "recent";
/// 保留上限：超出丢最旧（避免 kv 无限增长）。
pub const AUDIO_SESSION_CAP: usize = 50;

fn audio_session_parse(raw: Option<&str>) -> Vec<Value> {
    raw.and_then(|t| serde_json::from_str::<Vec<Value>>(t).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(Value::is_object)
        .collect()
}

/// 开始边沿：新会话入列；仍未结束的旧会话按新会话的开始时刻补 `endedAt`
/// （同一时刻只保留一条进行中）。`entry` 形状：`{id,title,url,startedAt,endedAt,kind}`。
pub fn audio_session_begin(entry: Value) -> Result<(), String> {
    let id = entry
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if id.is_empty() {
        return Err("audio_session_begin: id required".into());
    }
    let started = entry.get("startedAt").and_then(Value::as_i64).unwrap_or(0);
    with_db(|db| {
        db.ns_consume(AUDIO_SESSION_NS, AUDIO_SESSION_KEY, |raw| {
            let mut list = audio_session_parse(raw);
            for it in list.iter_mut() {
                if it.get("endedAt").map(Value::is_null).unwrap_or(true) {
                    if let Some(o) = it.as_object_mut() {
                        o.insert("endedAt".into(), json!(started));
                    }
                }
            }
            if !list
                .iter()
                .any(|x| x.get("id").and_then(Value::as_str) == Some(id.as_str()))
            {
                list.push(entry.clone());
            }
            if list.len() > AUDIO_SESSION_CAP {
                let drop = list.len() - AUDIO_SESSION_CAP;
                list.drain(..drop);
            }
            Ok(serde_json::to_string(&list).unwrap_or_else(|_| "[]".into()))
        })
    })
    .map(|_| ())
}

/// 结束边沿（eof / error / stop / 外置结束）：只给匹配 `id` 且仍未结束的会话补
/// `endedAt`（幂等；`at_ms` 早于 `startedAt` 时按 `startedAt` 收口）。
pub fn audio_session_end(id: &str, at_ms: i64) -> Result<(), String> {
    if id.is_empty() {
        return Ok(());
    }
    with_db(|db| {
        db.ns_consume(AUDIO_SESSION_NS, AUDIO_SESSION_KEY, |raw| {
            let mut list = audio_session_parse(raw);
            if let Some(it) = list
                .iter_mut()
                .find(|x| x.get("id").and_then(Value::as_str) == Some(id))
            {
                if it.get("endedAt").map(Value::is_null).unwrap_or(true) {
                    if let Some(o) = it.as_object_mut() {
                        let started = o.get("startedAt").and_then(Value::as_i64).unwrap_or(0);
                        o.insert("endedAt".into(), json!(at_ms.max(started)));
                    }
                }
            }
            Ok(serde_json::to_string(&list).unwrap_or_else(|_| "[]".into()))
        })
    })
    .map(|_| ())
}

/// 启动收尾：上次进程遗留的「未结束」会话按开始时刻补 `endedAt`（崩溃/退出未完的
/// 会话不再冒充「正在播」）；返回补了多少条。壳在 `setup` 里调用一次。
pub fn audio_session_close_stale() -> Result<usize, String> {
    let mut closed = 0usize;
    with_db(|db| {
        let current = audio_session_parse(db.ns_get(AUDIO_SESSION_NS, AUDIO_SESSION_KEY)?.as_deref());
        let open = current
            .iter()
            .filter(|it| it.get("endedAt").map(Value::is_null).unwrap_or(true))
            .count();
        if open == 0 {
            return Ok(());
        }
        db.ns_consume(AUDIO_SESSION_NS, AUDIO_SESSION_KEY, |raw| {
            let mut list = audio_session_parse(raw);
            for it in list.iter_mut() {
                if it.get("endedAt").map(Value::is_null).unwrap_or(true) {
                    if let Some(o) = it.as_object_mut() {
                        let started = o.get("startedAt").and_then(Value::as_i64).unwrap_or(0);
                        o.insert("endedAt".into(), json!(started));
                    }
                }
            }
            Ok(serde_json::to_string(&list).unwrap_or_else(|_| "[]".into()))
        })?;
        closed = open;
        Ok(())
    })?;
    Ok(closed)
}

/// 最近播放会话（`startedAt` 倒序，新 → 旧），只读。
pub fn audio_session_list(limit: usize) -> Result<Vec<Value>, String> {
    let mut list = with_db(|db| {
        Ok::<Vec<Value>, crate::kernel::KernelError>(audio_session_parse(
            db.ns_get(AUDIO_SESSION_NS, AUDIO_SESSION_KEY)?.as_deref(),
        ))
    })?;
    list.sort_by(|a, b| {
        let sa = a.get("startedAt").and_then(Value::as_i64).unwrap_or(0);
        let sb = b.get("startedAt").and_then(Value::as_i64).unwrap_or(0);
        sb.cmp(&sa)
    });
    list.truncate(limit);
    Ok(list)
}

/// `audio_session_recent`：最近播放会话，只读、不写库。
///
/// 入参 `{ limit? }`（默认 10，钳制 1..50）；返回 `{ ns:"audio_session", items:[…] }`，
/// 每项 `{ id, title, url, startedAt, endedAt|null, kind }`；`endedAt` 为 `null` 表示进行中。
pub fn audio_session_recent(args: &Value) -> HostReply {
    let raw = args.get("limit").and_then(Value::as_i64).unwrap_or(10);
    let limit = raw.clamp(1, AUDIO_SESSION_CAP as i64) as usize;
    match audio_session_list(limit) {
        Ok(items) => HostReply::ok(json!({ "ns": AUDIO_SESSION_NS, "items": items })),
        Err(e) => HostReply::err(format!("audio_session_recent: {e}")),
    }
}

// ---- P1 观看记录（kv ns = watch_history，单键 recent 存 JSON 数组；D2′ / D6′ / D12）----
//
// 与 `audio_session` 同构（kv + cap + `ns_consume` 事务读改写），但语义是「按媒体聚合
// 的观看记录」而不是「一次播放会话」：同一 `key` 只有一条，进度覆盖；**只存点播**
// （`kind` 恒 "vod"；音频/直播仍由 `audio_session` 表达，两域不交叉写入，K2）。
// `plays` = 已看完次数（D12）：只在「旧 endedAt 为 null（进行中）→ 本次 ended 且已看完」
// 的唯一边沿 +1；重看时 `finished` 回落而 `plays` 保留。

/// 观看记录命名空间（kv）。
pub const WATCH_HISTORY_NS: &str = "watch_history";
/// 观看记录列表键：值为 JSON 数组（`updatedAt` 升序落库，读时倒序）。
pub const WATCH_HISTORY_KEY: &str = "recent";
/// 保留上限：超出丢 `updatedAt` 最旧（D2′）。
pub const WATCH_HISTORY_CAP: usize = 100;

static WATCH_SEQ: AtomicU64 = AtomicU64::new(0);

fn watch_history_parse(raw: Option<&str>) -> Vec<Value> {
    raw.and_then(|t| serde_json::from_str::<Vec<Value>>(t).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(Value::is_object)
        .collect()
}

/// 观看记录归一 key（纯函数，§3.2 八行归一表）：
/// - `source == "vodhub"` 且 `episodeId` 非空 → `vodhub::{sourceId}::{episodeId}`；
/// - `source == "vodhub"` 只有 `seriesId` → `vodhub::{sourceId}::{seriesId}`；
/// - http(s)：trim → 去 `#` 片段 → **保留 query 原样**（K1）→ scheme/host 小写、路径保留大小写；
/// - 本地路径：trim → 去 `?`/`#` 之后 → `\`→`/` → 全小写；
/// - 非 vodhub 且 `sourceId` 非空 → 前缀 `{sourceId}::`（防跨源误合）。
pub fn watch_key(url: &str, source: &str, episode_id: &str, source_id: &str, series_id: &str) -> String {
    let sid = source_id.trim();
    if source.trim() == "vodhub" {
        let ep = episode_id.trim();
        if !ep.is_empty() {
            return format!("vodhub::{sid}::{ep}");
        }
        let ser = series_id.trim();
        if !ser.is_empty() {
            return format!("vodhub::{sid}::{ser}");
        }
    }
    let base = watch_key_base(url.trim());
    if sid.is_empty() {
        base
    } else {
        format!("{sid}::{base}")
    }
}

fn watch_key_base(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        let no_frag = raw.split('#').next().unwrap_or("");
        if let Some((scheme, rest)) = no_frag.split_once("://") {
            let cut = rest.find(|c| c == '/' || c == '?').unwrap_or(rest.len());
            let (host, tail) = rest.split_at(cut);
            return format!(
                "{}://{}{}",
                scheme.to_ascii_lowercase(),
                host.to_ascii_lowercase(),
                tail
            );
        }
        return no_frag.to_string();
    }
    let cut = raw.find(|c| c == '?' || c == '#').unwrap_or(raw.len());
    raw[..cut].replace('\\', "/").to_lowercase()
}

fn watch_text(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// `watch_progress_save`：观看记录 upsert。
///
/// 入参 `{url, title, positionMs, durationMs?, ended?, finished?, source?, sourceId?,
/// seriesId?, episodeId?, episodeLabel?}`；`url` 必填。**不接受 `kind`**（D2′/K2：传了也
/// 忽略，条目 `kind` 恒 "vod"）。返回 `{saved, item, total}`。
pub fn watch_progress_save(args: &Value) -> HostReply {
    match watch_save_at(args, crate::kernel::now_ms() as i64) {
        Ok(v) => HostReply::ok(v),
        Err(e) => HostReply::err(format!("watch_progress_save: {e}")),
    }
}

/// `watch_progress_save` 的唯一实现（`now` 由调用方给，单测可注入时钟）。
///
/// 字段 × 事件更新矩阵见 `design/windows/vod.md` §3.3：
/// - `ended:false` 强制复位 `endedAt = null`；仅当旧 `endedAt !== null` 时刷新 `lastStartedAt`；
/// - `ended:true` 落 `endedAt = max(now, lastStartedAt)`；
/// - `plays` 只在「旧 `endedAt === null` 且本次已看完」时 +1；新插入且本次已看完为 1，否则 0；
/// - `finished` = 入参 `true` 或（`durationMs > 0` 且 `positionMs ≥ 90% × durationMs`，D6′）；
/// - `durationMs` 只接受 `> 0` 覆盖（`≤ 0`/缺省保留旧值，新条为 0 = 未知，不猜）；
/// - 非空才覆盖：`title` / `source` / `sourceId` / `seriesId` / `episodeId` / `episodeLabel`；
/// - `key` / `id` / `startedAt` / `kind` 不可变。
fn watch_save_at(args: &Value, now: i64) -> Result<Value, String> {
    let url = args
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if url.is_empty() {
        return Err("url required".into());
    }
    let title = watch_text(args, "title");
    let source_in = watch_text(args, "source");
    let source_id = watch_text(args, "sourceId");
    let series_id = watch_text(args, "seriesId");
    let episode_id = watch_text(args, "episodeId");
    let episode_label = watch_text(args, "episodeLabel");
    let key = watch_key(
        url,
        source_in.as_deref().unwrap_or(""),
        episode_id.as_deref().unwrap_or(""),
        source_id.as_deref().unwrap_or(""),
        series_id.as_deref().unwrap_or(""),
    );
    let position_in = args
        .get("positionMs")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .clamp(0, i32::MAX as i64);
    let duration_in = args.get("durationMs").and_then(Value::as_i64).unwrap_or(0);
    let ended = args.get("ended").and_then(Value::as_bool).unwrap_or(false);
    let finished_in = args.get("finished").and_then(Value::as_bool).unwrap_or(false);

    let mut out_item = Value::Null;
    let mut total = 0usize;
    with_db(|db| {
        db.ns_consume(WATCH_HISTORY_NS, WATCH_HISTORY_KEY, |raw| {
            let mut list = watch_history_parse(raw);
            let existing = list
                .iter()
                .position(|it| it.get("key").and_then(Value::as_str) == Some(key.as_str()));
            let item = match existing {
                Some(idx) => {
                    let old = &list[idx];
                    let old_dur = old
                        .get("durationMs")
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                        .max(0);
                    let old_open = old.get("endedAt").map(Value::is_null).unwrap_or(true);
                    let dur = if duration_in > 0 { duration_in } else { old_dur };
                    let pos = if dur > 0 { position_in.min(dur) } else { position_in };
                    let finished =
                        finished_in || (dur > 0 && (pos as i128) * 100 >= (dur as i128) * 90);
                    let plays = old.get("plays").and_then(Value::as_i64).unwrap_or(0)
                        + if ended && old_open && finished { 1 } else { 0 };
                    let last_started = if !ended && !old_open {
                        now
                    } else {
                        old.get("lastStartedAt").and_then(Value::as_i64).unwrap_or(now)
                    };
                    let mut o = old.as_object().cloned().unwrap_or_default();
                    o.insert("url".into(), json!(url));
                    if let Some(t) = title.as_deref() {
                        o.insert("title".into(), json!(t));
                    }
                    if let Some(s) = source_in.as_deref() {
                        o.insert("source".into(), json!(s));
                    }
                    if let Some(s) = source_id.as_deref() {
                        o.insert("sourceId".into(), json!(s));
                    }
                    if let Some(s) = series_id.as_deref() {
                        o.insert("seriesId".into(), json!(s));
                    }
                    if let Some(s) = episode_id.as_deref() {
                        o.insert("episodeId".into(), json!(s));
                    }
                    if let Some(s) = episode_label.as_deref() {
                        o.insert("episodeLabel".into(), json!(s));
                    }
                    o.insert("lastStartedAt".into(), json!(last_started));
                    o.insert(
                        "endedAt".into(),
                        if ended { json!(now.max(last_started)) } else { Value::Null },
                    );
                    o.insert("updatedAt".into(), json!(now));
                    o.insert("positionMs".into(), json!(pos));
                    o.insert("durationMs".into(), json!(dur));
                    o.insert("plays".into(), json!(plays));
                    o.insert("finished".into(), json!(finished));
                    Value::Object(o)
                }
                None => {
                    let dur = if duration_in > 0 { duration_in } else { 0 };
                    let finished = finished_in
                        || (dur > 0 && (position_in as i128) * 100 >= (dur as i128) * 90);
                    let seq = WATCH_SEQ.fetch_add(1, Ordering::Relaxed);
                    json!({
                        "id": format!("w-{now}-{seq}"),
                        "key": key,
                        "title": title.clone().unwrap_or_default(),
                        "url": url,
                        "kind": "vod",
                        "source": source_in.clone().unwrap_or_else(|| "unknown".into()),
                        "sourceId": source_id.clone(),
                        "seriesId": series_id.clone(),
                        "episodeId": episode_id.clone(),
                        "episodeLabel": episode_label.clone().unwrap_or_default(),
                        "startedAt": now,
                        "lastStartedAt": now,
                        "endedAt": if ended { json!(now) } else { Value::Null },
                        "updatedAt": now,
                        "positionMs": position_in,
                        "durationMs": dur,
                        "plays": if ended && finished { 1 } else { 0 },
                        "finished": finished,
                    })
                }
            };
            if let Some(idx) = existing {
                list[idx] = item.clone();
            } else {
                list.push(item.clone());
            }
            list.sort_by_key(|it| it.get("updatedAt").and_then(Value::as_i64).unwrap_or(0));
            if list.len() > WATCH_HISTORY_CAP {
                let drop = list.len() - WATCH_HISTORY_CAP;
                list.drain(..drop);
            }
            out_item = item;
            total = list.len();
            Ok(serde_json::to_string(&list).unwrap_or_else(|_| "[]".into()))
        })
    })?;
    Ok(json!({ "saved": true, "item": out_item, "total": total }))
}

/// `watch_history_recent`：只读，不写库。
///
/// 入参 `{limit?, kind?}`；**先按 `kind` 过滤 → `updatedAt` 倒序 → 截断 `limit`**
/// （默认 20，钳 1..=100）；`total` 是过滤后总条数（不是截断后的条数）。P1 只有
/// "vod" 一种 kind（传 `audio` 返回空列表，不报错）。
pub fn watch_history_recent(args: &Value) -> HostReply {
    let limit = args
        .get("limit")
        .and_then(Value::as_i64)
        .unwrap_or(20)
        .clamp(1, WATCH_HISTORY_CAP as i64) as usize;
    let kind = watch_text(args, "kind");
    let loaded = with_db(|db| {
        Ok::<Vec<Value>, crate::kernel::KernelError>(watch_history_parse(
            db.ns_get(WATCH_HISTORY_NS, WATCH_HISTORY_KEY)?.as_deref(),
        ))
    });
    match loaded {
        Ok(mut list) => {
            if let Some(k) = kind.as_deref() {
                list.retain(|it| it.get("kind").and_then(Value::as_str) == Some(k));
            }
            list.sort_by(|a, b| {
                let ua = a.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
                let ub = b.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
                ub.cmp(&ua)
            });
            let total = list.len();
            list.truncate(limit);
            HostReply::ok(json!({ "ns": WATCH_HISTORY_NS, "items": list, "total": total }))
        }
        Err(e) => HostReply::err(format!("watch_history_recent: {e}")),
    }
}

/// `watch_history_remove`：`{id}` 删单条 / `{all:true}` 清空；两者皆缺报错。
///
/// 返回 `{removed, total}`（`total` 为删后剩余条数）。
pub fn watch_history_remove(args: &Value) -> HostReply {
    let all = args.get("all").and_then(Value::as_bool).unwrap_or(false);
    let id = args
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if !all && id.is_empty() {
        return HostReply::err("watch_history_remove: id or all required");
    }
    let mut removed = 0usize;
    let mut total = 0usize;
    let res = with_db(|db| {
        db.ns_consume(WATCH_HISTORY_NS, WATCH_HISTORY_KEY, |raw| {
            let mut list = watch_history_parse(raw);
            let before = list.len();
            if all {
                list.clear();
            } else {
                list.retain(|it| it.get("id").and_then(Value::as_str) != Some(id.as_str()));
            }
            removed = before - list.len();
            total = list.len();
            Ok(serde_json::to_string(&list).unwrap_or_else(|_| "[]".into()))
        })
    });
    match res {
        Ok(_) => HostReply::ok(json!({ "removed": removed, "total": total })),
        Err(e) => HostReply::err(format!("watch_history_remove: {e}")),
    }
}

/// `translate_selection`：选中文字 → 复用 S7 翻译降级链（Hint::Plain）。
///
/// 入参 `{ text, from?, to? }`。全链失败 `degraded` 且 `translated == text`
/// —— 对齐规格「翻译失效只留原文」，前端据此只显示原文。
pub fn translate_selection(args: &Value) -> HostReply {
    use crate::plugins::s8_reader::ReadingChain;
    let Some(text) = args.get("text").and_then(Value::as_str) else {
        return HostReply::err("translate_selection: text must be a string");
    };
    let from = args.get("from").and_then(Value::as_str).unwrap_or("en");
    let to = args.get("to").and_then(Value::as_str).unwrap_or("zh");
    let time_ms = args.get("time_ms").and_then(Value::as_u64).unwrap_or(0);
    let mut chain = ReadingChain::new(800);
    let o = chain.translate_selection(text, from, to, time_ms);
    HostReply::ok(json!({
        "text": o.text,
        "translated": o.translated,
        "hasTranslation": o.has_translation(),
        "degraded": o.degraded,
        "hint": o.hint,
        "pluginId": o.plugin_id,
        "time": o.time_ms,
        "attempts": o.attempts,
        "chain": chain.translation_provider_ids(),
        "originalOnly": o.degraded,
    }))
}

/// `read_chapter`：章节文本 → `tts_provider`，只订阅 `book:text_for_read`。
///
/// 入参 `{ text }`。空文本明确报错，不伪造朗读指令；本地引擎不可用时系统语音兜底。
pub fn read_chapter(args: &Value) -> HostReply {
    use crate::plugins::s8_reader::ReadingChain;
    let Some(text) = args.get("text").and_then(Value::as_str) else {
        return HostReply::err("read_chapter: text must be a string");
    };
    if text.trim().is_empty() {
        return HostReply::err("read_chapter: text is empty, nothing to read");
    }
    let time_ms = args.get("time_ms").and_then(Value::as_u64).unwrap_or(0);
    let mut chain = ReadingChain::new(800);
    let d = match chain.read_chapter(text, time_ms) {
        Some(d) => d,
        None => return HostReply::err("read_chapter: tts topic not subscribed"),
    };
    HostReply::ok(json!({
        "topic": d.topic,
        "text": d.text,
        "rate": d.rate,
        "pauseMs": d.pause_ms,
        "voice": d.voice,
        "engine": chain.tts().engine(),
        "pending": chain.tts().pending(),
        "pluginId": d.plugin_id,
        "time": d.time_ms,
    }))
}

// ---------------------------------------------------------------------------
// 直播源爬取（source_*）：内核层命令 = 纯配置 / 快照 / 标志 / 确认，零网络 I/O。
// 联网的两条（source_discover / source_refresh）由各壳 match 分支 + 注入 transport 实现。
// ---------------------------------------------------------------------------

use crate::plugins::source_iptv;

fn source_plugin_id(args: &Value) -> Result<String, String> {
    plugin_id_of(args)
}

/// 读原始配置 JSON 文本（不存在 → None）。
fn source_config_raw(plugin_id: &str) -> Result<Option<String>, String> {
    with_db(|db| db.plugin_config_load(plugin_id)).map(|row| row.map(|r| r.config))
}

/// 加载 `SourceConfig`：不存在 → 默认配置；旧版/缺字段 → 按默认补齐并 `migrated=true`。
/// 返回 `(config, found, migrated)`。
pub fn source_config_load(
    plugin_id: &str,
) -> Result<(source_iptv::SourceConfig, bool, bool), String> {
    let raw = source_config_raw(plugin_id)?;
    let Some(text) = raw else {
        return Ok((source_iptv::SourceConfig::default(), false, false));
    };
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("配置解析失败：{e}"))?;
    let (cfg, migrated) = source_iptv::parse_config_json(&v)?;
    Ok((cfg, true, migrated))
}

/// 保存 `SourceConfig`（内部用，不再重复校验：调用方已校验或只改了 health）。
pub fn source_config_store_raw(
    plugin_id: &str,
    cfg: &source_iptv::SourceConfig,
) -> Result<usize, String> {
    let text = source_iptv::config_to_json(cfg).to_string();
    if text.len() > source_iptv::CONFIG_MAX_BYTES {
        return Err(format!(
            "配置超过上限（{} > {} 字节）",
            text.len(),
            source_iptv::CONFIG_MAX_BYTES
        ));
    }
    let bytes = text.len();
    with_db(|db| db.plugin_config_save(plugin_id, &text, now_ms() as i64))?;
    Ok(bytes)
}

/// 启动刷新一次性消费标志：同一进程内只允许判定为真一次，避免前端多处挂载
/// （App 级 initSourceStore + SourceManager onMount）重复拉配置导致多次自动刷新。
static START_REFRESH_FIRED: AtomicBool = AtomicBool::new(false);

fn source_snapshot_path() -> std::path::PathBuf {
    crate::kernel::storage::data_dir()
        .join("snapshots")
        .join("source-last-good.m3u")
}

/// 原子写「好快照」（临时文件 + rename，master §6.1/§6.4）。只留最后一份。
pub fn source_snapshot_write(m3u: &str) -> Result<(), String> {
    let path = source_snapshot_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("创建快照目录失败：{e}"))?;
    }
    let tmp = path.with_extension("m3u.tmp");
    std::fs::write(&tmp, m3u.as_bytes()).map_err(|e| format!("写快照失败：{e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("替换快照失败：{e}"))?;
    Ok(())
}

pub fn source_snapshot_read() -> Result<String, String> {
    std::fs::read_to_string(source_snapshot_path()).map_err(|e| format!("读取快照失败：{e}"))
}

/// Relay 目录增量快照（R85）的落点：与「好快照」同目录、跟随 `data_dir`，不新造状态目录。
///
/// 为什么不塞进 `plugin_config`：那份配置有 32 KiB 上限（`CONFIG_MAX_BYTES`），
/// 800 频道的快照就有几十 KB，塞进去会让刷新后的配置保存直接失败。
fn source_catalog_memo_path() -> std::path::PathBuf {
    crate::kernel::storage::data_dir()
        .join("snapshots")
        .join("source-catalog.memo.json")
}

/// 读增量快照。**缺文件、坏文件一律当「没有快照」**：它是加速器，
/// 绝不能因为一份可丢弃的缓存读不出来，就让整次刷新失败。
pub fn source_catalog_memo_load() -> crate::plugins::catalog_sync::CatalogSnapshot {
    std::fs::read_to_string(source_catalog_memo_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// 原子写增量快照（先写 `.tmp` 再 rename，与好快照同一套做法）。
pub fn source_catalog_memo_save(
    snap: &crate::plugins::catalog_sync::CatalogSnapshot,
) -> Result<(), String> {
    let path = source_catalog_memo_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("创建快照目录失败：{e}"))?;
    }
    let text = serde_json::to_string(snap).map_err(|e| format!("序列化快照失败：{e}"))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text.as_bytes()).map_err(|e| format!("写快照失败：{e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("替换快照失败：{e}"))?;
    Ok(())
}

/// 刷新任务「未完成」标记（master §6.2）。刷新开始写、正常结束删；进程崩溃留下，
/// 下次启动由 `source_config_get` 回包 `pendingRefresh` 带给前端提示是否回滚。
/// 与好快照同目录，跟随 `data_dir`，不新造状态目录。
fn source_pending_path() -> std::path::PathBuf {
    crate::kernel::storage::data_dir()
        .join("snapshots")
        .join("source-refresh.pending")
}

/// 写/清未完成标记。失败只记日志、不影响刷新主流程（标记是可靠性辅助，非真值）。
pub fn source_pending_mark() {
    let path = source_pending_path();
    if let Some(dir) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(dir) {
            crate::elog!("[source] 写未完成标记失败（建目录）：{e}");
            return;
        }
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let body = format!("started_at={now}\n");
    if let Err(e) = std::fs::write(&path, body.as_bytes()) {
        crate::elog!("[source] 写未完成标记失败：{e}");
    }
}

pub fn source_pending_clear() {
    let path = source_pending_path();
    if path.exists() {
        if let Err(e) = std::fs::remove_file(&path) {
            crate::elog!("[source] 清未完成标记失败：{e}");
        }
    }
}

pub fn source_pending_exists() -> bool {
    source_pending_path().exists()
}

/// 设置暂停标志（`source_refresh_pause` / `source_refresh_resume` / 刷新开始前复位）。
pub fn source_set_paused(paused: bool) -> bool {
    source_iptv::PAUSED.store(paused, std::sync::atomic::Ordering::Relaxed);
    paused
}

pub fn source_is_paused() -> bool {
    source_iptv::PAUSED.load(std::sync::atomic::Ordering::Relaxed)
}

/// `source_config_get{pluginId}` → `{config, found, migrated, storage, ...}`
pub fn source_config_get(args: &Value) -> HostReply {
    let pid = match source_plugin_id(args) {
        Ok(v) => v,
        Err(e) => return HostReply::err(format!("source_config_get: {e}")),
    };
    match source_config_load(&pid) {
        Ok((cfg, found, migrated)) => {
            if migrated && found {
                // 旧版补齐后写回（不覆盖已有值：只补缺字段默认）。
                let _ = source_config_store_raw(&pid, &cfg);
            }
            let (kind, path, problem) = storage_status();
            // 启动刷新判定（master §11 五条规则）由后端算好交给前端，避免前端重算规则漂移。
            // 这是一次性提示：前端消费后调用 source_alert_ack{ackPending:true} 清标记防重复触发。
            let now_secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            // compare_exchange 保证只放行一次：首次为真返回 true 并置位，后续一律 false。
            let should_refresh = source_iptv::should_refresh_on_start(&cfg, now_secs)
                && !START_REFRESH_FIRED.swap(true, Ordering::SeqCst);
            let pending_refresh = source_pending_exists();
            HostReply::ok(json!({
                "pluginId": pid,
                "config": source_iptv::config_to_json(&cfg),
                "found": found,
                "migrated": migrated,
                "storage": kind,
                "path": path,
                "problem": problem,
                "shouldRefreshOnStart": should_refresh,
                "pendingRefresh": pending_refresh,
            }))
        }
        Err(e) => HostReply::err_code("E_SOURCE_CONFIG", format!("source_config_get: {e}")),
    }
}

/// `source_config_set{pluginId, config}` → 校验（正则/上限）后只写，不拉取。
pub fn source_config_set(args: &Value) -> HostReply {
    let pid = match source_plugin_id(args) {
        Ok(v) => v,
        Err(e) => return HostReply::err(format!("source_config_set: {e}")),
    };
    let Some(cfgv) = args.get("config") else {
        return HostReply::err_code("E_SOURCE_CONFIG", "source_config_set: 缺少 config");
    };
    if !cfgv.is_object() {
        return HostReply::err_code("E_SOURCE_CONFIG", "source_config_set: config 必须是对象");
    }
    let (mut cfg, _) = match source_iptv::parse_config_json(cfgv) {
        Ok(v) => v,
        Err(e) => return HostReply::err_code("E_SOURCE_CONFIG", format!("source_config_set: {e}")),
    };
    cfg.version = source_iptv::CONFIG_VERSION;
    let (text, bytes) = match source_iptv::validate_and_serialize(&cfg) {
        Ok(v) => v,
        Err(e) => return HostReply::err_code("E_SOURCE_CONFIG", format!("source_config_set: {e}")),
    };
    match with_db(|db| db.plugin_config_save(&pid, &text, now_ms() as i64)) {
        Ok(()) => {
            let (kind, path, problem) = storage_status();
            HostReply::ok(json!({
                "pluginId": pid,
                "saved": true,
                "bytes": bytes,
                "storage": kind,
                "path": path,
                "problem": problem,
            }))
        }
        Err(e) => HostReply::err(format!("source_config_set: {e}")),
    }
}

/// `source_candidate_dismiss{pluginId, url}` → 写 dismissed，发现时跳过（二次确认在前端）。
pub fn source_candidate_dismiss(args: &Value) -> HostReply {
    let pid = match source_plugin_id(args) {
        Ok(v) => v,
        Err(e) => return HostReply::err(format!("source_candidate_dismiss: {e}")),
    };
    let Some(url) = args
        .get("url")
        .and_then(Value::as_str)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    else {
        return HostReply::err_code("E_SOURCE_CONFIG", "source_candidate_dismiss: 缺少 url");
    };
    let (mut cfg, _, _) = match source_config_load(&pid) {
        Ok(v) => v,
        Err(e) => return HostReply::err(format!("source_candidate_dismiss: {e}")),
    };
    source_iptv::dismiss_url(&mut cfg, url);
    match source_config_store_raw(&pid, &cfg) {
        Ok(_) => {
            HostReply::ok(json!({ "dismissed": true, "url": source_iptv::normalize_url(url) }))
        }
        Err(e) => HostReply::err(format!("source_candidate_dismiss: {e}")),
    }
}

/// `source_rollback{pluginId}` → 读好快照 → `playlist::from_bytes` → 返回 Playlist。
pub fn source_rollback(args: &Value) -> HostReply {
    let _pid = match source_plugin_id(args) {
        Ok(v) => v,
        Err(e) => return HostReply::err(format!("source_rollback: {e}")),
    };
    let text = match source_snapshot_read() {
        Ok(t) => t,
        Err(e) => {
            return HostReply::err_code("E_SOURCE_NO_SNAPSHOT", format!("source_rollback: {e}"))
        }
    };
    match crate::shell::playlist::from_bytes("source:snapshot", text.as_bytes()) {
        Ok(pl) => HostReply::ok(pl.to_json()),
        Err(e) => HostReply::err_code("E_SOURCE_PARSE", format!("source_rollback: {e}")),
    }
}

/// `source_refresh_pause` / `source_refresh_resume{pluginId}` → `{paused}`。
pub fn source_refresh_pause(args: &Value) -> HostReply {
    let _pid = match source_plugin_id(args) {
        Ok(v) => v,
        Err(e) => return HostReply::err(format!("source_refresh_pause: {e}")),
    };
    HostReply::ok(json!({ "paused": source_set_paused(true) }))
}

pub fn source_refresh_resume(args: &Value) -> HostReply {
    let _pid = match source_plugin_id(args) {
        Ok(v) => v,
        Err(e) => return HostReply::err(format!("source_refresh_resume: {e}")),
    };
    HostReply::ok(json!({ "paused": source_set_paused(false) }))
}

/// `source_alert_ack{pluginId, sourceId?}` → 清 `health[].notified` 并落盘 → `{notified:0}`。
pub fn source_alert_ack(args: &Value) -> HostReply {
    let pid = match source_plugin_id(args) {
        Ok(v) => v,
        Err(e) => return HostReply::err(format!("source_alert_ack: {e}")),
    };
    let source_id = args.get("sourceId").and_then(Value::as_str);
    let (mut cfg, _, _) = match source_config_load(&pid) {
        Ok(v) => v,
        Err(e) => return HostReply::err(format!("source_alert_ack: {e}")),
    };
    let cleared = source_iptv::clear_notified(&mut cfg, source_id);
    if let Err(e) = source_config_store_raw(&pid, &cfg) {
        return HostReply::err(format!("source_alert_ack: {e}"));
    }
    // 启动刷新 / 崩溃恢复提示是一次性事件：前端消费后带 ackPending 清标记，
    // 避免下次 config_get 再报同一条。刷新流程本身也会 mark/clear 覆盖它。
    let ack_pending = args
        .get("ackPending")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if ack_pending {
        source_pending_clear();
    }
    HostReply::ok(json!({ "notified": 0, "cleared": cleared, "pendingCleared": ack_pending }))
}

/// 共享命令分发。返回 `None` 表示「这条不归我管」，由壳自己处理。
///
/// 用 `Option` 而不是 `Err`：`play_open` 不是错误，只是平台相关。
pub fn dispatch_shared(shell: HostShell, name: &str, args: &Value) -> Option<HostReply> {
    match name {
        "host_info" => Some(HostReply::ok(host_info(shell))),
        "plugin_scan_all" => Some(plugin_scan_all()),
        "slots_resolve" => Some(slots_resolve(args)),
        "set_hit_regions" => Some(set_hit_regions(args)),
        "ping" => Some(HostReply::ok(json!("pong"))),
        "settings_get" => Some(settings_get(args)),
        "settings_set" => Some(settings_set(args)),
        "ai_usage_get" => Some(ai_usage_get(args)),
        "ai_usage_consume" => Some(ai_usage_consume(args)),
        "plugin_config_get" => Some(plugin_config_get(args)),
        "plugin_config_set" => Some(plugin_config_set(args)),
        "plugin_config_list" => Some(plugin_config_list(args)),
        "plugin_config_delete" => Some(plugin_config_delete(args)),
        "plugin_config_export" => Some(plugin_config_export(args)),
        "plugin_config_import" => Some(plugin_config_import(args)),
        "translation_cache_put" => Some(translation_cache_put(args)),
        "translation_cache_list" => Some(translation_cache_list(args)),
        "translation_cache_delete" => Some(translation_cache_delete(args)),
        "translation_cache_clear" => Some(translation_cache_clear(args)),
        "translation_cache_trim" => Some(translation_cache_trim(args)),
        "plugin_set_enabled" => Some(plugin_set_enabled(args)),
        "plugin_repo_list" => Some(plugin_repo_list()),
        "plugin_install_inspect" => Some(plugin_install_inspect(args)),
        "plugin_install_commit" => Some(plugin_install_commit(args)),
        "plugin_uninstall" => Some(plugin_uninstall(args)),
        "input_key" => Some(input_key(args)),
        "input_commit" => Some(input_commit(args)),
        "input_state" => Some(input_state(args)),
        "epg_import" => Some(epg_import(args)),
        "epg_clear" => Some(epg_clear(args)),
        "epg_query" => Some(epg_query(args)),
        "epg_channels" => Some(epg_channels(args)),
        "m3u_import" => Some(m3u_import(args)),
        "local_scan" => Some(local_scan(args)),
        "subtitle_query" => Some(subtitle_query(args)),
        "book_open" => Some(book_open(args)),
        "book_chapter" => Some(book_chapter(args)),
        "book_progress_recent" => Some(book_progress_recent(args)),
        "chrono_intent_due" => Some(chrono_intent_due(args)),
        "audio_session_recent" => Some(audio_session_recent(args)),
        "watch_progress_save" => Some(watch_progress_save(args)),
        "watch_history_recent" => Some(watch_history_recent(args)),
        "watch_history_remove" => Some(watch_history_remove(args)),
        "translate_selection" => Some(translate_selection(args)),
        "read_chapter" => Some(read_chapter(args)),
        "source_config_get" => Some(source_config_get(args)),
        "source_config_set" => Some(source_config_set(args)),
        "source_candidate_dismiss" => Some(source_candidate_dismiss(args)),
        "source_rollback" => Some(source_rollback(args)),
        "source_refresh_pause" => Some(source_refresh_pause(args)),
        "source_refresh_resume" => Some(source_refresh_resume(args)),
        "source_alert_ack" => Some(source_alert_ack(args)),
        _ => None,
    }
}

/// 只处理共享命令的分发器，给尚未接入播放的壳用。
///
/// 两种「不是 ok」必须回不同的文案：
/// - `play_open`：命令存在，但本壳没有视频面 → 明确说未实现；
/// - 其它：命令根本不存在 → 把名字带回去。
///
/// 早先两者都回一个 `"unsupported"`，双宿主矩阵 diff 时无法区分「命令名拼错」
/// 和「壳缺这个能力」——那种门禁只会让人反复猜。
pub fn dispatch_or_unsupported(shell: HostShell, name: &str, args: &Value) -> HostReply {
    if let Some(reply) = dispatch_shared(shell, name, args) {
        return reply;
    }
    if name == PLAY_COMMAND {
        HostReply::err("play_open is not implemented by this shell")
    } else if name == "native_menu" || name == "set_subtitle" {
        HostReply::err(format!("{name} is not implemented by this shell"))
    } else {
        HostReply::err(format!("unknown command: {name}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ai_usage_day_enforces_cap_splits_by_task_and_host_and_rolls_over() {
        let mut day = AiUsageDay::new("2026-12-23");
        assert_eq!(day.cap, AI_USAGE_CAP);
        for _ in 0..AI_USAGE_CAP {
            assert!(day.consume("ai_aux", "api.siliconflow.cn"));
        }
        assert_eq!(day.requests, AI_USAGE_CAP);
        assert_eq!(day.by_task["ai_aux"], AI_USAGE_CAP);
        assert_eq!(day.by_host["api.siliconflow.cn"], AI_USAGE_CAP);
        let saved = day.to_value();
        assert!(!day.consume("mt", "api.siliconflow.cn"), "超限必须拦截");
        assert_eq!(day.blocked, 1);
        assert_eq!(day.requests, AI_USAGE_CAP, "拦截不计入 requests");
        assert_eq!(day.by_task.get("mt"), None, "拦截不计入 byTask");

        // 跨日切键：新日期回零值，旧账不串。
        let mut next = AiUsageDay::from_value("2026-12-24", Some(&saved));
        assert_eq!(next.date, "2026-12-24");
        assert_eq!(next.requests, 0);
        assert_eq!(next.blocked, 0);
        assert!(next.consume("mt", "api.siliconflow.cn"));
        // 坏值 / 非当日账一律回零值默认，不猜。
        let bad = AiUsageDay::from_value("2026-12-25", Some(&json!({"date": "2026-12-23", "requests": 99})));
        assert_eq!(bad.requests, 0);
        assert_eq!(bad.cap, AI_USAGE_CAP);
    }

    #[test]
    fn utc_day_string_handles_epoch_and_day_boundary() {
        assert_eq!(utc_day_string(0), "1970-01-01");
        assert_eq!(utc_day_string(86_399), "1970-01-01");
        assert_eq!(utc_day_string(86_400), "1970-01-02");
        assert_eq!(utc_day_string(1_797_984_000), "2026-12-23");
    }

    #[test]
    fn ai_usage_commands_are_shared_and_read_only_get_has_no_side_effect() {
        assert!(SHARED_COMMANDS.contains(&"ai_usage_get"));
        assert!(SHARED_COMMANDS.contains(&"ai_usage_consume"));
        let r = ai_usage_get(&json!({}));
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(r.result["cap"], AI_USAGE_CAP);
        assert!(r.result["requests"].is_u64());
        assert!(r.result["blocked"].is_u64());
        assert_eq!(r.result["date"], local_day_string());
    }

    #[test]
    fn platform_strings_match_the_ts_union() {
        // 与 src/lib/bridge/types.ts 的 Platform 逐字对应，改一处必须改两处。
        assert_eq!(HostShell::LinuxWebKit.platform(), "linux-webkit");
        assert_eq!(HostShell::LinuxQt6.platform(), "linux-qt");
        assert_eq!(HostShell::WindowsTauri.platform(), "windows-tauri");
    }

    #[test]
    fn shell_parse_is_exact() {
        assert_eq!(HostShell::parse("linux-qt"), Some(HostShell::LinuxQt6));
        assert_eq!(HostShell::parse("Linux-Qt"), None, "大小写不能放宽");
        assert_eq!(HostShell::parse("linux_qt"), None, "分隔符不能放宽");
    }

    #[test]
    fn host_info_is_distinct_per_shell() {
        let a = host_info(HostShell::LinuxWebKit);
        let b = host_info(HostShell::LinuxQt6);
        let c = host_info(HostShell::WindowsTauri);
        assert_eq!(a["platform"], "linux-webkit");
        assert_eq!(b["platform"], "linux-qt");
        assert_eq!(c["platform"], "windows-tauri");
        assert_eq!(a["svelte"], "5");
        assert_ne!(a["platform"], b["platform"]);
    }

    #[test]
    fn slots_resolve_is_shared_and_reads_core_mpv_control_actions() {
        // 命令必须进共享表：前端控制条在三壳上共用同一份 bundle。
        assert!(SHARED_COMMANDS.contains(&"slots_resolve"));

        // core.mpv 的 manifest 声明了 `control_action`，所以这里**不能**是空数组。
        // 这条正是「插槽机制是否真的活着」的判据：manifest 写了、容器收了、桥能吐出来。
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "slots_resolve",
            &json!({ "slot": "control_action", "ctx": { "platform": "linux" } }),
        )
        .unwrap();
        assert!(r.ok, "{:?}", r.error);
        let items = r.result["items"].as_array().expect("items 必须是数组");
        assert!(
            !items.is_empty(),
            "core.mpv 声明了 control_action，解析结果不该为空"
        );
        assert!(
            items
                .iter()
                .any(|i| i["plugin_id"] == "com.fluxhub.core.mpv"),
            "结果里必须能找到 core.mpv 的贡献：{}",
            r.result
        );
        // 前端要靠这个字段找组件/查归属，缺了就是契约断了。
        for i in items {
            assert!(
                i.get("key").and_then(Value::as_str).is_some(),
                "缺 key: {i}"
            );
            assert!(
                i.get("pinned").and_then(Value::as_bool).is_some(),
                "缺 pinned: {i}"
            );
        }

        // view 槽也有贡献（core.list-single 声明了 `view`）。
        let v = dispatch_shared(
            HostShell::LinuxWebKit,
            "slots_resolve",
            &json!({ "slot": "view" }),
        )
        .unwrap();
        assert!(v.ok, "{:?}", v.error);
        assert!(
            !v.result["items"].as_array().unwrap().is_empty(),
            "view 槽不该为空"
        );
    }

    #[test]
    fn slots_resolve_rejects_unknown_or_missing_slot() {
        // 拼错立刻报错，不返回空数组——空数组会让前端静默渲染成空控制条。
        let bad = dispatch_shared(
            HostShell::LinuxWebKit,
            "slots_resolve",
            &json!({ "slot": "control_actoin" }),
        )
        .unwrap();
        assert!(!bad.ok);
        assert!(bad.error.unwrap_or_default().contains("unknown slot"));

        let missing = dispatch_shared(HostShell::LinuxWebKit, "slots_resolve", &json!({})).unwrap();
        assert!(!missing.ok);
        assert!(missing.error.unwrap_or_default().contains("required"));
    }

    #[test]
    fn s11_playlist_import_is_a_shared_command() {
        // 碰全局注册表（m3u_admission）：与其它改启用集的测试串行。
        let _global = crate::kernel::storage::test_env::lock();
        // 命令名必须进共享表：否则 Qt6/Windows 壳会回 unknown command，
        // 而前端「播放列表」视图在三壳上是同一份 bundle。
        assert!(SHARED_COMMANDS.contains(&"m3u_import"));
        // 参数缺失 → 明确报错，不是静默返回空列表。
        let r = dispatch_shared(HostShell::LinuxWebKit, "m3u_import", &json!({})).unwrap();
        assert!(!r.ok);
        assert!(r.error.unwrap_or_default().contains("path"));

        let mut f = std::env::temp_dir();
        f.push(format!("fluxhub-hostapi-m3u-{}.m3u", std::process::id()));
        std::fs::write(
            &f,
            "#EXTM3U\n#EXTINF:-1 group-title=\"央视\",CCTV-1 综合\nhttp://example.com/1.m3u8\n",
        )
        .unwrap();
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "m3u_import",
            &json!({ "path": f.to_string_lossy() }),
        )
        .unwrap();
        let _ = std::fs::remove_file(&f);
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(r.result["count"], 1, "{}", r.result);
        assert_eq!(r.result["items"][0]["title"], "CCTV-1 综合");
        assert_eq!(r.result["groups"][0]["name"], "央视");

        // 拖拽通路：一份列表编码成 base64（FileReader.readAsDataURL 的形态），
        // 走 base64+fileName 入参应解析出条目，且 path 回显为文件名。
        let b64 = "I0VYVE0zVQojRVhUSU5GOi0xIGdyb3VwLXRpdGxlPSJDQ1RWIixDQ1RWLTEKaHR0cDovL2V4YW1wbGUuY29tLzEubTN1OAo=";
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "m3u_import",
            &json!({ "base64": b64, "fileName": "拖拽.m3u" }),
        )
        .unwrap();
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(r.result["count"], 1, "{}", r.result);
        assert_eq!(r.result["path"], "拖拽.m3u");
        assert_eq!(r.result["items"][0]["title"], "CCTV-1");
        assert_eq!(r.result["groups"][0]["name"], "CCTV");

        // 非法 base64 / 空内容都要报错，不能静默当空列表。
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "m3u_import",
            &json!({ "base64": "@@@", "fileName": "x.m3u" }),
        )
        .unwrap();
        assert!(!r.ok && r.error.unwrap_or_default().contains("base64"));
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "m3u_import",
            &json!({ "base64": "", "fileName": "x.m3u" }),
        )
        .unwrap();
        assert!(!r.ok && r.error.unwrap_or_default().contains("为空"));
    }

    /// 停用 M3U 解析器后，宿主必须在 `m3u_import` 入口拒绝解析（与播放准入同源），
    /// 重新启用后恢复；前端因此能给出宿主原文 + 去启用路径，而不是照常导入。
    #[test]
    fn m3u_import_rejects_when_parser_plugin_disabled() {
        let _global = crate::kernel::storage::test_env::lock();
        let key = "FLUXHUB_DATA_DIR";
        let prev = std::env::var_os(key);
        let dir =
            std::env::temp_dir().join(format!("fluxhub-m3u-admission-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::env::set_var(key, &dir);
        storage_shutdown();
        assert!(storage_init().is_ok());

        let mut f = std::env::temp_dir();
        f.push(format!("fluxhub-m3u-guard-{}.m3u", std::process::id()));
        std::fs::write(
            &f,
            "#EXTM3U\n#EXTINF:-1 group-title=\"央视\",CCTV-1 综合\nhttp://example.com/1.m3u8\n",
        )
        .unwrap();

        // 默认启用：正常导入。
        let ok = dispatch_shared(
            HostShell::LinuxWebKit,
            "m3u_import",
            &json!({ "path": f.to_string_lossy() }),
        )
        .unwrap();
        assert!(ok.ok, "默认应准入：{:?}", ok.error);
        assert_eq!(ok.result["count"], 1, "{}", ok.result);

        // 停用 core.m3u → 同一个文件也必须拒绝，理由是宿主原文（带恢复路径）。
        let off = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_set_enabled",
            &json!({ "pluginId": "com.fluxhub.core.m3u", "enabled": false }),
        )
        .unwrap();
        assert!(off.ok, "{:?}", off.error);
        let rej = dispatch_shared(
            HostShell::LinuxWebKit,
            "m3u_import",
            &json!({ "path": f.to_string_lossy() }),
        )
        .unwrap();
        assert!(!rej.ok, "停用解析器后 m3u_import 不得放行");
        let msg = rej.error.unwrap_or_default();
        assert!(msg.contains("M3U 解析器已停用"), "应返回宿主原文：{msg}");
        assert!(msg.contains("重新启用"), "要告诉用户去哪恢复：{msg}");

        // 重新启用 → 恢复导入。
        let on = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_set_enabled",
            &json!({ "pluginId": "com.fluxhub.core.m3u", "enabled": true }),
        )
        .unwrap();
        assert!(on.ok, "{:?}", on.error);
        let back = dispatch_shared(
            HostShell::LinuxWebKit,
            "m3u_import",
            &json!({ "path": f.to_string_lossy() }),
        )
        .unwrap();
        assert!(back.ok, "重新启用后应可导入：{:?}", back.error);

        let _ = std::fs::remove_file(&f);
        storage_shutdown();
        match prev {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn s6_epg_commands_import_query_and_replace() {
        // 这条会走到全局库单例（`ensure_db`），和 capi 的 init/shutdown 测试争同一个
        // 进程级状态：不加锁就会偶发「关库后又被别人建回来」。见 `test_env` 的说明。
        let _global = crate::kernel::storage::test_env::lock();
        use crate::plugins::epg_xmltv::parse_xmltv_time;
        let xml = r#"<tv>
<channel id="c1"><display-name>频道一</display-name></channel>
<programme start="20261208120000 +0800" stop="20261208130000 +0800" channel="c1"><title>午间</title></programme>
<programme start="20261208233000 +0800" stop="20261209010000 +0800" channel="c1"><title>夜场</title></programme>
</tv>"#;
        let day = parse_xmltv_time("20261208000000 +0800").unwrap();

        // 未导入时查询返回空，不是报错。
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "epg_query",
            &json!({ "day_start_ms": day }),
        )
        .unwrap();
        assert!(r.ok);
        assert_eq!(r.result["programmes"].as_array().unwrap().len(), 0);

        let r =
            dispatch_shared(HostShell::LinuxWebKit, "epg_import", &json!({ "xml": xml })).unwrap();
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(r.result["parsed"], 2);
        assert_eq!(r.result["stored"], 2);

        let r = dispatch_shared(HostShell::LinuxWebKit, "epg_channels", &json!({})).unwrap();
        assert_eq!(r.result["channels"].as_array().unwrap().len(), 1);

        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "epg_query",
            &json!({ "day_start_ms": day }),
        )
        .unwrap();
        let items = r.result["programmes"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["title"], "午间");
        assert_eq!(items[1]["title"], "夜场");
        assert_eq!(items[1]["continues_next"], true, "跨零点节目必须打续播标记");

        // 全量替换：新 XMLTV 只有一条，旧节目不能残留。
        let xml2 = r#"<tv><channel id="c2"><display-name>频道二</display-name></channel>
<programme start="20261208100000 +0800" stop="20261208110000 +0800" channel="c2"><title>新节目</title></programme></tv>"#;
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "epg_import",
            &json!({ "xml": xml2 }),
        )
        .unwrap();
        assert_eq!(r.result["stored"], 1);
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "epg_query",
            &json!({ "day_start_ms": day }),
        )
        .unwrap();
        let items = r.result["programmes"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["channel_id"], "c2");
    }

    #[test]
    fn s6_epg_clear_removes_channels_and_programmes() {
        let _global = crate::kernel::storage::test_env::lock();
        use crate::plugins::epg_xmltv::parse_xmltv_time;
        let xml = r#"<tv><channel id="c1"><display-name>频道一</display-name></channel>
<programme start="20261208120000 +0800" stop="20261208130000 +0800" channel="c1"><title>午间</title></programme></tv>"#;
        let day = parse_xmltv_time("20261208000000 +0800").unwrap();
        let r =
            dispatch_shared(HostShell::LinuxWebKit, "epg_import", &json!({ "xml": xml })).unwrap();
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(
            dispatch_shared(HostShell::LinuxWebKit, "epg_channels", &json!({}))
                .unwrap()
                .result["channels"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        let r = dispatch_shared(HostShell::LinuxWebKit, "epg_clear", &json!({})).unwrap();
        assert!(r.ok, "{:?}", r.error);
        assert!(r.result["deleted"].as_u64().unwrap() >= 1);
        assert_eq!(
            dispatch_shared(HostShell::LinuxWebKit, "epg_channels", &json!({}))
                .unwrap()
                .result["channels"]
                .as_array()
                .unwrap()
                .len(),
            0,
            "清空后频道不能留在内存投影里"
        );
        assert_eq!(
            dispatch_shared(
                HostShell::LinuxWebKit,
                "epg_query",
                &json!({ "day_start_ms": day })
            )
            .unwrap()
            .result["programmes"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        assert_eq!(
            dispatch_shared(HostShell::LinuxWebKit, "epg_clear", &json!({}))
                .unwrap()
                .result["deleted"]
                .as_u64()
                .unwrap(),
            0,
            "重复清空应幂等"
        );
    }

    #[test]
    fn s6_epg_import_rejects_missing_xml() {
        let r = dispatch_shared(HostShell::LinuxWebKit, "epg_import", &json!({})).unwrap();
        assert!(!r.ok);
        assert!(r.error.unwrap().contains("xml"));
        let r = dispatch_shared(HostShell::LinuxWebKit, "epg_query", &json!({})).unwrap();
        assert!(!r.ok);
        assert!(r.error.unwrap().contains("day_start_ms"));
    }

    #[test]
    fn s6_epg_import_accepts_gzip_base64_and_path() {
        let _global = crate::kernel::storage::test_env::lock();
        use crate::plugins::epg_xmltv::parse_xmltv_time;
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;

        let xml = r#"<tv><channel id="g1"><display-name>压缩频道</display-name></channel>
<programme start="20261208120000 +0800" stop="20261208130000 +0800" channel="g1"><title>压缩节目</title></programme></tv>"#;
        let day = parse_xmltv_time("20261208000000 +0800").unwrap();

        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(xml.as_bytes()).unwrap();
        let gz = enc.finish().unwrap();

        // base64 + fileName（WebView2 选文件 / 拖拽只能给字节）
        let b64 = b64_encode(&gz);
        let r = dispatch_shared(
            HostShell::WindowsTauri,
            "epg_import",
            &json!({ "base64": b64, "fileName": "e1.xml.gz" }),
        )
        .unwrap();
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(r.result["stored"], 1);
        assert_eq!(r.result["channels"], 1);

        // path（宿主读盘，gz 自动解压）
        let dir = std::env::temp_dir().join(format!("fluxhub-epg-bytes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("e1.xml.gz");
        std::fs::write(&f, &gz).unwrap();
        let r = dispatch_shared(
            HostShell::WindowsTauri,
            "epg_import",
            &json!({ "path": f.to_string_lossy() }),
        )
        .unwrap();
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(r.result["stored"], 1);
        std::fs::remove_dir_all(&dir).ok();

        let r = dispatch_shared(
            HostShell::WindowsTauri,
            "epg_query",
            &json!({ "day_start_ms": day }),
        )
        .unwrap();
        assert_eq!(r.result["programmes"][0]["title"], "压缩节目");

        // 不是 gzip 的坏数据：按文本走，解析不到节目但不崩，也不谎报导入。
        let r = epg_import_bytes(b"not xml at all", "bad.xml");
        assert!(
            r.ok,
            "非 XML 文本应走原有解析（0 条）而不是解压报错：{:?}",
            r.error
        );
        assert_eq!(r.result["stored"], 0);

        // 截断的 gzip：必须明确报解压失败。
        let r = epg_import_bytes(&gz[..gz.len() / 2], "cut.xml.gz");
        assert!(!r.ok, "截断的 gzip 不能当成功");

        // GBK 编码的 XMLTV：UTF-8 非法时回退 GB18030。
        let gbk: &[u8] = &[0xC6, 0xB5, 0xB5, 0xC0];
        assert_eq!(decode_epg_text(gbk), "频道");
        let bom = [&[0xEF, 0xBB, 0xBF][..], b"<tv/>"].concat();
        assert_eq!(decode_epg_text(&bom), "<tv/>");
    }

    #[test]
    fn unknown_command_names_itself() {
        let r = dispatch_or_unsupported(HostShell::LinuxQt6, "nope", &json!({}));
        assert!(!r.ok);
        let err = r.error.unwrap();
        assert_eq!(err, "unknown command: nope");
        assert!(
            !err.contains("play_open"),
            "未知命令不能和「播放未实现」混成同一句话，否则矩阵 diff 没信息"
        );
    }

    #[test]
    fn play_open_is_not_silently_shared() {
        let r = dispatch_or_unsupported(HostShell::WindowsTauri, PLAY_COMMAND, &json!({}));
        assert!(!r.ok);
        assert!(
            r.error.unwrap().contains("play_open"),
            "必须说清是播放未实现，不是命令不存在"
        );
    }

    #[test]
    fn hit_regions_validates_shape() {
        let bad = set_hit_regions(&json!({}));
        assert!(!bad.ok);
        let bad2 = set_hit_regions(&json!({ "regions": [{ "id": "a", "rect": { "x": 0 } }] }));
        assert!(!bad2.ok, "缺字段不能当通过");
        let good = set_hit_regions(&json!({
            "regions": [{ "id": "a", "rect": { "x": 0, "y": 0, "width": 10, "height": 10 }, "passthrough": false }]
        }));
        assert!(good.ok);
        assert_eq!(good.result["accepted"], 1);
        assert_eq!(good.result["applied"], false, "共享兜底没做穿透就不能报已应用");
        assert_eq!(good.result["input_capture"], "webview");
    }

    #[test]
    fn subtitle_track_args_builds_player_track_command_and_rejects_bad_index() {
        let cmd = subtitle_track_args(&json!({ "index": 3 })).unwrap();
        assert_eq!(cmd, json!({ "action": "track", "kind": "sub", "id": 3 }));
        let off = subtitle_track_args(&json!({ "index": 0 })).unwrap();
        assert_eq!(off["id"], 0);
        assert!(subtitle_track_args(&json!({})).is_err());
        assert!(subtitle_track_args(&json!({ "index": "2" })).is_err());
        assert!(subtitle_track_args(&json!({ "index": -1 })).is_err());
    }

    #[test]
    fn shell_specific_player_commands_are_explicitly_unsupported_on_qt() {
        for name in ["native_menu", "set_subtitle"] {
            let r = dispatch_or_unsupported(HostShell::LinuxQt6, name, &json!({}));
            assert!(!r.ok);
            assert!(
                r.error.unwrap().contains(name),
                "必须明说是该壳未实现而不是命令不存在"
            );
        }
    }

    #[test]
    fn reply_round_trips_through_json() {
        let r = HostReply::ok(json!({ "a": 1 }));
        let back = HostReply::from_json(&r.to_json()).expect("round trip");
        assert_eq!(back, r);
        assert!(
            HostReply::from_json(&json!({ "result": 1 })).is_none(),
            "缺 ok 视为畸形"
        );
    }

    // ---- S8-C 四个共享命令：纯函数行为 / 不伪造 / 独立域 ----
    #[test]
    fn s8_book_open_returns_card_catalog_and_isolated_progress_domain() {
        let r = book_open(&json!({ "book_id": "local-shanju" })).result;
        assert_eq!(r["book"]["title"], "山居笔记");
        assert_eq!(r["catalog"].as_array().unwrap().len(), 2);
        assert_eq!(r["source"], "local_file");
        assert_eq!(r["progressTable"], "book_progress");
        assert_ne!(r["progressDomain"], "history", "阅读进度域不能是播放历史");
        assert_eq!(r["theme"], "warm", "阅读主题暖色，与播放主题独立记忆");
        // 缺书明确报错，不伪造书卡
        let bad = book_open(&json!({ "book_id": "ghost" }));
        assert!(!bad.ok);
        assert!(bad.error.unwrap().contains("book not found"));
    }

    #[test]
    fn s8_book_chapter_renders_and_reports_missing_chapter() {
        let r =
            book_chapter(&json!({ "book_id": "local-shanju", "chapter_id": "ch-1", "offset": 42 }))
                .result;
        assert_eq!(r["rendererId"], "com.acme.renderer.plain");
        assert!(r["blocks"].as_array().unwrap().len() > 1);
        assert_eq!(r["blocks"][0]["kind"], "heading");
        assert_eq!(r["progress"]["offset"], 42);
        assert_eq!(r["ttsTopic"], "book:text_for_read");
        // 换渲染器：同一章结构一致、仅 rendererId 变化
        let rich = book_chapter(
            &json!({ "book_id": "local-shanju", "chapter_id": "ch-1", "renderer": "epub-rich" }),
        )
        .result;
        assert_eq!(rich["rendererId"], "com.acme.renderer.epub-rich");
        assert_eq!(rich["count"], r["count"]);
        // 漫画源：图片页序列，不伪造文字段落
        let comic =
            book_chapter(&json!({ "book_id": "comic-xinghai", "chapter_id": "ch-1" })).result;
        assert!(comic["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["kind"] == "image"));
        // 缺章节 / 未知渲染器明确报错
        assert!(!book_chapter(&json!({ "book_id": "local-shanju", "chapter_id": "ch-999" })).ok);
        assert!(
            !book_chapter(
                &json!({ "book_id": "local-shanju", "chapter_id": "ch-1", "renderer": "nope" })
            )
            .ok
        );
    }

    // ---- P3a / P3b：阅读进度跨书查询、意图到期提醒、播放会话落盘 ----
    #[test]
    fn p3_book_progress_recent_shape_and_chapter_persist_isolated() {
        let _global = crate::kernel::storage::test_env::lock();
        let r = book_progress_recent(&json!({ "limit": 8 }));
        assert!(r.ok, "book_progress_recent 必须只读成功: {:?}", r.error);
        assert_eq!(r.result["table"], "book_progress");
        assert!(r.result["items"].is_array());
        assert!(
            book_progress_recent(&json!({ "limit": 999 })).ok,
            "limit 越界钳制而不是报错"
        );
        // book_chapter 带 offset：落 book_progress 独立表并回显 persisted=true
        let ch = book_chapter(
            &json!({ "book_id": "local-shanju", "chapter_id": "ch-2", "offset": 17 }),
        );
        assert!(ch.ok);
        assert_eq!(ch.result["progress"]["offset"], 17);
        assert_eq!(ch.result["progress"]["persisted"], true);
        // 新写的行出现在跨书最近阅读里，书名来自 book_open 同源书卡（不猜书名）
        let recent = book_progress_recent(&json!({ "limit": 20 })).result;
        let hit = recent["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|it| it["bookId"] == "local-shanju" && it["chapterId"] == "ch-2")
            .expect("刚写入的阅读进度必须出现在跨书最近列表");
        assert_eq!(hit["title"], "山居笔记");
        assert_eq!(hit["offset"], 17);
        // 只读：重复查询不改写进度
        let again = book_progress_recent(&json!({ "limit": 20 })).result;
        let same = again["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|it| it["bookId"] == "local-shanju" && it["chapterId"] == "ch-2")
            .unwrap();
        assert_eq!(same["offset"], 17);
        assert_eq!(same["updatedAt"], hit["updatedAt"]);
    }

    #[test]
    fn p3_chrono_intent_due_validates_payload_without_side_effects() {
        let ok = chrono_intent_due(&json!({
            "id": "i-1", "time_ms": 1_700_000_000_000i64,
            "action": "观看：晚间新闻", "count": 3, "at": 1_700_000_000_500i64
        }));
        assert!(ok.ok);
        assert_eq!(ok.result["dispatched"], true);
        assert_eq!(ok.result["payload"]["id"], "i-1");
        assert_eq!(ok.result["payload"]["action"], "观看：晚间新闻");
        assert_eq!(ok.result["payload"]["count"], 3);
        assert!(!chrono_intent_due(&json!({ "time_ms": 1 })).ok, "缺 id 明确报错");
        assert!(
            !chrono_intent_due(&json!({ "id": "i-1", "time_ms": 0 })).ok,
            "time_ms 必须为正"
        );
        let blank = chrono_intent_due(&json!({ "id": "i-2", "time_ms": 5, "action": "  " })).result;
        assert_eq!(blank["payload"]["action"], "安排", "空动作回落占位文案");
    }

    #[test]
    fn p3_audio_session_begin_end_recent_and_close_stale() {
        let _global = crate::kernel::storage::test_env::lock();
        let base = 9_100_000_000_000i64;
        audio_session_begin(json!({
            "id": "test-sess-a", "title": "电台 A", "url": "http://example.invalid/a.m3u8",
            "startedAt": base, "endedAt": Value::Null, "kind": "live"
        }))
        .unwrap();
        audio_session_begin(json!({
            "id": "test-sess-b", "title": "测试曲", "url": "file:///a.mp3",
            "startedAt": base + 1000, "endedAt": Value::Null, "kind": "audio"
        }))
        .unwrap();
        let r = audio_session_recent(&json!({ "limit": 50 }));
        assert!(r.ok);
        assert_eq!(r.result["ns"], "audio_session");
        let items = r.result["items"].as_array().unwrap();
        let a = items.iter().find(|x| x["id"] == "test-sess-a").unwrap();
        assert_eq!(a["endedAt"], base + 1000, "新会话开始即给旧会话补结束边沿");
        let b = items.iter().find(|x| x["id"] == "test-sess-b").unwrap();
        assert!(b["endedAt"].is_null(), "最新会话处于进行中");
        assert!(
            items
                .windows(2)
                .all(|w| w[0]["startedAt"].as_i64() >= w[1]["startedAt"].as_i64()),
            "列表按 startedAt 新→旧排序"
        );
        audio_session_end("test-sess-b", base + 5000).unwrap();
        let after = audio_session_recent(&json!({ "limit": 50 })).result;
        assert_eq!(
            after["items"].as_array().unwrap().iter().find(|x| x["id"] == "test-sess-b").unwrap()
                ["endedAt"],
            base + 5000
        );
        // 幂等：重复结束不改已写入的 endedAt
        audio_session_end("test-sess-b", base + 9000).unwrap();
        let after2 = audio_session_recent(&json!({ "limit": 50 })).result;
        assert_eq!(
            after2["items"].as_array().unwrap().iter().find(|x| x["id"] == "test-sess-b").unwrap()
                ["endedAt"],
            base + 5000
        );
        // 启动收尾：遗留的未结束会话按开始时刻补 endedAt，不再冒充正在播
        audio_session_begin(json!({
            "id": "test-sess-c", "title": "遗留", "url": "file:///c.mp4",
            "startedAt": base + 20000, "endedAt": Value::Null, "kind": "vod"
        }))
        .unwrap();
        assert!(audio_session_close_stale().unwrap() >= 1);
        let after3 = audio_session_recent(&json!({ "limit": 50 })).result;
        assert_eq!(
            after3["items"].as_array().unwrap().iter().find(|x| x["id"] == "test-sess-c").unwrap()
                ["endedAt"],
            base + 20000
        );
        assert_eq!(
            audio_session_recent(&json!({ "limit": 1 })).result["items"]
                .as_array()
                .unwrap()
                .len(),
            1,
            "limit 截断"
        );
        // 缺 id 明确报错
        assert!(audio_session_begin(json!({ "title": "无名" })).is_err());
    }

    // ---- P1a：观看记录数据层（kv ns = watch_history / key = recent；D2′ / D6′ / D12） ----

    /// 每个用例独立的临时数据目录 + 清空 `watch_history`，结束还原环境。
    fn watch_env<T>(tag: &str, f: impl FnOnce() -> T) -> T {
        let _global = crate::kernel::storage::test_env::lock();
        let key = "FLUXHUB_DATA_DIR";
        let prev = std::env::var_os(key);
        let dir = std::env::temp_dir().join(format!("fluxhub-watch-{tag}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::env::set_var(key, &dir);
        storage_shutdown();
        assert!(storage_init().is_ok(), "临时数据目录应可初始化");
        with_db(|db| db.ns_set(WATCH_HISTORY_NS, WATCH_HISTORY_KEY, "[]"))
            .expect("清空 watch_history");
        let out = f();
        storage_shutdown();
        match prev {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
        std::fs::remove_dir_all(&dir).ok();
        out
    }

    #[test]
    fn p1a_watch_key_covers_the_normalization_table() {
        // 序 1/2：vodhub 带 episodeId 走集号；只有 seriesId 走剧号
        assert_eq!(
            watch_key("http://any/play/1", "vodhub", " ep-01 ", "src-a", "se-9"),
            "vodhub::src-a::ep-01"
        );
        assert_eq!(
            watch_key("http://any/play/1", "vodhub", "", "src-a", "se-9"),
            "vodhub::src-a::se-9"
        );
        // 序 3：http(s) 去片段、保留 query 原样、host 小写、路径保留大小写（K1）
        assert_eq!(
            watch_key("  HTTP://Example.COM/Path/A.mp4?Token=AbC#frag  ", "local", "", "", ""),
            "http://example.com/Path/A.mp4?Token=AbC"
        );
        // 序 4：本地路径去 query/#、反斜杠换正斜杠、全小写
        assert_eq!(
            watch_key("  E:\\Video\\Movie.MP4?t=1#x ", "local", "", "", ""),
            "e:/video/movie.mp4"
        );
        // 序 5：同一本地文件两次归一合并
        assert_eq!(
            watch_key("E:\\Video\\A.mp4", "local", "", "", ""),
            watch_key("e:/video/a.mp4?t=1", "local", "", "", "")
        );
        // 序 6：同 mediaId 不同 sourceId 不得误合（sourceId 前缀）
        assert_ne!(
            watch_key("http://h/a.mp4", "playlist", "", "src-a", ""),
            watch_key("http://h/a.mp4", "playlist", "", "src-b", "")
        );
        // 序 7（K1）：id 型点播 URL 的 query 必须进 key
        assert_ne!(
            watch_key("http://H/play.php?id=101", "local", "", "", ""),
            watch_key("http://h/play.php?id=102", "local", "", "", "")
        );
        // 序 8（K1）：片段不进 key
        assert_eq!(
            watch_key("http://h/a.mp4#t=10", "local", "", "", ""),
            watch_key("http://h/a.mp4", "local", "", "", "")
        );
        // 常量与设计一致
        assert_eq!(WATCH_HISTORY_NS, "watch_history");
        assert_eq!(WATCH_HISTORY_KEY, "recent");
        assert_eq!(WATCH_HISTORY_CAP, 100);
    }

    #[test]
    fn p1a_watch_save_upsert_matrix_and_plays_semantics() {
        watch_env("matrix", || {
            // ① 首写（挂载边沿）：进行中、零时长、plays 0
            let first = watch_save_at(
                &json!({ "url": "E:\\Video\\A.mp4", "title": "片 A", "positionMs": 0, "ended": false }),
                1_000,
            )
            .unwrap();
            assert_eq!(first["saved"], true);
            assert_eq!(first["total"], 1);
            let item = &first["item"];
            let id = item["id"].as_str().unwrap().to_string();
            assert!(id.starts_with("w-1000-"), "id 形如 w-<createdAt>-<seq>：{id}");
            assert_eq!(item["key"], "e:/video/a.mp4");
            assert_eq!(item["url"], "E:\\Video\\A.mp4");
            assert_eq!(item["kind"], "vod");
            assert_eq!(item["source"], "unknown", "缺省 source=unknown");
            assert!(item["sourceId"].is_null());
            assert!(item["seriesId"].is_null());
            assert!(item["episodeId"].is_null());
            assert_eq!(item["episodeLabel"], "");
            assert_eq!(item["startedAt"], 1_000);
            assert_eq!(item["lastStartedAt"], 1_000);
            assert!(item["endedAt"].is_null(), "ended:false → 进行中");
            assert_eq!(item["updatedAt"], 1_000);
            assert_eq!(item["positionMs"], 0);
            assert_eq!(item["durationMs"], 0);
            assert_eq!(item["plays"], 0);
            assert_eq!(item["finished"], false);

            // ② 进行中回报：同 key 合并；同一场会话不刷新 lastStartedAt；空 title 不覆盖
            let p = watch_save_at(
                &json!({ "url": "e:/video/a.mp4?t=1", "title": "", "positionMs": 10_000, "durationMs": 60_000, "ended": false }),
                11_000,
            )
            .unwrap();
            assert_eq!(p["total"], 1, "同 key 只保留一条");
            let item = &p["item"];
            assert_eq!(item["id"], id.as_str(), "id 稳定不变");
            assert_eq!(item["title"], "片 A", "空 title 不覆盖");
            assert_eq!(item["startedAt"], 1_000);
            assert_eq!(item["lastStartedAt"], 1_000, "同一场会话不刷新 lastStartedAt");
            assert_eq!(item["updatedAt"], 11_000);
            assert_eq!(item["positionMs"], 10_000);
            assert_eq!(item["durationMs"], 60_000);
            assert_eq!(item["plays"], 0);
            assert_eq!(item["finished"], false);
            assert!(item["endedAt"].is_null());

            // ③ eof：首次看完 → plays 0→1，endedAt 落地
            let e = watch_save_at(
                &json!({ "url": "E:\\Video\\A.mp4", "positionMs": 60_000, "ended": true, "finished": true }),
                61_000,
            )
            .unwrap();
            let item = &e["item"];
            assert_eq!(item["plays"], 1, "一次看完只 +1（D12）");
            assert_eq!(item["finished"], true);
            assert_eq!(item["endedAt"], 61_000);
            assert_eq!(item["lastStartedAt"], 1_000);

            // ④ 重复 ended（同一场已结束）：plays 不重复计
            let dup = watch_save_at(
                &json!({ "url": "E:\\Video\\A.mp4", "positionMs": 60_000, "ended": true, "finished": true }),
                62_000,
            )
            .unwrap();
            assert_eq!(dup["item"]["plays"], 1, "重复 ended 不再 +1");

            // ⑤ 重看：ended:false 复位 endedAt、刷新 lastStartedAt、finished 回落、plays 保留（D12）
            let re = watch_save_at(
                &json!({ "url": "E:\\Video\\A.mp4", "positionMs": 5_000, "ended": false }),
                70_000,
            )
            .unwrap();
            let item = &re["item"];
            assert!(item["endedAt"].is_null(), "ended:false 强制复位 endedAt");
            assert_eq!(item["lastStartedAt"], 70_000, "旧 endedAt 非空 = 新一场开始");
            assert_eq!(item["startedAt"], 1_000, "startedAt 是首次观看，不动");
            assert_eq!(item["finished"], false, "重看进度回落");
            assert_eq!(item["plays"], 1, "累计看完次数不回落");
            assert_eq!(item["durationMs"], 60_000, "缺 durationMs 保留旧值");

            // ⑥ 同一场继续回报：lastStartedAt 不变
            let cont = watch_save_at(
                &json!({ "url": "E:\\Video\\A.mp4", "positionMs": 20_000, "ended": false }),
                75_000,
            )
            .unwrap();
            assert_eq!(cont["item"]["lastStartedAt"], 70_000);
            assert_eq!(cont["item"]["updatedAt"], 75_000);

            // ⑦ 再看完一次 → plays 2
            let second = watch_save_at(
                &json!({ "url": "E:\\Video\\A.mp4", "positionMs": 60_000, "ended": true, "finished": true }),
                100_000,
            )
            .unwrap();
            assert_eq!(second["item"]["plays"], 2, "第二次看完再 +1");
            assert_eq!(second["item"]["endedAt"], 100_000);

            // ⑧ 新插入即 ended:true + finished:true → plays 1
            let b = watch_save_at(
                &json!({ "url": "D:\\Vids\\B.mp4", "title": "片 B", "positionMs": 30_000, "durationMs": 60_000, "ended": true, "finished": true }),
                200_000,
            )
            .unwrap();
            assert_eq!(b["item"]["plays"], 1);
            assert_eq!(b["item"]["finished"], true);
            assert_eq!(b["item"]["endedAt"], 200_000);
            assert_eq!(b["item"]["lastStartedAt"], 200_000);

            // ⑨ 新插入即 ended:true 但没看完（中间退出）→ plays 0
            let c = watch_save_at(
                &json!({ "url": "D:\\Vids\\C.mp4", "title": "片 C", "positionMs": 15_000, "durationMs": 100_000, "ended": true }),
                300_000,
            )
            .unwrap();
            assert_eq!(c["item"]["plays"], 0, "中途退出不计看完次数");
            assert_eq!(c["item"]["finished"], false);
            assert_eq!(c["item"]["endedAt"], 300_000);
        });
    }

    #[test]
    fn p1a_watch_finished_threshold_is_ninety_percent() {
        watch_env("threshold", || {
            // 时长 100s：89.9% 未完成（D6′）→ 进行中与结束都不算看完
            watch_save_at(
                &json!({ "url": "D:\\Vids\\T1.mp4", "title": "边界片", "positionMs": 0, "durationMs": 100_000, "ended": false }),
                1_000,
            )
            .unwrap();
            let g = watch_save_at(
                &json!({ "url": "D:\\Vids\\T1.mp4", "positionMs": 89_900, "ended": false }),
                2_000,
            )
            .unwrap();
            assert_eq!(g["item"]["finished"], false, "89.9% 不算看完（D6′）");
            assert_eq!(g["item"]["positionMs"], 89_900);
            let e = watch_save_at(
                &json!({ "url": "D:\\Vids\\T1.mp4", "positionMs": 89_900, "ended": true }),
                3_000,
            )
            .unwrap();
            assert_eq!(e["item"]["finished"], false);
            assert_eq!(e["item"]["plays"], 0);

            // 重看至 90.0% 结束（不传 finished，由阈值判定）→ 已看完、plays +1
            watch_save_at(
                &json!({ "url": "D:\\Vids\\T1.mp4", "positionMs": 0, "ended": false }),
                4_000,
            )
            .unwrap();
            let ok = watch_save_at(
                &json!({ "url": "D:\\Vids\\T1.mp4", "positionMs": 90_000, "ended": true }),
                5_000,
            )
            .unwrap();
            assert_eq!(ok["item"]["finished"], true, "90.0% 即已看完（D6′）");
            assert_eq!(ok["item"]["plays"], 1);

            // 时长未知（durationMs=0）的 eof：入参 finished:true 兜底（P1-3）
            watch_save_at(
                &json!({ "url": "D:\\Vids\\T2.mp4", "title": "流式片", "positionMs": 0, "ended": false }),
                6_000,
            )
            .unwrap();
            let unknown = watch_save_at(
                &json!({ "url": "D:\\Vids\\T2.mp4", "positionMs": 12_345, "ended": true, "finished": true }),
                7_000,
            )
            .unwrap();
            assert_eq!(unknown["item"]["durationMs"], 0, "时长未知不得编造");
            assert_eq!(unknown["item"]["finished"], true);
            assert_eq!(unknown["item"]["plays"], 1);
            assert_eq!(unknown["item"]["positionMs"], 12_345, "时长未知不钳位");
        });
    }

    #[test]
    fn p1a_watch_save_clamps_position_and_duration() {
        watch_env("clamp", || {
            // 负 position → 0；负 duration → 0（不猜）
            let a = watch_save_at(
                &json!({ "url": "D:\\Vids\\N.mp4", "positionMs": -5, "durationMs": -1, "ended": false }),
                1_000,
            )
            .unwrap();
            assert_eq!(a["item"]["positionMs"], 0);
            assert_eq!(a["item"]["durationMs"], 0);

            // 超 i32::MAX 的 position 钳到 i32::MAX
            let big = (i32::MAX as i64) + 100;
            let b = watch_save_at(
                &json!({ "url": "D:\\Vids\\H.mp4", "positionMs": big, "ended": false }),
                2_000,
            )
            .unwrap();
            assert_eq!(b["item"]["positionMs"], i32::MAX as i64);

            // 已知时长时（旧条 durationMs>0）position 钳到 ≤ durationMs；durationMs 缺省/≤0 保留旧值
            // （矩阵：新插入只钳 0..=i32::MAX，不按新时长钳位）
            watch_save_at(
                &json!({ "url": "D:\\Vids\\C.mp4", "positionMs": 1_000, "durationMs": 60_000, "ended": false }),
                3_000,
            )
            .unwrap();
            let c = watch_save_at(
                &json!({ "url": "D:\\Vids\\C.mp4", "positionMs": 90_000, "ended": false }),
                3_500,
            )
            .unwrap();
            assert_eq!(c["item"]["positionMs"], 60_000, "position 不得超过已知时长");
            assert_eq!(c["item"]["durationMs"], 60_000);
            let d = watch_save_at(
                &json!({ "url": "D:\\Vids\\C.mp4", "positionMs": 10, "durationMs": 0, "ended": false }),
                4_000,
            )
            .unwrap();
            assert_eq!(d["item"]["durationMs"], 60_000, "durationMs ≤ 0 保留旧值");
            assert_eq!(d["item"]["positionMs"], 10);
        });
    }

    #[test]
    fn p1a_watch_history_recent_filters_sorts_limits_and_reports_total() {
        watch_env("recent", || {
            for (i, url) in ["D:\\Vids\\u1.mp4", "D:\\Vids\\u2.mp4", "D:\\Vids\\u3.mp4"].iter().enumerate() {
                watch_save_at(
                    &json!({ "url": url, "title": format!("片{}", i + 1), "positionMs": 0, "ended": false }),
                    1_000 + i as i64 * 1_000,
                )
                .unwrap();
            }
            // u1 再回报一次 → updatedAt 最新
            watch_save_at(&json!({ "url": "D:\\Vids\\u1.mp4", "positionMs": 5_000, "ended": false }), 4_000).unwrap();

            let r = watch_history_recent(&json!({}));
            assert!(r.ok, "{:?}", r.error);
            assert_eq!(r.result["ns"], "watch_history");
            let items = r.result["items"].as_array().unwrap();
            assert_eq!(r.result["total"], 3);
            assert_eq!(items.len(), 3, "缺省 limit 20 覆盖 3 条");
            let keys: Vec<&str> = items.iter().map(|x| x["key"].as_str().unwrap()).collect();
            assert_eq!(keys, vec!["d:/vids/u1.mp4", "d:/vids/u3.mp4", "d:/vids/u2.mp4"], "updatedAt 倒序");

            let lim = watch_history_recent(&json!({ "limit": 2 }));
            assert_eq!(lim.result["items"].as_array().unwrap().len(), 2);
            assert_eq!(lim.result["total"], 3, "total = 过滤后总条数，不是截断后的条数");

            let zero = watch_history_recent(&json!({ "limit": 0 }));
            assert_eq!(zero.result["items"].as_array().unwrap().len(), 1, "limit 钳 1..=100");

            // P1 只有 vod 一种 kind：入参 kind 只做过滤，不报错（D2′/K2）
            let audio = watch_history_recent(&json!({ "kind": "audio" }));
            assert!(audio.ok);
            assert_eq!(audio.result["items"].as_array().unwrap().len(), 0);
            assert_eq!(audio.result["total"], 0);
            let vod = watch_history_recent(&json!({ "kind": "vod", "limit": 50 }));
            assert_eq!(vod.result["items"].as_array().unwrap().len(), 3);
            assert_eq!(vod.result["total"], 3);
        });
    }

    #[test]
    fn p1a_watch_history_cap_100_drops_oldest_updated() {
        watch_env("cap", || {
            for i in 0..105 {
                watch_save_at(
                    &json!({ "url": format!("D:\\Vids\\cap{i}.mp4"), "title": format!("片 {i}"), "positionMs": 0, "ended": false }),
                    10_000 + i as i64,
                )
                .unwrap();
            }
            let r = watch_history_recent(&json!({ "limit": 100 }));
            let items = r.result["items"].as_array().unwrap();
            assert_eq!(r.result["total"], 100, "cap 100");
            assert_eq!(items.len(), 100);
            let keys: Vec<String> = items.iter().map(|x| x["key"].as_str().unwrap().to_string()).collect();
            assert!(keys.contains(&"d:/vids/cap104.mp4".to_string()));
            assert!(keys.contains(&"d:/vids/cap5.mp4".to_string()));
            for dropped in 0..5 {
                assert!(!keys.contains(&format!("d:/vids/cap{dropped}.mp4")), "最旧的 5 条被丢");
            }

            // 老条目被重新观看后变成最新，不应被优先淘汰
            watch_save_at(&json!({ "url": "D:\\Vids\\cap5.mp4", "positionMs": 1_000, "ended": false }), 20_000).unwrap();
            watch_save_at(&json!({ "url": "D:\\Vids\\cap105.mp4", "positionMs": 0, "ended": false }), 20_001).unwrap();
            let r2 = watch_history_recent(&json!({ "limit": 100 }));
            let keys2: Vec<String> = r2.result["items"].as_array().unwrap().iter().map(|x| x["key"].as_str().unwrap().to_string()).collect();
            assert_eq!(r2.result["total"], 100);
            assert!(keys2.contains(&"d:/vids/cap5.mp4".to_string()), "刚看过的旧条保留");
            assert!(!keys2.contains(&"d:/vids/cap6.mp4".to_string()), "淘汰的是 updatedAt 最旧的 cap6");
        });
    }

    #[test]
    fn p1a_watch_history_remove_by_id_or_all_and_rejects_empty_url() {
        watch_env("remove", || {
            let a = watch_save_at(&json!({ "url": "D:\\Vids\\r1.mp4", "title": "一", "positionMs": 0, "ended": false }), 1_000).unwrap();
            let b = watch_save_at(&json!({ "url": "D:\\Vids\\r2.mp4", "title": "二", "positionMs": 0, "ended": false }), 2_000).unwrap();
            let id_a = a["item"]["id"].as_str().unwrap().to_string();
            let id_b = b["item"]["id"].as_str().unwrap().to_string();

            let one = watch_history_remove(&json!({ "id": id_a }));
            assert!(one.ok, "{:?}", one.error);
            assert_eq!(one.result["removed"], 1);
            assert_eq!(one.result["total"], 1);
            let left = watch_history_recent(&json!({})).result;
            assert_eq!(left["items"].as_array().unwrap().len(), 1);
            assert_eq!(left["items"][0]["id"], id_b.as_str());

            let none = watch_history_remove(&json!({ "id": "w-none" }));
            assert!(none.ok);
            assert_eq!(none.result["removed"], 0);
            assert_eq!(none.result["total"], 1);

            // 两者皆缺（或空白）→ 明确报错
            let missing = watch_history_remove(&json!({}));
            assert!(!missing.ok);
            assert!(missing.error.unwrap_or_default().contains("id or all required"));
            let blank = watch_history_remove(&json!({ "id": "  " }));
            assert!(!blank.ok);
            assert!(blank.error.unwrap_or_default().contains("id or all required"));

            // all:true 清空
            let all = watch_history_remove(&json!({ "all": true }));
            assert!(all.ok, "{:?}", all.error);
            assert_eq!(all.result["removed"], 1);
            assert_eq!(all.result["total"], 0);
            let empty = watch_history_recent(&json!({})).result;
            assert_eq!(empty["items"].as_array().unwrap().len(), 0);
            assert_eq!(empty["total"], 0);

            // url 空 → 报错 url required（错误文本不带 URL 凭据）
            let no_url = watch_progress_save(&json!({ "title": "无源", "positionMs": 0 }));
            assert!(!no_url.ok);
            assert!(no_url.error.unwrap_or_default().contains("url required"));
            let blank_url = watch_progress_save(&json!({ "url": "   ", "title": "无源" }));
            assert!(!blank_url.ok);
            assert!(blank_url.error.unwrap_or_default().contains("url required"));
        });
    }

    #[test]
    fn p1a_watch_commands_are_shared_and_kind_is_forced_to_vod() {
        assert!(SHARED_COMMANDS.contains(&"watch_progress_save"));
        assert!(SHARED_COMMANDS.contains(&"watch_history_recent"));
        assert!(SHARED_COMMANDS.contains(&"watch_history_remove"));
        assert!(!SHARED_COMMANDS.contains(&PLAY_COMMAND), "play_open 仍留在壳侧");

        watch_env("shared", || {
            // 传了 kind 也忽略：条目恒为 vod（D2′/K2）
            let r = dispatch_shared(
                HostShell::LinuxWebKit,
                "watch_progress_save",
                &json!({
                    "url": "D:\\Vids\\K.mp4", "title": "点播片", "positionMs": 1_000, "ended": false,
                    "kind": "audio", "source": "playlist", "sourceId": "src-a"
                }),
            )
            .expect("共享命令应被 dispatch_shared 识别");
            assert!(r.ok, "{:?}", r.error);
            assert_eq!(r.result["item"]["kind"], "vod", "kind 入参被忽略");
            assert_eq!(r.result["item"]["source"], "playlist");
            assert_eq!(r.result["item"]["sourceId"], "src-a");
            assert_eq!(r.result["item"]["key"], "src-a::d:/vids/k.mp4", "sourceId 进 key 前缀");

            // 同 key 再次回报（带一致的 source/sourceId）：仍是同一条，非空字段才覆盖
            let r2 = dispatch_shared(
                HostShell::LinuxWebKit,
                "watch_progress_save",
                &json!({
                    "url": "D:\\Vids\\K.mp4", "positionMs": 2_000, "ended": false,
                    "source": "playlist", "sourceId": "src-a", "episodeLabel": "第 2 集"
                }),
            )
            .unwrap();
            assert!(r2.ok, "{:?}", r2.error);
            assert_eq!(r2.result["total"], 1, "同 key 不新增条目");
            assert_eq!(r2.result["item"]["title"], "点播片", "空 title 不覆盖");
            assert_eq!(r2.result["item"]["source"], "playlist");
            assert_eq!(r2.result["item"]["sourceId"], "src-a");
            assert_eq!(r2.result["item"]["episodeLabel"], "第 2 集");
            let r3 = watch_progress_save(&json!({
                "url": "D:\\Vids\\K.mp4", "positionMs": 3_000, "ended": false,
                "source": "playlist", "sourceId": "src-a"
            }));
            assert_eq!(r3.result["item"]["episodeLabel"], "第 2 集", "未传 episodeLabel 不覆盖");

            // 不同 sourceId、相同 mediaId：不得误合（序 6）
            let other = watch_progress_save(&json!({
                "url": "D:\\Vids\\K.mp4", "title": "另一源", "positionMs": 0, "ended": false,
                "source": "playlist", "sourceId": "src-b"
            }));
            assert_eq!(other.result["total"], 2, "不同 sourceId 各记一条");
            assert_eq!(other.result["item"]["key"], "src-b::d:/vids/k.mp4");

            // 只读命令走 dispatch_shared 也识别
            let recent = dispatch_shared(HostShell::LinuxWebKit, "watch_history_recent", &json!({ "limit": 5 }))
                .expect("watch_history_recent 应被识别");
            assert!(recent.ok);
            assert_eq!(recent.result["ns"], "watch_history");
            assert_eq!(recent.result["total"], 2);
            let removed = dispatch_shared(HostShell::LinuxWebKit, "watch_history_remove", &json!({ "all": true }))
                .expect("watch_history_remove 应被识别");
            assert!(removed.ok);
            assert_eq!(removed.result["removed"], 2);
            assert_eq!(removed.result["total"], 0);
        });
    }

    #[test]
    fn s8_translate_selection_degrades_to_original_only() {
        let ok = translate_selection(&json!({ "text": "hello" })).result;
        assert_eq!(ok["translated"], "你好");
        assert_eq!(ok["hasTranslation"], true);
        assert_eq!(ok["hint"], "plain");
        let miss = translate_selection(&json!({ "text": "生僻句子" })).result;
        assert_eq!(miss["degraded"], true);
        assert_eq!(miss["translated"], "生僻句子", "失效只留原文");
        assert_eq!(miss["originalOnly"], true);
        assert!(!translate_selection(&json!({})).ok, "缺 text 明确报错");
    }

    #[test]
    fn s8_read_chapter_subscribes_book_topic_and_rejects_empty() {
        let r = read_chapter(&json!({ "text": "山居的第一个清晨" })).result;
        assert_eq!(r["topic"], "book:text_for_read");
        assert_eq!(r["engine"], "local");
        assert_eq!(r["pending"], 1);
        assert!(
            !read_chapter(&json!({ "text": "  " })).ok,
            "空文本不伪造朗读"
        );
        assert!(!read_chapter(&json!({})).ok);
    }

    // ---- L1 设置读写（纯函数层，不碰全局单例/真实数据目录）----

    #[test]
    fn settings_roundtrip_through_one_connection() {
        let db = Storage::open_in_memory().unwrap();
        assert!(
            settings_read(&db).unwrap().is_none(),
            "从没写过 → null，不猜默认值"
        );
        let written = json!({ "v": 1, "appearance": { "theme": "B", "density": "compact" } });
        let bytes = settings_write(&db, &written).unwrap();
        assert_eq!(bytes, written.to_string().len());
        assert_eq!(settings_read(&db).unwrap().unwrap(), written);
    }

    #[test]
    fn settings_write_rejects_non_object_and_oversize() {
        let db = Storage::open_in_memory().unwrap();
        assert!(settings_write(&db, &json!("A")).is_err(), "字符串不是设置");
        assert!(settings_write(&db, &json!([1, 2])).is_err(), "数组不是设置");
        let huge = json!({ "blob": "x".repeat(SETTINGS_MAX_BYTES) });
        let err = settings_write(&db, &huge).unwrap_err();
        assert!(err.contains("超过上限"), "超限要明说原因，实际：{err}");
        assert!(
            settings_read(&db).unwrap().is_none(),
            "拒绝的写入不能留下半份数据"
        );
    }

    #[test]
    fn settings_namespace_is_not_a_plugin_domain() {
        // 用户设置与插件配置物理隔离：写设置不能污染任何 plugin_id 命名空间。
        let db = Storage::open_in_memory().unwrap();
        settings_write(&db, &json!({ "v": 1 })).unwrap();
        assert_eq!(db.ns_count("app.settings").unwrap(), 1);
        assert_eq!(db.ns_count("com.acme.translate").unwrap(), 0);
        // 反向：卸载插件清域不能带走用户设置。
        db.ns_set("com.acme.translate", "engine", "local").unwrap();
        db.wipe_namespace("com.acme.translate").unwrap();
        assert_eq!(db.ns_count("app.settings").unwrap(), 1);
    }

    #[test]
    fn epg_rehydrate_rebuilds_projection_from_rows() {
        // 回灌后必须能按天查到节目，且频道名没丢——这是「重启后节目单还在」的判据。
        let db = Storage::open_in_memory().unwrap();
        let rows = vec![
            crate::kernel::storage::EpgRow {
                channel_id: "cctv1".into(),
                channel_name: Some("CCTV-1".into()),
                title: "新闻30分".into(),
                description: None,
                start_ms: 1_000,
                stop_ms: 2_000,
                icon: None,
            },
            crate::kernel::storage::EpgRow {
                channel_id: "cctv1".into(),
                channel_name: Some("CCTV-1".into()),
                title: "天气预报".into(),
                description: None,
                start_ms: 2_000,
                stop_ms: 3_000,
                icon: None,
            },
        ];
        db.import_epg_batch(&rows).unwrap();
        let data = epg_projection_from(&db).unwrap().expect("有行就必须有投影");
        assert_eq!(data.channels.len(), 1);
        assert_eq!(data.programmes.len(), 2);
        assert_eq!(
            data.channels.get("cctv1").map(String::as_str),
            Some("CCTV-1")
        );
        assert_eq!(data.grid_for_day(0).len(), 2, "回灌后按天查询必须能出块");
    }
    #[test]
    fn l2_plugin_config_roundtrip_validation_and_isolation() {
        // 碰全局库单例 + 环境变量：必须拿锁（见 storage::test_env 的说明）。
        let _global = crate::kernel::storage::test_env::lock();
        let key = "FLUXHUB_DATA_DIR";
        let prev = std::env::var_os(key);
        let dir = std::env::temp_dir().join(format!("fluxhub-l2-cmd-{}", std::process::id()));
        std::env::set_var(key, &dir);
        storage_shutdown();
        let opened = storage_init();
        assert!(opened.is_ok(), "临时目录里的库必须能开：{opened:?}");

        // 命令必须进共享表，否则 Qt6/Windows 壳回 unknown command，而设置页是三壳同一份 bundle。
        for cmd in [
            "plugin_config_get",
            "plugin_config_set",
            "plugin_config_list",
            "plugin_config_delete",
        ] {
            assert!(SHARED_COMMANDS.contains(&cmd), "{cmd} 必须进共享命令表");
        }

        // 没配过 → config:null（不是 {}，更不是报错）。
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_config_get",
            &json!({"pluginId":"com.acme.x"}),
        )
        .unwrap();
        assert!(r.ok, "{:?}", r.error);
        assert!(r.result["config"].is_null());
        assert_eq!(r.result["storage"], "persistent");
        // 落盘前提下也不能凭空造出「配过」的假象。
        assert_eq!(r.result["updatedAt"], Value::Null);

        // 写入 → 读回
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_config_set",
            &json!({"pluginId":"com.acme.x","config":{"size":18,"mode":"auto"}}),
        )
        .unwrap();
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(r.result["saved"], true);
        assert!(
            r.result["updatedAt"].as_i64().unwrap_or(0) > 0,
            "必须打时间戳"
        );

        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_config_get",
            &json!({"pluginId":"com.acme.x"}),
        )
        .unwrap();
        assert_eq!(r.result["config"]["size"], 18);
        assert_eq!(r.result["config"]["mode"], "auto");

        // 列表只回元信息，不回正文（首屏不该被几十份 JSON 撑大）。
        let r = dispatch_shared(HostShell::LinuxWebKit, "plugin_config_list", &json!({})).unwrap();
        assert_eq!(r.result["count"], 1);
        let item = &r.result["items"][0];
        assert_eq!(item["pluginId"], "com.acme.x");
        assert!(item["bytes"].as_u64().unwrap_or(0) > 0);
        assert!(item.get("config").is_none(), "list 不回配置正文");

        // 与设置域隔离：写插件配置不动 app.settings，删插件配置也不动。
        dispatch_shared(
            HostShell::LinuxWebKit,
            "settings_set",
            &json!({"settings":{"v":1,"appearance":{"theme":"B"}}}),
        )
        .unwrap();
        let r = dispatch_shared(HostShell::LinuxWebKit, "plugin_config_list", &json!({})).unwrap();
        assert_eq!(r.result["count"], 1, "设置不该出现在插件配置列表里");
        dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_config_delete",
            &json!({"pluginId":"com.acme.x"}),
        )
        .unwrap();
        let s = dispatch_shared(HostShell::LinuxWebKit, "settings_get", &json!({})).unwrap();
        assert_eq!(
            s.result["settings"]["appearance"]["theme"], "B",
            "删插件配置不得动用户设置"
        );

        // 删不存在的：ok + deleted:false（幂等，不报错）。
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_config_delete",
            &json!({"pluginId":"com.acme.x"}),
        )
        .unwrap();
        assert!(r.ok);
        assert_eq!(r.result["deleted"], false);

        // 校验：缺 id / 非法字符 / 非对象 / 超大，一律明确报错，不静默丢弃。
        for bad in [
            json!({}),
            json!({"pluginId":"  "}),
            json!({"pluginId":"../etc/passwd"}),
            json!({"pluginId":"a b"}),
        ] {
            let r = dispatch_shared(HostShell::LinuxWebKit, "plugin_config_get", &bad).unwrap();
            assert!(!r.ok, "非法 id 必须报错：{bad}");
            assert!(r.error.unwrap_or_default().contains("pluginId"));
        }
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_config_set",
            &json!({"pluginId":"com.acme.x","config":"nope"}),
        )
        .unwrap();
        assert!(!r.ok);
        assert!(r.error.unwrap_or_default().contains("必须是对象"));
        let big = "x".repeat(PLUGIN_CONFIG_MAX_BYTES);
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_config_set",
            &json!({"pluginId":"com.acme.x","config":{"blob":big}}),
        )
        .unwrap();
        assert!(!r.ok);
        assert!(r.error.unwrap_or_default().contains("上限"));

        // 关库后（未初始化）命令仍可用，但必须自报 ephemeral，不能假装存下了。
        storage_shutdown();
        let r = dispatch_shared(HostShell::LinuxWebKit, "plugin_config_list", &json!({})).unwrap();
        assert!(r.ok);
        assert_eq!(
            r.result["storage"], "ephemeral",
            "临时库必须自报，不许假装落盘"
        );

        storage_shutdown();
        match prev {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 启停必须是**进程级**的：同一个进程里这条命令停用，下一条命令就得看到停用。
    ///
    /// 旧实现每条命令都 `load_common_plugins()` 现建一份注册表，`enabled` 恒为
    /// 「全部启用」，所以「停用」只可能存在于一个随即被丢弃的对象里——这条测试
    /// 用「扫描 → 停用 → 再扫描」把那种退化钉死。
    #[test]
    fn plugin_enable_toggle_is_process_wide_and_persisted() {
        // 碰全局库、注册表单例与环境变量：必须拿锁（见 storage::test_env 的说明）。
        let _global = crate::kernel::storage::test_env::lock();
        let key = "FLUXHUB_DATA_DIR";
        let prev = std::env::var_os(key);
        let dir = std::env::temp_dir().join(format!("fluxhub-plugins-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::env::set_var(key, &dir);
        storage_shutdown();
        let opened = storage_init();
        assert!(opened.is_ok(), "临时目录里的库必须能开：{opened:?}");

        // 命令必须进共享表：设置页是三壳同一份 bundle，Qt6/Windows 也要能回。
        assert!(SHARED_COMMANDS.contains(&"plugin_set_enabled"));

        let enabled_of = |items: &Value, id: &str| -> Option<bool> {
            items
                .as_array()?
                .iter()
                .find(|v| v.get("id").and_then(Value::as_str) == Some(id))
                .and_then(|v| v.get("enabled"))
                .and_then(Value::as_bool)
        };

        let scan = dispatch_shared(HostShell::LinuxWebKit, "plugin_scan_all", &json!({})).unwrap();
        assert!(scan.ok, "{:?}", scan.error);
        assert_eq!(
            enabled_of(&scan.result, "com.fluxhub.core.mpv"),
            Some(true),
            "默认全启用"
        );

        // playDriver 是 manifest 的结构性事实（贡献 play_engine seam），与 enabled 无关：
        // 前端据此给那一行加标记、停用前预警，不硬编码具体 id。
        let play_driver_of = |items: &Value, id: &str| -> Option<bool> {
            items
                .as_array()?
                .iter()
                .find(|v| v.get("id").and_then(Value::as_str) == Some(id))
                .and_then(|v| v.get("playDriver"))
                .and_then(Value::as_bool)
        };
        assert_eq!(
            play_driver_of(&scan.result, "com.fluxhub.core.mpv"),
            Some(true)
        );
        assert_eq!(
            play_driver_of(&scan.result, "com.fluxhub.core.list-single"),
            Some(false)
        );

        // 停用 → 立刻再扫：必须还是停用（同一份注册表）。
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_set_enabled",
            &json!({"pluginId":"com.fluxhub.core.mpv","enabled":false}),
        )
        .unwrap();
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(r.result["changed"], true);
        assert_eq!(r.result["storage"], "persistent");
        let scan = dispatch_shared(HostShell::LinuxWebKit, "plugin_scan_all", &json!({})).unwrap();
        assert_eq!(
            enabled_of(&scan.result, "com.fluxhub.core.mpv"),
            Some(false),
            "停用没有留在同一份注册表里"
        );

        // 幂等：重复停用回 changed:false，不报错。
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_set_enabled",
            &json!({"pluginId":"com.fluxhub.core.mpv","enabled":false}),
        )
        .unwrap();
        assert!(r.ok);
        assert_eq!(r.result["changed"], false);
        assert_eq!(r.result["disabled"], json!(["com.fluxhub.core.mpv"]));

        // 插槽下发必须跟着走：core.mpv 是 control_action 的唯一贡献者，停用它就该是空。
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "slots_resolve",
            &json!({"slot":"control_action","ctx":{}}),
        )
        .unwrap();
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(
            r.result["items"].as_array().map(Vec::len),
            Some(0),
            "停用插件的贡献仍然下发了"
        );

        // 重启语义：丢掉注册表 + 关库再开（= 一次进程退出），停用状态必须还在。
        plugins_shutdown();
        storage_shutdown();
        let reopened = storage_init();
        assert!(reopened.is_ok(), "{reopened:?}");
        let scan = dispatch_shared(HostShell::LinuxWebKit, "plugin_scan_all", &json!({})).unwrap();
        assert_eq!(
            enabled_of(&scan.result, "com.fluxhub.core.mpv"),
            Some(false),
            "停用名单没有从 app.plugins 恢复"
        );

        // 重新启用 → 名单清空、插槽回来，且库里那行被删掉（不留空名单垃圾）。
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_set_enabled",
            &json!({"pluginId":"com.fluxhub.core.mpv","enabled":true}),
        )
        .unwrap();
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(r.result["disabled"], json!([]));
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "slots_resolve",
            &json!({"slot":"control_action","ctx":{}}),
        )
        .unwrap();
        assert!(
            r.result["items"].as_array().map(Vec::len).unwrap_or(0) > 0,
            "启用后插槽必须回来"
        );
        let left = with_db(|db| db.ns_get(PLUGIN_STATE_NS, PLUGIN_STATE_KEY)).unwrap();
        assert_eq!(left, None, "全启用是默认态，不该留一行空名单");

        // 入参校验：未知 id / 非布尔 / 缺 id 都要明确报错，不静默 no-op。
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_set_enabled",
            &json!({"pluginId":"com.acme.nope","enabled":false}),
        )
        .unwrap();
        assert!(!r.ok, "未知插件必须报错");
        assert!(
            r.error.unwrap_or_default().contains("com.acme.nope"),
            "报错要带上那个 id，否则用户不知道该去查哪个插件"
        );
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_set_enabled",
            &json!({"pluginId":"com.fluxhub.core.mpv","enabled":"false"}),
        )
        .unwrap();
        assert!(!r.ok, "字符串 \"false\" 不能当布尔用");
        assert!(r.error.unwrap_or_default().contains("布尔"));
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_set_enabled",
            &json!({"enabled":true}),
        )
        .unwrap();
        assert!(!r.ok);
        assert!(r.error.unwrap_or_default().contains("pluginId"));

        // 没有持久库时：命令照样生效（本次会话），但必须自报 ephemeral。
        storage_shutdown(); // 顺带丢掉注册表
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_set_enabled",
            &json!({"pluginId":"com.fluxhub.core.mpv","enabled":false}),
        )
        .unwrap();
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(
            r.result["storage"], "ephemeral",
            "临时库必须自报，不许假装存下了"
        );
        let scan = dispatch_shared(HostShell::LinuxWebKit, "plugin_scan_all", &json!({})).unwrap();
        assert_eq!(
            enabled_of(&scan.result, "com.fluxhub.core.mpv"),
            Some(false)
        );

        storage_shutdown();
        match prev {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 启停贯穿播放链路：播放准入读的是同一份进程级启用集，停用驱动就拒绝。
    /// 这条把「界面灰了按钮、引擎照旧起」的退化钉死在宿主层。
    #[test]
    fn playback_admission_follows_the_process_enabled_set() {
        let _global = crate::kernel::storage::test_env::lock();
        let key = "FLUXHUB_DATA_DIR";
        let prev = std::env::var_os(key);
        let dir = std::env::temp_dir().join(format!("fluxhub-admission-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::env::set_var(key, &dir);
        storage_shutdown();
        assert!(storage_init().is_ok());

        // 默认全启用：准入，且驱动/component 都从 manifest 解析出来（不硬编码）。
        let a = playback_admission();
        assert!(a.admissible, "{:?}", a.reason);
        assert_eq!(a.driver.as_deref(), Some("com.fluxhub.core.mpv"));
        assert_eq!(a.component.as_deref(), Some("core.player.view"));
        assert!(a.reason.is_none());

        // 停用 core.mpv → 立刻不准入；理由指回设置页，壳可直接回给前端。
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_set_enabled",
            &json!({"pluginId":"com.fluxhub.core.mpv","enabled":false}),
        )
        .unwrap();
        assert!(r.ok, "{:?}", r.error);
        let a = playback_admission();
        assert!(!a.admissible, "停用播放驱动后不得准入");
        assert!(a.driver.is_none());
        assert!(
            a.reason.as_deref().is_some_and(|s| s.contains("重新启用")),
            "拒绝理由要告诉用户去哪恢复：{:?}",
            a.reason
        );

        // 重启语义：丢掉注册表再查（= 新进程），停用态还在 → 仍拒绝。
        plugins_shutdown();
        let a = playback_admission();
        assert!(!a.admissible, "重启后启用集没恢复，播放会悄悄放行");

        // 重新启用 → 恢复准入并带回组件归属。
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_set_enabled",
            &json!({"pluginId":"com.fluxhub.core.mpv","enabled":true}),
        )
        .unwrap();
        assert!(r.ok);
        let a = playback_admission();
        assert!(a.admissible);
        assert_eq!(a.driver.as_deref(), Some("com.fluxhub.core.mpv"));

        // 临时库（没有持久库）时：命令仍生效，准入跟着走——本次会话一致。
        storage_shutdown();
        dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_set_enabled",
            &json!({"pluginId":"com.fluxhub.core.mpv","enabled":false}),
        )
        .unwrap();
        assert!(!playback_admission().admissible, "本次会话内停用必须生效");

        storage_shutdown();
        match prev {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 遥控器接入：前端只报「按了哪个键」，翻译由宿主查表完成；
    /// 键表跟着启用集走——停用 profile 插件后不再命中，停用核心键表后彻底失效。
    #[test]
    fn remote_keys_are_translated_host_side_and_follow_the_enable_set() {
        let _global = crate::kernel::storage::test_env::lock();
        let key = "FLUXHUB_DATA_DIR";
        let prev = std::env::var_os(key);
        let dir = std::env::temp_dir().join(format!(
            "fluxhub-remote-{}-{}",
            std::process::id(),
            now_ms()
        ));
        std::fs::remove_dir_all(&dir).ok();
        std::env::set_var(key, &dir);
        storage_shutdown();
        assert!(storage_init().is_ok());

        // 默认启用 g23pro：诊断能看到它的键表。
        let s = dispatch_shared(HostShell::LinuxWebKit, "input_state", &json!({})).unwrap();
        assert!(s.ok, "{:?}", s.error);
        assert_eq!(s.result["keyboard"], true);
        assert!(
            s.result["profiles"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["plugin"] == "com.acme.g23pro"),
            "默认应能看到遥控器 profile：{}",
            s.result
        );

        // 音量键 → volume_up：动作由宿主查表得出，前端没有选择权。
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "input_key",
            &json!({"key":"AudioVolumeUp","state":"down"}),
        )
        .unwrap();
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(r.result["actions"][0]["id"], "volume_up", "{}", r.result);

        // 数字键累计后提交：`12` 不是 `1`、`2` 两次动作。
        for k in ["1", "2"] {
            let r = dispatch_shared(
                HostShell::LinuxWebKit,
                "input_key",
                &json!({"key":k,"state":"down"}),
            )
            .unwrap();
            assert!(r.ok, "{:?}", r.error);
            assert_eq!(
                r.result["actions"][0]["id"],
                "x.fluxhub.player.channel_digit"
            );
        }
        let r = dispatch_shared(HostShell::LinuxWebKit, "input_commit", &json!({})).unwrap();
        assert_eq!(r.result["channel"], 12, "{}", r.result);

        // 不认的键不许编动作（前端伪造按键也拿不到插件动作）。
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "input_key",
            &json!({"key":"F13","state":"down"}),
        )
        .unwrap();
        assert!(r.ok);
        assert!(
            r.result["actions"].as_array().unwrap().is_empty(),
            "{}",
            r.result
        );

        // 停用遥控器 profile → 键表消失；核心键表兜底仍在（不静默失灵）。
        dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_set_enabled",
            &json!({"pluginId":"com.acme.g23pro","enabled":false}),
        )
        .unwrap();
        let s = dispatch_shared(HostShell::LinuxWebKit, "input_state", &json!({})).unwrap();
        assert!(
            s.result["profiles"].as_array().unwrap().is_empty(),
            "停用后不该再看到键表：{}",
            s.result
        );
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "input_key",
            &json!({"key":"AudioVolumeMute","state":"down"}),
        )
        .unwrap();
        assert_eq!(
            r.result["actions"][0]["id"], "x.fluxhub.player.volume_mute",
            "{}",
            r.result
        );

        // 停用核心键表 → 遥控映射彻底失效，且必须说明原因。
        dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_set_enabled",
            &json!({"pluginId":"com.fluxhub.core.keyboard","enabled":false}),
        )
        .unwrap();
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "input_key",
            &json!({"key":"AudioVolumeUp","state":"down"}),
        )
        .unwrap();
        assert!(r.ok);
        assert!(
            r.result["actions"].as_array().unwrap().is_empty(),
            "{}",
            r.result
        );
        assert!(
            r.result["reason"]
                .as_str()
                .unwrap_or_default()
                .contains("核心键表已停用"),
            "失效必须给原因：{}",
            r.result
        );

        storage_shutdown();
        // 单例里还留着「停用了 core.keyboard」——不丢会给后面的测试留下一份脏启用集。
        plugins_shutdown();
        match prev {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// P3：schema 随插件清单下发；config.json 备份能完整恢复，且坏输入有明确报错。
    #[test]
    fn p3_schema_and_config_backup_roundtrip() {
        let _global = crate::kernel::storage::test_env::lock();
        let key = "FLUXHUB_DATA_DIR";
        let prev = std::env::var_os(key);
        let dir =
            std::env::temp_dir().join(format!("fluxhub-p3-{}-{}", std::process::id(), now_ms()));
        std::fs::remove_dir_all(&dir).ok();
        std::env::set_var(key, &dir);
        storage_shutdown();
        assert!(storage_init().is_ok());

        // schema 必须来自 manifest，不是前端硬编码；core.mpv 的字段是真实声明。
        let scan = dispatch_shared(HostShell::LinuxWebKit, "plugin_scan_all", &json!({})).unwrap();
        assert!(scan.ok, "{:?}", scan.error);
        let mpv = scan
            .result
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "com.fluxhub.core.mpv")
            .expect("清单里应有 core.mpv");
        let schema = &mpv["configSchema"];
        assert_eq!(
            schema["properties"]["hwdec"]["enum"],
            json!(["auto", "yes", "no"])
        );
        assert_eq!(schema["properties"]["subtitleSize"]["type"], "number");

        for cmd in ["plugin_config_export", "plugin_config_import"] {
            assert!(SHARED_COMMANDS.contains(&cmd), "{cmd} 必须进共享命令表");
        }

        let set = |id: &str, cfg: Value| {
            dispatch_shared(
                HostShell::LinuxWebKit,
                "plugin_config_set",
                &json!({"pluginId": id, "config": cfg}),
            )
            .unwrap()
        };
        assert!(
            set(
                "com.fluxhub.core.mpv",
                json!({"hwdec": "auto", "subtitleSize": 24})
            )
            .ok
        );
        assert!(set("com.fluxhub.core.m3u", json!({"url": "http://x/list.m3u"})).ok);

        let exp =
            dispatch_shared(HostShell::LinuxWebKit, "plugin_config_export", &json!({})).unwrap();
        assert!(exp.ok, "{:?}", exp.error);
        assert_eq!(exp.result["format"], "fluxhub.plugin-config");
        assert_eq!(exp.result["v"], 1);
        assert_eq!(exp.result["configs"].as_array().unwrap().len(), 2);
        assert_eq!(exp.result["storage"], "persistent");
        // 导出的是对象，不是被转义一遍的字符串（列表按 plugin_id 排，先按 id 找）。
        let exported_mpv = exp.result["configs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["pluginId"] == "com.fluxhub.core.mpv")
            .unwrap();
        assert_eq!(exported_mpv["config"]["hwdec"], "auto");

        for id in ["com.fluxhub.core.mpv", "com.fluxhub.core.m3u"] {
            let r = dispatch_shared(
                HostShell::LinuxWebKit,
                "plugin_config_delete",
                &json!({"pluginId": id}),
            )
            .unwrap();
            assert!(r.ok);
        }
        let after =
            dispatch_shared(HostShell::LinuxWebKit, "plugin_config_list", &json!({})).unwrap();
        assert_eq!(after.result["count"], 0);

        let payload = json!({ "v": exp.result["v"], "configs": exp.result["configs"] });
        let imp = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_config_import",
            &json!({"payload": payload}),
        )
        .unwrap();
        assert!(imp.ok, "{:?}", imp.error);
        assert_eq!(imp.result["applied"], 2);
        let got = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_config_get",
            &json!({"pluginId":"com.fluxhub.core.m3u"}),
        )
        .unwrap();
        assert_eq!(got.result["config"]["url"], "http://x/list.m3u");

        // 重复 id 后者胜出，只写一次；未知插件默认拒绝，skipUnknown 时跳过并报名字。
        let dup = json!({"payload":{"v":1,"configs":[
            {"pluginId":"com.fluxhub.core.mpv","config":{"hwdec":"no"},"updatedAt":10},
            {"pluginId":"com.fluxhub.core.mpv","config":{"hwdec":"yes"},"updatedAt":20}
        ]}});
        let imp = dispatch_shared(HostShell::LinuxWebKit, "plugin_config_import", &dup).unwrap();
        assert!(imp.ok, "{:?}", imp.error);
        assert_eq!(imp.result["applied"], 1, "同一 id 不该写两行");
        let got = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_config_get",
            &json!({"pluginId":"com.fluxhub.core.mpv"}),
        )
        .unwrap();
        assert_eq!(got.result["config"]["hwdec"], "yes");

        let unknown =
            json!({"payload":{"v":1,"configs":[{"pluginId":"com.acme.gone","config":{}}]}});
        let r = dispatch_shared(HostShell::LinuxWebKit, "plugin_config_import", &unknown).unwrap();
        assert!(!r.ok, "未知插件默认必须拒绝");
        assert!(r.error.unwrap_or_default().contains("未装载"));
        let unknown_skip = json!({"payload":{"v":1,"configs":[{"pluginId":"com.acme.gone","config":{}}]},"skipUnknown":true});
        let r = dispatch_shared(
            HostShell::LinuxWebKit,
            "plugin_config_import",
            &unknown_skip,
        )
        .unwrap();
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(r.result["applied"], 0);
        assert_eq!(r.result["skipped"][0]["pluginId"], "com.acme.gone");

        // 形态错误一律明确报错，不静默改库。
        for bad in [
            json!({}),
            json!({"payload":[]}),
            json!({"payload":{"v":99,"configs":[]}}),
            json!({"payload":{"v":1,"configs":{}}}),
            json!({"payload":{"v":1,"configs":[{"config":{}}]}}),
            json!({"payload":{"v":1,"configs":[{"pluginId":"com.fluxhub.core.mpv","config":"nope"}]}}),
            json!({"payload":{"v":1,"configs":[{"pluginId":"../bad","config":{}}]}}),
        ] {
            let r = dispatch_shared(HostShell::LinuxWebKit, "plugin_config_import", &bad).unwrap();
            assert!(!r.ok, "坏备份必须报错：{bad}");
        }

        storage_shutdown();
        let r =
            dispatch_shared(HostShell::LinuxWebKit, "plugin_config_export", &json!({})).unwrap();
        assert!(r.ok);
        assert_eq!(r.result["storage"], "ephemeral", "没有库时不能假装导出成功");
        match prev {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    fn b64_encode(bytes: &[u8]) -> String {
        const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
        for chunk in bytes.chunks(3) {
            let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
            let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
            let n = ((chunk[0] as u32) << 16) | (b1 << 8) | b2;
            out.push(T[(n >> 18) as usize & 63] as char);
            out.push(T[(n >> 12) as usize & 63] as char);
            out.push(if chunk.len() > 1 {
                T[(n >> 6) as usize & 63] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                T[n as usize & 63] as char
            } else {
                '='
            });
        }
        out
    }

    fn test_manifest(id: &str, name: &str, version: &str, permissions: &str) -> String {
        format!(
            r#"{{"id":"{id}","name":"{name}","version":"{version}","category":"ui_extension","lifecycle":{{"on_load":"init","on_suspend":"suspend","on_unload":"dispose"}},"runtime":"builtin","trust_level":"signed","permissions":[{permissions}],"contributes":{{"seams":[],"slots":["view"],"actions":[]}}}}"#
        )
    }

    fn call(name: &str, args: Value) -> HostReply {
        dispatch_shared(HostShell::LinuxWebKit, name, &args)
            .unwrap_or_else(|| panic!("{name} 不在共享命令表"))
    }

    /// `.fxp` 九步安装（宿主命令版）：仓库真实包 → inspect（①–⑥）→ commit（⑦–⑨）→
    /// 注册表出现（默认禁用）→ 落库 → 模拟重启后仍在；启用后再重启保持启用。
    #[test]
    fn plugin_install_nine_steps_repo_and_persist_across_restart() {
        let _global = crate::kernel::storage::test_env::lock();
        let key = "FLUXHUB_DATA_DIR";
        let prev = std::env::var_os(key);
        let dir = std::env::temp_dir().join(format!(
            "fluxhub-install-{}-{}",
            std::process::id(),
            now_ms()
        ));
        std::fs::remove_dir_all(&dir).ok();
        std::env::set_var(key, &dir);
        storage_shutdown();
        plugins_shutdown();
        assert!(storage_init().is_ok(), "临时库应能初始化");

        for cmd in [
            "plugin_repo_list",
            "plugin_install_inspect",
            "plugin_install_commit",
        ] {
            assert!(SHARED_COMMANDS.contains(&cmd), "{cmd} 必须进共享命令表");
        }

        // 仓库列表来自真实嵌入包：13 条、事实字段齐全。
        let list = call("plugin_repo_list", json!({}));
        assert!(list.ok, "{:?}", list.error);
        let items = list.result.as_array().expect("repo 列表是数组");
        let repo_items: Vec<&Value> = items.iter().filter(|v| v["source"] == "repo").collect();
        assert_eq!(repo_items.len(), 13, "build/fxp 的 13 个真实包都要上架");
        assert!(
            items
                .iter()
                .all(|v| v["source"] == "repo" || v["source"] == "local"),
            "每条仓库记录都要标 source（repo / local）"
        );
        let xt = repo_items
            .iter()
            .find(|v| v["id"] == "com.acme.xtream")
            .expect("列表里应有 xtream");
        assert_eq!(xt["version"], "0.7.0");
        assert_eq!(xt["trust"], "signed");
        let sha = xt["sha256"].as_str().unwrap().to_string();
        let size = xt["size"].as_u64().unwrap();
        assert_eq!(sha.len(), 64);
        assert!(size > 0 && size < 65536);

        // 完整性闸：索引摘要/体积不符在进九步前就拒。
        let bad = call(
            "plugin_install_inspect",
            json!({
                "entryId": "com.acme.xtream", "expectSha256": "0".repeat(64), "expectSize": size, "mode": "install"
            }),
        );
        assert!(!bad.ok);
        assert!(bad.error.unwrap_or_default().contains("E_HASH_MISMATCH"));
        let bad = call(
            "plugin_install_inspect",
            json!({
                "entryId": "com.acme.xtream", "expectSha256": sha, "expectSize": size + 1, "mode": "install"
            }),
        );
        assert!(!bad.ok);
        assert!(bad.error.unwrap_or_default().contains("E_SIZE_MISMATCH"));

        // ①–⑥：返回计划，不触碰注册表。
        let r = call(
            "plugin_install_inspect",
            json!({
                "entryId": "com.acme.xtream", "expectSha256": sha, "expectSize": size, "mode": "install"
            }),
        );
        assert!(r.ok, "{:?}", r.error);
        let plan = &r.result;
        assert_eq!(plan["id"], "com.acme.xtream");
        assert_eq!(plan["mode"], "install");
        assert_eq!(plan["trust"], "signed");
        assert_eq!(plan["needsUserConfirm"], false);
        assert_eq!(plan["steps"].as_array().map(Vec::len), Some(6));
        let ticket = plan["ticket"].as_str().unwrap().to_string();
        let scan = call("plugin_scan_all", json!({}));
        assert!(
            scan.result
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["id"] != "com.acme.xtream"),
            "inspect 不应写注册表"
        );

        // ticket 不匹配必须拒绝，不能提交别的计划。
        let wrong = call(
            "plugin_install_commit",
            json!({"ticket": "fxp-wrong", "confirm": false}),
        );
        assert!(!wrong.ok);
        assert!(wrong.error.unwrap_or_default().contains("E_TICKET"));

        // ⑦–⑨：提交 → 注册表出现且默认禁用 → 清单缓存 / 已装记录落库。
        let c = call(
            "plugin_install_commit",
            json!({"ticket": ticket, "confirm": false}),
        );
        assert!(c.ok, "{:?}", c.error);
        assert_eq!(c.result["id"], "com.acme.xtream");
        assert_eq!(c.result["version"], "0.7.0");
        assert_eq!(c.result["enabled"], false, "市场安装默认禁用");
        assert_eq!(c.result["storage"], "persistent");
        let scan = call("plugin_scan_all", json!({}));
        let item = scan
            .result
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "com.acme.xtream")
            .expect("装完应在注册表里");
        assert_eq!(item["version"], "0.7.0");
        assert_eq!(item["enabled"], false);
        assert_eq!(
            item["origin"], "sideload",
            "从仓库 .fxp 安装的条目来源是侧载"
        );
        assert_eq!(item["sha256"], sha, "扫描要带已装包真实摘要");
        assert_eq!(item["size"].as_u64(), Some(size), "扫描要带已装包真实体积");
        assert_eq!(
            item["configSchema"]["properties"]["base"]["type"], "string",
            "清单 schema 随插件下发"
        );
        // 未装 .fxp 的内置插件：来源 builtin，没有包摘要/体积。
        let core = scan
            .result
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "com.fluxhub.core.mpv")
            .expect("内置插件仍在");
        assert_eq!(core["origin"], "builtin");
        assert!(
            core["sha256"].is_null() && core["size"].is_null(),
            "内置插件没有 .fxp 包摘要/体积"
        );
        assert_eq!(
            with_db(|db| db.ns_get("market.catalog", "com.acme.xtream.version"))
                .unwrap()
                .as_deref(),
            Some("0.7.0")
        );

        // 重复安装同 id → E_CONFLICT（不降级/不重装）
        let dup = call(
            "plugin_install_inspect",
            json!({
                "entryId": "com.acme.xtream", "expectSha256": sha, "expectSize": size, "mode": "install"
            }),
        );
        assert!(!dup.ok);
        assert!(dup.error.unwrap_or_default().contains("E_CONFLICT"));

        // 重启（丢注册表 + 关库重开）：新装插件仍在，且保持默认禁用。
        plugins_shutdown();
        storage_shutdown();
        assert!(storage_init().is_ok());
        let scan = call("plugin_scan_all", json!({}));
        let item = scan
            .result
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "com.acme.xtream")
            .expect("重启后已装插件应恢复");
        assert_eq!(item["enabled"], false, "新装默认禁用要跨重启保持");
        assert_eq!(
            item["origin"], "sideload",
            "重启后来源仍按已装记录判定为侧载"
        );
        assert_eq!(item["sha256"], sha);

        // 启用后再重启：启用状态也要恢复。
        let en = call(
            "plugin_set_enabled",
            json!({"pluginId": "com.acme.xtream", "enabled": true}),
        );
        assert!(en.ok, "{:?}", en.error);
        plugins_shutdown();
        storage_shutdown();
        assert!(storage_init().is_ok());
        let scan = call("plugin_scan_all", json!({}));
        let item = scan
            .result
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "com.acme.xtream")
            .expect("重启后已装插件应恢复");
        assert_eq!(item["enabled"], true, "用户启用的已装插件重启后应保持启用");

        plugins_shutdown();
        storage_shutdown();
        match prev {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 卸载侧载插件：内核零残留 + 宿主五处落库全清 + 重启不复活；内置/未知 id 拒绝。
    #[test]
    fn plugin_uninstall_clears_every_store_and_does_not_resurrect() {
        let _global = crate::kernel::storage::test_env::lock();
        let key = "FLUXHUB_DATA_DIR";
        let prev = std::env::var_os(key);
        let dir = std::env::temp_dir().join(format!(
            "fluxhub-uninstall-{}-{}",
            std::process::id(),
            now_ms()
        ));
        std::fs::remove_dir_all(&dir).ok();
        std::env::set_var(key, &dir);
        storage_shutdown();
        plugins_shutdown();
        assert!(storage_init().is_ok(), "临时库应能初始化");

        assert!(
            SHARED_COMMANDS.contains(&"plugin_uninstall"),
            "卸载必须进共享命令表"
        );

        // 装一个仓库侧载包（真实 .fxp），拿到摘要/体积。
        let list = call("plugin_repo_list", json!({}));
        let xt = list
            .result
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "com.acme.xtream" && v["source"] == "repo")
            .unwrap()
            .clone();
        let sha = xt["sha256"].as_str().unwrap().to_string();
        let size = xt["size"].as_u64().unwrap();
        let r = call(
            "plugin_install_inspect",
            json!({
                "entryId": "com.acme.xtream", "expectSha256": sha, "expectSize": size, "mode": "install"
            }),
        );
        assert!(r.ok, "{:?}", r.error);
        let ticket = r.result["ticket"].as_str().unwrap().to_string();
        let c = call(
            "plugin_install_commit",
            json!({"ticket": ticket, "confirm": false}),
        );
        assert!(c.ok, "{:?}", c.error);
        // 启用 + 写配置 + 写 kv 配置域：这些是卸载必须一并清掉的用户数据。
        assert!(
            call(
                "plugin_set_enabled",
                json!({"pluginId": "com.acme.xtream", "enabled": true})
            )
            .ok
        );
        assert!(
            call(
                "plugin_config_set",
                json!({
                    "pluginId": "com.acme.xtream", "config": {"url": "http://x", "size": 18}
                })
            )
            .ok
        );
        with_db(|db| db.ns_set("com.acme.xtream", "cache", "stale")).unwrap();

        // 卸载前的落库证据都应在。
        assert_eq!(
            with_db(|db| db.ns_get("market.catalog", "com.acme.xtream.version"))
                .unwrap()
                .as_deref(),
            Some("0.7.0")
        );
        assert!(with_db(|db| db.plugin_config_load("com.acme.xtream"))
            .unwrap()
            .is_some());
        assert!(with_db(|db| db.ns_get("com.acme.xtream", "cache"))
            .unwrap()
            .is_some());
        assert!(installed_map().contains_key("com.acme.xtream"));

        // 卸载：residue=0、storage=persistent、无 problem。
        let u = call("plugin_uninstall", json!({"pluginId": "com.acme.xtream"}));
        assert!(u.ok, "{:?}", u.error);
        assert_eq!(u.result["id"], "com.acme.xtream");
        assert_eq!(u.result["residue"].as_u64(), Some(0), "内核卸载必须零残留");
        assert_eq!(u.result["storage"], "persistent");
        assert!(
            u.result["problem"].is_null(),
            "持久库卸载不该有落库问题：{:?}",
            u.result
        );

        // 注册表不再有该插件；其余内置插件不受影响。
        let scan = call("plugin_scan_all", json!({}));
        let arr = scan.result.as_array().unwrap();
        assert!(
            arr.iter().all(|v| v["id"] != "com.acme.xtream"),
            "卸载后注册表不该再有该插件"
        );
        assert!(
            arr.iter().any(|v| v["id"] == "com.fluxhub.core.mpv"),
            "卸载不能带走内置插件"
        );

        // 五处落库全清。
        assert!(
            !installed_map().contains_key("com.acme.xtream"),
            "已装记录要删"
        );
        assert_eq!(
            with_db(|db| db.ns_get("market.catalog", "com.acme.xtream.version")).unwrap(),
            None,
            "清单版本缓存要删"
        );
        assert!(
            with_db(|db| db.plugin_config_load("com.acme.xtream"))
                .unwrap()
                .is_none(),
            "插件配置要删"
        );
        assert!(
            with_db(|db| db.ns_get("com.acme.xtream", "cache"))
                .unwrap()
                .is_none(),
            "kv 配置域要清"
        );
        assert!(
            !with_db(|db| db.ns_get(PLUGIN_STATE_NS, PLUGIN_STATE_KEY))
                .unwrap()
                .map(|s| s.contains("com.acme.xtream"))
                .unwrap_or(false),
            "停用名单不该残留该 id"
        );

        // 重启：不复活（已装记录删了，build_registry 不会重建它）。
        plugins_shutdown();
        storage_shutdown();
        assert!(storage_init().is_ok());
        let scan = call("plugin_scan_all", json!({}));
        assert!(
            scan.result
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["id"] != "com.acme.xtream"),
            "卸载后重启不能复活"
        );

        // 内置插件（随宿主发行，无已装记录）不可卸载。
        let builtin = call(
            "plugin_uninstall",
            json!({"pluginId": "com.fluxhub.core.mpv"}),
        );
        assert!(!builtin.ok);
        assert!(builtin.error.unwrap_or_default().contains("E_BUILTIN"));
        // 完全未知的 id 也拒绝。
        let unknown = call("plugin_uninstall", json!({"pluginId": "com.nope.missing"}));
        assert!(!unknown.ok);
        assert!(unknown
            .error
            .unwrap_or_default()
            .contains("E_NOT_INSTALLED"));
        // 缺 id 明确报错，不是静默 no-op。
        let missing = call("plugin_uninstall", json!({}));
        assert!(!missing.ok);

        plugins_shutdown();
        storage_shutdown();
        match prev {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 危险权限 / 运行时不支持：确认边界与内核首片边界都要如实回错，不能假装成功。
    #[test]
    fn plugin_install_requires_confirm_for_dangerous_and_reports_kernel_limits() {
        let _global = crate::kernel::storage::test_env::lock();
        let key = "FLUXHUB_DATA_DIR";
        let prev = std::env::var_os(key);
        let dir = std::env::temp_dir().join(format!(
            "fluxhub-install-danger-{}-{}",
            std::process::id(),
            now_ms()
        ));
        std::fs::remove_dir_all(&dir).ok();
        std::env::set_var(key, &dir);
        storage_shutdown();
        plugins_shutdown();
        assert!(storage_init().is_ok());

        // 含 system 危险权限的签名包：inspect 要标 needsUserConfirm；commit 不确认必须拒。
        let m = test_manifest("com.test.danger", "危险测试", "1.0.0", r#""system""#);
        let fxp = installer::pack_fxp(&m, "<svg/>");
        let b64 = b64_encode(&fxp);
        let r = call(
            "plugin_install_inspect",
            json!({"base64": b64, "fileName": "danger.fxp", "mode": "install"}),
        );
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(r.result["needsUserConfirm"], true);
        assert_eq!(r.result["needsSecondConfirm"], false);
        assert_eq!(r.result["dangerousPermissions"], json!(["system"]));
        let ticket = r.result["ticket"].as_str().unwrap().to_string();
        let deny = call(
            "plugin_install_commit",
            json!({"ticket": ticket, "confirm": false}),
        );
        assert!(!deny.ok);
        assert!(deny.error.unwrap_or_default().contains("E_NEED_CONFIRM"));
        // 同一张 ticket 仍可用（确认前不丢计划）
        let ok = call(
            "plugin_install_commit",
            json!({"ticket": ticket, "confirm": true}),
        );
        assert!(ok.ok, "{:?}", ok.error);
        assert_eq!(ok.result["enabled"], false);

        // 仓库里的 quickjs 包（TVBox）：内核第 ⑧ 步已接入 vendored QuickJS——能装、
        // 默认禁用、启用后可被注册表视为真插件（BoxSource 由包内 entry/box.js 构造）。
        let list = call("plugin_repo_list", json!({}));
        let tv = list
            .result
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "com.acme.tvbox")
            .unwrap();
        let tv_sha = tv["sha256"].as_str().unwrap().to_string();
        let tv_size = tv["size"].as_u64().unwrap();
        let r = call(
            "plugin_install_inspect",
            json!({
                "entryId": "com.acme.tvbox", "expectSha256": tv_sha, "expectSize": tv_size, "mode": "install"
            }),
        );
        assert!(r.ok, "{:?}", r.error);
        let ticket = r.result["ticket"].as_str().unwrap().to_string();
        let c = call(
            "plugin_install_commit",
            json!({"ticket": ticket, "confirm": true}),
        );
        assert!(c.ok, "quickjs 包应能安装：{:?}", c.error);
        assert_eq!(c.result["enabled"], false, "新装默认禁用");
        let scan = call("plugin_scan_all", json!({}));
        let tv_item = scan
            .result
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "com.acme.tvbox")
            .expect("安装后应出现在插件清单");
        assert_eq!(tv_item["origin"], "sideload");
        assert_eq!(tv_item["enabled"], false);
        // 启用走 QuickJS 宿主：BoxSource 构造成功 → 状态翻转
        let en = call(
            "plugin_set_enabled",
            json!({"pluginId": "com.acme.tvbox", "enabled": true}),
        );
        assert!(en.ok, "{:?}", en.error);
        let scan = call("plugin_scan_all", json!({}));
        let tv_item = scan
            .result
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "com.acme.tvbox")
            .unwrap();
        assert_eq!(tv_item["enabled"], true, "启用后应为启用态");
        // 收尾卸掉（临时库），不给后续断言留残留
        let u = call("plugin_uninstall", json!({"pluginId": "com.acme.tvbox"}));
        assert!(u.ok, "{:?}", u.error);

        // 无 entryId/path/base64：明确报错。
        let none = call("plugin_install_inspect", json!({}));
        assert!(!none.ok);
        assert!(none.error.unwrap_or_default().contains("entryId"));

        plugins_shutdown();
        storage_shutdown();
        match prev {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 升级路径：同 id 更高版本走 commit_replace，保配置、保启停（启用中保持启用），重启后版本更新。
    #[test]
    fn plugin_update_replaces_same_id_and_keeps_enabled_state() {
        let _global = crate::kernel::storage::test_env::lock();
        let key = "FLUXHUB_DATA_DIR";
        let prev = std::env::var_os(key);
        let dir = std::env::temp_dir().join(format!(
            "fluxhub-update-{}-{}",
            std::process::id(),
            now_ms()
        ));
        std::fs::remove_dir_all(&dir).ok();
        std::env::set_var(key, &dir);
        storage_shutdown();
        plugins_shutdown();
        assert!(storage_init().is_ok());

        let v1 = installer::pack_fxp(
            &test_manifest("com.test.upd", "升级测试", "1.0.0", r#""local_config""#),
            "<svg/>",
        );
        let v2 = installer::pack_fxp(
            &test_manifest("com.test.upd", "升级测试", "1.1.0", r#""local_config""#),
            "<svg/>",
        );
        let r = call(
            "plugin_install_inspect",
            json!({"base64": b64_encode(&v1), "mode": "install"}),
        );
        assert!(r.ok, "{:?}", r.error);
        let c = call(
            "plugin_install_commit",
            json!({"ticket": r.result["ticket"], "confirm": false}),
        );
        assert!(c.ok, "{:?}", c.error);
        let en = call(
            "plugin_set_enabled",
            json!({"pluginId": "com.test.upd", "enabled": true}),
        );
        assert!(en.ok);
        // 写一份配置，升级后必须还在
        let cfg = call(
            "plugin_config_set",
            json!({"pluginId": "com.test.upd", "config": {"k": "v"}}),
        );
        assert!(cfg.ok, "{:?}", cfg.error);

        // 同版本/降级都必须拒；mode=install 同 id 也是冲突。
        let same = call(
            "plugin_install_inspect",
            json!({"base64": b64_encode(&v1), "mode": "update"}),
        );
        assert!(!same.ok);
        assert!(same.error.unwrap_or_default().contains("E_CONFLICT"));
        let downgrade = call(
            "plugin_install_inspect",
            json!({"base64": b64_encode(&v1), "mode": "auto"}),
        );
        assert!(!downgrade.ok);

        // 更高版本：mode=update → 替换，报告保留启用；注册表版本变 1.1.0 且仍启用。
        let up = call(
            "plugin_install_inspect",
            json!({"base64": b64_encode(&v2), "mode": "update"}),
        );
        assert!(up.ok, "{:?}", up.error);
        assert_eq!(up.result["mode"], "update");
        assert_eq!(up.result["replaces"], "1.0.0");
        let uc = call(
            "plugin_install_commit",
            json!({"ticket": up.result["ticket"], "confirm": false}),
        );
        assert!(uc.ok, "{:?}", uc.error);
        assert_eq!(uc.result["version"], "1.1.0");
        assert_eq!(uc.result["replaced"], "1.0.0");
        assert_eq!(uc.result["enabled"], true, "升级应保留原启用状态");
        let scan = call("plugin_scan_all", json!({}));
        let item = scan
            .result
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "com.test.upd")
            .expect("升级后仍在");
        assert_eq!(item["version"], "1.1.0");
        assert_eq!(item["enabled"], true);
        assert_eq!(item["origin"], "sideload");
        assert_eq!(
            item["sha256"],
            crate::shell::market::sha256_hex(&v2),
            "已装记录摘要要随升级替换为新包"
        );
        assert_eq!(item["size"].as_u64(), Some(v2.len() as u64));
        let got = call("plugin_config_get", json!({"pluginId": "com.test.upd"}));
        assert_eq!(got.result["config"]["k"], "v", "升级不应清掉插件配置");

        // 重启后仍是升级后的版本且启用。
        plugins_shutdown();
        storage_shutdown();
        assert!(storage_init().is_ok());
        let scan = call("plugin_scan_all", json!({}));
        let item = scan
            .result
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "com.test.upd")
            .expect("重启后还在");
        assert_eq!(item["version"], "1.1.0");
        assert_eq!(item["enabled"], true);
        assert_eq!(item["origin"], "sideload", "重启后侧载来源不丢");
        assert_eq!(item["sha256"], crate::shell::market::sha256_hex(&v2));

        plugins_shutdown();
        storage_shutdown();
        match prev {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 可选本机目录源（FLUXHUB_LOCAL_REPO_DIR）：只服务未上架侧载插件——
    /// 同 id 取最高版本、仓库/内置 id 跳过、列表标 source=local；装/升级复用两段式命令与
    /// commit_replace（保持启用）；列表过期时 expect 摘要闸挡在九步之前。
    #[test]
    fn local_repo_dir_lists_sideload_source_and_updates_from_card() {
        let _global = crate::kernel::storage::test_env::lock();
        let data_key = "FLUXHUB_DATA_DIR";
        let local_key = crate::shell::local_repo::ENV_DIR;
        let prev_data = std::env::var_os(data_key);
        let prev_local = std::env::var_os(local_key);
        let now = now_ms();
        let data_dir = std::env::temp_dir().join(format!(
            "fluxhub-localsrc-data-{}-{now}",
            std::process::id()
        ));
        let local_dir =
            std::env::temp_dir().join(format!("fluxhub-localsrc-dir-{}-{now}", std::process::id()));
        std::fs::remove_dir_all(&data_dir).ok();
        std::fs::remove_dir_all(&local_dir).ok();
        std::fs::create_dir_all(&local_dir).unwrap();
        std::env::set_var(data_key, &data_dir);
        std::env::set_var(local_key, &local_dir);
        storage_shutdown();
        plugins_shutdown();
        assert!(storage_init().is_ok());

        let v1 = installer::pack_fxp(
            &test_manifest("com.test.local", "本机源测试", "1.0.0", r#""local_config""#),
            "<svg/>",
        );
        let v2 = installer::pack_fxp(
            &test_manifest("com.test.local", "本机源测试", "1.1.0", r#""local_config""#),
            "<svg/>",
        );
        // 与本地仓库重复 id / 随宿主发行的内置 id：本机目录源里出现也必须被跳过。
        let dup_repo = installer::pack_fxp(
            &test_manifest("com.acme.xtream", "冒充仓库", "9.9.9", r#""local_config""#),
            "<svg/>",
        );
        let dup_core = installer::pack_fxp(
            &test_manifest(
                "com.fluxhub.core.mpv",
                "冒充内置",
                "9.9.9",
                r#""local_config""#,
            ),
            "<svg/>",
        );
        std::fs::write(local_dir.join("a-local.fxp"), &v1).unwrap();
        std::fs::write(local_dir.join("dup-repo.fxp"), &dup_repo).unwrap();
        std::fs::write(local_dir.join("dup-core.fxp"), &dup_core).unwrap();
        std::fs::write(local_dir.join("broken.fxp"), b"broken").unwrap();

        let sha1 = crate::shell::market::sha256_hex(&v1);
        let size1 = v1.len() as u64;
        let list = call("plugin_repo_list", json!({}));
        assert!(list.ok, "{:?}", list.error);
        let items = list.result.as_array().unwrap();
        assert_eq!(
            items.iter().filter(|v| v["source"] == "repo").count(),
            13,
            "仓库 13 个不动"
        );
        let locals: Vec<&Value> = items.iter().filter(|v| v["source"] == "local").collect();
        assert_eq!(locals.len(), 1, "只列出未上架的新 id：{locals:?}");
        let lp = locals[0];
        assert_eq!(lp["id"], "com.test.local");
        assert_eq!(lp["version"], "1.0.0");
        assert_eq!(lp["trust"], "signed");
        assert_eq!(lp["sha256"], sha1);
        assert_eq!(lp["size"].as_u64(), Some(size1));
        assert!(lp["path"]
            .as_str()
            .unwrap_or_default()
            .ends_with("a-local.fxp"));
        let xt = items.iter().find(|v| v["id"] == "com.acme.xtream").unwrap();
        assert_eq!(xt["version"], "0.7.0", "与本地仓库重复的 id 以仓库为准");

        // 绕过防护：目录里虽有仓库 id（com.acme.xtream）与内置 id（com.fluxhub.core.mpv）
        // 的同名冒充包，但从 entryId 预检必须走仓库/内置口径，绝不能解析成 local: 侧载包
        // 把宿主插件或仓库条目顶替掉。
        let spoof_repo = call(
            "plugin_install_inspect",
            json!({
                "entryId": "com.acme.xtream", "mode": "auto"
            }),
        );
        assert!(
            spoof_repo.ok,
            "仓库 id 应从编译期仓库取包：{:?}",
            spoof_repo.error
        );
        assert_eq!(
            spoof_repo.result["source"], "repo:com.acme.xtream",
            "仓库 id 不能被目录冒充包顶替"
        );
        assert_eq!(
            spoof_repo.result["version"], "0.7.0",
            "版本应来自仓库而非目录里的 9.9.9 冒充包"
        );
        let spoof_core = call(
            "plugin_install_inspect",
            json!({
                "entryId": "com.fluxhub.core.mpv", "mode": "auto"
            }),
        );
        assert!(!spoof_core.ok, "随宿主发行的内置 id 不得从本机目录源安装");
        assert!(spoof_core
            .error
            .unwrap_or_default()
            .contains("E_NO_PACKAGE"));

        // 完整性闸仍在前：索引摘要不符在进九步前拒。
        let bad = call(
            "plugin_install_inspect",
            json!({
                "entryId": "com.test.local", "expectSha256": "0".repeat(64), "expectSize": size1, "mode": "install"
            }),
        );
        assert!(!bad.ok);
        assert!(bad.error.unwrap_or_default().contains("E_HASH_MISMATCH"));

        // 从卡片装：entryId 由宿主解析到本机目录源 → 九步 ①–⑥ → ⑦–⑨ 落库。
        let r = call(
            "plugin_install_inspect",
            json!({
                "entryId": "com.test.local", "expectSha256": sha1, "expectSize": size1, "mode": "install"
            }),
        );
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(r.result["id"], "com.test.local");
        assert_eq!(r.result["mode"], "install");
        assert_eq!(r.result["source"], "local:com.test.local");
        let c = call(
            "plugin_install_commit",
            json!({"ticket": r.result["ticket"], "confirm": false}),
        );
        assert!(c.ok, "{:?}", c.error);
        assert_eq!(c.result["mode"], "install");
        assert_eq!(c.result["source"], "local:com.test.local");
        assert_eq!(c.result["enabled"], false, "新装默认禁用");
        let scan = call("plugin_scan_all", json!({}));
        let item = scan
            .result
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "com.test.local")
            .expect("装完应在注册表");
        assert_eq!(item["origin"], "sideload");
        assert_eq!(item["version"], "1.0.0");
        assert_eq!(item["sha256"], sha1);
        let en = call(
            "plugin_set_enabled",
            json!({"pluginId": "com.test.local", "enabled": true}),
        );
        assert!(en.ok, "{:?}", en.error);

        // 目录里换成更高版本：列表给 1.1.0（旧文件删掉），升级走 update 并保持启用。
        std::fs::remove_file(local_dir.join("a-local.fxp")).unwrap();
        std::fs::write(local_dir.join("a-local.fxp"), &v2).unwrap();
        let sha2 = crate::shell::market::sha256_hex(&v2);
        let size2 = v2.len() as u64;
        let list = call("plugin_repo_list", json!({}));
        let lp = list
            .result
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "com.test.local")
            .unwrap();
        assert_eq!(lp["source"], "local");
        assert_eq!(lp["version"], "1.1.0");
        assert_eq!(lp["sha256"], sha2);

        let up = call(
            "plugin_install_inspect",
            json!({
                "entryId": "com.test.local", "expectSha256": sha2, "expectSize": size2, "mode": "update"
            }),
        );
        assert!(up.ok, "{:?}", up.error);
        assert_eq!(up.result["mode"], "update");
        assert_eq!(up.result["replaces"], "1.0.0");
        let uc = call(
            "plugin_install_commit",
            json!({"ticket": up.result["ticket"], "confirm": false}),
        );
        assert!(uc.ok, "{:?}", uc.error);
        assert_eq!(uc.result["version"], "1.1.0");
        assert_eq!(uc.result["mode"], "update");
        assert_eq!(uc.result["enabled"], true, "升级保留启用状态");
        let scan = call("plugin_scan_all", json!({}));
        let item = scan
            .result
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "com.test.local")
            .unwrap();
        assert_eq!(item["version"], "1.1.0");
        assert_eq!(item["enabled"], true);
        assert_eq!(item["sha256"], sha2);
        assert_eq!(
            with_db(|db| db.ns_get("market.catalog", "com.test.local.version"))
                .unwrap()
                .as_deref(),
            Some("1.1.0")
        );

        // 列表拿到之后目录被换回旧包：前端带着旧列表的 expect 来预检 → 在九步前被完整性闸拦下。
        std::fs::write(local_dir.join("a-local.fxp"), &v1).unwrap();
        let stale = call(
            "plugin_install_inspect",
            json!({
                "entryId": "com.test.local", "expectSha256": sha2, "expectSize": size2, "mode": "update"
            }),
        );
        assert!(!stale.ok);
        let err = stale.error.unwrap_or_default();
        assert!(
            err.contains("E_HASH_MISMATCH") || err.contains("E_SIZE_MISMATCH"),
            "过期列表要被摘要/体积闸挡下：{err}"
        );

        plugins_shutdown();
        storage_shutdown();
        match prev_data {
            Some(v) => std::env::set_var(data_key, v),
            None => std::env::remove_var(data_key),
        }
        match prev_local {
            Some(v) => std::env::set_var(local_key, v),
            None => std::env::remove_var(local_key),
        }
        std::fs::remove_dir_all(&data_dir).ok();
        std::fs::remove_dir_all(&local_dir).ok();
    }
}

#[cfg(test)]
mod translation_cache_cmd_tests {
    use super::*;

    #[test]
    fn shared_translation_cache_commands_roundtrip() {
        let key = format!("summary:test-{}", std::process::id());
        let put = dispatch_shared(
            HostShell::WindowsTauri,
            "translation_cache_put",
            &json!({
                "key": key, "source": "hello", "from": "en", "to": "zh",
                "result": "你好", "backend": "online-openai", "createdAt": 1700000000000i64
            }),
        )
        .expect("命令必须注册到共享表");
        assert!(put.ok, "{:?}", put.error);
        let list = dispatch_shared(
            HostShell::WindowsTauri,
            "translation_cache_list",
            &json!({ "limit": 4096 }),
        )
        .unwrap();
        assert!(list.ok);
        let items = list.result["items"].as_array().unwrap();
        let row = items
            .iter()
            .find(|r| r["key"] == json!(key))
            .expect("写入的键必须能在列表里回读");
        assert_eq!(row["result"], "你好");
        assert_eq!(row["backend"], "online-openai");
        assert_eq!(row["createdAt"], 1700000000000i64);
        let del = dispatch_shared(
            HostShell::WindowsTauri,
            "translation_cache_delete",
            &json!({ "keys": [key] }),
        )
        .unwrap();
        assert!(del.ok);
        assert_eq!(del.result["removed"], 1);
        let after = dispatch_shared(
            HostShell::WindowsTauri,
            "translation_cache_list",
            &json!({ "limit": 4096 }),
        )
        .unwrap();
        assert!(after.result["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["key"] != json!(key)));
    }
}
