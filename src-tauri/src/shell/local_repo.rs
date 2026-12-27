//! 可选「本机目录源」：把 `FLUXHUB_LOCAL_REPO_DIR` 第一层的 `.fxp` 列成侧载包来源。
//!
//! 只服务未上架、侧载安装的插件，补上 §22.6 最后一项「未上架插件的安装/更新判定」的
//! 可选形态：不内置任何目录、不联网，用户显式设置环境变量才生效。
//! - 环境变量没设 / 空白 / 不是目录 → 空列表，市场行为与未引入本模块时完全一致；
//! - 只看目录第一层的 `.fxp`（不递归），最多 [`MAX_LOCAL_FILES`] 个文件，每个都不超过
//!   [`crate::shell::market::MAX_PACKAGE_BYTES`]；
//! - 同一 id 有多个包取 semver 最高版本（同版本按文件名排序先到先得，结果确定）；
//! - `excluded` 里的 id（本地仓库已上架的 10 个 / 随宿主发行的内置插件）一律跳过：
//!   前者以编译期仓库为准，后者版本跟宿主走、不从本机目录更新；
//! - 这里只解析清单 + 现算真实字节摘要，验签/完整性仍在内核九步 ①–⑥ 的 `inspect` 里做。
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::shell::market::Semver;
use crate::shell::market_repo::{parse_manifest, trust_str};

/// 指向本机目录源的 ASCII 环境变量名（值为目录路径，可含空格，首尾空白忽略）。
pub const ENV_DIR: &str = "FLUXHUB_LOCAL_REPO_DIR";
/// 最多扫多少个 `.fxp`（防止指到下载目录/桌面时逐个解 zip 拖慢启动）。
pub const MAX_LOCAL_FILES: usize = 32;

/// 一条本机目录源记录：清单事实 + 真实字节摘要/体积 + 包文件路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPackage {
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
    pub path: String,
}

/// 环境变量指向的本机目录；没设 / 空白 / 不是目录都当关闭。
pub fn dir() -> Option<PathBuf> {
    let raw = std::env::var(ENV_DIR).ok()?;
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let path = PathBuf::from(raw);
    if !path.is_dir() {
        crate::elog!("[local_repo] {ENV_DIR}={raw} 不是目录，本机目录源关闭");
        return None;
    }
    Some(path)
}

/// 列出当前本机目录源（排除 `excluded` 里的 id）。未启用返回空。
pub fn list(excluded: &[String]) -> Vec<LocalPackage> {
    match dir() {
        Some(d) => list_in(&d, excluded),
        None => Vec::new(),
    }
}

/// 按 id 找本机目录源里的包（多版本取最高版本）。
///
/// `excluded` 与 [`list`] 同口径：调用方必须传入「编译期仓库 id + 随宿主发行的内置 id」，
/// 否则有人可用内置 id 在目录里放同 id 包，绕过列表过滤从 `entryId` 预检把宿主插件顶替掉。
pub fn find(id: &str, excluded: &[String]) -> Option<LocalPackage> {
    list(excluded).into_iter().find(|p| p.id == id)
}

/// 纯函数版扫描：直接给目录（测试用临时目录，不碰进程环境变量）。
pub fn list_in(dir: &Path, excluded: &[String]) -> Vec<LocalPackage> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        crate::elog!("[local_repo] 读不了目录 {}，按空处理", dir.display());
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_fxp(p))
        .collect();
    files.sort();
    if files.len() > MAX_LOCAL_FILES {
        crate::elog!(
            "[local_repo] 目录里 {} 个 .fxp，超过上限 {MAX_LOCAL_FILES}，只看前 {MAX_LOCAL_FILES} 个",
            files.len()
        );
        files.truncate(MAX_LOCAL_FILES);
    }

    // id → (版本, 记录)：同一 id 只留最高版本；BTreeMap 让输出按 id 稳定排序。
    let mut best: BTreeMap<String, (Semver, LocalPackage)> = BTreeMap::new();
    for path in files {
        let shown = path.display().to_string();
        let meta = match std::fs::metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                crate::elog!("[local_repo] 跳过 {shown}：{e}");
                continue;
            }
        };
        if meta.len() == 0 || meta.len() > crate::shell::market::MAX_PACKAGE_BYTES {
            crate::elog!(
                "[local_repo] 跳过 {shown}：体积 {} 不在 (0, {}] 内",
                meta.len(),
                crate::shell::market::MAX_PACKAGE_BYTES
            );
            continue;
        }
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                crate::elog!("[local_repo] 跳过 {shown}：{e}");
                continue;
            }
        };
        let Some(m) = parse_manifest(&bytes) else {
            crate::elog!("[local_repo] 跳过 {shown}：读不到 flux.plugin.json 清单");
            continue;
        };
        if excluded.iter().any(|x| x == &m.id) {
            continue;
        }
        let Some(ver) = Semver::parse(&m.version) else {
            crate::elog!(
                "[local_repo] 跳过 {shown}：版本号 {} 不是合法 semver",
                m.version
            );
            continue;
        };
        let pkg = LocalPackage {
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
            sha256: crate::shell::market::sha256_hex(&bytes),
            size: bytes.len() as u64,
            path: shown,
        };
        match best.get(&pkg.id) {
            Some((cur, _)) if *cur >= ver => {}
            _ => {
                best.insert(pkg.id.clone(), (ver, pkg));
            }
        }
    }
    best.into_values().map(|(_, p)| p).collect()
}

fn is_fxp(path: &Path) -> bool {
    path.extension()
        .and_then(|x| x.to_str())
        .map(|x| x.eq_ignore_ascii_case("fxp"))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(id: &str, name: &str, version: &str) -> String {
        format!(
            r#"{{"id":"{id}","name":"{name}","version":"{version}","category":"ui_extension","lifecycle":{{"on_load":"init","on_suspend":"suspend","on_unload":"dispose"}},"runtime":"builtin","trust_level":"signed","permissions":["local_config"],"contributes":{{"seams":[],"slots":["view"],"actions":[]}}}}"#
        )
    }

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "fluxhub-localrepo-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|x| x.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&d).expect("建临时目录");
        d
    }

    /// 同 id 多版本取最高；与仓库/内置重复的 id 排除；坏包与非 .fxp 文件跳过；摘要/体积取真实字节。
    #[test]
    fn list_in_picks_highest_version_and_skips_bad_or_excluded() {
        let dir = tmp_dir("scan");
        let v1 = crate::kernel::installer::pack_fxp(
            &manifest("com.test.local", "本机源测试", "1.0.0"),
            "<svg/>",
        );
        let v2 = crate::kernel::installer::pack_fxp(
            &manifest("com.test.local", "本机源测试", "1.10.0"),
            "<svg/>",
        );
        let v3 = crate::kernel::installer::pack_fxp(
            &manifest("com.test.local", "本机源测试", "1.9.0"),
            "<svg/>",
        );
        let excluded = crate::kernel::installer::pack_fxp(
            &manifest("com.test.excluded", "被排除", "2.0.0"),
            "<svg/>",
        );
        let other = crate::kernel::installer::pack_fxp(
            &manifest("com.test.other", "另一个", "0.3.0"),
            "<svg/>",
        );
        std::fs::write(dir.join("a.fxp"), &v1).unwrap();
        std::fs::write(dir.join("b.FXP"), &v2).unwrap(); // 扩展名大小写不敏感
        std::fs::write(dir.join("c.fxp"), &v3).unwrap();
        std::fs::write(dir.join("excl.fxp"), &excluded).unwrap();
        std::fs::write(dir.join("other.fxp"), &other).unwrap();
        std::fs::write(dir.join("bad.fxp"), b"not a zip").unwrap();
        std::fs::write(dir.join("note.txt"), b"ignored").unwrap();

        let got = list_in(&dir, &["com.test.excluded".to_string()]);
        let ids: Vec<&str> = got.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["com.test.local", "com.test.other"],
            "同 id 只留一条、排除名单跳过、坏包/非 .fxp 跳过"
        );

        let local = &got[0];
        assert_eq!(
            local.version, "1.10.0",
            "1.10.0 必须大于 1.9.0（按数字序而非字典序）"
        );
        assert_eq!(local.name, "本机源测试");
        assert_eq!(local.category, "ui_extension");
        assert_eq!(local.runtime, "Builtin");
        assert_eq!(local.permissions, vec!["local_config"]);
        assert_eq!(local.trust, "signed");
        assert_eq!(local.size, v2.len() as u64, "体积取真实包字节");
        assert_eq!(
            local.sha256,
            crate::shell::market::sha256_hex(&v2),
            "摘要取真实包字节"
        );
        assert!(
            local.path.ends_with("b.FXP"),
            "路径指向实际被选中的文件：{}",
            local.path
        );

        // 目录不存在 → 空（启用失败时不报错、不拖垮 plugin_repo_list）。
        assert!(list_in(&dir.join("no-such-subdir"), &[]).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }
}
