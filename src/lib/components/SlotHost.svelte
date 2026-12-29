<script lang="ts">
  /**
   * 渲染一条插槽贡献。
   *
   * 只做「按 component id 找组件 → 挂上去」这一件事，找不到就显示明确的占位。
   * 视图类贡献（`view`）把这条贡献原样作为 `slotItem` 传给组件，组件据此读
   * `payload` 里的静态配置；运行时上下文（当前播什么、关播回哪）走各自的 store，
   * 不塞进 manifest——manifest 描述「装配」，不描述「状态」。
   */
  import type { ResolvedSlot } from '../types/slots';
  import { lookupComponent } from '../slotRegistry';

  let { item }: { item: ResolvedSlot } = $props();

  let entry = $derived(lookupComponent(item.component));
</script>

{#if entry}
  {@const View = entry.component}
  <View slotItem={item} />
{:else}
  <!-- 不静默留白：id 直接显示出来，谁写错了一眼能看见。 -->
  <div class="missing" role="alert">
    <strong>未注册组件</strong>
    <code>{item.component ?? '(null)'}</code>
    <span>插件 <code>{item.plugin_id}</code> 声明了这个组件，但前端注册表里没有实现。</span>
    <span>在 <code>src/lib/slotRegistry.ts</code> 里补一条映射即可。</span>
  </div>
{/if}

<style>
  .missing {
    display: grid;
    gap: 4px;
    margin: 12px;
    padding: 12px 14px;
    border-radius: 8px;
    background: var(--err-soft);
    color: var(--err-fg);
    font-size: var(--fs-12);
    line-height: 1.6;
  }
  .missing strong { font-size: var(--fs-13); }
  .missing code {
    font-family: var(--font-mono, monospace);
    background: var(--chip-bg);
    padding: 1px 5px;
    border-radius: 4px;
  }

  /* ── 视觉打磨层：占位块层次与代码标记 ── */
  .missing {
    border-left: 3px solid var(--err-fg);
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
  }
  :global([data-theme="C"]) .missing { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .missing code { border: 1px solid var(--card-border); }
</style>
