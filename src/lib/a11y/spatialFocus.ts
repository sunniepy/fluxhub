/**
 * 方向键空间导航（R36）：遥控器只有四方向 + OK，没有 Tab、没有鼠标。
 *
 * 三件事分开做，互不耦合：
 * 1. `pickDirectional` 是**纯几何打分**，只吃盒子，不碰 DOM——能被探针直接断言；
 * 2. `moveFocusSpatial` 是"在作用域里往某个方向挪一格"，给没自己处理方向键的视图兜底；
 * 3. `jumpFocusGroup` 是"整组跳"，跑在 `[data-focus-group]` 标记的块之间。
 *
 * 为什么不是全局接管所有方向键：先算的那批视图（时间轴、节目单网格、播放页、
 * 播放列表）已经按业务语义自己处理了方向键并 `preventDefault`；全局层只看
 * `defaultPrevented`，没被处理的才补位——一次按键永远只产生一次移动。
 */

/** 四方向。 */
export type Dir = 'left' | 'right' | 'up' | 'down';

/** 参与打分的矩形（与 `DOMRect` 同形，便于直接喂 `getBoundingClientRect`）。 */
export interface Box {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface SpatialCandidate<T> {
  box: Box;
  value: T;
}

/** 主轴距离权重（就是 1，留常量是为了说明它不是随手写的）。 */
const MAIN_WEIGHT = 1;
/** 有重叠时，垂直/水平偏心的小权重：同一列里优先挑正对着的那个。 */
const PERP_WEIGHT_NEAR = 0.25;
/** 无重叠时偏心权重放大——宁可挑斜前方的近处，也不要把焦点甩到很远但"看起来对齐"的行尾。 */
const PERP_WEIGHT_FAR = 2;
/**
 * 完全无重叠的重罚：只在"整个方向都没有对齐的候选"时才起作用，
 * 仍要保证这条路走得通（不然一排竖排按钮按 ←/→ 就彻底卡死）。
 */
const NO_OVERLAP_PENALTY = 4000;
/** 中心点必须真的越过起点（浮点容差），避免抖动时把同一行的左右邻居来回选中。 */
const PROGRESS_EPS = 0.5;

const isHorizontal = (dir: Dir): boolean => dir === 'left' || dir === 'right';

function centerX(b: Box): number {
  return b.x + b.width / 2;
}

function centerY(b: Box): number {
  return b.y + b.height / 2;
}

/**
 * 挑出 `dir` 方向上最该去的那个候选，没有就返回 `null`。
 *
 * 打分口径（越小越优先）：
 * - 主轴间距：起点的前缘到目标的后缘，重叠则按 0 计；
 * - 垂直（横向移动时）/水平（纵向移动时）重叠：有重叠说明"正对着"，给零惩罚；
 *   没重叠按偏心距离重罚——这就是"同一行优先、跨行次之"的来源；
 * - 必须沿主轴真的前进（中心点越过起点），否则那个方向的邻居会被自己在
 *   正上方/正左方的同类反选回来。
 */
export function pickDirectional<T>(from: Box, candidates: SpatialCandidate<T>[], dir: Dir): T | null {
  const horizontal = isHorizontal(dir);
  const positive = dir === 'right' || dir === 'down';

  const fromMainCenter = horizontal ? centerX(from) : centerY(from);
  const fromPerpCenter = horizontal ? centerY(from) : centerX(from);
  const fromMainNear = horizontal ? (positive ? from.x + from.width : from.x) : positive ? from.y + from.height : from.y;
  const fromPerpNear = horizontal ? from.y : from.x;
  const fromPerpFar = horizontal ? from.y + from.height : from.x + from.width;

  let best: T | null = null;
  let bestScore = Number.POSITIVE_INFINITY;

  for (const cand of candidates) {
    const b = cand.box;
    const mainCenter = horizontal ? centerX(b) : centerY(b);
    // 没越过起点中心 → 不是这个方向的目标。
    if (positive ? mainCenter <= fromMainCenter + PROGRESS_EPS : mainCenter >= fromMainCenter - PROGRESS_EPS) {
      continue;
    }
    const mainNear = horizontal ? (positive ? b.x : b.x + b.width) : positive ? b.y : b.y + b.height;
    const mainGap = Math.max(0, positive ? mainNear - fromMainNear : fromMainNear - mainNear);

    const perpNear = horizontal ? b.y : b.x;
    const perpFar = horizontal ? b.y + b.height : b.x + b.width;
    const overlap = Math.min(fromPerpFar, perpFar) - Math.max(fromPerpNear, perpNear);
    const perpOffset = Math.abs((horizontal ? centerY(b) : centerX(b)) - fromPerpCenter);

    const score =
      mainGap * MAIN_WEIGHT +
      (overlap > 0 ? perpOffset * PERP_WEIGHT_NEAR : NO_OVERLAP_PENALTY + perpOffset * PERP_WEIGHT_FAR);

    if (score < bestScore) {
      bestScore = score;
      best = cand.value;
    }
  }

  return best;
}

/* ── DOM 胶水 ─────────────────────────────────────────────────────────────── */

/** 与 `modalFocus` 同一份可聚焦口径（不含 tabindex=-1 的 roving 非活动项）。 */
const FOCUSABLE = 'button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])';

function isVisible(el: HTMLElement): boolean {
  if (el.getClientRects().length === 0) return false;
  if (el.closest('[aria-hidden="true"]')) return false;
  // QtWebKit 5.212 没有 `inert` 属性实现，但写了 `inert` 的浮层（本仓库 Sheet/抽屉）
  // 语义上就是不可达，按属性判定即可。
  if (el.closest('[inert]')) return false;
  if (el.hasAttribute('disabled')) return false;
  return true;
}

/**
 * 当前作用域：优先最上层的 `aria-modal` 浮层，其次主区 `<main>`，最后整页。
 * 遥控不能把焦点挪到被浮层盖住的背景里去。
 */
export function focusScope(): HTMLElement {
  const modals = document.querySelectorAll<HTMLElement>('[aria-modal="true"]');
  for (let i = modals.length - 1; i >= 0; i--) {
    const modal = modals[i];
    if (modal.getClientRects().length > 0) return modal;
  }
  return document.querySelector<HTMLElement>('main') ?? document.body;
}

function focusablesIn(root: ParentNode): HTMLElement[] {
  const list: HTMLElement[] = [];
  root.querySelectorAll<HTMLElement>(FOCUSABLE).forEach((el) => {
    if (el.getAttribute('tabindex') === '-1') return;
    if (!isVisible(el)) return;
    list.push(el);
  });
  return list;
}

function boxOf(el: Element): Box {
  const r = el.getBoundingClientRect();
  return { x: r.left, y: r.top, width: r.width, height: r.height };
}

/** 滚到看得见：`nearest` 不动已经可见的项，避免遥控按一下就整页大跳。 */
function reveal(el: Element): void {
  el.scrollIntoView({ block: 'nearest', inline: 'nearest' });
}

/** 当前焦点元素（不在文档焦点链上时返回 null）。 */
function activeElement(): HTMLElement | null {
  const el = document.activeElement;
  return el instanceof HTMLElement && el !== document.body ? el : null;
}

/**
 * 在作用域内往 `dir` 挪一格。焦点不在作用域里（刚切视图、刚关浮层）时先送进首个可聚焦项，
 * 这样遥控第一次按方向键不会"空按"。
 */
export function moveFocusSpatial(dir: Dir): boolean {
  const scope = focusScope();
  const items = focusablesIn(scope);
  if (items.length === 0) return false;

  const current = activeElement();
  const from = current && items.includes(current) ? current : null;
  if (!from) {
    items[0].focus({ preventScroll: true });
    reveal(items[0]);
    return true;
  }

  const candidates = items
    .filter((el) => el !== from)
    .map((el) => ({ box: boxOf(el), value: el }));
  const next = pickDirectional(boxOf(from), candidates, dir);
  if (!next) return false;
  next.focus({ preventScroll: true });
  reveal(next);
  return true;
}

/**
 * 收集焦点分组（显式 `[data-focus-group]`）。
 * 只认"看得见的"：折叠面板/隐藏抽屉里的分组不该被遥控跳进去。
 *
 * 没有显式标记时走兜底分组（`autoGroups`）：13 个视图里只有 4 个手打过标记，
 * 其余视图按 F6 / Ctrl+方向会"按了没反应"——用户分不清是键坏了还是这页没有分组。
 */
export function focusGroups(scope: HTMLElement = focusScope()): HTMLElement[] {
  const list: HTMLElement[] = [];
  scope.querySelectorAll<HTMLElement>('[data-focus-group]').forEach((el) => {
    if (!isVisible(el)) return;
    list.push(el);
  });
  if (list.length >= 2) return list;
  const auto = autoGroups(scope);
  return auto.length >= 2 ? auto : list;
}

/** 某一层里"各自含有可聚焦项"的子块。 */
function childBlocks(root: HTMLElement): HTMLElement[] {
  const kids: HTMLElement[] = [];
  for (const el of Array.from(root.children)) {
    if (!(el instanceof HTMLElement)) continue;
    if (!isVisible(el)) continue;
    if (focusablesIn(el).length === 0) continue;
    kids.push(el);
  }
  return kids;
}

/**
 * 兜底分组：沿"装东西最多的那一层"往下走，直到出现 ≥2 个各自含可聚焦项的兄弟块。
 * 这跟视图自己的结构对齐——页头、工具条、列表、侧栏、底栏天然各成一块，
 * 不需要给每个 `<section>` 手写标记（手写的那 4 个视图仍然优先，见上）。
 * 深度上限 4：再多说明结构是"一层套一层"，继续下沉只会把列表行当分组。
 */
function autoGroups(scope: HTMLElement): HTMLElement[] {
  let root: HTMLElement = scope;
  for (let depth = 0; depth < 4; depth += 1) {
    const kids = childBlocks(root);
    if (kids.length >= 2) return kids;
    if (kids.length === 0) return [];
    root = kids[0];
  }
  return [];
}

/**
 * 把焦点送进某分组的落点：组内首个可聚焦项。
 * 组内没有可聚焦项就**不动**——把焦点扔到容器上（tabindex=-1 的 div）会看不见焦点环，
 * 遥控用户会以为按键失灵；留在原地至少方向键还能继续往下试。
 */
function focusElement(el: HTMLElement): boolean {
  el.focus({ preventScroll: true });
  reveal(el);
  return true;
}

function focusFirstIn(group: HTMLElement): boolean {
  const first = focusablesIn(group)[0];
  return first ? focusElement(first) : false;
}

/** 焦点当前所在分组（不属于任何分组时返回 null）。 */
function groupOf(el: HTMLElement | null, groups: HTMLElement[]): HTMLElement | null {
  if (!el) return null;
  return groups.find((g) => g.contains(el)) ?? null;
}

/**
 * 分组切换（F6 / Shift+F6）：按 DOM 顺序在可见分组之间循环，首尾绕回。
 *
 * 与 `jumpFocusGroup` 的分工：那个回答"屏幕上左边/右边是哪块"（几何），
 * 这个回答"下一块是哪块"（顺序）。竖排单列里几何给不出右侧邻居，
 * 但它们仍然是两块——顺序循环才是用户想要的"切换"。
 * 少于两个分组时返回 false：只有一块就没有"切换"可言，把键让回去。
 */
export function cycleFocusGroup(delta: 1 | -1): boolean {
  const groups = focusGroups();
  if (groups.length < 2) return false;
  const here = groupOf(activeElement(), groups);
  if (!here) return focusFirstIn(delta > 0 ? groups[0] : groups[groups.length - 1]);
  const index = groups.indexOf(here);
  return focusFirstIn(groups[(index + delta + groups.length) % groups.length]);
}

/**
 * 整组跳：`dir` 方向上的相邻分组，落点是组内首个可聚焦项。
 *
 * 几何优先（真按屏幕位置，左右两栏/上下堆叠都成立），几何给不出答案时按 DOM 顺序兜底
 * （竖排单列里按 ←/→ 时几何会返回 null，这时"上一块/下一块"才是最不意外的行为）。
 * 少于两个分组时直接返回 false，把按键让给组内的空间移动。
 */
export function jumpFocusGroup(dir: Dir): boolean {
  const groups = focusGroups();
  if (groups.length < 2) return false;

  const current = activeElement();
  const here = current ? (groups.find((g) => g.contains(current)) ?? null) : null;
  if (!here) return focusFirstIn(groups[0]);

  const candidates = groups
    .filter((g) => g !== here)
    .map((g) => ({ box: boxOf(g), value: g }));
  const picked = pickDirectional(boxOf(here), candidates, dir);
  const target = picked ?? domNeighbor(groups, here, dir);
  if (!target) return false;
  // 目标组里没有可聚焦项就**停住**，不把按键还给线性移动：线性移动会挑到页面另一头
  // 最近"看起来在右边"的元素（实测从源管理左栏按 → 会飞到顶栏的「说明」按钮），
  // 比"这一下没动"更让人失去方位。
  focusFirstIn(target);
  return true;
}

/** DOM 顺序兜底：`right`/`down` 取下一块，`left`/`up` 取上一块。 */
function domNeighbor(groups: HTMLElement[], here: HTMLElement, dir: Dir): HTMLElement | null {
  const index = groups.indexOf(here);
  if (index < 0) return null;
  const step = dir === 'right' || dir === 'down' ? 1 : -1;
  return groups[index + step] ?? null;
}
