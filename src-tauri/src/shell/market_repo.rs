//! 本地静态插件仓库：把 `build/fxp/*.fxp` 编进宿主（三壳共享、零文件系统依赖）。
//!
//! 市场条目不再靠前端写死假 sha256/size：`plugin_repo_list` 直接读真实包字节，
//! 摘要与体积取实际打包结果；安装时宿主再按索引声明的体积/sha256 复核一遍，
//! 通过后才进入 `kernel::installer` 的九步安装。
//!
//! 仓库包由 `python3 scripts/pack_fxp.py` 从 `plugins/acme.*/flux.plugin.json` 打出，
//! `market_gate` 会逐个复核「包内清单 id == 仓库 id、验签通过」。
use crate::kernel::manifest::{Manifest, TrustLevel};
use crate::kernel::zip_reader::read_zip;
use crate::shell::market::sha256_hex;
use std::sync::OnceLock;

/// 仓库里的十三个真实 `.fxp`（id 即文件名，路径相对仓库根；编译期嵌入）。
pub const PACKAGES: &[(&str, &[u8])] = &[
    (
        "com.acme.asr",
        include_bytes!("../../../build/fxp/com.acme.asr.fxp"),
    ),
    (
        "com.acme.download-direct",
        include_bytes!("../../../build/fxp/com.acme.download-direct.fxp"),
    ),
    (
        "com.acme.fluxdown",
        include_bytes!("../../../build/fxp/com.acme.fluxdown.fxp"),
    ),
    (
        "com.acme.gallery-dl",
        include_bytes!("../../../build/fxp/com.acme.gallery-dl.fxp"),
    ),
    (
        "com.acme.epg-xmltv",
        include_bytes!("../../../build/fxp/com.acme.epg-xmltv.fxp"),
    ),
    (
        "com.acme.g23pro",
        include_bytes!("../../../build/fxp/com.acme.g23pro.fxp"),
    ),
    (
        "com.acme.libretv",
        include_bytes!("../../../build/fxp/com.acme.libretv.fxp"),
    ),
    (
        "com.acme.local-file",
        include_bytes!("../../../build/fxp/com.acme.local-file.fxp"),
    ),
    (
        "com.acme.subtitle-parser",
        include_bytes!("../../../build/fxp/com.acme.subtitle-parser.fxp"),
    ),
    (
        "com.acme.translate",
        include_bytes!("../../../build/fxp/com.acme.translate.fxp"),
    ),
    (
        "com.acme.tts",
        include_bytes!("../../../build/fxp/com.acme.tts.fxp"),
    ),
    (
        "com.acme.tvbox",
        include_bytes!("../../../build/fxp/com.acme.tvbox.fxp"),
    ),
    (
        "com.acme.xtream",
        include_bytes!("../../../build/fxp/com.acme.xtream.fxp"),
    ),
];

/// 一条仓库上架信息：事实字段全部取自包内清单与真实字节，展示文案由前端补齐。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoPackageInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub category: String,
    pub runtime: String,
    pub permissions: Vec<String>,
    pub depends_on: Vec<String>,
    pub conflicts_with: Vec<String>,
    pub trust: String,
    pub sha256: String,
    pub size: u64,
}

/// 信任等级字符串（与 `MarketEntry.trust` 的三值口径一致）。
pub fn trust_str(t: &TrustLevel) -> &'static str {
    match t {
        TrustLevel::Official => "official",
        TrustLevel::Signed => "signed",
        TrustLevel::Unsigned => "unsigned",
        // 篡改包永不上架，这里只为穷尽枚举。
        TrustLevel::Tampered => "tampered",
    }
}

/// 取仓库里某个 id 的包字节。
pub fn package(id: &str) -> Option<&'static [u8]> {
    PACKAGES
        .iter()
        .find(|(pid, _)| *pid == id)
        .map(|(_, bytes)| *bytes)
}

/// 解析一个 `.fxp` 的根清单（只读、不验签；验签在 `kernel::installer::inspect`）。
pub fn parse_manifest(bytes: &[u8]) -> Option<Manifest> {
    let entries = read_zip(bytes).ok()?;
    let m = entries.iter().find(|e| e.name == "flux.plugin.json")?;
    serde_json::from_slice::<Manifest>(&m.data).ok()
}

/// 编译期仓库列表缓存：包字节是 `include_bytes!` 静态内容，解析清单与 sha256 只需做一次；
/// 市场每次打开/安装后刷新/按 entryId 校验排除名单都调 `list()`，不再重复解 zip。
static LIST_CACHE: OnceLock<Vec<RepoPackageInfo>> = OnceLock::new();

/// 仓库上架列表。包损坏或清单与 id 不一致的条目直接跳过（不让坏包上架）。
pub fn list() -> Vec<RepoPackageInfo> {
    LIST_CACHE.get_or_init(build_list).clone()
}

fn build_list() -> Vec<RepoPackageInfo> {
    let mut out = Vec::with_capacity(PACKAGES.len());
    for (id, bytes) in PACKAGES {
        let Some(m) = parse_manifest(bytes) else {
            crate::elog!("[market_repo] 跳过无法解析的包：{id}");
            continue;
        };
        if m.id != *id {
            crate::elog!(
                "[market_repo] 跳过 id 不一致的包：{id}（清单写的是 {}）",
                m.id
            );
            continue;
        }
        out.push(RepoPackageInfo {
            id: m.id.clone(),
            name: m.name.clone(),
            version: m.version.clone(),
            category: m.category.as_str().to_string(),
            runtime: format!("{:?}", m.runtime),
            permissions: m
                .permissions
                .iter()
                .map(|p| p.as_str().to_string())
                .collect(),
            depends_on: m.depends_on.clone(),
            conflicts_with: m.conflicts_with.clone(),
            trust: trust_str(&m.trust_level).to_string(),
            sha256: sha256_hex(bytes),
            size: bytes.len() as u64,
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 本地静态仓库列表缓存：静态包字节不变时复用解析/摘要结果，且与 PACKAGES 一一对应。
    #[test]
    fn list_is_cached_and_covers_all_embedded_packages() {
        let first = list();
        let second = list();
        assert_eq!(first, second);
        assert_eq!(first.len(), PACKAGES.len(), "每个嵌入包都要上架");
        assert!(LIST_CACHE.get().is_some(), "首次调用后应填入 OnceLock 缓存");
        let ids: Vec<&str> = first.iter().map(|p| p.id.as_str()).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted, "仓库列表按 id 稳定排序");
    }
}
