<script lang="ts">
  /**
   * 三主题与双密度预览（规格 v0.6 §7A.12/§7A.13、O3）。
   * 令牌来自 src/theme.css（与 shell/theme.rs 内核同构，theme_gate 逐字锁定）。
   * 切换只改 data-theme / data-density 属性——不动布局几何、不重排、不黑屏；
   * 字色 0ms、面板 alpha 160ms、洞几何 0px 位移。
   *
   * 本轮加强：循环主题（T）/ 双密度（D）/ 导出令牌（E）三键盘动作落地；
   * 右侧「令牌实测」面板用 getComputedStyle 现读 32 个令牌（不是抄常量），切主题即变。
   */
  import {
    theme, setTheme, density, setDensity, cycleTheme, CURRENT_SETTINGS_KEY,
    type Theme, type Density,
  } from '../stores/themeStore';
  import UiIcon from './UiIcon.svelte';
  import { tooltip as tip } from '../a11y/tooltip';

  // 主题与密度都走共享 store（唯一写入点）——早先这里各写一份 dataset.theme、
  // 密度还只是局部 `$state`：从壳体切到 B 再进本页会被重置回 A，紧凑模式刷新即丢，
  // 用户看到的就是「切了没用」。深链优先级（#theme= / #density=）由 store 统一处理。

  const THEME_NAME: Record<Theme, string> = { A: '纯黑', B: '柔光', C: '浅色' };

  function pick(t: Theme): void {
    setTheme(t);
    note = `已切主题 → ${t} ${THEME_NAME[t]}`;
  }

  function cycle(): void {
    cycleTheme();
    note = `已循环主题 → ${$theme} ${THEME_NAME[$theme]}`;
  }

  function pickDensity(d: Density): void {
    setDensity(d);
    note = `已切密度 → ${d === 'single' ? '单档' : '紧凑'}`;
  }

  function toggleDensity(): void {
    setDensity($density === 'single' ? 'compact' : 'single');
    note = `已切密度 → ${$density === 'single' ? '单档' : '紧凑'}`;
  }

  /** 与 src/theme.css 的 32 个令牌一一对应（theme_gate 锁定键集一致）。 */
  const TOKENS = [
    '--bg-base', '--bg-app', '--surface-1', '--surface-2', '--surface-3',
    '--accent', '--accent-weak', '--accent-hover', '--success', '--warning', '--danger',
    '--text-1', '--text-2', '--text-3', '--disabled-text', '--text-on-accent',
    '--subtitle-scrim-bright', '--subtitle-scrim-dark', '--subtitle-scrim-c',
    '--subtitle-fg-bright', '--subtitle-fg-dark', '--subtitle-fg-c',
    '--overlay-alpha', '--island-bg-alpha-default', '--island-bg-alpha-focus',
    '--focus-pad', '--focus-ring', '--focus-pad-color',
    '--font-size-base', '--radius-md', '--spacing-md', '--icon-stroke',
  ];

  let tokenVals = $state<Record<string, string>>({});
  /** 最近一次切换后发生变化（或取消变化）的令牌：差异标记「改」。 */
  let changedTokens = $state<string[]>([]);
  let note = $state('');
  /** 上一次读数只存普通变量（非响应式）：避免在 $effect 里读 tokenVals 又写它造成自触发循环。 */
  let prevVals: Record<string, string> | null = null;

  /** 现读根元素上的计算值：主题/密度一变就重读，证明「切主题只改变量」。 */
  function readTokens(mark = true): void {
    const cs = getComputedStyle(document.documentElement);
    const next: Record<string, string> = {};
    for (const t of TOKENS) next[t] = cs.getPropertyValue(t).trim();
    if (mark && prevVals) {
      const prev = prevVals;
      changedTokens = TOKENS.filter((t) => prev[t] !== undefined && prev[t] !== next[t]);
    }
    prevVals = next;
    tokenVals = next;
  }

  $effect(() => {
    void $theme;
    void $density;
    readTokens();
  });

  // ── 对比度实测（WCAG 2.1 相对亮度）：读的是刚算出来的令牌值，不是手写比例 ──
  const CONTRAST_PAIRS = [
    { label: '正文 / 底色', fg: '--text-1', bg: '--bg-base' },
    { label: '按钮字 / 强调', fg: '--text-on-accent', bg: '--accent' },
    { label: '强调文字 / 底色', fg: '--accent', bg: '--bg-base' },
  ] as const;

  function parseRgb(input: string): [number, number, number] | null {
    const s = input.trim();
    let m = /^#([0-9a-f]{3})$/i.exec(s);
    if (m) {
      return [parseInt(m[1][0] + m[1][0], 16), parseInt(m[1][1] + m[1][1], 16), parseInt(m[1][2] + m[1][2], 16)];
    }
    m = /^#([0-9a-f]{6})$/i.exec(s);
    if (m) {
      return [parseInt(m[1].slice(0, 2), 16), parseInt(m[1].slice(2, 4), 16), parseInt(m[1].slice(4, 6), 16)];
    }
    m = /^rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)/i.exec(s);
    if (m) return [Number(m[1]), Number(m[2]), Number(m[3])];
    return null;
  }

  function relLuminance([r, g, b]: [number, number, number]): number {
    const lin = (c: number) => {
      const v = c / 255;
      return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
    };
    return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
  }

  function contrastRatio(fg: string, bg: string): number | null {
    const a = parseRgb(fg);
    const b = parseRgb(bg);
    if (!a || !b) return null;
    const la = relLuminance(a);
    const lb = relLuminance(b);
    return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
  }

  let contrastRows = $derived.by(() =>
    CONTRAST_PAIRS.map((p) => {
      const ratio = contrastRatio(tokenVals[p.fg] ?? '', tokenVals[p.bg] ?? '');
      return {
        ...p,
        text: ratio === null ? '—' : `${ratio.toFixed(2)} : 1`,
        grade: ratio === null ? '—' : ratio >= 7 ? 'AAA' : ratio >= 4.5 ? 'AA' : ratio >= 3 ? 'AA 大字' : '不达标',
        ok: ratio !== null && ratio >= 4.5,
      };
    }),
  );

  function exportTokens(): void {
    readTokens(false);
    const payload = {
      theme: $theme,
      density: $density,
      exportedAt: new Date().toISOString(),
      tokens: { ...tokenVals },
    };
    const blob = new Blob([JSON.stringify(payload, null, 2)], { type: 'application/json' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `fluxhub-theme-${$theme}.json`;
    a.click();
    URL.revokeObjectURL(url);
    note = `已导出 ${TOKENS.length} 个令牌（主题 ${$theme} / 密度 ${$density}）→ fluxhub-theme-${$theme}.json`;
  }

  function onKey(event: KeyboardEvent): void {
    const el = event.target as HTMLElement | null;
    if (el && el.closest('input, textarea, select, [contenteditable="true"]')) return;
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const k = event.key.toLowerCase();
    if (k === 't') { event.preventDefault(); cycle(); }
    else if (k === 'd') { event.preventDefault(); toggleDensity(); }
    else if (k === 'e') { event.preventDefault(); exportTokens(); }
  }

  const samples = [
    { token: '--accent', label: '强调色' },
    { token: '--accent-weak', label: '弱强调' },
    { token: '--success', label: '成功' },
    { token: '--warning', label: '警告' },
    { token: '--danger', label: '危险' },
  ];
</script>

<svelte:window onkeydown={onKey} />

<section class="theme-demo" data-active={$theme}>
  <div class="vhead">
    <div class="v-title">
      <p class="v-eyebrow">主题 · THEME</p>
      <h3>三主题与双密度 <small>切变量不切几何 · 字色 0ms / alpha 160ms / 洞位移 0px</small></h3>
    </div>
    <div class="v-hud">
      <span class="v-pill accent">主题 {$theme}</span>
      <span class="v-pill">密度 {$density === 'single' ? '单档 32/112/16' : '紧凑 26/90/12'}</span>
      <span class="v-pill">令牌 {TOKENS.length} · {CURRENT_SETTINGS_KEY}</span>
    </div>
  </div>

  <div class="controls">
    <div class="ctl-group" role="group" aria-label="切换主题">
      <span class="ctl-label">主题</span>
      <button class="v-btn sm" class:on={$theme === 'A'} aria-pressed={$theme === 'A'} onclick={() => pick('A')}>A 纯黑</button>
      <button class="v-btn sm" class:on={$theme === 'B'} aria-pressed={$theme === 'B'} onclick={() => pick('B')}>B 柔光</button>
      <button class="v-btn sm" class:on={$theme === 'C'} aria-pressed={$theme === 'C'} onclick={() => pick('C')}>C 浅色</button>
      <button class="v-btn sm" onclick={cycle} use:tip={{ text: '循环 A → B → C', key: 'T', placement: 'bottom' }}><UiIcon name="theme" size={13} /> 循环 <kbd>T</kbd></button>
    </div>
    <div class="ctl-group" role="group" aria-label="切换密度">
      <span class="ctl-label">密度</span>
      <button class="v-btn sm" class:on={$density === 'single'} aria-pressed={$density === 'single'} onclick={() => pickDensity('single')}>单档密度</button>
      <button class="v-btn sm" class:on={$density === 'compact'} aria-pressed={$density === 'compact'} onclick={() => pickDensity('compact')}>紧凑密度</button>
      <button class="v-btn sm" onclick={toggleDensity} use:tip={{ text: '在单档与紧凑之间切换', key: 'D', placement: 'bottom' }}><UiIcon name="density" size={13} /> 双密度 <kbd>D</kbd></button>
    </div>
    <div class="ctl-group">
      <button class="v-btn sm" onclick={exportTokens} use:tip={{ text: '把当前主题的 32 个令牌计算值导出成 JSON', key: 'E', placement: 'bottom' }}><UiIcon name="download" size={13} /> 导出令牌 <kbd>E</kbd></button>
    </div>
  </div>

  {#if note}<p class="io-note" role="status">{note}</p>{/if}

  <div class="theme-layout">
    <!-- 用令牌变量渲染的面板：切主题只换色，几何尺寸固定（由洞几何不变量保证） -->
    <div class="surface" class:compact={$density === 'compact'}>
      <div class="panel-overlay">
        <div class="panel-head">
          <span class="mark"><UiIcon name="play" size={12} /></span>
          <div class="ph-text">
            <strong>主题令牌面板</strong>
            <small>面板 alpha 随主题，几何零位移</small>
          </div>
          <span class="alpha">overlay α {$theme === 'A' ? '.88' : $theme === 'B' ? '.92' : '.96'}</span>
        </div>

        <div class="swatches">
          {#each samples as s}
            <div class="swatch">
              <i style="background:var({s.token})"></i>
              <span>{s.label}</span>
              <code>{s.token}</code>
            </div>
          {/each}
        </div>

        <div class="rows">
          <div class="row primary">
            <span class="ic"><UiIcon name="play" size={12} /></span><span>主按钮 · Accent</span><span class="hint">40h / r8 / 图标 20</span>
          </div>
          <div class="row">
            <span class="ic">+</span><span>次按钮 · Surface</span><span class="hint">28h / r6</span>
          </div>
          <div class="row focus-row">
            <span class="ic">◎</span><span>焦点项 · F 岛</span><span class="hint">2px + 3px 深垫 + 8px 角标</span>
          </div>
          <div class="row disabled">
            <span class="ic">×</span><span>禁用项 · 斜纹</span><span class="hint">45° 1px / 6px</span>
          </div>
        </div>

        <div class="progress">
          <span class="pl">12:04 / 45:30</span>
          <div class="track"><i></i></div>
          <span class="pct">26.6%</span>
        </div>

        <div class="subtitle-scrim">字幕衬底 · 高对比不压画面</div>
      </div>
    </div>

    <!-- 令牌实测：现读根元素计算值，切主题/密度后逐项变化（不是抄一份常量表） -->
    <aside class="inspector" aria-label="令牌实测">
      <div class="ins-head">
        <div class="ins-title">
          <strong>令牌实测</strong>
          <span>getComputedStyle 现读 {TOKENS.length} 项</span>
        </div>
        <span class="delta" class:zero={changedTokens.length === 0}>
          {changedTokens.length ? `本次变 ${changedTokens.length} 项` : '与上次相同'}
        </span>
      </div>
      <ul class="contrast" aria-label="对比度实测">
        {#each contrastRows as c (c.fg + c.bg)}
          <li>
            <span class="cp">{c.label}</span>
            <code>{c.text}</code>
            <em class:ok={c.ok}>{c.grade}</em>
          </li>
        {/each}
      </ul>
      <ul class="tok-list">
        {#each TOKENS as t (t)}
          <li class:chg={changedTokens.includes(t)}>
            <i style="background: var({t})" aria-hidden="true"></i>
            <code>{t}</code>
            <span title={tokenVals[t] ?? ''}>{tokenVals[t] || '—'}</span>
            {#if changedTokens.includes(t)}<em class="tchg">改</em>{/if}
          </li>
        {/each}
      </ul>
    </aside>
  </div>

  <div class="legend">
    <span>切主题：仅 <code>data-theme</code> 变量变化</span>
    <span>洞几何 / 栅格 / 圆角 / 像素尺寸 <b>全部主题无关</b></span>
    <span>命中区恒 <b>56×56</b>，不改几何</span>
  </div>
</section>

<style>
  .theme-demo { margin-top: 4px; color: var(--text-1); }
  /* HUD 三枚胶囊必须和标题同排：单档标签比紧凑多 2 个字符，原先在 1134 逻辑宽下
     刚好挤到下一行，切一次密度整页下跳 48px——与「切变量不切几何」自相矛盾。
     缩掉胶囊内空与间距后两种密度都留在同一行，切 D 不再位移。 */
  .theme-demo :global(.vhead) { gap: 8px 12px; }
  .theme-demo :global(.v-hud) { gap: 6px; }
  .controls { display: flex; align-items: center; gap: 8px 16px; flex-wrap: wrap; margin-bottom: 10px; }
  .ctl-group { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
  .ctl-group kbd {
    padding: 0 4px; border: 1px solid currentColor; border-radius: 4px; opacity: .65;
    font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace;
  }
  .ctl-label { color: var(--text-2); font-size: var(--fs-11); margin-right: 2px; }
  .io-note { margin: 0 0 10px; padding: 6px 10px; border-radius: 8px; background: var(--ok-soft); color: var(--ok-fg); font-size: var(--fs-12); }

  .theme-layout { display: grid; grid-template-columns: minmax(0, 1fr) 380px; gap: 12px; align-items: start; }

  /* 面板底色用主题令牌；尺寸固定，切主题不重排。 */
  .surface {
    background: var(--bg-base);
    border: 1px solid var(--card-border);
    border-radius: 12px;
    padding: 16px;
    min-height: 360px;
    min-width: 0;
  }
  .panel-overlay { background: var(--surface-1); border-radius: 10px; padding: 16px 18px; }
  .panel-head { display: flex; align-items: center; gap: 12px; padding-bottom: 14px; border-bottom: 1px solid var(--divider); }
  .panel-head .mark {
    display: grid; place-items: center; flex: none;
    width: 32px; height: 32px; border-radius: 8px;
    background: var(--accent); color: var(--text-on-accent); font-size: var(--fs-14);
  }
  .ph-text { min-width: 0; }
  .panel-head strong { display: block; color: var(--text-1); font-size: var(--fs-14); }
  .panel-head small { color: var(--text-2); font-size: var(--fs-11); }
  .alpha {
    margin-left: auto; flex: none; padding: 3px 9px; border-radius: 999px;
    border: 1px solid var(--accent); color: var(--accent);
    font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; white-space: nowrap;
  }

  .swatches { display: grid; grid-template-columns: repeat(5, minmax(0, 1fr)); gap: 10px; margin: 16px 0; }
  .swatch {
    display: flex; flex-direction: column; gap: 6px; align-items: center;
    padding: 12px 6px; background: var(--surface-2); border-radius: 10px;
  }
  .swatch i { width: 28px; height: 28px; border-radius: 8px; display: block; }
  .swatch span { color: var(--text-1); font-size: var(--fs-12); }
  .swatch code { color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; }

  .rows { display: grid; gap: 8px; }
  .row {
    display: flex; align-items: center; gap: 10px; height: 40px; padding: 0 14px;
    background: var(--surface-2); border: 1px solid var(--card-border); border-radius: 8px;
    color: var(--text-1); font-size: var(--fs-12);
  }
  .row .ic { display: grid; place-items: center; width: 20px; height: 20px; color: var(--accent); }
  .row .hint { margin-left: auto; color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; white-space: nowrap; }
  .row.primary { background: var(--accent); border-color: var(--accent); color: var(--text-on-accent); }
  .row.primary .ic { color: var(--text-on-accent); }
  .row.primary .hint { color: var(--text-on-accent); }
  .row.focus-row { position: relative; box-shadow: 0 0 0 2px var(--accent), 0 0 0 5px var(--surface-1); }
  .row.focus-row::after { content: ''; position: absolute; right: -4px; top: -4px; width: 8px; height: 8px; background: var(--accent); }
  .row.disabled { opacity: .55; background: repeating-linear-gradient(45deg, transparent, transparent 6px, var(--surface-3) 6px, var(--surface-3) 7px); }

  .progress { display: flex; align-items: center; gap: 10px; margin-top: 16px; color: var(--text-2); font-size: var(--fs-11); }
  .progress .track { flex: 1; height: 6px; background: var(--surface-3); border-radius: 3px; overflow: hidden; }
  .progress .track i { display: block; width: 26.6%; height: 100%; background: var(--accent); }
  .pct { font-variant-numeric: tabular-nums; }
  .subtitle-scrim {
    margin-top: 16px; display: inline-block; padding: 6px 12px; border-radius: 6px;
    background: var(--subtitle-scrim-bright); color: var(--subtitle-fg-bright); font-size: var(--fs-12);
  }

  /* 双密度：紧凑档整体行高缩放（命中区仍 56×56） */
  .surface.compact .row { height: 34px; padding: 0 10px; }
  .surface.compact .swatch { padding: 8px 4px; }
  .surface.compact .swatch i { width: 22px; height: 22px; }

  .inspector {
    display: flex; flex-direction: column; min-width: 0;
    max-height: max(360px, calc(100vh - 250px));
    background: var(--card-bg); border: 1px solid var(--card-border); border-radius: 12px; padding: 12px 14px;
  }
  .ins-head { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding-bottom: 8px; border-bottom: 1px solid var(--divider); flex: none; }
  .ins-title { display: flex; align-items: baseline; gap: 8px; flex-wrap: wrap; min-width: 0; }
  .ins-head strong { font-size: var(--fs-13); }
  .ins-title span { color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; }
  /* 底色用 accent 混出来的淡染（--accent-weak 在 A/C 是浅蓝、在 B 是浅橙，当底色会与字色撞） */
  .delta {
    flex: none; padding: 1px 8px; border-radius: 999px; white-space: nowrap;
    background: var(--accent-soft);
    border: 1px solid var(--accent-edge);
    color: var(--text-1);
    font: var(--fs-11)/1.6 ui-monospace, SFMono-Regular, Menlo, monospace;
  }
  .delta.zero { background: var(--chip-bg); color: var(--text-2); border-color: transparent; }
  .contrast { list-style: none; margin: 8px 0 0; padding: 0; display: grid; gap: 4px; flex: none; }
  .contrast li { display: flex; align-items: center; gap: 8px; font-size: var(--fs-11); }
  .contrast .cp { flex: none; width: 96px; color: var(--text-2); }
  .contrast code { flex: 1; color: var(--text-1); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; font-variant-numeric: tabular-nums; }
  .contrast em {
    flex: none; font-style: normal; padding: 0 7px; border-radius: 999px;
    background: var(--warn-soft); color: var(--warn-fg);
    font: var(--fs-11)/1.6 ui-monospace, SFMono-Regular, Menlo, monospace;
  }
  .contrast em.ok { background: var(--ok-soft); color: var(--ok-fg); }
  .tok-list { list-style: none; margin: 8px 0 0; padding: 0; display: grid; gap: 1px; overflow: auto; min-height: 0; }
  .tok-list li { display: flex; align-items: center; gap: 8px; min-height: 22px; font-size: var(--fs-11); padding: 0 4px; border-radius: 4px; }
  .tok-list li.chg {
    background: var(--accent-soft);
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .tok-list .tchg { flex: none; font-style: normal; color: var(--text-1); font: var(--fs-11)/1.6 ui-monospace, SFMono-Regular, Menlo, monospace; font-weight: 600; }
  .tok-list i { flex: none; width: 12px; height: 12px; border-radius: 3px; border: 1px solid var(--divider); }
  .tok-list code { flex: none; width: 186px; color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .tok-list span { flex: 1; min-width: 0; color: var(--text-1); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  .legend { display: flex; gap: 8px 16px; flex-wrap: wrap; margin-top: 10px; font-size: var(--fs-11); color: var(--text-2); }
  .legend code { font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; color: var(--text-1); }
  .legend b { color: var(--accent); }

  @media (max-width: 1100px) {
    .theme-layout { grid-template-columns: minmax(0, 1fr); }
    .inspector { max-height: 420px; }
  }
  @media (max-width: 760px) {
    .swatches { grid-template-columns: repeat(3, minmax(0, 1fr)); }
    .row .hint { display: none; }
  }

  /* ── 视觉打磨层：展示面板层次、令牌行与控件反馈 ── */
  .surface { box-shadow: 0 10px 30px rgba(0, 0, 0, .28); }
  :global([data-theme="C"]) .surface { box-shadow: 0 10px 30px rgba(11, 18, 32, .08); }
  .panel-overlay { box-shadow: inset 0 0 0 1px var(--divider); }
  .inspector {
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  :global([data-theme="C"]) .inspector { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .inspector:hover { border-color: var(--card-border-strong); }
  .swatch { transition: background-color 140ms var(--ease), box-shadow 140ms var(--ease); }
  .swatch:hover { box-shadow: inset 0 0 0 1px var(--card-border-strong); }
  .row {
    transition: border-color 140ms var(--ease), background-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .row:not(.primary):not(.focus-row):not(.disabled):hover { border-color: var(--card-border-strong); }
  .progress .track i { transition: width 200ms var(--ease); }
  .delta { transition: background-color 140ms var(--ease), border-color 140ms var(--ease), color 140ms var(--ease); }
  .tok-list li { transition: background-color 140ms var(--ease), box-shadow 140ms var(--ease); }
  .tok-list li:hover { background: var(--row-hover); }
  .tok-list li.chg:hover { background: var(--accent-soft); }
  .io-note { box-shadow: 0 1px 2px rgba(0, 0, 0, .12); }
  .ctl-group kbd { transition: border-color 140ms var(--ease), color 140ms var(--ease); }
</style>
