//! Flux Field 内容场契约内核（规格 v0.6 §7B.2）。
//!
//! 与 `chrono.rs` 同构：视图层只渲染，布局与焦点在这里结算。理由是把
//! 「相似度公式 / 8 扇区固定归属 / 五档半径吸附 / 12 次力导向 / >9 折叠 /
//! 极坐标焦点 / 两档降级」这些容易在前端写歪的规则变成可测的确定性纯函数。
//!
//! **无平台类型**：不引用 X11 / WebKit / `shell::s2d`；三壳链接同一份逻辑
//! （`tests/flux_field_gate.rs` 源码扫描锁定）。角度单位统一为「度」，
//! 时间为分钟，坐标单位为 CSS px@1080p，避免视图层单位漂移。

use serde::{Deserialize, Serialize};

// ── 几何 / 布局常量（§7B.2；主题无关）─────────────────────────────────
/// 主卡宽（居中）。
pub const MAIN_W: f64 = 300.0;
/// 主卡高。
pub const MAIN_H: f64 = 168.0;
/// 主卡圆角。
pub const MAIN_R: f64 = 18.0;
/// 节点宽下限（200–216 宽）。
pub const NODE_W_MIN: f64 = 200.0;
/// 节点宽上限。
pub const NODE_W_MAX: f64 = 216.0;
/// 节点圆角。
pub const NODE_R: f64 = 14.0;
/// 连线宽度与透明度。
pub const LINK_W: f64 = 1.0;
pub const LINK_ALPHA: f64 = 0.7;
/// 固定扇区数（同源聚同扇区）。
pub const SECTOR_COUNT: usize = 8;
/// 每扇区角度 = 360/8 = 45°。
pub const SECTOR_DEG: f64 = 360.0 / SECTOR_COUNT as f64;
/// 五档半径（150/210/270/330/420）。
pub const RADII: [f64; 5] = [150.0, 210.0, 270.0, 330.0, 420.0];
/// 力导向固定迭代次数（v0.4 覆盖原 30 次）。
pub const FORCE_ITERS: usize = 12;
/// 每页最多绘制 9 个节点，其余折叠「更多相关」。
pub const MAX_NODES_PER_PAGE: usize = 9;
/// 折叠节点置最外档 r=420。
pub const FOLD_RADIUS: f64 = 420.0;
/// 折叠节点文案。
pub const FOLD_LABEL: &str = "更多相关";
/// 默认时长预算 20min。
pub const T_BUDGET_MIN: f64 = 20.0;

// ── 视口自适应放置（避让层）───────────────────────────────────────────
// 语义布局只回答「谁离焦点近、归哪个扇区」；能不能摆得下是几何问题。
// 卡片是 200×52 的横矩形：同一环上相邻两个只差 68px 就会水平压在一起，
// 固定 45° 扇区里塞 7 个节点时必然叠压（本轮修的就是这个）。
/// 节点卡高（与视图 `.node { height }` 一致）。
pub const NODE_H: f64 = 52.0;
/// 卡片之间要求的最小缝隙；矩形避让按此判定。
pub const NODE_GAP: f64 = 16.0;
/// 内环中心距 = 主卡半宽 150 + 节点半宽 100 + 10，保证水平方向不压主卡。
pub const PLACE_R0: f64 = 260.0;
/// 径向步进 = 卡高 + 缝隙（同角度上下叠放时刚好不碰）。
pub const PLACE_STEP: f64 = 68.0;
/// 环数上限（6 环外侧 = 260 + 5×68 = 600）。
pub const PLACE_RINGS: usize = 6;
/// 一组节点占用的角度跨度：名义 45°，人多时向空扇区扩展，上限 3×45°。
pub const SPAN_MIN_DEG: f64 = 45.0;
pub const SPAN_MAX_DEG: f64 = 135.0;
/// 跨度试探步长与角度搜索步长。
pub const SPAN_STEP_DEG: f64 = 15.0;
pub const ANGLE_STEP_DEG: f64 = 1.5;

// 相似度权重：S = 0.5×主题余弦 + 0.3×同源布尔 + 0.2×时长匹配。
pub const W_THEME: f64 = 0.5;
pub const W_SAME_SOURCE: f64 = 0.3;
pub const W_DURATION: f64 = 0.2;

// 详情轻量弹层（非侧栏）。
pub const DETAIL_W: f64 = 280.0;
pub const DETAIL_ACTIONS: [&str; 3] = ["播放", "详情", "加入队列"];
/// F 岛焦点：2px + 3px 深垫 + 右上 8px 角标。
pub const FOCUS_PAD: f64 = 3.0;
pub const FOCUS_CORNER: f64 = 8.0;

/// 一个候选内容节点。主题向量取三维（视频/阅读/音频倾向），用于余弦相似度。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FfNode {
    pub id: String,
    pub title: String,
    /// 来源 id；同源聚同扇区。
    pub source: String,
    /// 主题倾向向量（三维，非负；零向量按中性处理）。
    pub theme: [f64; 3],
    /// 内容时长（分钟）。
    pub duration_min: f64,
}

/// 降级档位（§7B.2）：档1 关模糊/外发光；档2 无 GPU 走两列环形列表。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Degrade {
    /// 全效：模糊 + 外发光 + 连线 + 极坐标焦点。
    Full,
    /// 档1：关模糊/外发光，节点纯色 + 2px 实色边框。
    NoFx,
    /// 档2：无 GPU，两列环形列表，焦点退回上下换节点/左右换列。
    NoGpu,
}

impl Degrade {
    pub fn profile(self) -> DegradeProfile {
        match self {
            Degrade::Full => DegradeProfile {
                show_link: true,
                show_blur: true,
                show_glow: true,
                polar_focus: true,
                columns: 0,
            },
            Degrade::NoFx => DegradeProfile {
                show_link: true,
                show_blur: false,
                show_glow: false,
                polar_focus: true,
                columns: 0,
            },
            Degrade::NoGpu => DegradeProfile {
                show_link: false,
                show_blur: false,
                show_glow: false,
                polar_focus: false,
                columns: 2,
            },
        }
    }
}

/// 降级档位决定渲染能力；`columns>0` 表示两列环形列表。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DegradeProfile {
    pub show_link: bool,
    pub show_blur: bool,
    pub show_glow: bool,
    /// 极坐标焦点（false 时退回网格上下/左右焦点）。
    pub polar_focus: bool,
    /// 两列列表列数（0 表示非列表模式）。
    pub columns: u8,
}

/// 布局后的一个节点（视图据此极坐标定位）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaidNode {
    pub id: String,
    pub title: String,
    pub source: String,
    /// 扇区序号 0..7。
    pub sector: usize,
    /// 极角（度），落在扇区内。
    pub angle_deg: f64,
    /// 吸附后的半径档位。
    pub radius: f64,
    /// 相似度 0..=1。
    pub similarity: f64,
    /// 「更多相关」折叠节点。
    pub folded: bool,
    /// 相对主卡中心的显示偏移 x（视图直接用它定位，不再由极坐标反算）。
    /// `layout` 填极坐标投影，`layout_fit` 填避让结果；两者都不含中心点。
    #[serde(default)]
    pub x: f64,
    /// 相对主卡中心的显示偏移 y。
    #[serde(default)]
    pub y: f64,
}

/// 极坐标焦点：扇区 + 该扇区内的角度 + 半径档位索引。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolarFocus {
    pub sector: usize,
    pub radius_index: usize,
}

impl PolarFocus {
    pub fn angle_deg(self) -> f64 {
        self.sector as f64 * SECTOR_DEG + SECTOR_DEG / 2.0
    }

    pub fn radius(self) -> f64 {
        RADII[self.radius_index.min(RADII.len() - 1)]
    }
}

// ── 相似度 ────────────────────────────────────────────────────────────

/// 三维主题向量余弦相似度，值域 0..=1（零向量按中性 0.5 处理）。
///
/// 主题倾向向量各分量非负，故余弦本身落在 [0,1]：正交主题=0、同向=1，
/// 直接 clamp 即可。不采用 (cos+1)/2 —— 那会把「正交」错误抬到 0.5，
/// 让毫无共同主题的内容拿到一半相似度。
pub fn theme_cosine(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let na = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    let nb = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
    if na <= 0.0 || nb <= 0.0 {
        return 0.5;
    }
    (dot / (na * nb)).clamp(0.0, 1.0)
}

/// 时长匹配 = max(0, 1 − |T内容−T预算|/T预算)。
pub fn duration_match(duration_min: f64, budget_min: f64) -> f64 {
    if budget_min <= 0.0 {
        return 0.0;
    }
    (1.0 - (duration_min - budget_min).abs() / budget_min).max(0.0)
}

/// 相似度 S = 0.5×主题余弦 + 0.3×同源布尔 + 0.2×时长匹配。
pub fn similarity(node: &FfNode, focus: &FfNode, budget_min: f64) -> f64 {
    W_THEME * theme_cosine(&node.theme, &focus.theme)
        + W_SAME_SOURCE
            * if node.source == focus.source {
                1.0
            } else {
                0.0
            }
        + W_DURATION * duration_match(node.duration_min, budget_min)
}

// ── 扇区与半径 ────────────────────────────────────────────────────────

/// 来源 id → 固定扇区（FNV-1a 确定性哈希 % 8）。同源必同扇区。
pub fn sector_of(source: &str) -> usize {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in source.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (h % SECTOR_COUNT as u64) as usize
}

/// r = clamp(150+(1−S)×270) 后吸附最近档。
pub fn radius_for_similarity(s: f64) -> f64 {
    snap_radius(150.0 + (1.0 - s.clamp(0.0, 1.0)) * 270.0)
}

/// 吸附到五档中最近的一档（无 unwrap，RADII 编译期非空）。
pub fn snap_radius(r: f64) -> f64 {
    let mut best = RADII[0];
    let mut best_d = (r - RADII[0]).abs();
    for &cand in &RADII[1..] {
        let d = (r - cand).abs();
        if d < best_d {
            best = cand;
            best_d = d;
        }
    }
    best
}

// ── 确定性布局 ────────────────────────────────────────────────────────

/// 12 次切向松弛：同扇区节点角度向「均匀分布目标」收敛，始终留在扇区内、
/// 顺序不变。确定性（无随机），故同一输入永远得到同一布局。
fn relax_sector(angles: &mut [f64], sector: usize) {
    if angles.is_empty() {
        return;
    }
    let base = sector as f64 * SECTOR_DEG;
    let n = angles.len();
    for _ in 0..FORCE_ITERS {
        // 目标：扇区内均分，节点 i 落在 base + (i+0.5)×(45/n)。
        let targets: Vec<f64> = (0..n)
            .map(|i| base + (i as f64 + 0.5) * (SECTOR_DEG / n as f64))
            .collect();
        for (cur, target) in angles.iter_mut().zip(targets) {
            *cur += (target - *cur) * 0.5;
            // 钳制在扇区内（留 0.5° 边界余量，不跨扇区）。
            *cur = cur.clamp(base + 0.5, base + SECTOR_DEG - 0.5);
        }
    }
}

/// 确定性布局。按扇区分组、组内按 S 降序；显示 `page` 页（每页 ≤9），
/// 其余折叠为单个「更多相关」节点置 r=420。力导向只做切向微调不跨扇区。
///
/// 这是**语义**布局：只决定扇区、角度与半径档位。屏幕坐标由
/// [`layout_fit`] 在避让后才确定——固定 45° 扇区放不下的节点必须外扩，
/// 而「放不下」是几何事实，不能靠调小半径糊过去。
pub fn layout(nodes: &[FfNode], focus: &FfNode, page: usize, budget_min: f64) -> Vec<LaidNode> {
    layout_paged(nodes, focus, page, budget_min, MAX_NODES_PER_PAGE)
}

/// 同 [`layout`]，但每页节点数由调用方给（视口越矮每页越少，见 [`page_capacity`]）。
pub fn layout_paged(
    nodes: &[FfNode],
    focus: &FfNode,
    page: usize,
    budget_min: f64,
    per_page: usize,
) -> Vec<LaidNode> {
    let per_page = per_page.clamp(1, MAX_NODES_PER_PAGE);
    if nodes.is_empty() {
        return Vec::new();
    }

    // 1) 计算 S 并按 (扇区, S 降序, id) 稳定排序。
    let mut scored: Vec<(usize, f64, &FfNode)> = nodes
        .iter()
        .map(|n| (sector_of(&n.source), similarity(n, focus, budget_min), n))
        .collect();
    scored.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
            .then_with(|| a.2.id.cmp(&b.2.id))
    });

    // 2) 按**扇区轮转**展开：先给每个扇区发一个最相似的，再发第二个。
    // 直接按 (扇区, S) 排序取前 N 会让一页只剩一个来源（实测 13 条演示数据里
    // 第 1 页全是同一扇区），画面一半空着、也看不到其他来源；轮转后每页都有
    // 多个来源，组内仍是 S 降序（越相似越靠内）。
    let mut buckets: Vec<Vec<(usize, f64, &FfNode)>> = vec![Vec::new(); SECTOR_COUNT];
    for item in &scored {
        buckets[item.0].push(*item);
    }
    let mut ordered: Vec<(usize, f64, &FfNode)> = Vec::with_capacity(scored.len());
    let mut round = 0usize;
    loop {
        let mut any = false;
        for bucket in &buckets {
            if let Some(item) = bucket.get(round) {
                ordered.push(*item);
                any = true;
            }
        }
        if !any {
            break;
        }
        round += 1;
    }

    // 3) 取当前页的 per_page 个；其余折叠。
    let start = page.saturating_mul(per_page);
    let page_slice: Vec<(usize, f64, &FfNode)> =
        ordered.iter().skip(start).take(per_page).copied().collect();

    // 4) 同扇区节点集中做切向松弛。
    let mut angles = vec![0.0_f64; page_slice.len()];
    for sec in 0..SECTOR_COUNT {
        let idx: Vec<usize> = page_slice
            .iter()
            .enumerate()
            .filter_map(|(i, (s, _, _))| if *s == sec { Some(i) } else { None })
            .collect();
        if idx.is_empty() {
            continue;
        }
        let mut sub: Vec<f64> = idx
            .iter()
            .map(|&i| {
                let pos = idx.iter().position(|&x| x == i).unwrap();
                sec as f64 * SECTOR_DEG + (pos as f64 + 0.5) * (SECTOR_DEG / idx.len() as f64)
            })
            .collect();
        relax_sector(&mut sub, sec);
        for (slot, &i) in idx.iter().enumerate() {
            angles[i] = sub[slot];
        }
    }

    // 5) 生成布局节点（语义极坐标 → 显示偏移，视图可直接用）。
    let mut out: Vec<LaidNode> = page_slice
        .iter()
        .enumerate()
        .map(|(i, (sec, s, n))| {
            let radius = radius_for_similarity(*s);
            let rad = angles[i].to_radians();
            LaidNode {
                id: n.id.clone(),
                title: n.title.clone(),
                source: n.source.clone(),
                sector: *sec,
                angle_deg: angles[i],
                radius,
                similarity: *s,
                folded: false,
                x: rad.cos() * radius,
                y: rad.sin() * radius,
            }
        })
        .collect();

    // 6) >per_page 节点折叠「更多相关」置最外档（r=420），作为额外的第 n+1 个节点。
    if scored.len() > per_page {
        let rad = (SECTOR_DEG / 2.0).to_radians();
        out.push(LaidNode {
            id: format!("__more__page{page}"),
            title: FOLD_LABEL.into(),
            source: String::new(),
            sector: 0,
            angle_deg: SECTOR_DEG / 2.0,
            radius: FOLD_RADIUS,
            similarity: 0.0,
            folded: true,
            x: rad.cos() * FOLD_RADIUS,
            y: rad.sin() * FOLD_RADIUS,
        });
    }
    out
}

// ── 视口自适应放置（避让层）───────────────────────────────────────────

/// 一块轴对齐矩形（卡片占位）。
#[derive(Debug, Clone, Copy)]
struct Rect {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

impl Rect {
    fn at(x: f64, y: f64) -> Rect {
        Rect {
            x0: x - NODE_W_MIN / 2.0,
            y0: y - NODE_H / 2.0,
            x1: x + NODE_W_MIN / 2.0,
            y1: y + NODE_H / 2.0,
        }
    }

    /// 是否「贴得太近」：任一轴向的净间隙都 < gap 才算冲突。
    /// 卡片是横矩形，只要上下留够 gap 就不算压——比圆形包围盒少浪费一半面积。
    fn conflicts(&self, other: &Rect, gap: f64) -> bool {
        let dx = (self.x0 - other.x1).max(other.x0 - self.x1);
        let dy = (self.y0 - other.y1).max(other.y0 - self.y1);
        dx < gap && dy < gap
    }
}

/// 每页能放几个节点：跟视口短边成正比（1020×620 → 6，1440×900 → 9）。
/// 矮窗口塞 9 张 200×52 的卡必然叠压，所以分页阈值必须随视口走。
pub fn page_capacity(viewport_w: f64, viewport_h: f64) -> usize {
    let short = if viewport_w.is_finite() && viewport_h.is_finite() {
        viewport_w.min(viewport_h).max(0.0)
    } else {
        0.0
    };
    ((short / 100.0).round() as usize).clamp(4, MAX_NODES_PER_PAGE)
}

/// 在给定跨度内为 `n` 个节点找互不冲突的位置；找不到返回 None（外层放大跨度重试）。
fn try_place_group(
    n: usize,
    center_deg: f64,
    span_deg: f64,
    rings: usize,
    gap: f64,
    taken: &[(f64, f64)],
    main: &Rect,
) -> Option<Vec<(f64, f64)>> {
    if n == 0 {
        return Some(Vec::new());
    }
    // 候选角度按「离扇区中心由近到远」排：先占中间，再向两侧铺开。
    let half = span_deg / 2.0;
    let steps = (half / ANGLE_STEP_DEG).floor() as usize;
    let mut angles: Vec<f64> = Vec::with_capacity(steps * 2 + 1);
    angles.push(center_deg);
    for k in 1..=steps {
        let d = k as f64 * ANGLE_STEP_DEG;
        angles.push(center_deg - d);
        angles.push(center_deg + d);
    }

    let mut local: Vec<(f64, f64)> = taken.to_vec();
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(n);
    for _ in 0..n {
        let mut hit: Option<(f64, f64)> = None;
        'search: for ring in 0..rings {
            let r = PLACE_R0 + ring as f64 * PLACE_STEP;
            for &a in &angles {
                let (x, y) = (r * a.to_radians().cos(), r * a.to_radians().sin());
                let rect = Rect::at(x, y);
                if rect.conflicts(main, gap) {
                    continue;
                }
                if local
                    .iter()
                    .any(|&(px, py)| rect.conflicts(&Rect::at(px, py), gap))
                {
                    continue;
                }
                hit = Some((x, y));
                break 'search;
            }
        }
        let p = hit?;
        local.push(p);
        out.push(p);
    }
    Some(out)
}

/// 语义布局 + 避让放置：先按 `capacity` 分页算语义位置，再按扇区分组把卡片
/// 逐个放进不冲突的（环, 角度）槽位。`x/y` 是相对主卡中心的显示偏移。
///
/// 组内顺序不变（S 降序），所以「越相似越靠内」仍然成立；放不下时先扩大该组
/// 的角度跨度（吃空扇区），再放宽环数与缝隙——**不靠缩小卡片或允许叠压过关**。
pub fn layout_fit(
    nodes: &[FfNode],
    focus: &FfNode,
    page: usize,
    budget_min: f64,
    capacity: usize,
) -> Vec<LaidNode> {
    let mut laid = layout_paged(nodes, focus, page, budget_min, capacity);
    if laid.is_empty() {
        return laid;
    }
    let main = Rect {
        x0: -MAIN_W / 2.0,
        y0: -MAIN_H / 2.0,
        x1: MAIN_W / 2.0,
        y1: MAIN_H / 2.0,
    };
    let mut taken: Vec<(f64, f64)> = Vec::new();

    // 按扇区收集索引（轮转分页后同扇区不再相邻），组内保持 laid 原序 = S 降序。
    for sector in 0..SECTOR_COUNT {
        let idx: Vec<usize> = (0..laid.len())
            .filter(|&i| laid[i].sector == sector)
            .collect();
        if idx.is_empty() {
            continue;
        }
        let n = idx.len();
        let center = sector as f64 * SECTOR_DEG + SECTOR_DEG / 2.0;

        let mut span = SPAN_MIN_DEG;
        let mut placed: Option<Vec<(f64, f64)>> = None;
        while span <= SPAN_MAX_DEG + 1e-9 {
            if let Some(p) = try_place_group(n, center, span, PLACE_RINGS, NODE_GAP, &taken, &main)
            {
                placed = Some(p);
                break;
            }
            span += SPAN_STEP_DEG;
        }
        // 保底：更外环 + 更小缝隙。矩形不重叠仍由 Rect 保证。
        let placed = placed
            .or_else(|| {
                try_place_group(
                    n,
                    center,
                    SPAN_MAX_DEG,
                    PLACE_RINGS * 2,
                    NODE_GAP / 2.0,
                    &taken,
                    &main,
                )
            })
            .or_else(|| {
                try_place_group(n, center, SPAN_MAX_DEG, PLACE_RINGS * 4, 0.0, &taken, &main)
            })
            .unwrap_or_else(|| vec![(0.0, 0.0); n]);
        for (k, &i) in idx.iter().enumerate() {
            laid[i].x = placed[k].0;
            laid[i].y = placed[k].1;
        }
        taken.extend(placed);
    }
    laid
}

/// 内容包围盒半宽/半高（含主卡）。视图据此算 scale：居中锚点始终是主卡中心，
/// 图整体缩放到视口内，而不是按固定 1000×1000 画布裁掉外侧节点。
pub fn content_extent(laid: &[LaidNode]) -> (f64, f64) {
    let mut hx = MAIN_W / 2.0;
    let mut hy = MAIN_H / 2.0;
    for n in laid {
        hx = hx.max(n.x.abs() + NODE_W_MIN / 2.0);
        hy = hy.max(n.y.abs() + NODE_H / 2.0);
    }
    (hx, hy)
}

/// 给定视口与包围盒，返回 (scale, 可用半宽, 可用半高)。scale ≤ 1：
/// 内容比视口小时不放大，保持卡片可读尺寸。
pub fn fit_scale(extent_x: f64, extent_y: f64, viewport_w: f64, viewport_h: f64, pad: f64) -> f64 {
    let hw = (viewport_w / 2.0 - pad).max(1.0) / extent_x.max(1.0);
    let hh = (viewport_h / 2.0 - pad).max(1.0) / extent_y.max(1.0);
    hw.min(hh).clamp(0.2, 1.0)
}

// ── 极坐标焦点 ────────────────────────────────────────────────────────

/// ←→ 换角度：固定 8 扇区 45° 步进，环绕。
pub fn focus_turn(cur: PolarFocus, right: bool) -> PolarFocus {
    let sector = if right {
        (cur.sector + 1) % SECTOR_COUNT
    } else {
        (cur.sector + SECTOR_COUNT - 1) % SECTOR_COUNT
    };
    PolarFocus {
        sector,
        radius_index: cur.radius_index,
    }
}

/// ↑↓ 调半径：五档 ±1 档，钳制不越界。
pub fn focus_zoom(cur: PolarFocus, outward: bool) -> PolarFocus {
    let radius_index = if outward {
        (cur.radius_index + 1).min(RADII.len() - 1)
    } else {
        cur.radius_index.saturating_sub(1)
    };
    PolarFocus {
        sector: cur.sector,
        radius_index,
    }
}

/// 降级两档-profile 判定（纯函数，便于门禁锁定）。
pub fn degrade_profile(level: Degrade) -> DegradeProfile {
    level.profile()
}

/// 详情弹层 x：锚节点右侧，超视口则翻到左侧，再钳制在视口内。
pub fn detail_x(node_right: f64, node_left: f64, viewport_w: f64) -> f64 {
    let gap = 8.0;
    let right = node_right + gap;
    if right + DETAIL_W <= viewport_w {
        right
    } else {
        let left = node_left - gap - DETAIL_W;
        left.clamp(0.0, (viewport_w - DETAIL_W).max(0.0))
    }
}

// ── 库单测 ────────────────────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, source: &str, theme: [f64; 3], dur: f64) -> FfNode {
        FfNode {
            id: id.into(),
            title: id.into(),
            source: source.into(),
            theme,
            duration_min: dur,
        }
    }

    #[test]
    fn similarity_formula_and_bounds() {
        let a = node("a", "src1", [1.0, 0.0, 0.0], 20.0);
        let focus = node("f", "src1", [1.0, 0.0, 0.0], 20.0);
        assert!((similarity(&a, &focus, T_BUDGET_MIN) - 1.0).abs() < 1e-9);

        let b = node("b", "src2", [0.0, 1.0, 0.0], 90.0);
        assert!((similarity(&b, &focus, T_BUDGET_MIN) - (W_THEME * 0.0)).abs() < 1e-9);
        assert!(duration_match(90.0, T_BUDGET_MIN) == 0.0);

        // 全部输入落到 0..=1。
        for s in ["src1", "src2", "src3"] {
            for t in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 0.0]] {
                let n = node("x", s, t, 15.0);
                let v = similarity(&n, &focus, T_BUDGET_MIN);
                assert!((0.0..=1.0).contains(&v));
            }
        }
    }

    #[test]
    fn sector_is_stable_and_groups_same_source() {
        assert_eq!(sector_of("m3u"), sector_of("m3u"));
        assert_eq!(sector_of("m3u"), sector_of("m3u")); // 同源必同扇区
        assert!(sector_of("m3u") < SECTOR_COUNT);
    }

    #[test]
    fn radius_snaps_to_five_tiers() {
        assert_eq!(radius_for_similarity(1.0), 150.0);
        assert_eq!(radius_for_similarity(0.0), 420.0);
        for i in 0..=100 {
            let s = i as f64 / 100.0;
            assert!(RADII.contains(&radius_for_similarity(s)));
        }
        // S 越大半径越小（单调）。
        assert!(radius_for_similarity(0.9) <= radius_for_similarity(0.2));
    }

    #[test]
    fn layout_sectors_order_cap_and_fold() {
        let focus = node("f", "src0", [1.0, 0.0, 0.0], 20.0);
        let nodes: Vec<FfNode> = (0..12)
            .map(|i| {
                node(
                    &format!("n{i}"),
                    &format!("src{}", i % 3),
                    [1.0, 0.0, 0.0],
                    20.0,
                )
            })
            .collect();
        let laid = layout(&nodes, &focus, 0, T_BUDGET_MIN);
        let real: Vec<&LaidNode> = laid.iter().filter(|n| !n.folded).collect();
        assert_eq!(real.len(), MAX_NODES_PER_PAGE);
        assert_eq!(laid.len(), MAX_NODES_PER_PAGE + 1);
        let fold = laid.last().unwrap();
        assert!(fold.folded && fold.radius == FOLD_RADIUS && fold.title == FOLD_LABEL);
        for n in &real {
            let lo = n.sector as f64 * SECTOR_DEG;
            assert!(n.angle_deg >= lo && n.angle_deg <= lo + SECTOR_DEG);
            assert!(RADII.contains(&n.radius));
        }
        // 第 2 页取剩余 3 个 + 折叠。
        let page2 = layout(&nodes, &focus, 1, T_BUDGET_MIN);
        assert_eq!(page2.iter().filter(|n| !n.folded).count(), 3);
        assert_eq!(page2.iter().filter(|n| n.folded).count(), 1);
    }

    #[test]
    fn force_iterations_is_12_and_deterministic() {
        assert_eq!(FORCE_ITERS, 12);
        let focus = node("f", "src0", [1.0, 0.0, 0.0], 20.0);
        let nodes: Vec<FfNode> = (0..6)
            .map(|i| node(&format!("n{i}"), "src0", [1.0, 0.0, 0.0], 20.0))
            .collect();
        assert_eq!(
            layout(&nodes, &focus, 0, T_BUDGET_MIN),
            layout(&nodes, &focus, 0, T_BUDGET_MIN)
        );
    }

    #[test]
    fn polar_focus_wraps_and_clamps() {
        let f = PolarFocus {
            sector: 0,
            radius_index: 0,
        };
        assert_eq!(focus_turn(f, false).sector, SECTOR_COUNT - 1); // 左环绕
        assert_eq!(
            focus_turn(
                PolarFocus {
                    sector: 7,
                    radius_index: 2
                },
                true
            )
            .sector,
            0
        ); // 右环绕
        assert_eq!(focus_zoom(f, false).radius_index, 0); // 内钳制
        assert_eq!(
            focus_zoom(
                PolarFocus {
                    sector: 2,
                    radius_index: 4
                },
                true
            )
            .radius_index,
            4
        ); // 外钳制
        assert_eq!(focus_zoom(f, true).radius(), RADII[1]);
    }

    #[test]
    fn degrade_two_levels() {
        assert_eq!(degrade_profile(Degrade::Full).show_glow, true);
        assert_eq!(degrade_profile(Degrade::NoFx).show_glow, false);
        assert_eq!(degrade_profile(Degrade::NoFx).show_link, true);
        let p2 = degrade_profile(Degrade::NoGpu);
        assert_eq!(
            (p2.show_link, p2.polar_focus, p2.columns),
            (false, false, 2)
        );
    }

    #[test]
    fn detail_layer_anchors_right_and_flips() {
        assert_eq!(detail_x(600.0, 400.0, 1000.0), 608.0);
        // 右侧放不下 → 翻到左侧。
        let x = detail_x(900.0, 700.0, 1000.0);
        assert!(x < 700.0);
        assert!(x + DETAIL_W <= 1000.0);
    }

    // ── 避让放置 ──────────────────────────────────────────────────────

    /// 复刻视图里的演示数据：4 个来源、13 条内容，其中 7 条挤在同一扇区
    /// （这正是旧布局叠压的现场）。
    fn demo_like() -> Vec<FfNode> {
        let mut out = Vec::new();
        let plan = [("m3u", 1), ("local", 4), ("book", 4), ("xtream", 3)];
        for (src, count) in plan {
            for i in 0..count {
                out.push(node(
                    &format!("{src}{i}"),
                    src,
                    [1.0, 0.0, 0.0],
                    20.0 + i as f64,
                ));
            }
        }
        out
    }

    fn assert_no_overlap(laid: &[LaidNode]) {
        let main = Rect {
            x0: -MAIN_W / 2.0,
            y0: -MAIN_H / 2.0,
            x1: MAIN_W / 2.0,
            y1: MAIN_H / 2.0,
        };
        let rects: Vec<Rect> = laid.iter().map(|n| Rect::at(n.x, n.y)).collect();
        for (i, r) in rects.iter().enumerate() {
            assert!(
                !r.conflicts(&main, NODE_GAP),
                "节点 {} 压在主卡上",
                laid[i].id
            );
            for (j, other) in rects.iter().enumerate().skip(i + 1) {
                assert!(
                    !r.conflicts(other, NODE_GAP),
                    "节点 {} 与 {} 叠压：({:.0},{:.0}) vs ({:.0},{:.0})",
                    laid[i].id,
                    laid[j].id,
                    laid[i].x,
                    laid[i].y,
                    laid[j].x,
                    laid[j].y
                );
            }
        }
    }

    #[test]
    fn page_capacity_follows_short_side() {
        assert_eq!(page_capacity(1020.0, 620.0), 6);
        assert_eq!(page_capacity(1120.0, 760.0), 8);
        assert_eq!(page_capacity(1300.0, 900.0), 9);
        // 极端值钳制，不允许 0 页或超上限。
        assert_eq!(page_capacity(120.0, 90.0), 4);
        assert_eq!(page_capacity(f64::NAN, 900.0), 4);
    }

    #[test]
    fn placement_never_overlaps_on_any_page() {
        let f = node("f", "m3u", [1.0, 0.0, 0.0], 20.0);
        let nodes = demo_like();
        for cap in 4..=MAX_NODES_PER_PAGE {
            let pages = (nodes.len() + cap - 1) / cap;
            for page in 0..pages {
                let laid = layout_fit(&nodes, &f, page, T_BUDGET_MIN, cap);
                let real: Vec<&LaidNode> = laid.iter().filter(|n| !n.folded).collect();
                assert!(real.len() <= cap, "每页不得超过容量 {cap}");
                assert_no_overlap(&laid);
            }
        }
    }

    #[test]
    fn placement_keeps_similarity_order_inward() {
        // 同一扇区内，S 更高的节点必须先被放到更靠内的环（顺序不变）。
        let f = node("f", "m3u", [1.0, 0.0, 0.0], 20.0);
        let mut nodes: Vec<FfNode> = (0..5)
            .map(|i| {
                node(
                    &format!("n{i}"),
                    "m3u",
                    [1.0, 0.0, 0.0],
                    20.0 + i as f64 * 6.0,
                )
            })
            .collect();
        nodes.push(node("far", "m3u", [0.0, 1.0, 0.0], 200.0));
        let laid = layout_fit(&nodes, &f, 0, T_BUDGET_MIN, 9);
        let sec: Vec<&LaidNode> = laid
            .iter()
            .filter(|n| !n.folded && n.sector == sector_of("m3u"))
            .collect();
        for w in sec.windows(2) {
            let r0 = (w[0].x * w[0].x + w[0].y * w[0].y).sqrt();
            let r1 = (w[1].x * w[1].x + w[1].y * w[1].y).sqrt();
            assert!(w[0].similarity >= w[1].similarity, "组内必须保持 S 降序");
            assert!(
                r0 <= r1 + PLACE_STEP,
                "更相似的不能反而跑更外：{r0:.0} vs {r1:.0}"
            );
        }
        // 确定性：同输入两次完全一致。
        assert_eq!(laid, layout_fit(&nodes, &f, 0, T_BUDGET_MIN, 9));
    }

    #[test]
    fn extent_and_scale_keep_everything_visible() {
        let f = node("f", "m3u", [1.0, 0.0, 0.0], 20.0);
        let laid = layout_fit(&demo_like(), &f, 0, T_BUDGET_MIN, 9);
        let (hx, hy) = content_extent(&laid);
        for n in &laid {
            assert!(n.x.abs() + NODE_W_MIN / 2.0 <= hx + 1e-6);
            assert!(n.y.abs() + NODE_H / 2.0 <= hy + 1e-6);
        }
        // 两档视口（1120×760、1440×900）下按 scale 缩放后，内容必须整体落在视口内。
        for (vw, vh) in [(1120.0, 760.0), (1440.0, 900.0)] {
            let s = fit_scale(hx, hy, vw, vh, 8.0);
            assert!(s > 0.3, "scale 不该小到看不清：{s}");
            assert!(hx * s <= vw / 2.0 && hy * s <= vh / 2.0);
        }
    }
}
