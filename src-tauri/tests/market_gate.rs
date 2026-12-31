//! 插件市场门禁（S11 · §4.10 安装链 / O8 常用集 / §661 市场 UI）。
//!
//! 三件事实必须由门禁锁死，而不是靠 UI 自觉：
//! 1. **索引合法**：真实 `plugins/*/flux.plugin.json` 派生出的索引零问题；
//! 2. **下载可信**：体积/sha256 不符在进安装链之前就被拒；
//! 3. **不降级、不越内核**：任何「按钮该不该亮」的判定都在内核里算完。

use std::path::{Path, PathBuf};

use fluxhub::kernel::installer::{
    commit, commit_replace, inspect, pack_fxp, AllowUnsignedDevVerifier, Sha256DevVerifier,
};
use fluxhub::kernel::manifest::Manifest;
use fluxhub::kernel::registry::Registry;
use fluxhub::shell::market::{
    browse, decide, entry_from_manifest, risk, sha256_hex, validate, verify_package, BlockReason,
    BrowseQuery, Decision, IndexIssue, MarketEntry, MarketIndex, PackageError, RepoEntryMeta,
    Semver, SortBy, UpdateLevel, INDEX_SCHEMA,
};

/// 当前内核版本（与 Cargo 包版本一致，索引 `min_kernel` 以此为门槛）。
const KERNEL: &str = env!("CARGO_PKG_VERSION");

/// 真实仓库：13 个上架插件（清单 + 图标都来自工作区，不造假数据）。
const REPO: &[(&str, &str, &str)] = &[
    (
        "com.acme.asr",
        include_str!("../../plugins/acme.asr/flux.plugin.json"),
        include_str!("../../plugins/acme.asr/icon.svg"),
    ),
    (
        "com.acme.download-direct",
        include_str!("../../plugins/acme.download-direct/flux.plugin.json"),
        include_str!("../../plugins/acme.download-direct/icon.svg"),
    ),
    (
        "com.acme.fluxdown",
        include_str!("../../plugins/acme.fluxdown/flux.plugin.json"),
        include_str!("../../plugins/acme.fluxdown/icon.svg"),
    ),
    (
        "com.acme.gallery-dl",
        include_str!("../../plugins/acme.gallery-dl/flux.plugin.json"),
        include_str!("../../plugins/acme.gallery-dl/icon.svg"),
    ),
    (
        "com.acme.epg-xmltv",
        include_str!("../../plugins/acme.epg-xmltv/flux.plugin.json"),
        include_str!("../../plugins/acme.epg-xmltv/icon.svg"),
    ),
    (
        "com.acme.g23pro",
        include_str!("../../plugins/acme.g23pro/flux.plugin.json"),
        include_str!("../../plugins/acme.g23pro/icon.svg"),
    ),
    (
        "com.acme.libretv",
        include_str!("../../plugins/acme.libretv/flux.plugin.json"),
        include_str!("../../plugins/acme.libretv/icon.svg"),
    ),
    (
        "com.acme.local-file",
        include_str!("../../plugins/acme.local-file/flux.plugin.json"),
        include_str!("../../plugins/acme.local-file/icon.svg"),
    ),
    (
        "com.acme.subtitle-parser",
        include_str!("../../plugins/acme.subtitle-parser/flux.plugin.json"),
        include_str!("../../plugins/acme.subtitle-parser/icon.svg"),
    ),
    (
        "com.acme.translate",
        include_str!("../../plugins/acme.translate/flux.plugin.json"),
        include_str!("../../plugins/acme.translate/icon.svg"),
    ),
    (
        "com.acme.tts",
        include_str!("../../plugins/acme.tts/flux.plugin.json"),
        include_str!("../../plugins/acme.tts/icon.svg"),
    ),
    (
        "com.acme.tvbox",
        include_str!("../../plugins/acme.tvbox/flux.plugin.json"),
        include_str!("../../plugins/acme.tvbox/icon.svg"),
    ),
    (
        "com.acme.xtream",
        include_str!("../../plugins/acme.xtream/flux.plugin.json"),
        include_str!("../../plugins/acme.xtream/icon.svg"),
    ),
];

fn read(rel: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("读不到 {}: {e}", p.display()))
}

/// 由真实清单生成条目（sha256/size 用真实打包字节，不是编的）。
fn entry_of(idx: usize) -> (MarketEntry, Vec<u8>) {
    let (id, m, icon) = REPO[idx];
    let manifest: Manifest = serde_json::from_str(m).expect("manifest parse");
    assert_eq!(manifest.id, id, "REPO 表与清单 id 不一致");
    let fxp = pack_fxp(m, icon);
    let summary = format!("{} 内置插件", manifest.name);
    let meta = RepoEntryMeta {
        summary: &summary,
        sha256: &sha256_hex(&fxp),
        size: fxp.len() as u64,
        min_kernel: KERNEL,
        rating: 4.5,
        downloads: 1000,
        publisher: "acme",
        tags: &["内置", "常用集"],
    };
    (entry_from_manifest(&manifest, &meta), fxp)
}

fn repo_entries() -> Vec<MarketEntry> {
    (0..REPO.len()).map(|i| entry_of(i).0).collect()
}

fn index_of(entries: Vec<MarketEntry>) -> MarketIndex {
    MarketIndex {
        schema_version: INDEX_SCHEMA,
        generated_at: "2026-12-09T21:00:00Z".into(),
        entries,
    }
}

/// semver 必须按数字序比较，且正式版高于同号预发布版。
#[test]
fn semver_follows_numeric_and_prerelease_order() {
    let p = |s: &str| Semver::parse(s).expect(s);
    assert!(
        p("1.10.0") > p("1.9.9"),
        "1.10 必须大于 1.9（字典序会判反）"
    );
    assert!(p("1.0.0") > p("1.0.0-rc.1"), "正式版高于预发布");
    assert!(p("1.0.0-rc.10") > p("1.0.0-rc.2"), "预发布数字段按数值比");
    assert_eq!(p("1.0.0+ci.7"), p("1.0.0"), "build 元数据不参与比较");
    assert!(Semver::parse("0.6").is_none());
    assert!(Semver::parse("1.0.0-").is_none());
}

/// 索引校验必须一次报全（不是短路报第一条），且覆盖每条字段规则。
#[test]
fn index_validation_reports_every_field_defect() {
    let (mut good, _) = entry_of(0);
    good.rating = 5.5; // 越界
    good.category = "unknown_cat".into();
    good.permissions = vec!["root".into()];
    good.trust = "tampered".into(); // 篡改包不得上架
    good.sha256 = "XYZ".into();
    good.size = 0;
    let dup = good.clone();

    let mut idx = index_of(vec![good, dup]);
    idx.schema_version = INDEX_SCHEMA + 1;

    let codes: Vec<&str> = validate(&idx).iter().map(|i| i.code()).collect();
    for want in [
        "schema_version",
        "bad_rating",
        "bad_category",
        "bad_permission",
        "bad_trust",
        "bad_sha256",
        "zero_size",
        "duplicate_id",
    ] {
        assert!(codes.contains(&want), "缺少校验项 {want}；实际 {codes:?}");
    }
    assert!(
        matches!(validate(&idx)[0], IndexIssue::SchemaVersion { .. }),
        "schema 问题应排在最前"
    );
}

/// 真实 10 个插件派生出的索引必须零问题（索引与包不漂移）。
#[test]
fn real_repo_manifests_yield_clean_index() {
    let entries = repo_entries();
    assert_eq!(entries.len(), 13, "13 个真实插件都要上架");
    let issues = validate(&index_of(entries.clone()));
    assert!(issues.is_empty(), "真实仓库索引不应有问题：{issues:?}");
    // 分类必须落在内核枚举内，且每个 id 与清单一致；信任等级来自清单（core 插件可为 official）。
    for (i, e) in entries.iter().enumerate() {
        assert_eq!(e.id, REPO[i].0);
        assert!(
            matches!(e.trust.as_str(), "official" | "signed" | "unsigned"),
            "{} 的信任等级非法：{}",
            e.id,
            e.trust
        );
    }
}

/// 浏览：分类过滤、文本命中（名称/摘要/标签/ID）、三种排序都确定。
#[test]
fn browse_filters_and_orders_deterministically() {
    let mut entries = repo_entries();
    entries[0].rating = 5.0;
    entries[1].rating = 3.0;
    let by_rating = browse(
        &entries,
        &BrowseQuery {
            sort: SortBy::Rating,
            ..Default::default()
        },
    );
    assert_eq!(by_rating[0].id, entries[0].id, "评分最高在前");
    assert_eq!(by_rating.len(), entries.len());

    let cat = entries[0].category.clone();
    let only = browse(
        &entries,
        &BrowseQuery {
            category: Some(cat),
            ..Default::default()
        },
    );
    assert!(!only.is_empty());
    assert!(only.iter().all(|e| e.category == entries[0].category));

    let hit = browse(
        &entries,
        &BrowseQuery {
            text: Some("TRANSLATE".into()),
            ..Default::default()
        },
    );
    assert_eq!(hit.len(), 1, "搜索应大小写不敏感且命中 id");
    assert_eq!(hit[0].id, "com.acme.translate");

    let by_name = browse(
        &entries,
        &BrowseQuery {
            sort: SortBy::Name,
            ..Default::default()
        },
    );
    let names: Vec<&str> = by_name.iter().map(|e| e.name.as_str()).collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted, "名称排序必须稳定");
}

/// 不降级 + 内核门槛：两条都必须在点按钮前判死。
#[test]
fn decide_blocks_downgrade_and_old_kernel() {
    let (mut e, _) = entry_of(0);
    e.version = "0.6.0".into();
    assert_eq!(
        decide(&e, Some("0.7.0"), &[], KERNEL),
        Decision::Blocked(BlockReason::Downgrade {
            from: "0.7.0".into(),
            to: "0.6.0".into()
        })
    );
    e.min_kernel = "9.0.0".into();
    assert!(matches!(
        decide(&e, None, &[], KERNEL),
        Decision::Blocked(BlockReason::KernelTooOld { .. })
    ));
}

/// 依赖与冲突：缺依赖、与已装互斥时按钮不亮；依赖满足则放行。
#[test]
fn decide_blocks_missing_deps_and_conflicts() {
    let (mut e, _) = entry_of(0);
    e.depends_on = vec!["com.acme.core".into()];
    assert_eq!(
        decide(&e, None, &[], KERNEL),
        Decision::Blocked(BlockReason::DepsMissing(vec!["com.acme.core".into()]))
    );
    assert_eq!(
        decide(&e, None, &["com.acme.core".into()], KERNEL),
        Decision::Install
    );

    e.depends_on.clear();
    e.conflicts_with = vec!["com.acme.libretv".into()];
    assert_eq!(
        decide(&e, None, &["com.acme.libretv".into()], KERNEL),
        Decision::Blocked(BlockReason::Conflict(vec!["com.acme.libretv".into()]))
    );
}

/// 端到端：索引 → （模拟下载）.fxp → 完整性校验 → 九步安装 → 版本登记 → 判定最新。
#[test]
fn end_to_end_local_repo_install_then_up_to_date() {
    let (entry, fxp) = entry_of(9); // com.acme.translate（REPO 按字母序）
    let index = index_of(vec![entry.clone()]);
    assert!(validate(&index).is_empty());

    // 未安装 → 可装
    assert_eq!(decide(&entry, None, &[], KERNEL), Decision::Install);

    // 下载完整性（体积 + sha256）
    verify_package(&entry, &fxp).expect("本地仓库包应通过完整性校验");

    // 九步安装（与 installer_gate 同一路径，不另起一套）
    let mut reg = Registry::new().expect("registry");
    let before = reg.ids().len();
    let pending = inspect(&fxp, &Sha256DevVerifier, &reg.ids()).expect("inspect");
    let report = commit(&mut reg, pending, false, &Sha256DevVerifier).expect("commit");
    assert_eq!(report.id, "com.acme.translate");
    assert_eq!(report.version, "0.6.0");
    assert!(!report.enabled, "市场安装同样默认禁用，由用户显式启用");
    assert_eq!(reg.ids().len(), before + 1);

    // 版本登记进 market.catalog（UI 的「已装 vX」来自这里）
    let cached = reg
        .storage()
        .ns_get("market.catalog", "com.acme.translate.version")
        .expect("catalog read");
    assert_eq!(cached.as_deref(), Some("0.6.0"));

    // 再判一次：已是最新，不再给「更新」按钮
    assert_eq!(
        decide(&entry, Some(&report.version), &reg.ids(), KERNEL),
        Decision::UpToDate
    );
}

/// 下载被篡改（字节变了）必须在安装前拒绝：长度不符先拦，同长改字节靠 sha256 拦。
#[test]
fn tampered_download_rejected_before_install() {
    let (entry, fxp) = entry_of(1);

    // ① 截断 → 体积不符（比摘要更早拦下）
    let short = &fxp[..fxp.len() - 1];
    assert!(matches!(
        verify_package(&entry, short),
        Err(PackageError::SizeMismatch { .. })
    ));

    // ② 同长度改一个字节 → sha256 不符（安装链自身只校验清单签名，拦不住载荷替换）
    let mut evil = fxp.clone();
    let last = evil.len() - 1;
    evil[last] ^= 0xff;
    match verify_package(&entry, &evil) {
        Err(PackageError::HashMismatch { expected, got }) => {
            assert_eq!(expected, entry.sha256, "报错要给出索引声称的摘要");
            assert_ne!(got, entry.sha256);
        }
        other => panic!("应判 sha256 不符，实际 {other:?}"),
    }
}

/// 升级幅度：patch/minor/major 三档要能区分（major 需要 UI 额外警示）。
#[test]
fn version_bump_maps_to_update_levels() {
    let (base, _) = entry_of(0);
    let with = |v: &str| {
        let mut e = base.clone();
        e.version = v.into();
        e
    };
    assert_eq!(
        decide(&with("0.6.1"), Some("0.6.0"), &[], KERNEL),
        Decision::Update(UpdateLevel::Patch)
    );
    assert_eq!(
        decide(&with("0.7.0"), Some("0.6.0"), &[], KERNEL),
        Decision::Update(UpdateLevel::Minor)
    );
    assert_eq!(
        decide(&with("1.0.0"), Some("0.6.0"), &[], KERNEL),
        Decision::Update(UpdateLevel::Major)
    );
}

/// 风险摘要：危险权限 / 未签名 → 需要二次确认（卡片黄条 + 权限清单）。
#[test]
fn risk_requires_confirm_for_dangerous_or_unsigned() {
    let (mut e, _) = entry_of(4);
    let plain = risk(&e);
    assert!(!plain.needs_confirm || plain.dangerous > 0 || plain.unsigned);
    e.permissions = vec!["device".into(), "system".into()];
    e.trust = "unsigned".into();
    let r = risk(&e);
    assert_eq!(r.dangerous, 2);
    assert!(r.unsigned && r.needs_confirm);
}

/// 本地仓库（编译期嵌入的 build/fxp/*.fxp）：每个包都能过九步 ①–⑥、清单 id 与仓库键一致，
/// 且宿主 `plugin_repo_list` 回的 sha256/size 就是真实包字节的摘要与体积（不是编的）。
#[test]
fn local_repo_embedded_fxps_are_real_signed_packages() {
    let list = fluxhub::shell::host_api::plugin_repo_list();
    assert!(list.ok, "{:?}", list.error);
    let all = list.result.as_array().expect("repo 列表必须是数组");
    assert!(
        all.iter()
            .all(|v| v["source"] == "repo" || v["source"] == "local"),
        "每条记录都要标 source：repo=编译期仓库 / local=本机目录源"
    );
    let items: Vec<&serde_json::Value> = all.iter().filter(|v| v["source"] == "repo").collect();
    assert_eq!(
        items.len(),
        13,
        "build/fxp 下 13 个包都应上架（source=repo）"
    );
    for (id, bytes) in fluxhub::shell::market_repo::PACKAGES {
        let pending =
            inspect(bytes, &AllowUnsignedDevVerifier, &[]).unwrap_or_else(|e| panic!("{id}: {e}"));
        assert_eq!(pending.manifest.id, *id, "仓库键必须与包内清单 id 一致");
        let item = items
            .iter()
            .find(|v| v["id"] == *id)
            .unwrap_or_else(|| panic!("plugin_repo_list 缺少 {id}"));
        assert_eq!(item["version"], pending.manifest.version.as_str());
        assert_eq!(item["size"].as_u64(), Some(bytes.len() as u64));
        assert_eq!(item["sha256"].as_str(), Some(sha256_hex(bytes).as_str()));
    }
}

/// 升级路径：同 id 新包必须走 commit_replace（步骤 ⑦–⑨ 的升级分支），
/// 保留原启用态与配置；旧插件换下、新版本上装并登记 market.catalog。
#[test]
fn kernel_commit_replace_upgrades_same_id_preserving_state() {
    let base = REPO[9].1; // com.acme.translate 0.6.0
    let newer = base.replace("\"version\": \"0.6.0\"", "\"version\": \"0.6.1\"");
    assert_ne!(newer, base);
    let v1 = pack_fxp(base, REPO[9].2);
    let v2 = pack_fxp(&newer, REPO[9].2);

    let mut reg = Registry::new().expect("registry");
    let p = inspect(&v1, &Sha256DevVerifier, &reg.ids()).expect("inspect v1");
    commit(&mut reg, p, false, &Sha256DevVerifier).expect("commit v1");
    reg.set_enabled("com.acme.translate", true)
        .expect("enable v1");

    // 同名同版本仍是冲突（升级必须严格更高）
    let pending = inspect(&v2, &Sha256DevVerifier, &[]).expect("inspect v2");
    let report = commit_replace(&mut reg, pending, false, &Sha256DevVerifier).expect("replace");
    assert_eq!(report.version, "0.6.1");
    assert!(report.enabled, "升级应保持原启用状态");
    let m = reg
        .manifests()
        .into_iter()
        .find(|m| m.id == "com.acme.translate")
        .expect("manifest");
    assert_eq!(m.version, "0.6.1");
    assert_eq!(
        reg.storage()
            .ns_get("market.catalog", "com.acme.translate.version")
            .unwrap()
            .as_deref(),
        Some("0.6.1")
    );
    assert_eq!(
        reg.ids()
            .iter()
            .filter(|id| *id == "com.acme.translate")
            .count(),
        1,
        "不能留下同 id 两份"
    );
}

/// 前端同构：常量与文案必须与内核一致，防止「内核算了、视图另写一套」。
#[test]
fn frontend_mirrors_kernel_contract() {
    let model = read("../src/lib/stores/marketModel.ts");
    let view = read("../src/lib/components/MarketView.svelte");

    for (name, value) in [
        ("MARKET_SIDEBAR_W", "220"),
        ("MARKET_CARD_COLS", "3"),
        ("MARKET_ICON", "42"),
        ("MARKET_DANGER_BAR", "2"),
        ("MAX_PACKAGE_BYTES", "67108864"),
    ] {
        let needle = format!("{name} = {value}");
        assert!(
            model.contains(&needle),
            "marketModel.ts 缺少常量定义 `{needle}`"
        );
    }
    // 判定语义必须来自 model（不重写）。`function X` 同时匹配 `export function` 与 `export async function`。
    for fn_name in [
        "function decide",
        "function browse",
        "function verifyPackage",
    ] {
        assert!(model.contains(fn_name), "marketModel.ts 缺少 {fn_name}");
    }
    // 规格 §661 的界面事实：分类侧栏、3 列网格、未信任黄条、.fxp 空位卡
    for label in ["分类", "搜索", "更新", "已装", "＋ 从文件安装 .fxp", "权限"] {
        assert!(
            view.contains(label),
            "MarketView.svelte 缺少文案「{label}」"
        );
    }
    // 插件详情抽屉（§续作十四）：权限人话解释、信任说法、依赖/互斥逐项状态都由 model 算，
    // 视图只负责画；宿主配置表单走 plugin_config_get/set/delete 三条既有命令。
    for fn_name in [
        "function permissionInfo",
        "function trustInfo",
        "function dependencyStates",
        "function conflictStates",
    ] {
        assert!(model.contains(fn_name), "marketModel.ts 缺少 {fn_name}");
    }
    for label in [
        "插件详情",
        "本机已装 · 未上架",
        "保存配置",
        "清空已存",
        "依赖与互斥",
        "信任与完整性",
        "plugin_config_set",
    ] {
        assert!(
            view.contains(label),
            "MarketView.svelte 缺少文案「{label}」"
        );
    }
    // 安装/更新接内核 .fxp 九步：市场不再用本地演示状态，必须真调宿主两段式命令。
    for label in [
        "plugin_repo_list",
        "plugin_install_inspect",
        "plugin_install_commit",
        "从文件安装 .fxp",
        ".needsUserConfirm",
        "按路径预检",
        "mode: 'auto'",
    ] {
        assert!(
            view.contains(label),
            "MarketView.svelte 缺少「{label}」（安装/更新尚未接内核九步）"
        );
    }
    // 「仅可更新」且可更新为 0：要有专属空态，不再复用通用「没有匹配的插件」文案。
    for label in [
        "已是最新：没有可更新的插件",
        "filter === 'updates' && updateCount === 0",
        "查看全部插件",
    ] {
        assert!(
            view.contains(label),
            "MarketView.svelte 缺少「{label}」（可更新为 0 的统一空态）"
        );
    }
    // 本机未上架的内置插件也要有索引元数据：6 个 core 插件的展示元数据 + 事实取自 plugin_scan_all。
    for label in [
        "function localEntryOf",
        "依赖与互斥",
        "信任与完整性",
        "com.fluxhub.core.mpv",
        "com.fluxhub.core.m3u",
        "com.fluxhub.core.storage",
        "com.fluxhub.core.keyboard",
        "com.fluxhub.core.theme-a",
        "com.fluxhub.core.list-single",
    ] {
        assert!(
            view.contains(label),
            "MarketView.svelte 缺少「{label}」（未上架插件缺索引元数据）"
        );
    }
    // 未上架区块接入搜索/分类/排序：与仓库条目共用 browse；空态按「仓库 + 本机」合并判定；
    // 侧栏计数与标题同时计入本机插件；「仅可更新」仍不含未上架（内置插件没有本机更新源）。
    for label in [
        "let localEntries = $derived(localOnly.map(localEntryOf))",
        "filter === 'updates' ? [] : browse(localEntries, { category: cat, text, sort })",
        "list.length === 0 && localList.length === 0",
        "const all = [...demo, ...localEntries]",
        "{localSideload} 个侧载插件 · {localBuiltin} 个随宿主发行",
        "let repoCount = $derived(demo.length - localSrcCount)",
        "demo.length + localEntries.length",
        "{#if localList.length > 0}",
        "{#if !text.trim() && cat === null && filter === 'all'}",
    ] {
        assert!(
            view.contains(label),
            "MarketView.svelte 缺少「{label}」（未上架插件未接入搜索/分类/排序）"
        );
    }
    // 未上架条目区分来源：随宿主发行 vs 侧载 .fxp（已装记录带真实包摘要/体积），
    // 侧载更新引导回「从文件安装」路径入口（宿主 mode=auto 自动判定 update，不另写更新规则）。
    for label in [
        "source?: 'repo' | 'local'",
        "source: localSrc ? 'local' : 'repo'",
        "localSrcCount",
        "let localSrcCount = $derived(demo.filter((e) => e.source === 'local').length)",
        "本机源 · 未上架",
        "{#if e.source === 'local'}",
        "本机目录源（FLUXHUB_LOCAL_REPO_DIR）未上架本地仓库",
        "tags: c?.tags ?? (localSrc ? [] : ['本地仓库'])",
        "用于放置自行下载的 .fxp",
        "本机目录源未上架本地仓库，摘要取目录内真实包字节",
        "flex-wrap: wrap",
        "gap: 2px 6px",
        "function localSourceTrustText",
        "<dt>包来源</dt><dd>本机目录源 · 未上架</dd>",
        "await loadRepo();",
    ] {
        assert!(
            view.contains(label),
            "MarketView.svelte 缺少「{label}」（本机目录源条目未接入市场）"
        );
    }
    // 未上架条目区分来源：随宿主发行 vs 侧载 .fxp（已装记录带真实包摘要/体积），
    // 侧载更新引导回「从文件安装」路径入口（宿主 mode=auto 自动判定 update，不另写更新规则）。
    for label in [
        "p.origin === 'sideload'",
        "侧载 .fxp",
        "随宿主",
        "sha256: p.sha256 ?? ''",
        "size: p.size ?? 0",
        "function gotoSideloadUpdate",
        "选择 .fxp 更新",
        "侧载 .fxp · 未上架",
        "随宿主发行 · 未上架",
        "app.plugins/installed",
        "自动判定为「更新」并保留启停状态",
        "tags: c?.tags ?? (sideload ? ['侧载'] : ['内置'])",
        "function sideloadTrustText",
        "完整性以已装记录里的真实包摘要为准",
    ] {
        assert!(
            view.contains(label),
            "MarketView.svelte 缺少「{label}」（未上架条目未区分来源/更新方式）"
        );
    }
    // 卸载闭环（§31）：只有侧载插件有卸载入口，内置被宿主拒绝；二次确认 + 零残留文案 +
    // 重扫刷新（loadRepo/closeDetail）。command 走宿主 plugin_uninstall，不另造安装器。
    for label in [
        "uninstallPlugin",
        "pendingUninstall",
        "confirmUninstall",
        "确认卸载",
        "danger-ghost",
        "随宿主发行的插件不能卸载",
        "重启后不会复活",
        "此操作不可撤销",
        "影响服务/插槽",
        "justUninstalled",
        "reinstallJustUninstalled",
        "一键重装",
    ] {
        assert!(
            view.contains(label),
            "MarketView.svelte 缺少「{label}」（卸载闭环未接入）"
        );
    }
    // 卸载影响面（§578）+ 一键重装：PluginMeta 带 slots/seams，宿主按 manifest 事实下发。
    let types = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/lib/bridge/types.ts"),
    )
    .expect("types.ts");
    assert!(
        types.contains("slots?: string[]") && types.contains("seams?: string[]"),
        "PluginMeta 缺少 slots/seams（卸载确认无法显示影响服务/插槽）"
    );
    let store = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/lib/stores/pluginStore.ts"),
    )
    .expect("pluginStore.ts");
    assert!(
        store.contains("export async function uninstallPlugin")
            && store.contains("'plugin_uninstall'"),
        "pluginStore.ts 缺少 uninstallPlugin 封装（卸载必须走宿主命令 + 重扫）"
    );
}

/// 前端构建产物必须已经嵌入市场视图（防止只改源码不重建）。
#[test]
fn frontend_bundle_contains_market_view() {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/index.html");
    let html = std::fs::read_to_string(&p).expect("assets/index.html");
    assert!(
        html.contains("插件市场") || html.contains("从文件安装"),
        "assets/index.html 未包含市场视图，先跑 npm run build"
    );
}
