/**
 * 模态焦点契约（无障碍 U2）：进入落点 + Tab 循环 + 关闭归还。
 *
 * 为什么不靠 `inert`：本套壳是 QtWebKit 5.212（WebKit 2.24 时代），既无 `inert` 属性
 * 也无 `HTMLElement.prototype.inert`；写了等于没写，背景仍能被 Tab 穿过去。
 * 所以用最老三件套——记触发元素、落首焦点、拦 Tab 在面板内首尾循环、销毁时归还。
 *
 * 用 Svelte 5 action 形态（`use:modalFocus`）：面板是条件渲染的（`{#if open}`），
 * action 的 mount/destroy 正好对上「开面板 / 关面板」两个时刻，不用在各页手写
 * `$effect` + `onDestroy`。面板内容会随滚动加载 / 条件渲染变化，故可聚焦元素**每次
 * 现查不缓存**——缓存列表会在动态内容插入后把 Tab 循环卡在已经不存在的节点上。
 */

export interface ModalFocusOptions {
  /** 打开后首焦点选择器；默认 `[data-autofocus]`，找不到则取首个可见可聚焦元素。 */
  initial?: string;
}

/** 可聚焦候选（不含 tabindex=-1 的）。 */
const FOCUSABLE = 'button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])';

/**
 * 减动效判定：系统偏好或应用内「强制减动效」（设置 → 外观 → 动效，落在
 * `<html data-motion="reduce">`）任一为真即算 reduce。滚动/过渡类调用点共用这一处。
 */
export function isReducedMotion(): boolean {
  if (typeof window === 'undefined') return false;
  const media = typeof window.matchMedia === 'function' && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  return media === true || document.documentElement.dataset.motion === 'reduce';
}

/** 当前可见且未禁用的可聚焦元素（现查；`getClientRects` 为空即视为不可见）。 */
function focusablesIn(node: HTMLElement): HTMLElement[] {
  const list: HTMLElement[] = [];
  node.querySelectorAll<HTMLElement>(FOCUSABLE).forEach((el) => {
    if (el.hasAttribute('disabled') || el.getAttribute('aria-hidden') === 'true') return;
    // roving tabindex 的件（列表行/分段组里非活动项）显式写 -1：不能算进 Tab 首尾循环，
    // 否则循环会停在进不去的位置（焦点跳不回来）。
    if (el.getAttribute('tabindex') === '-1') return;
    if (el.getClientRects().length === 0) return;
    list.push(el);
  });
  return list;
}

type ActionReturn = {
  update: (next?: ModalFocusOptions) => void;
  destroy: () => void;
};

/** 把 `node` 当 `role="dialog" aria-modal="true"` 面板接管焦点。 */
export function modalFocus(node: HTMLElement, opts: ModalFocusOptions = {}): ActionReturn {
  // 触发元素：面板通常是点按钮打开的，那时它还是 activeElement。记不住就退化成
  // 「关闭后不还」——绝不把焦点丢回 body（键盘用户会从页首重新 Tab）。
  const trigger = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  let options: ModalFocusOptions = opts;

  // 面板没有焦点落点时 Tab/读屏都进不去：给它一个 tabindex=-1 兜底（不参与 Tab 序列）。
  if (!node.hasAttribute('tabindex')) node.setAttribute('tabindex', '-1');

  const initialTarget = (): HTMLElement | null => {
    const preferred = node.querySelector<HTMLElement>(options.initial ?? '[data-autofocus]');
    if (preferred && preferred.getClientRects().length > 0) return preferred;
    return focusablesIn(node)[0] ?? null;
  };

  const focusFirst = (): void => {
    const target = initialTarget() ?? node;
    target.focus({ preventScroll: true });
  };
  focusFirst();

  const onKeydown = (event: KeyboardEvent): void => {
    if (event.key !== 'Tab') return;
    // 焦点若已跑到面板外（点了背景、内容重渲染丢了焦点），先拉回面板内再算循环点。
    const active = document.activeElement as HTMLElement | null;
    if (!active || !node.contains(active)) {
      event.preventDefault();
      focusFirst();
      return;
    }
    const items = focusablesIn(node);
    if (items.length === 0) {
      event.preventDefault();
      node.focus({ preventScroll: true });
      return;
    }
    const first = items[0];
    const last = items[items.length - 1];
    if (event.shiftKey && (active === first || active === node)) {
      event.preventDefault();
      last.focus({ preventScroll: true });
    } else if (!event.shiftKey && active === last) {
      event.preventDefault();
      first.focus({ preventScroll: true });
    }
  };
  // 捕获阶段挂在 document 上：面板内焦点被移到别的浮层时也能拦住 Tab 逃逸。
  document.addEventListener('keydown', onKeydown, true);

  return {
    update(next: ModalFocusOptions = {}): void {
      options = next;
    },
    destroy(): void {
      document.removeEventListener('keydown', onKeydown, true);
      const active = document.activeElement;
      // 仅当焦点确实丢在 body / 面板内时归还——用户已经点到别处（如切了视图）就别抢。
      if (!active || active === document.body || node.contains(active)) {
        if (trigger?.isConnected) trigger.focus({ preventScroll: true });
      }
    },
  };
}
