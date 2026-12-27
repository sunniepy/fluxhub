//! 插件市场在线化契约内核（S11 · §4.10 安装链 / O8 常用集 / §661 市场 UI）。
//!
//! 与 `chrono.rs`/`flux_field.rs`/`theme.rs`/`state_memory.rs` 同构：**纯函数、无平台类型、无 I/O**。
//! 这里只定义「索引长什么样、什么算合法、怎么筛怎么排、这一版能不能装」，
//! 真正的网络拉取与 `.fxp` 下载由视图/宿主承担，落盘仍走 `kernel::installer` 九步。
//!
//! 三条容易在 UI 层写歪、因此必须下沉成契约的规则：
//! 1. **不降级**：候选版本低于已装版本一律拒装（`BlockReason::Downgrade`）。
//! 2. **内核门槛**：`min_kernel > 当前内核` 拒装，而不是装完在运行时崩。
//! 3. **依赖/冲突先判**：缺依赖或与已装互斥时，按钮就不该亮。

use serde::{Deserialize, Serialize};

use crate::kernel::manifest::{valid_plugin_id, Category, Manifest, Permission, TrustLevel};

/// 当前索引格式版本。格式不兼容时整份索引作废（不猜字段）。
pub const INDEX_SCHEMA: u32 = 1;

/// 单包体积上限（防御索引被塞超大包拖垮下载队列）。
pub const MAX_PACKAGE_BYTES: u64 = 64 * 1024 * 1024;

/// 市场认可的信任等级字符串（`tampered` 永不上架）。
pub const TRUST_LEVELS: &[&str] = &["official", "signed", "unsigned"];

/// 市场侧栏分类（直接取自内核 `Category`，避免两份权威漂移）。
pub fn categories() -> Vec<&'static str> {
    [
        Category::SourceProvider,
        Category::PlayEngine,
        Category::AsrProvider,
        Category::TranslateProvider,
        Category::TtsProvider,
        Category::DownloadProvider,
        Category::EpgProvider,
        Category::InputProvider,
        Category::StorageProvider,
        Category::UiExtension,
    ]
    .iter()
    .map(|c| c.as_str())
    .collect()
}

/// 五类权限（同样取自内核枚举）。
pub fn permissions() -> Vec<&'static str> {
    [
        Permission::Network,
        Permission::LocalFile,
        Permission::LocalConfig,
        Permission::Device,
        Permission::System,
    ]
    .iter()
    .map(|p| p.as_str())
    .collect()
}

/// 危险能力：设备与系统级权限，卡片上要标灰、启用前必须过权限清单。
pub fn is_dangerous_permission(p: &str) -> bool {
    matches!(p, "device" | "system")
}

// ───────────────────────────── semver ─────────────────────────────

/// 最小可用 semver（`major.minor.patch[-pre][+build]`）。不引第三方 crate：
/// 市场只需要「比大小」和「判不降级」，不需要完整 npm 语义。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Semver {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// 预发布标识（点分）。`None` 表示正式版，正式版恒大于同号预发布版。
    pub pre: Option<Vec<String>>,
}

impl Semver {
    /// 解析失败返回 `None`（调用方按「索引条目非法」处理，不猜默认值）。
    pub fn parse(raw: &str) -> Option<Semver> {
        let s = raw.trim();
        if s.is_empty() {
            return None;
        }
        // build 元数据对排序无意义，直接丢弃。
        let core_pre = s.split('+').next()?;
        let (core, pre_raw) = match core_pre.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (core_pre, None),
        };
        let mut it = core.split('.');
        let major = parse_num(it.next()?)?;
        let minor = parse_num(it.next()?)?;
        let patch = parse_num(it.next()?)?;
        if it.next().is_some() {
            return None;
        }
        let pre = match pre_raw {
            None => None,
            Some(p) => {
                let ids: Vec<String> = p.split('.').map(|x| x.to_string()).collect();
                if ids.iter().any(|x| {
                    x.is_empty() || !x.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                }) {
                    return None;
                }
                Some(ids)
            }
        };
        Some(Semver {
            major,
            minor,
            patch,
            pre,
        })
    }

    /// 是否为「候选可装入当前内核」的版本要求：`self <= kernel`。
    pub fn satisfied_by(&self, kernel: &Semver) -> bool {
        self.cmp(kernel) != std::cmp::Ordering::Greater
    }
}

fn parse_num(s: &str) -> Option<u64> {
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    // 拒绝前导零（`01`），避免 `1.01.0` 与 `1.1.0` 被视为同一版本。
    if s.len() > 1 && s.starts_with('0') {
        return None;
    }
    s.parse().ok()
}

impl Ord for Semver {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        self.major
            .cmp(&other.major)
            .then(self.minor.cmp(&other.minor))
            .then(self.patch.cmp(&other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                // 正式版 > 预发布版（1.0.0 > 1.0.0-rc.1）
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => cmp_pre(a, b),
            })
    }
}

impl PartialOrd for Semver {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn cmp_pre(a: &[String], b: &[String]) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    for (x, y) in a.iter().zip(b.iter()) {
        let nx = x.parse::<u64>().ok();
        let ny = y.parse::<u64>().ok();
        let ord = match (nx, ny) {
            (Some(i), Some(j)) => i.cmp(&j),
            // 数字标识小于字母标识（semver §11）
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => x.cmp(y),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

// ───────────────────────────── 索引模型 ─────────────────────────────

/// 市场索引中的一条上架记录。字段刻意与 `Manifest` 对齐（id/version/category/permissions/
/// depends_on/conflicts_with），另有市场专属的评分、下载量与包摘要。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub summary: String,
    pub category: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub rating: f32,
    pub downloads: u64,
    pub publisher: String,
    /// 要求的最小内核版本（含）。
    pub min_kernel: String,
    #[serde(default)]
    pub permissions: Vec<String>,
    pub trust: String,
    /// `.fxp` 的 sha256，小写十六进制 64 位。
    pub sha256: String,
    pub size: u64,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub conflicts_with: Vec<String>,
}

/// 一份完整索引（静态托管即一个 JSON 文件）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketIndex {
    pub schema_version: u32,
    pub generated_at: String,
    pub entries: Vec<MarketEntry>,
}

/// 索引校验问题。`code()` 返回稳定字符串，供门禁与 UI 直接展示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexIssue {
    SchemaVersion { got: u32 },
    BadId { id: String },
    DuplicateId { id: String },
    BadVersion { id: String, version: String },
    BadMinKernel { id: String, value: String },
    BadCategory { id: String, category: String },
    BadPermission { id: String, perm: String },
    BadTrust { id: String, trust: String },
    BadSha256 { id: String },
    BadRating { id: String },
    EmptyName { id: String },
    EmptySummary { id: String },
    ZeroSize { id: String },
    OversizePackage { id: String, size: u64 },
    SelfDependency { id: String },
}

impl IndexIssue {
    pub fn code(&self) -> &'static str {
        match self {
            IndexIssue::SchemaVersion { .. } => "schema_version",
            IndexIssue::BadId { .. } => "bad_id",
            IndexIssue::DuplicateId { .. } => "duplicate_id",
            IndexIssue::BadVersion { .. } => "bad_version",
            IndexIssue::BadMinKernel { .. } => "bad_min_kernel",
            IndexIssue::BadCategory { .. } => "bad_category",
            IndexIssue::BadPermission { .. } => "bad_permission",
            IndexIssue::BadTrust { .. } => "bad_trust",
            IndexIssue::BadSha256 { .. } => "bad_sha256",
            IndexIssue::BadRating { .. } => "bad_rating",
            IndexIssue::EmptyName { .. } => "empty_name",
            IndexIssue::EmptySummary { .. } => "empty_summary",
            IndexIssue::ZeroSize { .. } => "zero_size",
            IndexIssue::OversizePackage { .. } => "oversize_package",
            IndexIssue::SelfDependency { .. } => "self_dependency",
        }
    }
}

/// 全量校验：返回**所有**问题（不短路），顺序确定（按条目顺序，条目内按检查顺序）。
pub fn validate(index: &MarketIndex) -> Vec<IndexIssue> {
    let mut issues = Vec::new();
    if index.schema_version != INDEX_SCHEMA {
        issues.push(IndexIssue::SchemaVersion {
            got: index.schema_version,
        });
    }
    let known_cats = categories();
    let known_perms = permissions();
    // 去重必须用集合：`Vec::contains` 是 O(n²)，300 条索引就吃掉 4ms（性能基线门禁实测）。
    // 只做成员判定、不参与遍历，报告顺序仍按 entries 原序，行为不变。
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for e in &index.entries {
        if !valid_plugin_id(&e.id) {
            issues.push(IndexIssue::BadId { id: e.id.clone() });
        }
        if !seen.insert(e.id.as_str()) {
            issues.push(IndexIssue::DuplicateId { id: e.id.clone() });
        }
        if Semver::parse(&e.version).is_none() {
            issues.push(IndexIssue::BadVersion {
                id: e.id.clone(),
                version: e.version.clone(),
            });
        }
        if Semver::parse(&e.min_kernel).is_none() {
            issues.push(IndexIssue::BadMinKernel {
                id: e.id.clone(),
                value: e.min_kernel.clone(),
            });
        }
        if !known_cats.contains(&e.category.as_str()) {
            issues.push(IndexIssue::BadCategory {
                id: e.id.clone(),
                category: e.category.clone(),
            });
        }
        for p in &e.permissions {
            if !known_perms.contains(&p.as_str()) {
                issues.push(IndexIssue::BadPermission {
                    id: e.id.clone(),
                    perm: p.clone(),
                });
            }
        }
        if !TRUST_LEVELS.contains(&e.trust.as_str()) {
            issues.push(IndexIssue::BadTrust {
                id: e.id.clone(),
                trust: e.trust.clone(),
            });
        }
        if !is_sha256_hex(&e.sha256) {
            issues.push(IndexIssue::BadSha256 { id: e.id.clone() });
        }
        if !(0.0..=5.0).contains(&e.rating) || !e.rating.is_finite() {
            issues.push(IndexIssue::BadRating { id: e.id.clone() });
        }
        if e.name.trim().is_empty() {
            issues.push(IndexIssue::EmptyName { id: e.id.clone() });
        }
        if e.summary.trim().is_empty() {
            issues.push(IndexIssue::EmptySummary { id: e.id.clone() });
        }
        if e.size == 0 {
            issues.push(IndexIssue::ZeroSize { id: e.id.clone() });
        }
        if e.size > MAX_PACKAGE_BYTES {
            issues.push(IndexIssue::OversizePackage {
                id: e.id.clone(),
                size: e.size,
            });
        }
        if e.depends_on.iter().any(|d| d == &e.id) {
            issues.push(IndexIssue::SelfDependency { id: e.id.clone() });
        }
    }
    issues
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64
        && s.chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

// ───────────────────────────── 浏览 ─────────────────────────────

/// 排序键（评分优先为默认：市场首屏按口碑排）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortBy {
    #[default]
    Rating,
    Downloads,
    Name,
}

#[derive(Debug, Clone, Default)]
pub struct BrowseQuery {
    pub category: Option<String>,
    pub text: Option<String>,
    pub sort: SortBy,
}

/// 筛选 + 排序。排序恒以 `id` 收尾，保证不同运行/不同实现的语言序一致（确定性）。
pub fn browse<'a>(entries: &'a [MarketEntry], q: &BrowseQuery) -> Vec<&'a MarketEntry> {
    let needle = q
        .text
        .as_ref()
        .map(|t| t.trim().to_lowercase())
        .filter(|t| !t.is_empty());
    let mut hits: Vec<&MarketEntry> = entries
        .iter()
        .filter(|e| q.category.as_ref().is_none_or(|c| &e.category == c))
        .filter(|e| match &needle {
            None => true,
            Some(n) => {
                e.name.to_lowercase().contains(n)
                    || e.summary.to_lowercase().contains(n)
                    || e.id.to_lowercase().contains(n)
                    || e.tags.iter().any(|t| t.to_lowercase().contains(n))
            }
        })
        .collect();
    hits.sort_by(|a, b| match q.sort {
        SortBy::Rating => b
            .rating
            .total_cmp(&a.rating)
            .then(b.downloads.cmp(&a.downloads))
            .then_with(|| a.id.cmp(&b.id)),
        SortBy::Downloads => b.downloads.cmp(&a.downloads).then_with(|| a.id.cmp(&b.id)),
        SortBy::Name => a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)),
    });
    hits
}

// ───────────────────────────── 可装性 ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateLevel {
    Patch,
    Minor,
    Major,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockReason {
    /// 候选版本低于已装（市场不做降级，降级走离线包与人工确认）。
    Downgrade {
        from: String,
        to: String,
    },
    KernelTooOld {
        need: String,
        current: String,
    },
    DepsMissing(Vec<String>),
    Conflict(Vec<String>),
    /// 条目自身非法（版本/内核门槛解析失败）——索引校验已拦，这里防御式再拒。
    BadEntry(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// 未安装，可装。
    Install,
    /// 已是最新。
    UpToDate,
    /// 可更新，附带升级幅度（UI 据此显示 major 警示）。
    Update(UpdateLevel),
    Blocked(BlockReason),
}

/// 判定「点这个按钮会发生什么」。`installed` 为该 id 的已装版本（未装为 `None`）；
/// `installed_ids` 为全部已装 id（判依赖/冲突）。
pub fn decide(
    entry: &MarketEntry,
    installed: Option<&str>,
    installed_ids: &[String],
    kernel: &str,
) -> Decision {
    let Some(cand) = Semver::parse(&entry.version) else {
        return Decision::Blocked(BlockReason::BadEntry("bad version"));
    };
    let Some(min) = Semver::parse(&entry.min_kernel) else {
        return Decision::Blocked(BlockReason::BadEntry("bad min_kernel"));
    };
    let Some(kern) = Semver::parse(kernel) else {
        return Decision::Blocked(BlockReason::BadEntry("bad kernel version"));
    };
    if !min.satisfied_by(&kern) {
        return Decision::Blocked(BlockReason::KernelTooOld {
            need: entry.min_kernel.clone(),
            current: kernel.to_string(),
        });
    }
    let missing: Vec<String> = entry
        .depends_on
        .iter()
        .filter(|d| !installed_ids.iter().any(|i| i == *d))
        .cloned()
        .collect();
    if !missing.is_empty() {
        return Decision::Blocked(BlockReason::DepsMissing(missing));
    }
    let conflicts: Vec<String> = entry
        .conflicts_with
        .iter()
        .filter(|c| installed_ids.iter().any(|i| i == *c))
        .cloned()
        .collect();
    if !conflicts.is_empty() {
        return Decision::Blocked(BlockReason::Conflict(conflicts));
    }
    let Some(cur) = installed else {
        return Decision::Install;
    };
    let Some(inst) = Semver::parse(cur) else {
        return Decision::Blocked(BlockReason::BadEntry("bad installed version"));
    };
    match cand.cmp(&inst) {
        std::cmp::Ordering::Less => Decision::Blocked(BlockReason::Downgrade {
            from: cur.to_string(),
            to: entry.version.clone(),
        }),
        std::cmp::Ordering::Equal => Decision::UpToDate,
        std::cmp::Ordering::Greater => {
            let level = if cand.major != inst.major {
                UpdateLevel::Major
            } else if cand.minor != inst.minor {
                UpdateLevel::Minor
            } else {
                UpdateLevel::Patch
            };
            Decision::Update(level)
        }
    }
}

/// 风险摘要：卡片角标与「启用前权限清单」用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RiskSummary {
    pub permissions: usize,
    pub dangerous: usize,
    /// 无签名 → 顶部 2px 黄条 + 二次确认（§661 / §4.10.2 步骤⑦）。
    pub unsigned: bool,
    pub needs_confirm: bool,
}

pub fn risk(entry: &MarketEntry) -> RiskSummary {
    let dangerous = entry
        .permissions
        .iter()
        .filter(|p| is_dangerous_permission(p))
        .count();
    let unsigned = entry.trust == "unsigned";
    RiskSummary {
        permissions: entry.permissions.len(),
        dangerous,
        unsigned,
        needs_confirm: unsigned || dangerous > 0,
    }
}

// ───────────────────────────── 下载完整性 ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageError {
    SizeMismatch { expected: u64, got: u64 },
    HashMismatch { expected: String, got: String },
}

/// 下载后、进入安装九步前的完整性闸：体积与 sha256 都必须与索引一致。
/// 索引声称的摘要与真实字节不符时立即拒装，不把判断留给后续签名步骤。
pub fn verify_package(entry: &MarketEntry, bytes: &[u8]) -> Result<(), PackageError> {
    let got = bytes.len() as u64;
    if got != entry.size {
        return Err(PackageError::SizeMismatch {
            expected: entry.size,
            got,
        });
    }
    let digest = sha256_hex(bytes);
    if digest != entry.sha256 {
        return Err(PackageError::HashMismatch {
            expected: entry.sha256.clone(),
            got: digest,
        });
    }
    Ok(())
}

/// 小写十六进制 sha256（索引生成与下载校验共用同一实现，避免两处算法漂移）。
pub use crate::kernel::sha256_hex;

// ───────────────────────────── 索引生成 ─────────────────────────────

/// 由真实清单派生索引条目的附加元数据（本地仓库/CI 生成索引时填）。
pub struct RepoEntryMeta<'a> {
    pub summary: &'a str,
    pub sha256: &'a str,
    pub size: u64,
    pub min_kernel: &'a str,
    pub rating: f32,
    pub downloads: u64,
    pub publisher: &'a str,
    pub tags: &'a [&'a str],
}

/// 清单 → 市场条目。保证「索引里的 id/version/分类/权限/依赖」与包内清单逐字一致，
/// 避免上架信息与真实包漂移（门禁用真实 `plugins/*/flux.plugin.json` 校验）。
pub fn entry_from_manifest(m: &Manifest, meta: &RepoEntryMeta<'_>) -> MarketEntry {
    MarketEntry {
        id: m.id.clone(),
        name: m.name.clone(),
        version: m.version.clone(),
        summary: meta.summary.to_string(),
        category: m.category.as_str().to_string(),
        tags: meta.tags.iter().map(|t| t.to_string()).collect(),
        rating: meta.rating,
        downloads: meta.downloads,
        publisher: meta.publisher.to_string(),
        min_kernel: meta.min_kernel.to_string(),
        permissions: m
            .permissions
            .iter()
            .map(|p| p.as_str().to_string())
            .collect(),
        trust: match m.trust_level {
            TrustLevel::Official => "official",
            TrustLevel::Signed => "signed",
            TrustLevel::Unsigned => "unsigned",
            // 篡改包不得伪装成 unsigned 混过校验：原样写出，由 validate 判 bad_trust 拒上架。
            TrustLevel::Tampered => "tampered",
        }
        .to_string(),
        sha256: meta.sha256.to_string(),
        size: meta.size,
        depends_on: m.depends_on.clone(),
        conflicts_with: m.conflicts_with.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, version: &str) -> MarketEntry {
        MarketEntry {
            id: id.into(),
            name: id.into(),
            version: version.into(),
            summary: "s".into(),
            category: "source_provider".into(),
            tags: vec![],
            rating: 4.5,
            downloads: 10,
            publisher: "acme".into(),
            min_kernel: "0.6.0".into(),
            permissions: vec!["network".into()],
            trust: "signed".into(),
            sha256: "a".repeat(64),
            size: 1024,
            depends_on: vec![],
            conflicts_with: vec![],
        }
    }

    #[test]
    fn semver_orders_numerically_and_prerelease_below_release() {
        let p = |s| Semver::parse(s).unwrap();
        assert!(p("1.10.0") > p("1.9.9")); // 数字序，不是字典序
        assert!(p("1.0.0") > p("1.0.0-rc.1"));
        assert!(p("1.0.0-rc.2") > p("1.0.0-rc.1"));
        assert!(p("1.0.0-alpha") < p("1.0.0-beta"));
        assert_eq!(p("1.0.0+build9"), p("1.0.0")); // build 元数据不参与比较
        assert!(Semver::parse("1.0").is_none());
        assert!(Semver::parse("01.0.0").is_none()); // 前导零拒绝
        assert!(Semver::parse("1.0.0-").is_none());
    }

    #[test]
    fn validate_reports_all_defects_not_just_first() {
        let mut bad = entry("acme.demo", "x.y.z");
        bad.rating = 9.0;
        bad.sha256 = "zz".into();
        bad.category = "nope".into();
        bad.permissions = vec!["root".into()];
        bad.size = 0;
        let dup = entry("acme.demo", "1.0.0");
        let idx = MarketIndex {
            schema_version: 99,
            generated_at: "2026-12-09".into(),
            entries: vec![bad, dup],
        };
        let codes: Vec<&str> = validate(&idx).iter().map(|i| i.code()).collect();
        for want in [
            "schema_version",
            "bad_version",
            "bad_category",
            "bad_permission",
            "bad_sha256",
            "bad_rating",
            "zero_size",
            "duplicate_id",
        ] {
            assert!(codes.contains(&want), "缺少校验项 {want}，实际 {codes:?}");
        }
    }

    #[test]
    fn browse_filters_and_sorts_deterministically() {
        let mut a = entry("acme.a", "1.0.0");
        a.rating = 4.0;
        a.category = "tts_provider".into();
        let mut b = entry("acme.b", "1.0.0");
        b.rating = 4.8;
        b.category = "tts_provider".into();
        b.tags = vec!["语音".into()];
        let c = entry("acme.c", "1.0.0");
        let all = vec![a, b, c];

        let by_cat = browse(
            &all,
            &BrowseQuery {
                category: Some("tts_provider".into()),
                ..Default::default()
            },
        );
        assert_eq!(by_cat.len(), 2);
        assert_eq!(by_cat[0].id, "acme.b", "评分高者在前");

        let hit = browse(
            &all,
            &BrowseQuery {
                text: Some("语音".into()),
                ..Default::default()
            },
        );
        assert_eq!(hit.len(), 1);
        assert_eq!(hit[0].id, "acme.b");

        let by_name = browse(
            &all,
            &BrowseQuery {
                sort: SortBy::Name,
                ..Default::default()
            },
        );
        assert_eq!(
            by_name.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            ["acme.a", "acme.b", "acme.c"]
        );
    }

    #[test]
    fn decide_install_update_and_block_downgrade() {
        let e = entry("acme.a", "1.2.0");
        assert_eq!(decide(&e, None, &[], "0.6.0"), Decision::Install);
        assert_eq!(
            decide(&e, Some("1.1.0"), &[], "0.6.0"),
            Decision::Update(UpdateLevel::Minor)
        );
        assert_eq!(
            decide(&e, Some("1.1.9"), &[], "0.6.0"),
            Decision::Update(UpdateLevel::Minor)
        );
        assert_eq!(decide(&e, Some("1.2.0"), &[], "0.6.0"), Decision::UpToDate);
        assert_eq!(
            decide(&e, Some("2.0.0"), &[], "0.6.0"),
            Decision::Blocked(BlockReason::Downgrade {
                from: "2.0.0".into(),
                to: "1.2.0".into()
            })
        );
    }

    #[test]
    fn decide_blocks_kernel_deps_and_conflicts() {
        let mut e = entry("acme.a", "1.0.0");
        e.min_kernel = "0.9.0".into();
        assert_eq!(
            decide(&e, None, &[], "0.6.0"),
            Decision::Blocked(BlockReason::KernelTooOld {
                need: "0.9.0".into(),
                current: "0.6.0".into()
            })
        );

        e.min_kernel = "0.6.0".into();
        e.depends_on = vec!["acme.core".into()];
        assert_eq!(
            decide(&e, None, &["acme.other".into()], "0.6.0"),
            Decision::Blocked(BlockReason::DepsMissing(vec!["acme.core".into()]))
        );
        assert_eq!(
            decide(&e, None, &["acme.core".into()], "0.6.0"),
            Decision::Install
        );

        e.depends_on.clear();
        e.conflicts_with = vec!["acme.other".into()];
        assert_eq!(
            decide(&e, None, &["acme.other".into()], "0.6.0"),
            Decision::Blocked(BlockReason::Conflict(vec!["acme.other".into()]))
        );
    }

    #[test]
    fn risk_flags_dangerous_permissions_and_unsigned() {
        let mut e = entry("acme.a", "1.0.0");
        assert!(!risk(&e).needs_confirm, "签名+普通权限无需二次确认");
        e.permissions = vec!["network".into(), "device".into()];
        let r = risk(&e);
        assert_eq!(r.dangerous, 1);
        assert!(r.needs_confirm);
        e.permissions.clear();
        e.trust = "unsigned".into();
        let r = risk(&e);
        assert!(r.unsigned && r.needs_confirm && r.dangerous == 0);
    }

    #[test]
    fn entry_from_manifest_keeps_identity_fields_in_sync() {
        let json = include_str!("../../../plugins/acme.translate/flux.plugin.json");
        let m: Manifest = serde_json::from_str(json).expect("manifest");
        let meta = RepoEntryMeta {
            summary: "双语翻译",
            sha256: &"b".repeat(64),
            size: 2048,
            min_kernel: "0.6.0",
            rating: 4.6,
            downloads: 1200,
            publisher: "acme",
            tags: &["翻译", "字幕"],
        };
        let e = entry_from_manifest(&m, &meta);
        assert_eq!(e.id, m.id);
        assert_eq!(e.version, m.version);
        assert_eq!(e.category, m.category.as_str());
        assert_eq!(e.permissions.len(), m.permissions.len());
        assert_eq!(e.depends_on, m.depends_on);
    }

    #[test]
    fn verify_package_rejects_size_and_hash_mismatch() {
        let bytes = b"fake fxp payload";
        let mut e = entry("acme.a", "1.0.0");
        e.size = bytes.len() as u64;
        e.sha256 = sha256_hex(bytes);
        assert_eq!(verify_package(&e, bytes), Ok(()));

        e.size = 1;
        assert!(matches!(
            verify_package(&e, bytes),
            Err(PackageError::SizeMismatch { .. })
        ));

        e.size = bytes.len() as u64;
        e.sha256 = "a".repeat(64);
        assert!(matches!(
            verify_package(&e, bytes),
            Err(PackageError::HashMismatch { .. })
        ));
    }
}
