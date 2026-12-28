<script lang="ts">
  /**
   * 键盘快捷键面板（`?` 或顶栏键盘按钮打开）。
   *
   * 三块内容同源：全局键读 shortcuts.ts 的真值表、当前视图键读 App 的 META.ops、
   * 桌宠键与设置页同口径（pet-shell RegisterHotKey）。不另抄一份文案——
   * 抄了就会在下次改键位时漏掉一块。焦点由 modalFocus 接管（Esc 由 App 收口）。
   */
  import { modalFocus } from '../a11y/modalFocus';
  import UiIcon from './UiIcon.svelte';
  import { GLOBAL_SHORTCUTS, PET_SHORTCUTS, SHORTCUT_NOTE, viewShortcut, type ViewId } from '../shortcuts';

  let {
    view,
    label,
    about,
    ops,
    onClose,
  }: {
    view: ViewId;
    label: string;
    about: string;
    ops: [string, string][];
    onClose: () => void;
  } = $props();
</script>

<div class="sc-scrim" role="presentation" onclick={onClose}></div>
<div class="sc-dialog" role="dialog" aria-modal="true" aria-label="键盘快捷键" use:modalFocus={{ initial: '.sc-close' }}>
  <header class="sc-head">
    <div class="sc-title">
      <p class="sc-eyebrow">SHORTCUTS</p>
      <h3>键盘快捷键</h3>
    </div>
    <button class="sc-close focus-corner" onclick={onClose} aria-label="关闭快捷键面板">
      <UiIcon name="close" size={16} />
    </button>
  </header>

  <div class="sc-body">
    <section class="sc-card">
      <h4><UiIcon name="keyboard" size={14} /> 全局</h4>
      <ul class="sc-list">
        {#each GLOBAL_SHORTCUTS as item (item.keys)}
          <li><span>{item.label}</span><kbd>{item.keys}</kbd></li>
        {/each}
      </ul>
    </section>

    <section class="sc-card">
      <h4>
        <UiIcon name="info" size={14} />
        <span>当前视图 · {label}</span>
        <kbd class="sc-view-key">{viewShortcut(view)}</kbd>
      </h4>
      <p class="sc-about">{about}</p>
      <ul class="sc-list">
        {#each ops as [name, key] (name)}
          <li><span>{name}</span><kbd>{key}</kbd></li>
        {/each}
      </ul>
    </section>

    <section class="sc-card sc-wide">
      <h4><UiIcon name="more" size={14} /> 桌宠果果 <small>任意软件前台都生效（Ctrl+Alt 字母，壳体注册）</small></h4>
      <ul class="sc-list sc-pet">
        {#each PET_SHORTCUTS as item (item.keys)}
          <li><span>{item.label}</span><kbd>{item.keys}</kbd></li>
        {/each}
      </ul>
    </section>
  </div>

  <footer class="sc-foot">
    <span>{SHORTCUT_NOTE}</span>
    <span class="sc-foot-close">按 <kbd>Esc</kbd> 或 <kbd>?</kbd> 关闭</span>
  </footer>
</div>

<style>
  .sc-scrim {
    position: fixed;
    inset: 0;
    z-index: 70;
    background: rgba(0, 0, 0, .52);
  }
  .sc-dialog {
    position: fixed;
    left: 50%;
    top: 50%;
    transform: translate(-50%, -50%);
    z-index: 71;
    display: flex;
    flex-direction: column;
    width: min(780px, calc(100vw - 32px));
    max-height: min(84vh, 720px);
    border: 1px solid var(--card-border-strong);
    border-radius: var(--radius-lg);
    background: var(--surface-1);
    color: var(--text-1);
    box-shadow: 0 24px 64px rgba(0, 0, 0, .48);
    overflow: hidden;
  }
  .sc-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 14px 16px 12px;
    border-bottom: 1px solid var(--divider);
    background: var(--bg-base);
  }
  .sc-eyebrow {
    margin: 0 0 2px;
    color: var(--accent);
    font: 700 var(--fs-11)/1 ui-monospace, SFMono-Regular, Menlo, monospace;
    letter-spacing: 1.4px;
  }
  .sc-title h3 {
    margin: 0;
    font-size: var(--fs-18);
    font-weight: 600;
    line-height: 1.35;
  }
  .sc-close {
    display: grid;
    place-items: center;
    width: 32px;
    height: 32px;
    border: 1px solid var(--card-border);
    border-radius: 8px;
    background: transparent;
    color: var(--text-2);
    cursor: pointer;
  }
  .sc-close:hover { background: var(--surface-3); color: var(--text-1); }

  .sc-body {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 12px;
    padding: 14px 16px;
    overflow-y: auto;
  }
  .sc-card {
    min-width: 0;
    padding: 12px 14px;
    border: 1px solid var(--card-border);
    border-radius: var(--radius-md);
    background: var(--card-bg);
  }
  .sc-wide { grid-column: 1 / -1; }
  .sc-card h4 {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 0 0 8px;
    color: var(--text-1);
    font-size: var(--fs-13);
    font-weight: 600;
  }
  .sc-card h4 small {
    color: var(--text-2);
    font-size: var(--fs-11);
    font-weight: 400;
  }
  .sc-view-key { margin-left: auto; }
  .sc-about {
    margin: 0 0 8px;
    color: var(--text-2);
    font-size: var(--fs-11);
    line-height: 1.65;
  }
  .sc-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 2px;
  }
  .sc-list li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    min-height: 30px;
    padding: 0 6px;
    border-radius: 6px;
    color: var(--text-1);
    font-size: var(--fs-12);
  }
  .sc-list li:hover { background: var(--row-hover); }
  .sc-list li span { min-width: 0; }
  .sc-pet { grid-template-columns: repeat(2, minmax(0, 1fr)); column-gap: 18px; }
  kbd {
    flex: none;
    padding: 1px 6px;
    border: 1px solid var(--card-border-strong);
    border-radius: 5px;
    background: var(--surface-1);
    color: var(--text-2);
    font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace;
    white-space: nowrap;
  }
  .sc-foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
    padding: 10px 16px;
    border-top: 1px solid var(--divider);
    background: var(--bg-base);
    color: var(--text-2);
    font-size: var(--fs-11);
    line-height: 1.5;
  }
  .sc-foot-close { white-space: nowrap; }

  @media (max-width: 640px) {
    .sc-body { grid-template-columns: minmax(0, 1fr); }
    .sc-pet { grid-template-columns: minmax(0, 1fr); }
  }

  /* ── 视觉打磨层：对话框层次、卡片与键帽反馈 ── */
  :global([data-theme="C"]) .sc-dialog { box-shadow: 0 24px 56px rgba(11, 18, 32, .18); }
  .sc-card {
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  :global([data-theme="C"]) .sc-card { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .sc-card:hover { border-color: var(--card-border-strong); }
  .sc-close {
    transition: background-color 140ms var(--ease), border-color 140ms var(--ease), color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .sc-close:hover {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .sc-list li { transition: background-color 140ms var(--ease), box-shadow 140ms var(--ease); }
  .sc-list li:hover { box-shadow: inset 0 0 0 1px var(--card-border); }
  kbd { box-shadow: 0 1px 0 var(--card-border-strong); }
  .sc-view-key { box-shadow: 0 0 0 2px var(--accent-soft), 0 1px 0 var(--card-border-strong); }
</style>
