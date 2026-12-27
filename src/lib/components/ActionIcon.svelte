<script lang="ts">
  /**
   * 控制条动作图标（内联 SVG，不吃系统字体）。
   *
   * 为什么不用 emoji：这台机器的 WebKitGTK 缺对应字形，⏸⏪⏩ 全部渲染成豆腐块。
   * emoji 的实际渲染结果取决于宿主机装了什么字体，播放器控制条不能赌这一点。
   * 内联 SVG 只依赖当前文字色，任何主题、任何机器都一样。
   */
  let { action, paused = false }: { action: string; paused?: boolean } = $props();
</script>

<svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" fill="currentColor">
  {#if action === 'x.fluxhub.player.media_play_pause'}
    {#if paused}
      <path d="M8 5.5v13l11-6.5z" />
    {:else}
      <rect x="7" y="5" width="3.6" height="14" rx="1" />
      <rect x="13.4" y="5" width="3.6" height="14" rx="1" />
    {/if}
  {:else if action === 'x.fluxhub.player.seek_backward'}
    <!-- 快退用双三角（⏪ 语义），与「上一个」的单三角+竖杠区分开，避免并排同形 -->
    <path d="M11.5 12 20 5.5v13z" />
    <path d="M3 12 11.5 5.5v13z" />
  {:else if action === 'x.fluxhub.player.seek_forward'}
    <path d="M12.5 12 4 5.5v13z" />
    <path d="M21 12 12.5 5.5v13z" />
  {:else if action === 'x.fluxhub.player.media_prev'}
    <path d="M6 5.5h2.6v13H6z" />
    <path d="M20 5.5 9.6 12 20 18.5z" />
  {:else if action === 'x.fluxhub.player.media_next'}
    <path d="M18 5.5h-2.6v13H18z" />
    <path d="M4 5.5 14.4 12 4 18.5z" />
  {:else}
    <circle cx="12" cy="12" r="3" />
  {/if}
</svg>

<style>
  svg { display: block; }
</style>
