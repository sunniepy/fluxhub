<script lang="ts">
  /**
   * 播放被拒提示条。只在 `play_open` 被宿主拒绝时出现——正常路径完全静默。
   *
   * 原因文案来自宿主（后端 `playback_admission()` 已经写好"请在 设置 → 插件
   * 中重新启用播放驱动"），这里不重写、不猜测：宿主是判据与文案的唯一真值。
   * 多给一个「去设置」按钮，把用户直接送到能恢复的地方，而不是让他自己猜。
   */
  import { playbackDenied, clearPlaybackDenied } from '../stores/playbackDenied';
  import UiIcon from './UiIcon.svelte';
  import { tooltip as tip } from '../a11y/tooltip';

  let { onGoSettings }: { onGoSettings: () => void } = $props();

  function goSettings() {
    clearPlaybackDenied();
    onGoSettings();
  }
</script>

{#if $playbackDenied}
  <aside class="denied" role="alert" aria-live="assertive">
    <div class="mark" aria-hidden="true">!</div>
    <div class="body">
      <div class="head"><strong>无法播放</strong><span class="tag">播放驱动已停用</span></div>
      <p class="line">{$playbackDenied}</p>
    </div>
    <button class="go" onclick={goSettings}>去设置 → 插件</button>
    <button class="close focus-corner" onclick={clearPlaybackDenied} aria-label="关闭提示" use:tip={{ text: '关闭提示', placement: 'bottom' }}><UiIcon name="close" size={14} /></button>
  </aside>
{/if}

<style>
  .denied {
    display: flex; align-items: center; gap: 12px;
    margin: 0 0 12px; padding: 10px 14px;
    border: 1px solid var(--warn-fg); border-radius: 10px;
    background: var(--warn-soft);
    color: var(--fg-1); font-size: var(--fs-12);
  }
  .mark {
    flex: 0 0 22px; height: 22px; border-radius: 50%;
    display: grid; place-items: center; font-weight: 700;
    background: var(--warn-fg); color: var(--bg-base);
  }
  .body { flex: 1 1 auto; min-width: 0; }
  .head { display: flex; align-items: center; gap: 8px; }
  .head strong { font-size: var(--fs-13); }
  .tag {
    font: var(--fs-11)/1 ui-monospace, monospace; padding: 2px 6px; border-radius: 999px;
    background: var(--chip-bg); color: var(--fg-2);
  }
  .line { margin: 4px 0 0; color: var(--fg-2); }
  .go, .close {
    font: inherit; cursor: pointer; border-radius: 8px; padding: 6px 11px;
    border: 1px solid var(--accent); color: var(--accent); background: transparent;
  }
  .go:hover { background: var(--accent-soft, var(--chip-bg)); }
  .close { padding: 6px 9px; border-color: var(--card-border-strong); color: var(--fg-2); }
</style>
