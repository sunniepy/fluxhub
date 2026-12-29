<script lang="ts">
  /**
   * 语音键 OSD 胶囊（窗口 label `voice-osd`，由 `windows-shell/src/voice_osd.rs` 创建）：
   * **只有焦点在 FluxHub（主窗前台）** 时，遥控语音键的「正在聆听… / 正在识别… / 结果」画在
   * 屏幕顶部居中的顶层透明小胶囊里；其他软件前台不拦截 Win+H（微软语音输入照常），胶囊隐藏。
   *
   * 这里只做渲染：状态由宿主 `osd_overlay` 镜像（主窗 `remote.ts` 的 OSD store 单源），
   * 挂载后先 `osd_overlay_get` 拉一次（顺带告诉宿主页面已就绪，宿主才 Show 窗口），
   * 之后靠事件 `fluxhub://voice-osd` 推送。**不建第二套文案/分级口径**。
   */
  import { onMount } from 'svelte';

  const EVENT = 'fluxhub://voice-osd';
  const SETTINGS_KEY = 'fluxhub.settings.v1';

  type OverlayState = {
    visible: boolean;
    text: string;
    detail: string;
    level: string;
    seq: number;
  };

  let state = $state<OverlayState>({ visible: false, text: '', detail: '', level: '', seq: 0 });

  /** 跟主窗主题对齐（同一 origin 的 localStorage；读不到/坏了回默认 A）。 */
  function applyTheme(): void {
    try {
      const raw = localStorage.getItem(SETTINGS_KEY);
      const theme = raw ? (JSON.parse(raw) as { appearance?: { theme?: string } })?.appearance?.theme : null;
      if (theme === 'A' || theme === 'B' || theme === 'C') document.documentElement.dataset.theme = theme;
    } catch {
      /* 隐私模式/坏 JSON：用默认主题 */
    }
  }

  function apply(next: unknown): void {
    if (!next || typeof next !== 'object') return;
    const r = next as Record<string, unknown>;
    applyTheme();
    state = {
      visible: r.visible === true,
      text: typeof r.text === 'string' ? r.text : '',
      detail: typeof r.detail === 'string' ? r.detail : '',
      level: typeof r.level === 'string' ? r.level : 'transient',
      seq: typeof r.seq === 'number' ? r.seq : 0,
    };
  }

  onMount(() => {
    applyTheme();
    const internals = (window as unknown as {
      __TAURI_INTERNALS__?: {
        transformCallback: (cb: (env: { event?: string; payload?: unknown }) => void) => unknown;
        invoke: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
      };
    }).__TAURI_INTERNALS__;
    if (!internals) return;
    let disposed = false;
    let unlisten: (() => void) | null = null;
    // 先挂事件再拉快照：拉取回包与推送并发时，两者都走 apply，不会丢最新状态。
    const handler = internals.transformCallback((env) => {
      if (env?.event === EVENT) apply(env.payload);
    });
    void internals
      .invoke<number>('plugin:event|listen', { event: EVENT, target: { kind: 'Any' }, handler })
      .then((id) => {
        if (disposed) {
          void internals.invoke('plugin:event|unlisten', { event: EVENT, eventId: id }).catch(() => {});
          return;
        }
        unlisten = () => {
          void internals.invoke('plugin:event|unlisten', { event: EVENT, eventId: id }).catch(() => {});
        };
      })
      .catch(() => {});
    void internals
      .invoke<unknown>('host_command', { name: 'osd_overlay_get', args: {} })
      .then(apply)
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  });

  let listening = $derived(state.visible && state.level === 'sticky');
  let critical = $derived(state.visible && state.level === 'critical');
</script>

{#if state.visible}
  <div class="root">
    {#key state.seq}
      <aside class="pill" class:sticky={listening} class:critical role={critical ? 'alert' : 'status'} aria-live={critical ? 'assertive' : 'polite'}>
        {#if listening}
          <span class="waves" aria-hidden="true">
            <i></i><i></i><i></i><i></i>
          </span>
        {:else}
          <span class="dot" aria-hidden="true"></span>
        {/if}
        <span class="txt">
          <strong>{state.text}</strong>
          {#if state.detail}<span>{state.detail}</span>{/if}
        </span>
      </aside>
    {/key}
  </div>
{/if}

<style>
  /* 透明浮窗：html/body 必须透明（index.html 的内联深色底 + style.css 的 body 底都要压掉）。 */
  :global(html),
  :global(body) {
    background: transparent !important;
    margin: 0 !important;
    overflow: hidden !important;
  }

  .root {
    position: fixed;
    inset: 0;
    display: flex;
    align-items: flex-start;
    justify-content: center;
    padding-top: 22px;
    box-sizing: border-box;
    pointer-events: none;
  }

  .pill {
    display: inline-flex;
    align-items: center;
    gap: 11px;
    max-width: 420px;
    box-sizing: border-box;
    padding: 9px 16px 9px 13px;
    border: 1px solid var(--card-border-strong);
    border-left: 3px solid var(--accent);
    border-radius: 14px;
    background: var(--surface-2);
    color: var(--text-1);
    box-shadow: 0 12px 34px rgba(0, 0, 0, 0.42);
    animation: osd-pop 150ms ease-out;
  }
  .pill.critical {
    border-left-color: var(--danger);
  }

  /* 视觉打磨层：三主题下的层次、聆听/告警态反馈（只改样式）。 */
  .pill.sticky:not(.critical) {
    border-color: var(--accent-edge);
    border-left-color: var(--accent);
  }
  .pill.sticky:not(.critical) .dot {
    box-shadow: 0 0 0 4px var(--accent-soft);
  }
  .pill.critical {
    box-shadow: 0 12px 34px rgba(0, 0, 0, 0.42), 0 0 0 1px rgba(255, 92, 92, 0.18);
  }
  :global([data-theme="C"]) .pill {
    box-shadow: 0 10px 28px rgba(11, 18, 32, 0.16), 0 1px 2px rgba(11, 18, 32, 0.05);
  }
  :global([data-theme="C"]) .pill.critical {
    box-shadow: 0 10px 28px rgba(217, 58, 58, 0.16), 0 1px 2px rgba(11, 18, 32, 0.05);
  }

  .txt {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }
  .txt strong,
  .txt span {
    display: block;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .txt strong {
    font-size: var(--fs-14);
    font-weight: 600;
    line-height: 1.4;
  }
  .txt span {
    font-size: var(--fs-11);
    color: var(--text-2);
    line-height: 1.45;
  }

  /* 聆听声波（4 根竖条）：sticky 态才跑动画，表示正在采集。 */
  .waves {
    display: inline-flex;
    align-items: center;
    gap: 2.5px;
    height: 18px;
    flex: none;
  }
  .waves i {
    width: 3px;
    height: 100%;
    border-radius: 2px;
    background: var(--accent);
    transform-origin: center;
    animation: osd-wave 900ms ease-in-out infinite;
  }
  .waves i:nth-child(2) { animation-delay: 140ms; }
  .waves i:nth-child(3) { animation-delay: 280ms; }
  .waves i:nth-child(4) { animation-delay: 420ms; }

  .dot {
    width: 9px;
    height: 9px;
    border-radius: 50%;
    background: var(--accent);
    flex: none;
  }
  .pill.critical .dot {
    background: var(--danger);
  }
  .pill:not(.sticky):not(.critical) .dot { animation: osd-dot 1.8s ease-in-out infinite; }
  @keyframes osd-dot {
    0%, 100% { opacity: 1; }
    50% { opacity: .55; }
  }

  @keyframes osd-wave {
    0%, 100% { transform: scaleY(0.32); opacity: 0.7; }
    50% { transform: scaleY(1); opacity: 1; }
  }
  @keyframes osd-pop {
    from { opacity: 0; transform: translateY(-5px) scale(0.97); }
    to { opacity: 1; transform: none; }
  }

  @media (prefers-reduced-motion: reduce) {
    .pill { animation: none; }
    .waves i { animation: none; transform: scaleY(0.6); }
    .pill:not(.sticky):not(.critical) .dot { animation: none; }
  }
</style>
