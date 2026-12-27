<script lang="ts">
  /**
   * 壳层通用线性图标（内联 SVG，不吃系统字体）。
   *
   * 为什么不继续用 ✕ ⤢ ⤡ 🔊 🔇 🎙 ☰ ⋯ ▶ 这些字符：它们的渲染结果取决于宿主装了哪些
   * 字体（WebKitGTK 上就出现过豆腐块），而关闭/全屏/静音/导航一个都不能赌。
   * 这里统一 24 网格、1.8 描边、currentColor——跟着文字色走，三主题一致。
   * 实心符号（play / pause / more 的点 / theme 的半圆）显式 fill=currentColor，
   * 其余保持描边，混排时不靠字体粗细找补。
   */
  type IconName =
    | 'close' | 'back' | 'fullscreen' | 'fullscreen-exit' | 'volume' | 'volume-mute' | 'mic'
    | 'menu' | 'more' | 'play' | 'pause' | 'theme' | 'info' | 'search' | 'keyboard'
    | 'chevron-left' | 'chevron-right' | 'filter' | 'download' | 'upload' | 'density';

  let { name, size = 16 }: { name: IconName; size?: number } = $props();
</script>

<svg
  viewBox="0 0 24 24"
  width={size}
  height={size}
  fill="none"
  stroke="currentColor"
  stroke-width="1.8"
  stroke-linecap="round"
  stroke-linejoin="round"
  aria-hidden="true"
>
  {#if name === 'close'}
    <path d="M6 6l12 12M18 6L6 18" />
  {:else if name === 'back'}
    <path d="M14.5 5.5 8 12l6.5 6.5" />
  {:else if name === 'fullscreen'}
    <path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" />
  {:else if name === 'fullscreen-exit'}
    <path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5" />
  {:else if name === 'volume'}
    <path d="M4 9.5h3.6L12 5.5v13L7.6 14.5H4z" />
    <path d="M15.4 9.2a4.3 4.3 0 0 1 0 5.6" />
  {:else if name === 'volume-mute'}
    <path d="M4 9.5h3.6L12 5.5v13L7.6 14.5H4z" />
    <path d="M16 9.5l5 5M21 9.5l-5 5" />
  {:else if name === 'mic'}
    <rect x="9" y="4" width="6" height="10" rx="3" />
    <path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3" />
  {:else if name === 'menu'}
    <path d="M4 7h16M4 12h16M4 17h16" />
  {:else if name === 'more'}
    <circle cx="5.5" cy="12" r="1.5" fill="currentColor" stroke="none" />
    <circle cx="12" cy="12" r="1.5" fill="currentColor" stroke="none" />
    <circle cx="18.5" cy="12" r="1.5" fill="currentColor" stroke="none" />
  {:else if name === 'play'}
    <path d="M8 5.5v13l11-6.5z" fill="currentColor" stroke="none" />
  {:else if name === 'pause'}
    <rect x="7" y="5" width="3.6" height="14" rx="1" fill="currentColor" stroke="none" />
    <rect x="13.4" y="5" width="3.6" height="14" rx="1" fill="currentColor" stroke="none" />
  {:else if name === 'theme'}
    <circle cx="12" cy="12" r="8.5" />
    <path d="M12 3.5a8.5 8.5 0 0 1 0 17z" fill="currentColor" stroke="none" />
  {:else if name === 'info'}
    <circle cx="12" cy="12" r="8.5" />
    <path d="M12 11v5.2" />
    <circle cx="12" cy="7.9" r="0.9" fill="currentColor" stroke="none" />
  {:else if name === 'search'}
    <circle cx="10.5" cy="10.5" r="6.5" />
    <path d="M15.4 15.4 20 20" />
  {:else if name === 'keyboard'}
    <rect x="3" y="6" width="18" height="12" rx="2" />
    <path d="M7.2 10h.01M10.4 10h.01M13.6 10h.01M16.8 10h.01M8 14h8" />
  {:else if name === 'chevron-left'}
    <path d="M14.5 5.5 8 12l6.5 6.5" />
  {:else if name === 'chevron-right'}
    <path d="M9.5 5.5 16 12l-6.5 6.5" />
  {:else if name === 'filter'}
    <path d="M4 6h16M7 12h10M10 18h4" />
  {:else if name === 'download'}
    <path d="M12 4v11M7.5 11.5 12 16l4.5-4.5M5 20h14" />
  {:else if name === 'upload'}
    <path d="M12 16V5M7.5 8.5 12 4l4.5 4.5M5 20h14" />
  {:else if name === 'density'}
    <rect x="4" y="4" width="16" height="16" rx="2" />
    <path d="M4 10h16M4 15h16" />
  {/if}
</svg>

<style>
  svg { display: block; flex: 0 0 auto; }
</style>
