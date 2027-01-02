//! 常用插件聚合（§8.2 首批：core 6 + acme 6）+ G23 Pro 具名 profile（D8）。
pub mod catalog_sync;
pub mod core_keyboard;
pub mod core_list_single;
pub mod core_m3u;
pub mod core_mpv;
pub mod core_storage;
pub mod core_theme_a;
pub mod download_direct;
pub mod epg_xmltv;
pub mod g23pro;
pub mod local_file;
pub mod player;
pub mod s4_sources;
pub mod s4_tvbox;
pub mod s5_downloads;
pub mod s7_ai_chain;
pub mod s7_asr;
pub mod s8_reader;
pub mod script_adapter;
pub mod source_iptv;
pub mod subtitle_parser;
pub mod translate;
pub mod tts;
pub mod vodhub;

use crate::kernel::error::KernelError;
use crate::kernel::installer::GenericResourcePlugin;
use crate::kernel::manifest::{Manifest, Runtime};
use crate::kernel::registry::{Plugin, Registry};
use crate::seam::PlayEngineHandle;

/// 正则条目校验（直播源爬取 / 点播源配置共用）：非空、≤200 字符、可编译。
pub(crate) fn check_regex(pattern: &str) -> Result<(), String> {
    if pattern.is_empty() {
        return Err("正则不能为空".into());
    }
    if pattern.len() > 200 {
        return Err(format!("正则过长（{} > 200 字符）", pattern.len()));
    }
    regex::Regex::new(pattern).map_err(|e| format!("正则编译失败：{pattern}（{e}）"))?;
    Ok(())
}

/// 装载 12 项常用插件的全新注册表（O8 常用集预置）。
pub fn load_common_plugins() -> Result<Registry, crate::kernel::KernelError> {
    load_common_plugins_with(None)
}

/// **宿主运行集** = 常用 12 项 + 设备 profile（`com.acme.g23pro`）。
///
/// 为什么叠加而不并进常用集：O8 把"常用集 12 项"钉成对外口径（README / testkit 门禁②），
/// 而 G23 Pro 是**设备插件**（`input_provider` seam），只在宿主要翻译遥控按键时才需要。
/// 但"宿主装了什么"只能有一个定义——三个壳、遥控会话、设置页都从这一份取，
/// 否则会出现"某条路径看不到这个插件"的分叉（`load_common_plugins()` 里没有它）。
pub fn load_host_plugins() -> Result<Registry, crate::kernel::KernelError> {
    load_host_plugins_with(None)
}

pub fn load_host_plugins_with(
    engine: Option<PlayEngineHandle>,
) -> Result<Registry, crate::kernel::KernelError> {
    let mut reg = load_common_plugins_with(engine)?;
    reg.load(Box::new(g23pro::G23Pro::new()))?;
    // 另外三项随宿主发行的扩展能力（市场仓库也上架同 id 的 .fxp）：
    // 下载引擎 FluxDown / gallery-dl 与本地 ASR。平台执行在 Windows 壳，注册表只负责
    // 清单/启用集/配置表单——停用后壳侧命令会以同一份启用集拒绝。
    reg.load(Box::new(s5_downloads::ExternalDownload::fluxdown()))?;
    reg.load(Box::new(s5_downloads::ExternalDownload::gallery_dl()))?;
    reg.load(Box::new(s7_asr::LocalAsr::new()))?;
    Ok(reg)
}

/// 同上，但把真播放引擎注入 `core.mpv`（组合根用；插件本身不构造引擎）。
pub fn load_common_plugins_with(
    engine: Option<PlayEngineHandle>,
) -> Result<Registry, crate::kernel::KernelError> {
    let mut reg = Registry::new()?;
    let mpv = match engine {
        Some(h) => core_mpv::CoreMpv::with_engine(h),
        None => core_mpv::CoreMpv::new(),
    };
    let all: Vec<Box<dyn Plugin>> = vec![
        Box::new(mpv),
        Box::new(core_m3u::CoreM3u::new()),
        Box::new(core_storage::CoreStorage::new()),
        Box::new(core_keyboard::CoreKeyboard::new()),
        Box::new(core_theme_a::CoreThemeA::new()),
        Box::new(core_list_single::CoreListSingle::new()),
        Box::new(subtitle_parser::SubtitleParser::new()),
        Box::new(translate::TranslatePlugin::new()),
        Box::new(tts::TtsPlugin::new()),
        Box::new(local_file::LocalFilePlugin::new()),
        Box::new(epg_xmltv::EpgXmltvPlugin::new()),
        Box::new(download_direct::DownloadDirect::new()),
    ];
    for p in all {
        reg.load(p)?;
    }
    Ok(reg)
}

/// TVBox 内置示例 BoxJS：与随包发行的 `plugins/acme.tvbox/entry/box.js` 同一份源码。
pub const TVBOX_DEMO_SCRIPT: &str = include_str!("../../../plugins/acme.tvbox/entry/box.js");

fn builtin_manifest(json: &str) -> Manifest {
    serde_json::from_str(json).expect("built-in plugin manifest")
}

/// S4 三源插件工厂（按 manifest id 构造真实现）。
///
/// `load_s4_sources()`（长尾源预置）与宿主注册表（安装器第 ⑧ 步 / 启动重建）共用
/// 这一处：避免「测试里是真源适配器、宿主里只是空壳」的两套构造。
/// `script` 仅 TVBox 使用（None → 随宿主示例脚本）。
pub fn s4_source_plugin(manifest: &Manifest, script: Option<&str>) -> Option<Box<dyn Plugin>> {
    match manifest.id.as_str() {
        "com.acme.xtream" => Some(Box::new(s4_sources::XtreamSource::new(
            s4_sources::XtreamConfig::default(),
        ))),
        "com.acme.libretv" => Some(Box::new(s4_sources::LibreTvSource::new(
            "http://127.0.0.1:8080/api.php/provide/vod",
        ))),
        "com.acme.tvbox" => Some(Box::new(s4_tvbox::BoxSource::new(
            script.unwrap_or(TVBOX_DEMO_SCRIPT),
        ))),
        _ => None,
    }
}

/// 包内入口脚本（`runtime: quickjs` 的 `manifest.entry`，如 `entry/box.js`）→ UTF-8 源码。
pub fn entry_script_of(
    manifest: &Manifest,
    files: &[(String, Vec<u8>)],
) -> Result<String, KernelError> {
    let entry = manifest
        .entry
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            KernelError::ManifestInvalid(format!(
                "E_MANIFEST_INVALID: {} 的 runtime quickjs 必须声明 entry",
                manifest.id
            ))
        })?;
    let (_, data) = files.iter().find(|(n, _)| n == entry).ok_or_else(|| {
        KernelError::ManifestInvalid(format!(
            "E_MANIFEST_INVALID: {} 的安装包缺少入口脚本 {entry}",
            manifest.id
        ))
    })?;
    String::from_utf8(data.clone()).map_err(|_| {
        KernelError::ManifestInvalid(format!(
            "E_MANIFEST_INVALID: {} 的入口脚本 {entry} 不是 UTF-8 文本",
            manifest.id
        ))
    })
}

/// QuickJS 插件工厂：已知 S4 源 id → 真源适配器（TVBox 跑 BoxJS），其余 → `ScriptAdapter`。
pub fn quickjs_plugin(manifest: &Manifest, script: &str) -> Result<Box<dyn Plugin>, KernelError> {
    if let Some(p) = s4_source_plugin(manifest, Some(script)) {
        return Ok(p);
    }
    Ok(Box::new(script_adapter::ScriptAdapter::new(
        manifest.clone(),
        script,
    )?))
}

/// 从「清单 + 包内文件」构造插件：九步安装第 ⑧ 步与宿主启动重建共用的唯一工厂。
///
/// - `builtin`：已知 S4 源 id（xtream/libretv）→ 真源适配器，否则通用资源壳；
/// - `quickjs`：入口脚本取自包内 `manifest.entry`，按 [`quickjs_plugin`] 构造；
/// - 其余运行时（process / resource）明确拒绝，不假装装成功。
pub fn plugin_from_files(
    manifest: &Manifest,
    files: &[(String, Vec<u8>)],
) -> Result<Box<dyn Plugin>, KernelError> {
    match &manifest.runtime {
        Runtime::Builtin => Ok(s4_source_plugin(manifest, None)
            .unwrap_or_else(|| Box::new(GenericResourcePlugin::new(manifest.clone())))),
        Runtime::QuickJs => {
            let script = entry_script_of(manifest, files)?;
            quickjs_plugin(manifest, &script)
        }
        other => Err(KernelError::ManifestInvalid(format!(
            "E_MANIFEST_INVALID: runtime {other:?} not supported by this kernel"
        ))),
    }
}

/// S4 长尾源扩容：常用集 12 项之外，另装 XTream / TVBox / LibreTV 三插件。
/// 不进 `load_common_plugins()`——O8 首片市场仍只上常用集（testkit 门禁②保持 12）。
/// 宿主装载（服务宿主命令/设置页）与门禁走同一份 [`s4_source_plugin`] 工厂。
pub fn load_s4_sources() -> Result<Registry, crate::kernel::KernelError> {
    let mut reg = Registry::new()?;
    for json in [
        s4_sources::XTREAM_MANIFEST,
        s4_sources::LIBRETV_MANIFEST,
        s4_tvbox::TVBOX_MANIFEST,
    ] {
        let m = builtin_manifest(json);
        let p = s4_source_plugin(&m, None)
            .ok_or_else(|| crate::kernel::KernelError::ManifestInvalid("unknown s4 source id".into()))?;
        reg.load(p)?;
    }
    Ok(reg)
}
