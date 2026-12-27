/**
 * 插槽解析（前端唯一入口）。
 *
 * 内核 `SlotRegistry` 负责仲裁（pin > priority > plugin_id > key），
 * 前端只做两件事：把上下文报上去、把结果渲染出来。
 *
 * 一个必须说清的边界：builtin 插件的 `component` 是**字符串 id**，不是可执行代码。
 * Svelte 组件在编译期就被打进 bundle，插件无法在运行时塞一个新组件进来。
 * 所以「插件贡献 UI」的准确含义是：
 *   - 插件决定**挂不挂、挂哪个、排第几、什么上下文挂**（改 manifest 即可）；
 *   - 组件实现本身必须已在前端 `slotRegistry.ts` 注册表里。
 * 注册表查不到就渲染明确的「未注册组件」占位，绝不静默留空——空白最难排查。
 */
import { writable, get } from 'svelte/store';
import { bridge } from '../bridge';
import type { ResolvedSlot, SlotContext, SlotName, SlotResolution } from '../types/slots';
import { isKnownSlot } from '../types/slots';

interface CacheEntry {
  at: number;
  value: SlotResolution;
}

/** 解析结果缓存：同一 (slot, ctx) 在 3 秒内不重复过桥。控制条每次重绘都问一次太浪费。 */
const CACHE_TTL_MS = 3000;
const cache = new Map<string, CacheEntry>();

function ctxKey(slot: string, ctx: SlotContext): string {
  const r = ctx.holeRect;
  return [
    slot,
    ctx.breakpoint ?? '-',
    ctx.inputMode ?? '-',
    ctx.platform ?? '-',
    r ? `${r[0]},${r[1]},${r[2]},${r[3]}` : '-',
  ].join('|');
}

/** 解析一个插槽。slot 名不在白名单里直接抛错（与内核同口径，不返回空数组）。 */
export async function resolveSlot(slot: SlotName, ctx: SlotContext = {}): Promise<SlotResolution> {
  if (!isKnownSlot(slot)) throw new Error(`resolveSlot: unknown slot ${slot}`);

  const key = ctxKey(slot, ctx);
  const hit = cache.get(key);
  if (hit && Date.now() - hit.at < CACHE_TTL_MS) return hit.value;

  const value = await bridge.sendCommand<SlotResolution>('slots_resolve', {
    slot,
    ctx: {
      breakpoint: ctx.breakpoint,
      inputMode: ctx.inputMode,
      platform: ctx.platform,
      holeRect: ctx.holeRect,
    },
  });
  cache.set(key, { at: Date.now(), value });
  return value;
}

/** 一个插槽的响应式视图：`subscribe` 即触发解析，失败时 `error` 带原文。 */
export function slotStore(slot: SlotName, ctx: () => SlotContext = () => ({})) {
  const inner = writable<{ items: ResolvedSlot[]; overflow: ResolvedSlot[]; error: string; loading: boolean }>({
    items: [],
    overflow: [],
    error: '',
    loading: true,
  });

  let seq = 0;
  async function reload(): Promise<void> {
    const my = ++seq;
    // 只置 loading，不清空旧 items：控制条在刷新时不该闪一下变空。
    inner.update((s) => ({ ...s, loading: true, error: '' }));
    try {
      const r = await resolveSlot(slot, ctx());
      if (my !== seq) return; // 有更新的请求在跑，丢弃这次结果
      inner.set({ items: r.items, overflow: r.overflow, error: '', loading: false });
    } catch (e) {
      if (my !== seq) return;
      inner.set({ items: [], overflow: [], error: String(e), loading: false });
    }
  }

  void reload();

  return {
    subscribe: inner.subscribe,
    reload,
    /** 只暴露有 `component` 的条目（纯动作贡献不渲染组件）。 */
    withComponent(): ResolvedSlot[] {
      return get(inner).items.filter((x) => x.component);
    },
  };
}
