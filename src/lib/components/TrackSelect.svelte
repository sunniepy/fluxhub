<script module lang="ts">
  /** 同一页面会挂音轨、字幕两个实例，panelId 必须互不相同。 */
  let panelSeq = 0;

  /** 面板内一律吞掉这些键：全局 onKey 在 window 冒泡，空格/←→/f/Esc 会误触播放、跳转、全屏、关页。 */
  const BLOCK_KEYS = new Set([
    'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight',
    'Home', 'End', 'Enter', ' ', 'Escape', 'f', 'F',
  ]);
</script>

<script lang="ts">
  /**
   * 音轨 / 字幕下拉选择器（自绘，替换原生 select）。
   *
   * 数据单向流：选项与「当前选中」全部来自 player:state 快照（经父组件过滤后传入），
   * 组件自身不猜、不乐观改标签。确认项只发一次 `track` 命令，随后关面板、焦点回触发器；
   * 标签要等下一次快照把新的 selected 推回来才更新——否则命令失败会假选中，100ms 后
   * 又「闪回」一次。等待期用 aria-busy=true 标注，快照变化或兜底超时后复位。
   *
   * 键盘模式是「焦点真实落在 option 上」的 roving tabindex，不用 aria-activedescendant。
   * 触发器与面板各自吞掉会与全局快捷键冲突的按键（双保险：父组件 onKey 也会查
   * defaultPrevented 与 [data-fluxhub-dropdown-open]）。
   */
  import { onMount, tick } from 'svelte';

  type Track = { kind: string; id: number; lang: string; title: string; selected: boolean };
  type Opt = { id: number; primary: string; lang: string; selected: boolean; off: boolean };

  let {
    kind,
    tracks,
    onSelect,
    includeOff = false,
    onPanelToggle = undefined,
  }: {
    kind: 'audio' | 'sub';
    tracks: Track[];
    onSelect: (kind: 'audio' | 'sub', id: number) => void;
    /** 字幕实例：在末尾附加「字幕关」(id=0) 项，并用分隔线隔开。 */
    includeOff?: boolean;
    /** 面板开合钩子：播放页据此临时隐藏原生视频子窗，避免面板被 mpv 子窗遮挡。 */
    onPanelToggle?: (open: boolean) => void;
  } = $props();

  const panelId = `fluxhub-tracklist-${++panelSeq}`;
  const baseName = $derived(kind === 'audio' ? '音轨' : '字幕');
  const listLabel = $derived(kind === 'audio' ? '音轨列表' : '字幕列表');

  /* 多语言音轨/字幕：ISO 639 代码（mpv 的 lang 字段，如 jpn / eng / chi）转中文可读名，
     未知代码原样大写保留，不猜语种。 */
  const LANG_NAMES: Record<string, string> = {
    zh: '中文', chi: '中文', zho: '中文', cmn: '中文', yue: '粤语',
    en: '英语', eng: '英语', ja: '日语', jpn: '日语', ko: '韩语', kor: '韩语',
    fr: '法语', fra: '法语', fre: '法语', de: '德语', deu: '德语', ger: '德语',
    es: '西班牙语', spa: '西班牙语', ru: '俄语', rus: '俄语', pt: '葡萄牙语', por: '葡萄牙语',
    it: '意大利语', ita: '意大利语', ar: '阿拉伯语', ara: '阿拉伯语', th: '泰语', tha: '泰语',
    vi: '越南语', vie: '越南语', id: '印尼语', ind: '印尼语', tr: '土耳其语', tur: '土耳其语',
    nl: '荷兰语', nld: '荷兰语', dut: '荷兰语', pl: '波兰语', pol: '波兰语', hi: '印地语', hin: '印地语',
    ms: '马来语', msa: '马来语', may: '马来语', sv: '瑞典语', swe: '瑞典语', no: '挪威语', nor: '挪威语',
    da: '丹麦语', dan: '丹麦语', fi: '芬兰语', fin: '芬兰语', cs: '捷克语', ces: '捷克语', cze: '捷克语',
    el: '希腊语', ell: '希腊语', gre: '希腊语', he: '希伯来语', heb: '希伯来语', uk: '乌克兰语', ukr: '乌克兰语',
    ro: '罗马尼亚语', ron: '罗马尼亚语', hu: '匈牙利语', hun: '匈牙利语', bn: '孟加拉语', ben: '孟加拉语',
  };
  function langName(raw: string): string {
    const k = String(raw ?? '').trim().toLowerCase().split(/[-_]/)[0];
    if (!k) return '';
    return LANG_NAMES[k] ?? k.toUpperCase();
  }

  /* 主标题退化：title → 语言中文名 →「音轨 N / 字幕 N」。lang 有 title 时降为副标签，避免重复。 */
  const options = $derived.by<Opt[]>(() => {
    const list: Opt[] = tracks.map((t, i) => {
      const fallback = `${baseName} ${t.id || i + 1}`;
      const lang = langName(t.lang);
      return {
        id: t.id,
        primary: t.title || lang || fallback,
        lang: t.title && lang ? lang : '',
        selected: t.selected,
        off: false,
      };
    });
    if (includeOff) {
      list.push({
        id: 0,
        primary: '字幕关',
        lang: '',
        selected: !tracks.some((t) => t.selected),
        off: true,
      });
    }
    return list;
  });

  const anySelected = $derived(tracks.some((t) => t.selected));
  const triggerLabel = $derived(
    includeOff && !anySelected
      ? '字幕关'
      : (options.find((o) => o.selected)?.primary ?? (includeOff ? '字幕关' : baseName)),
  );
  const disabled = $derived(tracks.length === 0);
  const hint = $derived(!includeOff && tracks.length === 1 ? `仅一条${baseName}` : '');

  let open = $state(false);
  let activeIndex = $state(0);
  let busy = $state(false);
  let rightAlign = $state(false);
  let triggerEl: HTMLButtonElement | null = $state(null);
  let wrapperEl: HTMLDivElement | null = $state(null);
  let panelEl: HTMLDivElement | null = $state(null);

  /* 非响应式辅助量：命令发出后等快照回传；快照没变时用超时兜底，避免 aria-busy 永久挂起。 */
  let busyTimer: number | undefined;
  let lastSelectedKey = '';

  function clearBusy() {
    if (busyTimer !== undefined) {
      clearTimeout(busyTimer);
      busyTimer = undefined;
    }
    busy = false;
  }

  /* 快照带回新的 selected → 选中位串变化 → 复位 aria-busy（不读 busy，避免自触发循环）。 */
  $effect(() => {
    const key = options.map((o) => (o.selected ? '1' : '0')).join('');
    if (key !== lastSelectedKey) {
      lastSelectedKey = key;
      clearBusy();
    }
  });

  function updateAlign() {
    const el = wrapperEl;
    if (!el) return;
    const r = el.getBoundingClientRect();
    const rightRoom = window.innerWidth - r.right;
    rightAlign = rightRoom < 240 && r.left > rightRoom;
  }

  async function focusOption(i: number) {
    const idx = Math.max(0, Math.min(options.length - 1, i));
    activeIndex = idx;
    await tick();
    panelEl?.querySelector<HTMLElement>(`[data-opt="${idx}"]`)?.focus();
  }

  async function openPanel() {
    if (disabled) return;
    open = true;
    onPanelToggle?.(true);
    updateAlign();
    const sel = options.findIndex((o) => o.selected);
    await focusOption(sel >= 0 ? sel : 0);
  }

  async function closePanel(restoreFocus: boolean) {
    if (!open) return;
    open = false;
    onPanelToggle?.(false);
    /* Tab 与外部 pointerdown 让焦点自然走；键盘关闭才回触发器，不抢用户的落点。 */
    if (restoreFocus) {
      await tick();
      triggerEl?.focus();
    }
  }

  function toggle() {
    if (disabled) return;
    if (open) void closePanel(true);
    else void openPanel();
  }

  function confirm(i: number) {
    const opt = options[i];
    if (!opt) return;
    void closePanel(true);
    if (opt.selected) return; // 已选中项：不重复发命令
    busy = true;
    if (busyTimer !== undefined) clearTimeout(busyTimer);
    busyTimer = window.setTimeout(() => {
      busyTimer = undefined;
      busy = false;
    }, 1500);
    onSelect(kind, opt.id);
  }

  function onTriggerKeyDown(e: KeyboardEvent) {
    if (e.key === 'Tab') {
      if (open) void closePanel(false);
      return; // Tab 不 preventDefault，焦点自然移动
    }
    if (BLOCK_KEYS.has(e.key)) {
      e.preventDefault();
      e.stopPropagation();
    }
    if (disabled) return; // 无字幕态：Enter/Space 真 no-op，空格也不会冒泡去切播放/暂停
    if (e.key === 'Enter' || e.key === ' ') {
      toggle();
    } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      if (!open) void openPanel();
    } else if (e.key === 'Escape' && open) {
      void closePanel(true);
    }
  }

  function onPanelKeyDown(e: KeyboardEvent) {
    const key = e.key;
    if (key === 'Tab') {
      open = false; // 关面板但不拦焦点，也不夺焦回触发器
      onPanelToggle?.(false); // 同步播放页恢复视频子窗（否则画面一直藏到下次开合）
      return;
    }
    if (BLOCK_KEYS.has(key)) {
      e.preventDefault();
      e.stopPropagation();
    }
    switch (key) {
      case 'ArrowDown':
        void focusOption(activeIndex + 1); // 到末尾停住，不循环
        break;
      case 'ArrowUp':
        void focusOption(activeIndex - 1);
        break;
      case 'Home':
        void focusOption(0);
        break;
      case 'End':
        void focusOption(options.length - 1);
        break;
      case 'Enter':
      case ' ':
        confirm(activeIndex);
        break;
      case 'Escape':
        void closePanel(true);
        break;
      default:
        // ←→ 与 f 已在上面 preventDefault + stopPropagation，但不做导航（避免与全局 seek/全屏冲突）
        break;
    }
  }

  onMount(() => {
    /* 用 pointerdown 不用 click：click 会与触发器的 toggle 相互抵消。
       冒泡阶段监听，面板内的 pointerdown 不算「外部」。 */
    const onDocPointerDown = (e: PointerEvent) => {
      if (!open) return;
      const target = e.target as Node | null;
      if (wrapperEl && target && !wrapperEl.contains(target)) void closePanel(false);
    };
    const onWinBlur = () => {
      if (open) void closePanel(false);
    };
    document.addEventListener('pointerdown', onDocPointerDown);
    window.addEventListener('blur', onWinBlur);
    return () => {
      document.removeEventListener('pointerdown', onDocPointerDown);
      window.removeEventListener('blur', onWinBlur);
      if (open) onPanelToggle?.(false);
      if (busyTimer !== undefined) clearTimeout(busyTimer);
    };
  });
</script>

<div class="wrap" bind:this={wrapperEl}>
  <button
    class="trigger focus-corner"
    class:open
    class:disabled
    bind:this={triggerEl}
    type="button"
    aria-haspopup="listbox"
    aria-expanded={open}
    aria-controls={panelId}
    aria-label={baseName}
    aria-disabled={disabled}
    aria-busy={busy}
    title={disabled ? (includeOff ? '暂无字幕轨道' : '暂无音轨') : undefined}
    onclick={toggle}
    onkeydown={onTriggerKeyDown}
  >
    {#if kind === 'audio'}
      <svg class="ico" viewBox="0 0 16 16" width="16" height="16" aria-hidden="true">
        <path d="M3 6v4" /><path d="M6 3.5v9" /><path d="M9 5v6" /><path d="M12 4v8" />
      </svg>
    {:else}
      <svg class="ico" viewBox="0 0 16 16" width="16" height="16" aria-hidden="true">
        <rect x="1.5" y="3.5" width="13" height="9" rx="2" />
        <path d="M4 7h8" /><path d="M4 9.6h5.5" />
      </svg>
    {/if}
    <span class="label">{triggerLabel}</span>
    <svg class="chev" viewBox="0 0 10 10" width="10" height="10" aria-hidden="true">
      <path d="M2 3.6 5 6.6 8 3.6" />
    </svg>
  </button>

  <!-- 常驻 DOM + hidden：让 aria-controls 始终指向存在的节点；打开时才挂 data 属性供父组件兜底拦截。 -->
  <div
    class="panel"
    class:right={rightAlign}
    id={panelId}
    role="listbox"
    aria-label={listLabel}
    tabindex="-1"
    hidden={!open}
    data-fluxhub-dropdown-open={open ? '' : undefined}
    bind:this={panelEl}
    onkeydown={onPanelKeyDown}
  >
    {#each options as opt, i (opt.id)}
      {#if i > 0 && opt.off}
        <div class="sep" aria-hidden="true"></div>
      {/if}
      <div
        class="opt"
        class:selected={opt.selected}
        class:off={opt.off}
        role="option"
        aria-selected={opt.selected}
        tabindex={i === activeIndex ? 0 : -1}
        data-opt={i}
        onclick={() => confirm(i)}
        onkeydown={(e) => { e.stopPropagation(); onPanelKeyDown(e); }}
      >
        <span class="opt-main">
          <span class="opt-title">{opt.primary}</span>
          {#if opt.lang}<span class="opt-lang">{opt.lang}</span>{/if}
        </span>
        <span class="check-slot" aria-hidden="true">
          {#if opt.selected}
            <svg class="check" viewBox="0 0 14 14" width="14" height="14" aria-hidden="true">
              <path d="M2.5 7.3 5.6 10.3 11.5 3.9" />
            </svg>
          {/if}
        </span>
      </div>
    {/each}
    {#if hint}
      <div class="hint" aria-hidden="true">{hint}</div>
    {/if}
  </div>
</div>

<style>
  .wrap {
    position: relative;
    display: inline-flex;
    align-items: center;
    flex: 0 0 auto;
  }

  /* ── 触发器 ───────────────────────────────────────────────────────────── */
  .trigger {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 30px;
    min-width: 72px;
    max-width: 118px;
    padding: 0 10px;
    border: 1px solid var(--btn-border);
    border-radius: 999px;
    background: var(--btn-bg);
    color: var(--text-1);
    font-family: inherit;
    font-size: var(--fs-12);
    cursor: pointer;
    transition: background-color var(--dur-f) var(--ease), border-color var(--dur-f) var(--ease);
  }
  .trigger:hover { border-color: var(--accent); }
  .trigger:hover .ico { stroke: var(--text-1); }
  .trigger.open {
    border-color: var(--accent);
    background: var(--row-hover);
  }
  .trigger.open .ico { stroke: var(--text-1); }
  .trigger.open .chev { transform: rotate(180deg); }
  .trigger.disabled {
    color: var(--text-2);
    border-color: var(--btn-border);
    cursor: default; /* 不用 opacity：禁用态靠颜色与不可点表达 */
  }
  .trigger.disabled .chev { opacity: 0.5; }
  .label {
    flex: 1 1 auto;
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    text-align: left;
  }
  .ico, .chev, .check {
    display: block;
    flex: 0 0 auto;
    fill: none;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .ico {
    stroke: var(--text-2);
    stroke-width: var(--icon-stroke);
  }
  .chev {
    width: 10px;
    height: 10px;
    stroke: var(--text-2);
    stroke-width: var(--icon-stroke);
    transition: transform var(--dur-f) var(--ease);
  }

  /* ── 面板 ─────────────────────────────────────────────────────────────── */
  .panel {
    position: absolute;
    bottom: calc(100% + 8px);
    left: 0;
    z-index: 60; /* 高于 .banner 的 10，向上弹不遮控制条 */
    box-sizing: border-box;
    padding: 6px 4px;
    min-width: 100%;
    width: max-content;
    max-width: 240px;
    max-height: 264px;
    overflow-y: auto;
    background: var(--card-bg); /* 实底，不靠 backdrop-filter 分层 */
    border: 1px solid var(--btn-border);
    border-radius: 10px;
    box-shadow: 0 10px 28px rgba(0, 0, 0, .55);
    animation: pop-in var(--dur-f) var(--ease);
  }
  .panel.right { left: auto; right: 0; }
  :global([data-theme="C"]) .panel { box-shadow: 0 10px 28px rgba(11, 18, 32, .20); }
  @keyframes pop-in {
    from { opacity: 0; transform: translateY(4px); }
    to { opacity: 1; transform: translateY(0); }
  }

  /* ── 选项行 ───────────────────────────────────────────────────────────── */
  .opt {
    position: relative;
    display: flex;
    align-items: center;
    gap: 8px;
    height: 36px;
    box-sizing: border-box;
    padding: 0 10px;
    border-radius: 6px;
    color: var(--text-1);
    cursor: pointer;
    outline: none;
  }
  .opt:hover, .opt:focus-visible { background: var(--row-hover); }
  /* 内描边防裁切：抵消 shell.css 里 :where(...,[tabindex]) 的 3px 外垫与 box-shadow。 */
  .opt:focus-visible {
    outline: 2px solid var(--focus-ring);
    outline-offset: -2px;
    box-shadow: none;
  }
  .opt.selected { background: var(--row-hover); }
  .opt.selected::before {
    content: '';
    position: absolute;
    left: 0;
    top: 6px;
    bottom: 6px;
    width: 3px;
    background: var(--accent);
  }
  .opt-main {
    flex: 1 1 auto;
    min-width: 0;
    display: flex;
    align-items: baseline;
    gap: 6px;
  }
  .opt-title {
    min-width: 0;
    font-size: var(--fs-14);
    font-weight: 500;
    color: var(--text-1);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .opt-lang {
    flex: 0 0 auto;
    font-size: var(--fs-11);
    color: var(--text-2);
  }
  /* 恒定 16px 槽位：未选中也不塌陷，✓ 出现时整行不跳动。 */
  .check-slot {
    flex: 0 0 16px;
    width: 16px;
    height: 16px;
    display: grid;
    place-items: center;
  }
  .check {
    width: 14px;
    height: 14px;
    stroke: var(--accent-hover);
    stroke-width: 2;
  }

  /* ── 「字幕关」与空态提示 ─────────────────────────────────────────────── */
  .sep {
    height: 1px; /* 不用 --divider：三主题对比度不足，用 --btn-border */
    margin: 6px 4px;
    background: var(--btn-border);
  }
  .opt.off { height: 32px; }
  .opt.off .opt-title { font-size: var(--fs-12); color: var(--text-2); font-weight: 400; }
  .opt.off.selected .opt-title { color: var(--text-1); }
  .hint {
    padding: 6px 10px 2px;
    font-size: var(--fs-11);
    color: var(--text-2);
  }

  /* ── 视觉打磨层：触发器悬停环与选项过渡 ── */
  .trigger {
    transition: background-color 140ms var(--ease), border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .trigger:hover:not(.disabled), .trigger.open {
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .trigger:active:not(.disabled) { background: var(--surface-2); }
  .opt { transition: background-color 120ms var(--ease), color 120ms var(--ease); }
</style>
