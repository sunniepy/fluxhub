//! 性能基线门禁（B 项第一步：先立基线，不改机能）。
//!
//! 只测**纯函数热点**，不启动 GUI、不依赖显示；跑法：
//! `just perf`（= `cargo test --offline --test perf_gate -- --nocapture`）。
//!
//! 定位说明（不要误读）：
//! - 这是**回归护栏**，不是性能指标。阈值取观测最快一轮的 6 倍，只为抓「数量级退化」
//!   （例如某天给 `layout` 塞进 O(n²)）。绿灯不代表快，红灯一定代表慢了一个量级。
//! - **按 `min` 判，不按中位数判**：2026-12-10 同一份代码连跑两次，`chrono_frame` 中位数
//!   25.69µs / 68.41µs（2.7×），而 `min` 18.94 / 23.04（1.2×）。机器负载只会让耗时变慢，
//!   取最快一轮最接近真实成本；按中位数判会在别人机器上随机变红，红几次就没人看门禁了。
//! - 默认跑 debug：数字比 release 慢 5–20 倍，只能同机同 profile 横向比。
//! - `FH_PERF_WRITE=1` 时把结果落盘，**按 profile 分文件**：
//!   debug → `docs/perf-baseline.json`，release → `docs/perf-baseline.release.json`。
//!   早先两者共用一个路径，跑一次 release 就把 debug 基线静默覆盖了（2026-12-10 修正）；
//!   两份 json 都带 `machine` 指纹，换机器后能看出「是机器不同还是真退化」。
//! - 判定上限**不读 json**，仍是代码内的 `ceilings()`；读盘只用于人工对比与
//!   [`release_build_is_measurably_faster_than_debug`] 的越界自检。
//!
//! 四个热点与前端场景一一对应：时间轴一帧、内容场一次布局、市场一次浏览+判定、主题一次切换。
use fluxhub::shell::chrono::{
    card_geometry, focus_horizontal, now_line_x, px_per_min, virtual_window, visible_card_indices,
    Focus, RailCard, Track, FOCUS_STEP_MS,
};
use fluxhub::shell::flux_field::{layout as ff_layout, layout_fit as ff_layout_fit, FfNode};
use fluxhub::shell::market::{
    browse, decide, validate, BrowseQuery, MarketEntry, MarketIndex, SortBy,
};
use fluxhub::shell::theme::{
    diff, effective_overlay_alpha, parse_alpha, switch_is_safe, tokens, ThemeId,
};
use std::hint::black_box;
use std::time::Instant;

fn root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

// ── 夹具 ────────────────────────────────────────────────────────────

fn base_ts() -> i64 {
    (1_700_000_000_000_i64 / FOCUS_STEP_MS) * FOCUS_STEP_MS
}

/// 4 轨 × 60 张 = 240 张，覆盖 24 小时（等于「一整天节目单」的规模）。
fn chrono_cards() -> Vec<RailCard> {
    let mut out = Vec::with_capacity(240);
    for track in Track::ALL {
        for i in 0..60_i64 {
            let s = base_ts() + i * 24 * 60_000;
            out.push(RailCard {
                id: format!("{}-{i}", track.index()),
                title: format!("节目 {i}"),
                track,
                start_ts: s,
                end_ts: s + 24 * 60_000,
                progress: 0.0,
            });
        }
    }
    out
}

/// 1000 个节点：远超单页 9 张 + 折叠阈值，压的是打分/排序/折叠全量扫描。
fn flux_nodes(n: usize) -> Vec<FfNode> {
    (0..n)
        .map(|i| FfNode {
            id: format!("n{i}"),
            title: format!("内容 {i}"),
            source: format!("src{}", i % 12),
            theme: [
                1.0 + (i % 5) as f64,
                ((i * 7) % 4) as f64,
                ((i * 3) % 3) as f64,
            ],
            duration_min: 5.0 + (i % 40) as f64,
        })
        .collect()
}

fn market_entries(n: usize) -> Vec<MarketEntry> {
    (0..n)
        .map(|i| MarketEntry {
            id: format!("com.demo.pkg{i}"),
            name: format!("插件 {i}"),
            version: format!("0.{}.{}", i % 9, i % 7),
            summary: "演示用清单，性能夹具".into(),
            category: [
                "subtitle_translate",
                "ui_extension",
                "scraper",
                "player_backend",
            ][i % 4]
                .into(),
            tags: vec!["demo".into()],
            rating: 4.0 + (i % 10) as f32 / 10.0,
            downloads: 1000 + i as u64 * 37,
            publisher: "demo".into(),
            min_kernel: "0.6.0".into(),
            permissions: vec!["network".into()],
            trust: "signed".into(),
            sha256: "0".repeat(64),
            size: 1024 * 1024,
            depends_on: vec![],
            conflicts_with: vec![],
        })
        .collect()
}

// ── 计时 ────────────────────────────────────────────────────────────

struct Stat {
    name: &'static str,
    iters: usize,
    median_us: f64,
    min_us: f64,
    max_us: f64,
}

/// 跑 `rounds` 轮，每轮重复 `iters` 次；取每轮「单次耗时」的中位数，滤掉调度抖动。
fn bench<F: FnMut()>(name: &'static str, iters: usize, rounds: usize, mut f: F) -> Stat {
    let mut per_iter = Vec::with_capacity(rounds);
    for _ in 0..rounds {
        let t = Instant::now();
        for _ in 0..iters {
            f();
        }
        per_iter.push(t.elapsed().as_secs_f64() * 1e6 / iters as f64);
    }
    let mut sorted = per_iter.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    Stat {
        name,
        iters,
        median_us: sorted[rounds / 2],
        min_us: sorted[0],
        max_us: sorted[rounds - 1],
    }
}

/// 当前编译 profile。`--release` 与 debug 的数字差一个量级，两条门禁必须分开看。
fn profile() -> &'static str {
    if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    }
}

/// 基线落盘路径：**按 profile 分文件**。
///
/// 这是本轮修掉的真实缺陷——原先两条路径都是 `docs/perf-baseline.json`，
/// 而 payload 里那个 `"profile"` 字段只是写了个标签，起不到隔离作用：
/// 跑一次 release 就把 debug 基线覆盖掉，且没有任何提示。
fn baseline_path_for(profile: &str) -> std::path::PathBuf {
    let name = match profile {
        "release" => "perf-baseline.release.json",
        _ => "perf-baseline.json",
    };
    root().join("docs").join(name)
}

fn baseline_path() -> std::path::PathBuf {
    baseline_path_for(profile())
}

/// 一条 hot path 的两档上限（µs）。
///
/// `debug` 列取自观测最快一轮 ×6（抓「多了一个零」，不抓 20% 抖动）；
/// `release` 列**不是**由 debug 猜出来的比例，而是 2026-12-10 在 aarch64 真机上
/// 实测 `release_min × 6` 定的（见 `docs/perf-baseline.release.json`）。
/// 原先 release 走的是 `× 0.25` 的经验缩放，等于「假定 release 快 4 倍」——
/// 猜小了门禁形同虚设，猜大了 release 下永远红、红完就没人看。
///
/// 每行注释里的 `实测 X µs` 就是定这一列的原始数字，改夹具时必须重测。
struct Ceiling {
    name: &'static str,
    debug_us: f64,
    release_us: f64,
}

impl Ceiling {
    fn limit(&self, profile: &str) -> f64 {
        if profile == "release" {
            self.release_us
        } else {
            self.debug_us
        }
    }
}

fn ceilings() -> Vec<Ceiling> {
    vec![
        Ceiling {
            name: "chrono_frame",
            debug_us: 140.0,
            release_us: 15.0,
        }, // 实测 2.44
        Ceiling {
            name: "chrono_focus_move",
            debug_us: 75.0,
            release_us: 0.7,
        }, // 实测 0.11
        Ceiling {
            name: "flux_layout_1000",
            debug_us: 9_200.0,
            release_us: 730.0,
        }, // 实测 120.01
        // 上一条只测语义层（打分/排序/折叠）；视图真正画的是下面两条（含避让放置）。
        Ceiling {
            name: "flux_fit_1000_cap5",
            debug_us: 9_000.0,
            release_us: 650.0,
        }, // 实测 106.78
        Ceiling {
            name: "flux_fit_1000_cap9",
            debug_us: 9_600.0,
            release_us: 700.0,
        }, // 实测 114.25
        Ceiling {
            name: "market_validate_300",
            debug_us: 25_500.0,
            release_us: 1_150.0,
        }, // 实测 187.62
        Ceiling {
            name: "market_browse_300",
            debug_us: 650.0,
            release_us: 90.0,
        }, // 实测 14.46
        Ceiling {
            name: "market_decide_each",
            debug_us: 36.0,
            release_us: 1.4,
        }, // 实测 0.22
        Ceiling {
            name: "theme_switch",
            debug_us: 160.0,
            release_us: 14.5,
        }, // 实测 2.32
    ]
}

// ── 机器指纹 ────────────────────────────────────────────────────────
//
// 没有指纹的基线，换机器后无法判断「是我改坏了还是机器不同」——这是这类文件
// 最容易失效的地方。只写不影响判定的诊断字段，不参与门禁。

#[cfg(unix)]
fn read_trim(path: &str) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// `/proc/cpuinfo` 里取型号。aarch64 有的只有 `CPU part`，取不到就留空，
/// 不猜、不硬编码成某台机器的名字。
#[cfg(unix)]
fn cpu_model() -> Option<String> {
    let raw = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    for key in ["model name", "Hardware", "Processor", "CPU part"] {
        for line in raw.lines() {
            if let Some((k, v)) = line.split_once(':') {
                if k.trim().eq_ignore_ascii_case(key) {
                    let v = v.trim();
                    if !v.is_empty() {
                        return Some(v.to_string());
                    }
                }
            }
        }
    }
    None
}

/// DRM 驱动名（如 `hisi-dpu-drm`）。取不到返回空——开发沙箱里 `/dev` 是私有
/// tmpfs，看不到 `dri`，这时**不能**据此推断「本机无 GPU」。
#[cfg(unix)]
fn drm_driver() -> Option<String> {
    std::fs::read_link("/sys/class/drm/card0/device/driver")
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
}

#[cfg(unix)]
fn machine() -> serde_json::Value {
    serde_json::json!({
        "profile": profile(),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "uname": read_trim("/proc/sys/kernel/osrelease"),
        "cpu": cpu_model(),
        "drm": drm_driver(),
    })
}

#[cfg(not(unix))]
fn machine() -> serde_json::Value {
    serde_json::json!({
        "profile": profile(),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
    })
}

#[test]
fn kernel_hot_paths_stay_within_budget() {
    let cards = chrono_cards();
    let nodes = flux_nodes(1000);
    let entries = market_entries(300);
    let index = MarketIndex {
        schema_version: 1,
        generated_at: "2026-12-09T00:00:00Z".into(),
        entries: entries.clone(),
    };
    let query = BrowseQuery {
        category: Some("ui_extension".into()),
        text: Some("插件".into()),
        sort: SortBy::Rating,
    };

    let track_w = 1600.0;
    let ppm = px_per_min(track_w);
    let view_start = base_ts() + 8 * 3_600_000;
    let now = view_start + 2 * 3_600_000;
    let focus = Focus {
        track: Track::Live,
        t: now,
    };

    // 时间轴一帧：虚拟窗口 → 可见集 → 逐卡几何 → 蓝线。
    let stat_chrono = bench("chrono_frame", 200, 5, || {
        let win = virtual_window(view_start, track_w);
        let idx = visible_card_indices(&cards, win);
        for i in idx {
            let c = &cards[i];
            black_box(card_geometry(c.start_ts, c.end_ts, view_start, ppm));
            black_box(c.phase_at(now));
        }
        black_box(now_line_x(now, view_start, ppm));
    });

    // 焦点右移一格（内含 pick_at / next_start 的全表扫描）。
    let stat_focus = bench("chrono_focus_move", 200, 5, || {
        black_box(focus_horizontal(focus, true, &cards, now));
    });

    // 内容场：1000 节点一次完整布局（打分 → 排序 → 折叠 → 12 次切向微调）。
    let stat_flux = bench("flux_layout_1000", 20, 5, || {
        black_box(ff_layout(&nodes, &nodes[0], 0, 20.0));
    });

    // 内容场热路径：视图实际调用的是 layout_fit（多一层避让放置），按两档视口容量各测一遍。
    // 容量 5 ≈ 1120×760、9 ≈ 1400×900（见 page_capacity）。
    let stat_fit5 = bench("flux_fit_1000_cap5", 20, 5, || {
        black_box(ff_layout_fit(&nodes, &nodes[0], 0, 20.0, 5));
    });
    let stat_fit9 = bench("flux_fit_1000_cap9", 20, 5, || {
        black_box(ff_layout_fit(&nodes, &nodes[0], 0, 20.0, 9));
    });

    // 市场：索引校验与浏览分开测（两者的成本来源不同，混在一起看不出谁在拖）。
    let stat_validate = bench("market_validate_300", 100, 5, || {
        black_box(validate(&index));
    });
    let stat_market = bench("market_browse_300", 200, 5, || {
        black_box(browse(&entries, &query));
    });
    let stat_decide = bench("market_decide_each", 500, 5, || {
        black_box(decide(&entries[7], None, &[], "0.6.0"));
    });

    // 主题：一次 A→C 切换的令牌差异 + alpha 解析。
    let stat_theme = bench("theme_switch", 2000, 5, || {
        black_box(diff(ThemeId::A, ThemeId::C));
        black_box(switch_is_safe(ThemeId::A, ThemeId::C));
        black_box(tokens(ThemeId::B).len());
        black_box(parse_alpha(".92"));
        black_box(effective_overlay_alpha(ThemeId::C));
    });

    let stats = [
        stat_chrono,
        stat_focus,
        stat_flux,
        stat_fit5,
        stat_fit9,
        stat_validate,
        stat_market,
        stat_decide,
        stat_theme,
    ];

    println!(
        "\n── 内核热点（{}，单次耗时 µs；门禁按 min 判，median 仅供参考）",
        profile()
    );
    println!(
        "{:<22} {:>10} {:>10} {:>10} {:>8}",
        "workload", "median", "min", "max", "iters"
    );
    for s in &stats {
        println!(
            "{:<22} {:>10.2} {:>10.2} {:>10.2} {:>8}",
            s.name, s.median_us, s.min_us, s.max_us, s.iters
        );
    }

    // 基线自检：只提示，不参与判定。写盘路径已按 profile 分开，理论上不会串；
    // 但手工复制文件（或从别的机器拷基线过来）时仍然会串，这时宁可吵一声。
    let current = baseline_path();
    if let Some(old) = load_baseline(profile()) {
        let got = old.get("profile").and_then(|v| v.as_str()).unwrap_or("?");
        if got != profile() {
            println!(
                "警告：{} 里的 profile={got}，与当前 {} 不符；判定上限仍按代码内 ceilings，不读该文件",
                current.display(),
                profile()
            );
        }
    }

    if std::env::var("FH_PERF_WRITE").is_ok() {
        let payload = serde_json::json!({
            "profile": profile(),
            "generated_at": stamp(),
            "unit": "us_per_call",
            "note": "回归护栏口径：判定上限 = 最快一轮 min × 6，用来抓数量级退化，不是对外性能指标。",
            "machine": machine(),
            "kernel": stats.iter().map(|s| serde_json::json!({
                "workload": s.name,
                "iters": s.iters,
                "median": round2(s.median_us),
                "min": round2(s.min_us),
                "max": round2(s.max_us),
            })).collect::<Vec<_>>(),
        });
        std::fs::write(
            &current,
            format!("{}\n", serde_json::to_string_pretty(&payload).unwrap()),
        )
        .unwrap_or_else(|e| panic!("写不到 {}: {e}", current.display()));
        println!("已写入 {}", current.display());
    }

    // 门禁：超上限即失败，说明引入了数量级退化。按 min 判（见文件头：中位数会被负载带偏）。
    let mut failures = Vec::new();
    for s in &stats {
        let limit = ceilings()
            .into_iter()
            .find(|c| c.name == s.name)
            .unwrap_or_else(|| panic!("每个 workload 都要有上限，缺 {}", s.name))
            .limit(profile());
        if s.min_us > limit {
            failures.push(format!(
                "{} 最快 {:.1}µs 超上限 {:.1}µs（{:.1}×）",
                s.name,
                s.min_us,
                limit,
                s.min_us / limit
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "性能门禁未通过（{} 口径）：\n  {}",
        profile(),
        failures.join("\n  ")
    );
}

/// 稳定性：同一夹具连跑三次，**最快一轮**的极差不超过 2 倍。
/// 取 min 而不是中位数：三次里只要有一次被别的进程挤到，中位数就会跟着飘（实测 2.7×），
/// 那种测试只会教人「多跑几次等它绿」。
#[test]
fn measurement_is_stable() {
    let cards = chrono_cards();
    let track_w = 1600.0;
    let ppm = px_per_min(track_w);
    let view_start = base_ts();
    let mut mins = Vec::new();
    for _ in 0..3 {
        let s = bench("chrono_frame", 100, 3, || {
            let win = virtual_window(view_start, track_w);
            for i in visible_card_indices(&cards, win) {
                let c = &cards[i];
                black_box(card_geometry(c.start_ts, c.end_ts, view_start, ppm));
            }
        });
        mins.push(s.min_us);
    }
    let lo = mins.iter().cloned().fold(f64::MAX, f64::min);
    let hi = mins.iter().cloned().fold(0.0, f64::max);
    assert!(
        lo > 0.0 && hi / lo < 2.0,
        "计时不稳定：{mins:?}（极差 {:.1}×）",
        hi / lo
    );
}

fn load_baseline(profile: &str) -> Option<serde_json::Value> {
    let path = baseline_path_for(profile);
    let text = std::fs::read_to_string(&path).ok()?;
    serde_json::from_str(&text).ok()
}

fn min_of(v: &serde_json::Value, workload: &str) -> Option<f64> {
    v.get("kernel")?
        .as_array()?
        .iter()
        .find(|r| r.get("workload").and_then(|w| w.as_str()) == Some(workload))?
        .get("min")?
        .as_f64()
}

/// debug 与 release 的基线必须是两个文件。
///
/// 这条锁的是本轮修掉的真实缺陷：两条路径曾经都指向 `docs/perf-baseline.json`，
/// 跑一次 release 就把 debug 基线覆盖掉——payload 里的 `"profile"` 字段骗过了肉眼，
/// 却没有任何隔离作用。
#[test]
fn debug_and_release_baselines_never_share_a_file() {
    let d = baseline_path_for("debug");
    let r = baseline_path_for("release");
    assert_ne!(d, r, "debug / release 基线不能共用一个文件");
    assert!(
        d.to_string_lossy().ends_with("docs/perf-baseline.json"),
        "debug 基线路径要保持不变（现有引用与文档都指向它）：{}",
        d.display()
    );
    assert!(
        r.to_string_lossy()
            .ends_with("docs/perf-baseline.release.json"),
        "release 基线文件名必须自带 profile：{}",
        r.display()
    );
}

/// release 是否**真的**优化生效了。
///
/// 判定上限是按实测 release 数字定的，一旦哪天 release 没真正优化（LTO 被关、
/// 或者热函数被 `#[inline(never)]` 拖住），新上限就会变成「拿慢数字当标准」，
/// 门禁从此形同虚设。这条单独盯住这个失效模式：release 的 min 必须明显快于 debug。
///
/// 两份基线不齐时**跳过而不是失败**：只跑 debug 的开发机不该因此变红。
#[test]
fn release_build_is_measurably_faster_than_debug() {
    let (Some(db), Some(rel)) = (load_baseline("debug"), load_baseline("release")) else {
        println!(
            "跳过：两份内核基线未齐（需 FH_PERF_WRITE=1 分别跑一次 debug 与 release）。\n\
             debug  → {}\nrelease → {}",
            baseline_path_for("debug").display(),
            baseline_path_for("release").display()
        );
        return;
    };
    let mut rows = Vec::new();
    let mut violations = Vec::new();
    for c in ceilings() {
        let (Some(dmin), Some(rmin)) = (min_of(&db, c.name), min_of(&rel, c.name)) else {
            continue;
        };
        if dmin <= 0.0 {
            continue;
        }
        let ratio = rmin / dmin;
        rows.push(format!(
            "{:<22} debug {:>9.2}  release {:>9.2}  ratio {ratio:.2}",
            c.name, dmin, rmin
        ));
        if ratio > RELEASE_SPEEDUP_LIMIT {
            violations.push(format!(
                "{} ratio {ratio:.2}（release {rmin:.2}µs / debug {dmin:.2}µs）",
                c.name
            ));
        }
    }
    println!(
        "\n── release 有效性（ratio = release_min / debug_min，上限 {RELEASE_SPEEDUP_LIMIT}）"
    );
    for r in &rows {
        println!("{r}");
    }
    assert!(
        violations.is_empty(),
        "release 没有真正生效（疑似 LTO 被关或热点被 inline(never) 拖住）：\n  {}",
        violations.join("\n  ")
    );
}

/// release 相对 debug 的最慢可接受比值。实测多数 workload 在 0.05–0.25；
/// 留到 0.5（即至少快 2 倍）已经足够宽松——超过它基本只能是「没优化」。
const RELEASE_SPEEDUP_LIMIT: f64 = 0.5;

/// 前端基线也要「分文件 + 不静默覆盖」。
///
/// 这条盯的是 `scripts/perf_report.py` 的两个语义（都是本轮修过的）：
/// 1. profile 决定文件名，debug / release 不共用；
/// 2. **换了采样后端时只跳过比对，不覆盖已有基线**——否则「关合成 / 开合成」
///    交叉跑两次，先跑的那份口径就永久丢了，下次比对直接判 ok。
#[test]
fn frontend_baseline_is_per_profile_and_never_silently_overwritten() {
    let dir = std::env::temp_dir().join(format!("fh-perf-gate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建临时目录");
    let report = dir.join("report.json");
    std::fs::write(
        &report,
        r#"{"mode":"raf","viewport":"1120x760@1","scenarios":[{"name":"idle","frames":60,"p50":8,"p95":13,"max":16}]}"#,
    )
    .expect("写临时报告");

    let script = root().join("scripts/perf_report.py");
    let run = |args: &[&str]| -> (bool, String) {
        let out = std::process::Command::new("python3")
            .arg(&script)
            .args(args)
            .env("FH_PERF_DOCS", &dir) // 写到临时目录，不碰真基线
            .output()
            .expect("跑不起 python3 scripts/perf_report.py");
        (
            out.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    };
    let rp = report.to_str().unwrap();

    let (ok, log) = run(&[
        rp,
        "--profile",
        "release",
        "--backend",
        "real-:0-software-paint",
        "--update",
    ]);
    assert!(ok, "release 落盘失败：{log}");
    let rel = dir.join("perf-ui-baseline.release.json");
    assert!(rel.exists(), "release 基线必须是独立文件：{log}");
    let first = std::fs::read_to_string(&rel).expect("读 release 基线");
    assert!(
        first.contains("real-:0-software-paint"),
        "基线要带 backend 指纹"
    );

    // 换后端、不给 --update：必须跳过比对，且**字节不变**。
    let (ok, log) = run(&[rp, "--profile", "release", "--backend", "xvfb-llvmpipe"]);
    assert!(ok, "跨后端不该判失败：{log}");
    assert!(log.contains("跳过比对"), "换后端必须明说不可比：{log}");
    assert_eq!(
        first,
        std::fs::read_to_string(&rel).expect("读 release 基线"),
        "跨后端跑一次就把基线覆盖了"
    );

    // debug 另有一个文件，不被 release 影响。
    let (ok, log) = run(&[rp, "--profile", "debug", "--update"]);
    assert!(ok, "debug 落盘失败：{log}");
    assert!(
        dir.join("perf-ui-baseline.json").exists(),
        "debug 基线文件名不能变"
    );
    assert_eq!(
        first,
        std::fs::read_to_string(&rel).expect("读 release 基线"),
        "写 debug 基线时不该动 release 那份"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// 文件名用固定格式即可：基线只在人工触发时写，不需要高精度时钟。
fn stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("epoch:{secs}")
}
