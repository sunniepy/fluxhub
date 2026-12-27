/**
 * Flux Field 前端同构模型（规格 v0.6 §7B.2）。
 *
 * 常量与布局算法与 Rust 契约内核 `shell/flux_field.rs` 一一对应；
 * `tests/flux_field_gate.rs::frontend_mirrors` 锁定这些字符串，防止「内核算、视图画」漂移。
 * 视图只负责把这里算出的极坐标画成节点环，不另写一套布局。
 */

// ── 契约常量（与 flux_field.rs 同值，门禁逐字校验）─────────────────────
export const MAIN_W = 300;
export const MAIN_H = 168;
export const MAIN_R = 18;
export const NODE_W_MIN = 200;
export const NODE_R = 14;
export const SECTOR_COUNT = 8;
export const SECTOR_DEG = 45;
/** 五档半径 150/210/270/330/420（与 Rust RADII 同值）。 */
export const RADII: number[] = [150, 210, 270, 330, 420];
export const FORCE_ITERS = 12;
export const MAX_NODES_PER_PAGE = 9;
export const FOLD_RADIUS = 420;
export const FOLD_LABEL = '更多相关';
export const T_BUDGET_MIN = 20;

// ── 视口自适应放置（与 Rust 同名常量逐值一致）────────────────────────
export const NODE_H = 52;
export const NODE_GAP = 16;
export const PLACE_R0 = 260;
export const PLACE_STEP = 68;
export const PLACE_RINGS = 6;
export const SPAN_MIN_DEG = 45;
export const SPAN_MAX_DEG = 135;
export const SPAN_STEP_DEG = 15;
export const ANGLE_STEP_DEG = 1.5;

export const W_THEME = 0.5;
export const W_SAME_SOURCE = 0.3;
export const W_DURATION = 0.2;

export const DETAIL_W = 280;
export const DETAIL_ACTIONS: string[] = ['播放', '详情', '加入队列'];
export const FOCUS_PAD = 3;
export const FOCUS_CORNER = 8;

export interface FfNode {
  id: string;
  title: string;
  source: string;
  /** 主题倾向三维向量（非负）。 */
  theme: [number, number, number];
  /** 内容时长（分钟）。 */
  duration_min: number;
}

export type Degrade = 'full' | 'nofx' | 'nogpu';

export interface DegradeProfile {
  showLink: boolean;
  showBlur: boolean;
  showGlow: boolean;
  polarFocus: boolean;
  columns: number;
}

export function degradeProfile(level: Degrade): DegradeProfile {
  switch (level) {
    case 'full': return { showLink: true, showBlur: true, showGlow: true, polarFocus: true, columns: 0 };
    case 'nofx': return { showLink: true, showBlur: false, showGlow: false, polarFocus: true, columns: 0 };
    case 'nogpu': return { showLink: false, showBlur: false, showGlow: false, polarFocus: false, columns: 2 };
  }
}

export interface LaidNode {
  id: string;
  title: string;
  source: string;
  sector: number;
  angle_deg: number;
  radius: number;
  similarity: number;
  folded: boolean;
  /** 视图用：极坐标 → 直角坐标。 */
  x: number;
  y: number;
}

export interface PolarFocus {
  sector: number;
  radius_index: number;
}

/** 三维主题向量余弦，值域 0..=1；零向量按中性 0.5。 */
export function themeCosine(a: [number, number, number], b: [number, number, number]): number {
  const dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
  const na = Math.sqrt(a[0] ** 2 + a[1] ** 2 + a[2] ** 2);
  const nb = Math.sqrt(b[0] ** 2 + b[1] ** 2 + b[2] ** 2);
  if (na <= 0 || nb <= 0) return 0.5;
  return Math.min(1, Math.max(0, dot / (na * nb)));
}

/** 时长匹配 = max(0, 1 − |T内容−T预算|/T预算)。 */
export function durationMatch(durationMin: number, budgetMin: number): number {
  if (budgetMin <= 0) return 0;
  return Math.max(0, 1 - Math.abs(durationMin - budgetMin) / budgetMin);
}

/** S = 0.5×主题余弦 + 0.3×同源布尔 + 0.2×时长匹配。 */
export function similarity(node: FfNode, focus: FfNode, budgetMin: number): number {
  return W_THEME * themeCosine(node.theme, focus.theme)
    + W_SAME_SOURCE * (node.source === focus.source ? 1 : 0)
    + W_DURATION * durationMatch(node.duration_min, budgetMin);
}

/** 来源 id → 固定扇区（UTF-8 字节 FNV-1a % 8），同源必同扇区；与 Rust sector_of 同构。 */
const utf8 = new TextEncoder();
export function sectorOf(source: string): number {
  let h = 0xcbf29ce484222325n;
  for (const byte of utf8.encode(source)) {
    h ^= BigInt(byte);
    h = (h * 0x100000001b3n) & 0xffffffffffffffffn;
  }
  return Number(h % BigInt(SECTOR_COUNT));
}

/** r = clamp(150+(1−S)×270) 后吸附最近档。 */
export function radiusForSimilarity(s: number): number {
  return snapRadius(150 + (1 - Math.min(1, Math.max(0, s))) * 270);
}

export function snapRadius(r: number): number {
  let best = RADII[0];
  let bestD = Math.abs(r - RADII[0]);
  for (const cand of RADII.slice(1)) {
    const d = Math.abs(r - cand);
    if (d < bestD) { best = cand; bestD = d; }
  }
  return best;
}

/** 12 次切向松弛：同扇区角度向均匀分布收敛，始终留在扇区内、顺序不变。 */
function relaxSector(angles: number[], sector: number): void {
  if (angles.length === 0) return;
  const base = sector * SECTOR_DEG;
  const n = angles.length;
  for (let iter = 0; iter < FORCE_ITERS; iter++) {
    for (let i = 0; i < n; i++) {
      const target = base + (i + 0.5) * (SECTOR_DEG / n);
      angles[i] += (target - angles[i]) * 0.5;
      angles[i] = Math.min(base + SECTOR_DEG - 0.5, Math.max(base + 0.5, angles[i]));
    }
  }
}

/**
 * 语义布局：只决定扇区 / 角度 / 半径档位，`x/y` 是相对主卡中心的偏移。
 * 屏幕位置由 `layoutFit` 避让后确定——放不下的节点必须外扩，不能靠叠压糊过去。
 */
export function layout(
  nodes: FfNode[], focusNode: FfNode, page: number, budgetMin: number,
  perPage: number = MAX_NODES_PER_PAGE,
): LaidNode[] {
  const cap = Math.min(MAX_NODES_PER_PAGE, Math.max(1, Math.trunc(perPage)));
  if (nodes.length === 0) return [];
  // 按 (扇区, S 降序, id) 稳定排序。
  const scored = nodes
    .map((n) => ({ sector: sectorOf(n.source), s: similarity(n, focusNode, budgetMin), node: n }))
    .sort((a, b) => a.sector - b.sector || b.s - a.s || a.node.id.localeCompare(b.node.id));

  // 扇区轮转：先给每个扇区发一个最相似的，再发第二个。
  // 直接按 (扇区, S) 取前 N 会让一页只剩一个来源（演示数据第 1 页全同源），
  // 画面一半空着；轮转后每页都有多个来源，组内仍保持 S 降序。
  const buckets: typeof scored[] = Array.from({ length: SECTOR_COUNT }, () => []);
  for (const item of scored) buckets[item.sector].push(item);
  const ordered: typeof scored = [];
  for (let round = 0; ; round++) {
    let any = false;
    for (const bucket of buckets) {
      const item = bucket[round];
      if (item) { ordered.push(item); any = true; }
    }
    if (!any) break;
  }

  const start = page * cap;
  const slice = ordered.slice(start, start + cap);

  // 同扇区集中做切向松弛。
  const angles = new Array<number>(slice.length).fill(0);
  for (let sec = 0; sec < SECTOR_COUNT; sec++) {
    const idx = slice.map((x, i) => (x.sector === sec ? i : -1)).filter((i) => i >= 0);
    if (idx.length === 0) continue;
    const sub = idx.map((_, pos) => sec * SECTOR_DEG + (pos + 0.5) * (SECTOR_DEG / idx.length));
    relaxSector(sub, sec);
    idx.forEach((slot, i) => { angles[slot] = sub[i]; });
  }

  const out: LaidNode[] = slice.map((item, i) => {
    const rad = (angles[i] * Math.PI) / 180;
    const radius = radiusForSimilarity(item.s);
    return {
      id: item.node.id,
      title: item.node.title,
      source: item.node.source,
      sector: item.sector,
      angle_deg: angles[i],
      radius,
      similarity: item.s,
      folded: false,
      x: Math.cos(rad) * radius,
      y: Math.sin(rad) * radius,
    };
  });

  if (scored.length > cap) {
    const foldRad = ((SECTOR_DEG / 2) * Math.PI) / 180;
    out.push({
      id: `__more__page${page}`, title: FOLD_LABEL, source: '', sector: 0,
      angle_deg: SECTOR_DEG / 2, radius: FOLD_RADIUS, similarity: 0, folded: true,
      x: Math.cos(foldRad) * FOLD_RADIUS,
      y: Math.sin(foldRad) * FOLD_RADIUS,
    });
  }
  return out;
}

// ── 视口自适应放置（与 Rust `layout_fit` 同构）─────────────────────────

interface Rect { x0: number; y0: number; x1: number; y1: number }

function rectAt(x: number, y: number): Rect {
  return {
    x0: x - NODE_W_MIN / 2, y0: y - NODE_H / 2,
    x1: x + NODE_W_MIN / 2, y1: y + NODE_H / 2,
  };
}

/** 任一轴向净间隙都 < gap 才算冲突（横矩形按轴判，比圆形包围盒省一半面积）。 */
function conflicts(a: Rect, b: Rect, gap: number): boolean {
  const dx = Math.max(a.x0 - b.x1, b.x0 - a.x1);
  const dy = Math.max(a.y0 - b.y1, b.y0 - a.y1);
  return dx < gap && dy < gap;
}

/** 每页能放几个节点：与视口短边成正比（620 → 6，900 → 9）。 */
export function pageCapacity(w: number, h: number): number {
  const short = Number.isFinite(w) && Number.isFinite(h) ? Math.max(0, Math.min(w, h)) : 0;
  return Math.min(MAX_NODES_PER_PAGE, Math.max(4, Math.round(short / 100)));
}

const MAIN_RECT: Rect = {
  x0: -MAIN_W / 2, y0: -MAIN_H / 2, x1: MAIN_W / 2, y1: MAIN_H / 2,
};

/** 在给定跨度内为 n 个节点找互不冲突的位置；失败返回 null（外层放大跨度重试）。 */
function tryPlaceGroup(
  n: number, centerDeg: number, spanDeg: number, rings: number, gap: number,
  taken: Array<[number, number]>,
): Array<[number, number]> | null {
  if (n === 0) return [];
  const half = spanDeg / 2;
  const steps = Math.floor(half / ANGLE_STEP_DEG);
  const angles: number[] = [centerDeg];
  for (let k = 1; k <= steps; k++) {
    const d = k * ANGLE_STEP_DEG;
    angles.push(centerDeg - d, centerDeg + d);
  }

  const local = taken.slice();
  const out: Array<[number, number]> = [];
  for (let i = 0; i < n; i++) {
    let hit: [number, number] | null = null;
    search:
    for (let ring = 0; ring < rings; ring++) {
      const r = PLACE_R0 + ring * PLACE_STEP;
      for (const a of angles) {
        const x = r * Math.cos((a * Math.PI) / 180);
        const y = r * Math.sin((a * Math.PI) / 180);
        const rect = rectAt(x, y);
        if (conflicts(rect, MAIN_RECT, gap)) continue;
        if (local.some(([px, py]) => conflicts(rect, rectAt(px, py), gap))) continue;
        hit = [x, y];
        break search;
      }
    }
    if (!hit) return null;
    local.push(hit);
    out.push(hit);
  }
  return out;
}

/**
 * 语义布局 + 避让放置。组内保持 S 降序（越相似越靠内）；放不下先扩大该组的
 * 角度跨度（吃空扇区），再放宽环数与缝隙，绝不靠缩小卡片或叠压过关。
 */
export function layoutFit(
  nodes: FfNode[], focusNode: FfNode, page: number, budgetMin: number, capacity: number,
): LaidNode[] {
  const laid = layout(nodes, focusNode, page, budgetMin, capacity);
  if (laid.length === 0) return laid;

  const taken: Array<[number, number]> = [];
  // 按扇区收集（轮转分页后同扇区不再相邻），组内保持 laid 原序 = S 降序。
  for (let sector = 0; sector < SECTOR_COUNT; sector++) {
    const idx: number[] = [];
    for (let i = 0; i < laid.length; i++) if (laid[i].sector === sector) idx.push(i);
    if (idx.length === 0) continue;
    const n = idx.length;
    const center = sector * SECTOR_DEG + SECTOR_DEG / 2;

    let placed: Array<[number, number]> | null = null;
    for (let span = SPAN_MIN_DEG; span <= SPAN_MAX_DEG + 1e-9; span += SPAN_STEP_DEG) {
      placed = tryPlaceGroup(n, center, span, PLACE_RINGS, NODE_GAP, taken);
      if (placed) break;
    }
    placed = placed
      ?? tryPlaceGroup(n, center, SPAN_MAX_DEG, PLACE_RINGS * 2, NODE_GAP / 2, taken)
      ?? tryPlaceGroup(n, center, SPAN_MAX_DEG, PLACE_RINGS * 4, 0, taken);
    if (!placed) {
      throw new Error('flux field placement failed: 节点数超出可用槽位');
    }
    idx.forEach((slot, k) => {
      laid[slot] = { ...laid[slot], x: placed![k][0], y: placed![k][1] };
    });
    taken.push(...placed);
  }
  return laid;
}

/** 内容包围盒半宽/半高（含主卡）。视图据此缩放，居中锚点始终是主卡中心。 */
export function contentExtent(laid: LaidNode[]): { hx: number; hy: number } {
  let hx = MAIN_W / 2;
  let hy = MAIN_H / 2;
  for (const n of laid) {
    hx = Math.max(hx, Math.abs(n.x) + NODE_W_MIN / 2);
    hy = Math.max(hy, Math.abs(n.y) + NODE_H / 2);
  }
  return { hx, hy };
}

/** scale ≤ 1：内容比视口小时不放大，保持卡片可读尺寸。 */
export function fitScale(hx: number, hy: number, viewportW: number, viewportH: number, pad: number): number {
  const w = Math.max(1, viewportW / 2 - pad) / Math.max(1, hx);
  const h = Math.max(1, viewportH / 2 - pad) / Math.max(1, hy);
  return Math.min(1, Math.max(0.2, Math.min(w, h)));
}

export function focusTurn(cur: PolarFocus, right: boolean): PolarFocus {
  const sector = right
    ? (cur.sector + 1) % SECTOR_COUNT
    : (cur.sector + SECTOR_COUNT - 1) % SECTOR_COUNT;
  return { sector, radius_index: cur.radius_index };
}

export function focusZoom(cur: PolarFocus, outward: boolean): PolarFocus {
  const radius_index = outward
    ? Math.min(RADII.length - 1, cur.radius_index + 1)
    : Math.max(0, cur.radius_index - 1);
  return { sector: cur.sector, radius_index };
}

/** 详情弹层 x：锚右侧，超视口翻左侧，再钳制。 */
export function detailX(nodeRight: number, nodeLeft: number, viewportW: number): number {
  const gap = 8;
  const right = nodeRight + gap;
  if (right + DETAIL_W <= viewportW) return right;
  const left = nodeLeft - gap - DETAIL_W;
  return Math.min(Math.max(0, viewportW - DETAIL_W), Math.max(0, left));
}

/** 来源配色：按来源分扇区，用主题色相区分；语义由来源角标文字承担。 */
export const SOURCE_HUE: Record<string, string> = {
  m3u: 'var(--accent)',
  xtream: 'var(--success)',
  local: 'var(--accent-weak)',
  book: 'var(--warning)',
};

export function sourceHue(source: string): string {
  return SOURCE_HUE[source] ?? 'var(--accent-weak)';
}
