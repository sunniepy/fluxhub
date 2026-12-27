/**
 * 全栈工具提示（tooltip）：一个固定定位的共享浮层，`use:tip` 挂到任意控件。
 *
 * 为什么不用原生 `title`：
 *   - 原生提示延迟约 1 秒、不能带主题令牌（浅色主题下仍是系统黄底黑字）、
 *     不能显示键帽（快捷键），且会被 `overflow:hidden/auto` 的容器裁掉；
 *   - 左栏 rail 正是 `overflow-y:auto`，右侧弹出的提示用伪元素必被裁。
 *
 * 这一层怎么做：
 *   - 单例 `<div id="fh-tip-layer" class="fh-tip">` 挂在 body 下，`position:fixed`，
 *     永不被父级裁剪；配色/字号全走 shell.css 的语义令牌（三主题一致）；
 *   - 悬停 320ms 出现（避免扫过一排按钮时闪成一片），键盘 focus-visible 立即出现；
 *   - 靠近视口边缘自动翻面（top↔bottom / left↔right）并夹在视口内；
 *   - 非 aria-label 控件补 `aria-describedby`（读屏能读到快捷键），离开即还原；
 *   - 触摸指针不弹（手指点按没有 hover 语义），滚动/缩放/按下/Esc 立即收起。
 *
 * 为什么不引第三方库：壳是单文件 bundle，工具提示只用到这些行为，自己写
 * 才能保证不吃 WebKit 新语法、颜色只认主题令牌。
 */

export type TipPlacement = 'top' | 'bottom' | 'left' | 'right';

export interface TipOptions {
  /** 提示正文（一句话，末尾不加句号）。 */
  text: string;
  /** 可选键帽（如 `Ctrl+K`、`Esc`、`F`）；与正文同一行显示。 */
  key?: string;
  /** 期望方位；默认 `top`，放不下会自动翻面。 */
  placement?: TipPlacement;
  /** 悬停延迟（ms）；默认 320，键盘聚焦恒为 0。 */
  delay?: number;
}

export type TipInput = string | TipOptions;

const GAP = 8;
const EDGE = 8;
const DEFAULT_DELAY = 320;
const LAYER_ID = 'fh-tip-layer';

let layer: HTMLDivElement | null = null;
let layerText: HTMLSpanElement | null = null;
let layerKey: HTMLElement | null = null;
let activeNode: HTMLElement | null = null;
let activeOpts: TipOptions | null = null;
let prevDescribedBy: string | null = null;
let showTimer: number | null = null;

function normalize(input: TipInput): TipOptions {
  return typeof input === 'string' ? { text: input } : input;
}

function ensureLayer(): HTMLDivElement {
  if (layer && layer.isConnected) return layer;
  layer = document.createElement('div');
  layer.className = 'fh-tip';
  layer.id = LAYER_ID;
  layer.setAttribute('role', 'tooltip');
  layer.dataset.show = '0';
  layerText = document.createElement('span');
  layerText.className = 'fh-tip-text';
  layerKey = document.createElement('kbd');
  layerKey.className = 'fh-tip-key';
  layerKey.hidden = true;
  layer.append(layerText, layerKey);
  document.body.appendChild(layer);
  return layer;
}

function clearTimer(): void {
  if (showTimer !== null) {
    window.clearTimeout(showTimer);
    showTimer = null;
  }
}

function restoreDescribed(node: HTMLElement | null): void {
  if (!node) return;
  if (prevDescribedBy === null || prevDescribedBy === undefined) node.removeAttribute('aria-describedby');
  else node.setAttribute('aria-describedby', prevDescribedBy);
}

/** 计算并写入浮层坐标：先按期望方位，越界翻面，最后夹进视口。 */
function position(node: HTMLElement, placement: TipPlacement): void {
  if (!layer) return;
  const r = node.getBoundingClientRect();
  const w = layer.offsetWidth;
  const h = layer.offsetHeight;
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  let place = placement;
  if (place === 'top' && r.top - h - GAP < EDGE) place = 'bottom';
  else if (place === 'bottom' && r.bottom + h + GAP > vh - EDGE) place = 'top';
  else if (place === 'right' && r.right + w + GAP > vw - EDGE) place = 'left';
  else if (place === 'left' && r.left - w - GAP < EDGE) place = 'right';

  let x = 0;
  let y = 0;
  if (place === 'top' || place === 'bottom') {
    x = r.left + r.width / 2 - w / 2;
    y = place === 'top' ? r.top - h - GAP : r.bottom + GAP;
  } else {
    y = r.top + r.height / 2 - h / 2;
    x = place === 'left' ? r.left - w - GAP : r.right + GAP;
  }
  x = Math.max(EDGE, Math.min(vw - w - EDGE, x));
  y = Math.max(EDGE, Math.min(vh - h - EDGE, y));
  layer.style.left = `${Math.round(x)}px`;
  layer.style.top = `${Math.round(y)}px`;
  layer.dataset.placement = place;
}

function hide(): void {
  clearTimer();
  if (!layer) return;
  layer.dataset.show = '0';
  restoreDescribed(activeNode);
  activeNode = null;
  activeOpts = null;
  prevDescribedBy = null;
  window.removeEventListener('scroll', hide, true);
  window.removeEventListener('resize', hide);
  window.removeEventListener('blur', hide);
}

function show(node: HTMLElement, opts: TipOptions): void {
  clearTimer();
  if (activeNode && activeNode !== node) restoreDescribed(activeNode);
  const el = ensureLayer();
  if (!layerText || !layerKey) return;
  layerText.textContent = opts.text;
  if (opts.key) {
    layerKey.textContent = opts.key;
    layerKey.hidden = false;
  } else {
    layerKey.textContent = '';
    layerKey.hidden = true;
  }
  activeNode = node;
  activeOpts = opts;
  // 只给没有 aria-label 的控件补 describedby：图标按钮的 aria-label 已是同一句话，
  // 再挂一遍读屏会念两次；按钮内的快捷键键帽仍可被读到。
  if (!node.hasAttribute('aria-label')) {
    prevDescribedBy = node.getAttribute('aria-describedby');
    node.setAttribute('aria-describedby', LAYER_ID);
  } else {
    prevDescribedBy = null;
  }
  el.dataset.show = '1';
  position(node, opts.placement ?? 'top');
  window.addEventListener('scroll', hide, true);
  window.addEventListener('resize', hide);
  window.addEventListener('blur', hide);
}

type ActionReturn = {
  update: (next?: TipInput) => void;
  destroy: () => void;
};

/** Svelte action：`use:tip={"说明"}` 或 `use:tip={{ text, key, placement }}`。 */
export function tooltip(node: HTMLElement, input: TipInput): ActionReturn {
  let opts = normalize(input);
  let pending = false;

  const fire = (immediate: boolean): void => {
    if (!opts.text) return;
    clearTimer();
    const delay = immediate ? 0 : (opts.delay ?? DEFAULT_DELAY);
    if (delay <= 0) {
      pending = false;
      show(node, opts);
      return;
    }
    pending = true;
    showTimer = window.setTimeout(() => {
      pending = false;
      if (!opts.text || !node.isConnected) return;
      // 延迟期间指针可能已经离开/窗口失焦
      if (document.activeElement !== node && !node.matches(':hover')) return;
      show(node, opts);
    }, delay);
  };

  const onEnter = (e: PointerEvent): void => {
    if (e.pointerType === 'touch') return;
    fire(false);
  };
  const onLeave = (): void => {
    if (pending || activeNode === node) {
      pending = false;
      hide();
    }
  };
  const onFocus = (): void => {
    let visible = false;
    try { visible = node.matches(':focus-visible'); } catch { visible = true; }
    if (visible) fire(true);
  };
  const onBlur = (): void => {
    if (activeNode === node || pending) {
      pending = false;
      hide();
    }
  };
  const onDown = (): void => {
    pending = false;
    if (activeNode === node) hide();
  };
  const onKey = (e: KeyboardEvent): void => {
    if (e.key === 'Escape' && activeNode === node) hide();
  };

  node.addEventListener('pointerenter', onEnter);
  node.addEventListener('pointerleave', onLeave);
  node.addEventListener('focus', onFocus);
  node.addEventListener('blur', onBlur);
  node.addEventListener('pointerdown', onDown);
  node.addEventListener('keydown', onKey);

  return {
    update(next?: TipInput): void {
      opts = normalize(next ?? opts);
      if (activeNode === node) {
        // 文案随状态变（如 全屏 ↔ 退出全屏）：原地重排，不闪不丢焦点。
        if (layerText) layerText.textContent = opts.text;
        if (layerKey) {
          if (opts.key) {
            layerKey.textContent = opts.key;
            layerKey.hidden = false;
          } else {
            layerKey.textContent = '';
            layerKey.hidden = true;
          }
        }
        position(node, opts.placement ?? 'top');
      }
    },
    destroy(): void {
      pending = false;
      node.removeEventListener('pointerenter', onEnter);
      node.removeEventListener('pointerleave', onLeave);
      node.removeEventListener('focus', onFocus);
      node.removeEventListener('blur', onBlur);
      node.removeEventListener('pointerdown', onDown);
      node.removeEventListener('keydown', onKey);
      if (activeNode === node) hide();
    },
  };
}

// 供调试/测试读取当前是否在展示（不参与业务逻辑）。
export function activeTooltipText(): string | null {
  return activeOpts?.text ?? null;
}
