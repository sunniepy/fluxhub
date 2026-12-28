<script lang="ts">
  import { bridge } from '../bridge';
  import { formatDuration } from '../format';
  import { SUBTITLE_SAMPLES, FORMAT_FILENAME, type SubFormat } from '../stores/subtitleDemo';
  import UiIcon from './UiIcon.svelte';
  import { tooltip as tip } from '../a11y/tooltip';

  type Cue = {
    start_ms: number; end_ms: number; original: string;
    translated: string | null; hasTranslation: boolean;
  };
  type Pill = {
    source: string; sizePxAt1080: number; radius: number; maxWidthPct: number;
    gapToControlsPx: number; darkBg: string; brightBg: string; maxLines: number;
  };

  let cues = $state<Cue[]>([]);
  let pill = $state<Pill | null>(null);
  let chain = $state<string[]>([]);
  let degraded = $state(false);
  let selected = $state(0);
  let error = $state('');
  let busy = $state(false);
  // 互斥开关：主字幕轨（mpv 原生）与译文 pill 不同显（§7.5）。
  let showTranslation = $state(true);

  // 当前装载的字幕源（哪份文件 / 什么格式 / 从哪来）
  let sourceName = $state('demo.srt');
  let sourceLabel = $state('内置示例 · SRT');
  let notice = $state('');

  // 导入面板：粘贴文本或选本地文件，按后缀走宿主的 SRT / VTT / ASS 解析器
  let showImport = $state(false);
  let importText = $state('');
  let importFormat = $state<SubFormat>('srt');
  const FORMATS: SubFormat[] = ['srt', 'vtt', 'ass'];
  let fileEl: HTMLInputElement | undefined = $state();

  // 模拟播放头：播放时按 100ms 推进 playMs，落到哪句就把哪句设为当前句
  let playing = $state(false);
  let playMs = $state(0);
  let duration = $derived(cues.length ? Math.max(...cues.map((c) => c.end_ms)) : 0);

  async function load(
    text: string,
    filename: string,
    label: string,
  ): Promise<void> {
    busy = true; error = '';
    try {
      const r = await bridge.sendCommand<{
        cues: Cue[]; count: number; translated: number; originalOnly: number;
        pill: Pill; chain: string[]; degraded: boolean;
      }>('subtitle_query', {
        text, filename, hint: 'subtitle',
        from: 'en', to: 'zh', timeout_ms: 800,
      });
      cues = r.cues; pill = r.pill; chain = r.chain; degraded = r.degraded;
      selected = 0; playMs = 0; playing = false;
      sourceName = filename; sourceLabel = label;
      notice = `已解析 ${r.count} 句 · 译出 ${r.translated} · 仅原文 ${r.originalOnly}（${filename}）`;
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  function loadSample(id: SubFormat): void {
    const s = SUBTITLE_SAMPLES.find((x) => x.id === id);
    if (!s) return;
    void load(s.text, s.filename, `内置示例 · ${id.toUpperCase()}`);
  }

  function importOwn(): void {
    if (!importText.trim()) {
      error = '请先粘贴字幕文本，或选择示例 / 本地文件';
      return;
    }
    const filename = FORMAT_FILENAME[importFormat];
    void load(importText, filename, `导入 · ${importFormat.toUpperCase()}`);
    notice = '';
    showImport = false;
    importText = '';
  }

  async function pickFile(event: Event): Promise<void> {
    const input = event.currentTarget as HTMLInputElement;
    const f = input.files?.[0];
    if (!f) return;
    const text = await f.text();
    void load(text, f.name, `文件 · ${f.name}`);
    input.value = '';
  }

  function fmtPrecise(ms: number): string {
    const t = Math.max(0, ms);
    const m = Math.floor(t / 60_000);
    const s = Math.floor((t % 60_000) / 1000);
    const d = Math.floor((t % 1000) / 100);
    return `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}.${d}`;
  }

  function seek(i: number): void {
    if (!cues.length) return;
    const idx = Math.max(0, Math.min(cues.length - 1, i));
    selected = idx;
    playMs = cues[idx].start_ms;
  }

  function step(dir: -1 | 1): void {
    if (!cues.length) return;
    seek(selected + dir);
  }

  function togglePlay(): void {
    if (!cues.length) return;
    if (!playing && playMs >= duration) playMs = 0;
    playing = !playing;
  }

  /** 键盘：空格播放/暂停、← → 换句、Esc 关导入面板；输入控件里不抢键。 */
  function onKey(event: KeyboardEvent): void {
    const el = event.target as HTMLElement | null;
    if (el && el.closest('input, textarea, select')) return;
    if (event.key === ' ') { event.preventDefault(); togglePlay(); return; }
    if (event.key === 'ArrowLeft') { event.preventDefault(); step(-1); return; }
    if (event.key === 'ArrowRight') { event.preventDefault(); step(1); return; }
    if (event.key === 'Escape') showImport = false;
  }

  // 播放头推进：只在播放时跑定时器，组件销毁/暂停时清掉。
  $effect(() => {
    if (!playing || duration <= 0) return;
    const t = setInterval(() => {
      const next = playMs + 100;
      if (next >= duration) {
        playMs = duration;
        playing = false;
        return;
      }
      playMs = next;
      const hit = cues.findIndex((c) => next >= c.start_ms && next < c.end_ms);
      if (hit >= 0 && hit !== selected) selected = hit;
    }, 100);
    return () => clearInterval(t);
  });

  // 载入一次默认字幕（浏览器预览与原生壳都走同一命令）。
  $effect(() => {
    void load(SUBTITLE_SAMPLES[0].text, SUBTITLE_SAMPLES[0].filename, '内置示例 · SRT');
  });

  let active = $derived(cues.length ? cues[Math.min(selected, cues.length - 1)] : null);
  let pct = $derived(duration > 0 ? Math.min(100, (playMs / duration) * 100) : 0);
</script>

<svelte:window onkeydown={onKey} />

<section class="subtitle">
  <div class="vhead">
    <div class="v-title">
      <p class="v-eyebrow">字幕 · SUBTITLE</p>
      <h3>双语字幕 pill <small>§7.5 权威几何 · 降级只留原文 · 主字幕轨与译文不同显</small></h3>
    </div>
    <div class="v-hud tools">
      <span class="v-pill">{cues.length} 条字幕 · {sourceName}</span>
      <button class="v-btn sm" onclick={togglePlay} use:tip={{ text: '播放 / 暂停', key: 'Space', placement: 'bottom' }}>
        <UiIcon name={playing ? 'pause' : 'play'} size={14} /> {playing ? '暂停' : '播放'}
      </button>
      <button
        class="v-btn sm"
        class:on={showTranslation}
        aria-pressed={showTranslation}
        onclick={() => (showTranslation = !showTranslation)}
        title="主字幕轨与译文 pill 互斥显示（§7.5）"
      >译文 {showTranslation ? '开' : '关'}</button>
      <button class="v-btn sm" class:on={showImport} aria-expanded={showImport} onclick={() => (showImport = !showImport)}>导入字幕</button>
      <button class="v-btn sm" onclick={() => void load(SUBTITLE_SAMPLES[0].text, SUBTITLE_SAMPLES[0].filename, '内置示例 · SRT')} disabled={busy}>
        {busy ? '翻译中…' : '重新翻译'}
      </button>
    </div>
  </div>

  {#if showImport}
    <div class="import-panel">
      <div class="imp-main">
        <div class="imp-row">
          <div class="seg" role="group" aria-label="字幕格式">
            {#each FORMATS as f (f)}
              <button class="v-btn sm" class:on={importFormat === f} aria-pressed={importFormat === f} onclick={() => (importFormat = f)}>
                {f.toUpperCase()}
              </button>
            {/each}
          </div>
          <button class="v-btn sm" onclick={() => fileEl?.click()} disabled={busy}>选择本地文件…</button>
          <input bind:this={fileEl} type="file" accept=".srt,.vtt,.ass" onchange={(e) => void pickFile(e)} hidden />
          <span class="imp-tip">或直接点示例（走各自的解析器）：</span>
          {#each SUBTITLE_SAMPLES as s (s.id)}
            <button class="v-btn sm ghost-sample" onclick={() => loadSample(s.id)} disabled={busy}>{s.label}</button>
          {/each}
        </div>
        <textarea bind:value={importText} placeholder="粘贴字幕文本（按上面选的格式解析，再整份送 subtitle_query 翻译）" aria-label="字幕文本"></textarea>
      </div>
      <div class="import-actions">
        <button class="v-btn primary" onclick={importOwn} disabled={busy}>解析并翻译</button>
        <button class="v-btn" onclick={() => (showImport = false)}>取消</button>
      </div>
    </div>
  {/if}

  {#if error}<p class="v-banner err">{error}</p>{/if}
  {#if notice}<p class="v-banner">{notice}</p>{/if}

  <div class="stage">
    <!-- 模拟视频画面；pill 距底部控制条 ≥8px、宽度 ≤60% 洞宽。 -->
    <div class="frame">
      <div class="video"><span>播放画面（主字幕轨由 mpv 原生渲染）</span></div>
      {#if active && pill}
        <div
          class="pill"
          class:original-only={!active.hasTranslation || !showTranslation}
          style:--pill-bg={pill.darkBg}
          style:--pill-radius={`${pill.radius}px`}
          style:--pill-gap={`${pill.gapToControlsPx}px`}
          style:max-width={`${pill.maxWidthPct}%`}
        >
          <div class="orig">{active.original}</div>
          {#if active.hasTranslation && showTranslation}
            <div class="trans">{active.translated}</div>
          {:else if !active.hasTranslation}
            <div class="fallback">AI 未译出 · 仅原文</div>
          {/if}
        </div>
      {/if}
      <div class="controls">
        <button class="play-dot" onclick={togglePlay} aria-label={playing ? '暂停' : '播放'}><UiIcon name={playing ? 'pause' : 'play'} size={14} /></button>
        <button class="bar-track" onclick={(e) => { const r = e.currentTarget.getBoundingClientRect(); playMs = Math.max(0, Math.min(duration, ((e.clientX - r.left) / r.width) * duration)); }} aria-label="播放进度">
          <i style="width:{pct.toFixed(1)}%"></i>
        </button>
        <span class="tc">{fmtPrecise(playMs)} / {formatDuration(duration)}</span>
      </div>
    </div>

    <div class="side">
      <div class="section-title"><h4>字幕轨</h4><span>{sourceLabel} · {cues.length} cues</span></div>
      <div class="cuelist">
        {#each cues as c, i}
          <button class="cue" class:active={i === selected} class:playing={playing && i === selected} onclick={() => seek(i)}>
            <span class="time">{formatDuration(c.start_ms)}</span>
            <span class="txt">
              <span class="orig-line">{c.original}</span>
              {#if c.hasTranslation}<span class="trans-line">{c.translated}</span>{/if}
            </span>
            <span class="dur">{((c.end_ms - c.start_ms) / 1000).toFixed(1)}s</span>
            {#if c.hasTranslation}<span class="tag ok">译</span>{:else}<span class="tag miss">原</span>{/if}
          </button>
        {:else}
          <p class="muted">点「导入字幕」粘贴文本，或直接点示例。</p>
        {/each}
      </div>
      {#if pill}
        <div class="audit">
          <div><span>降级链</span><b>{chain.join(' → ') || '—'}</b></div>
          <div><span>译文</span><b>{cues.filter((c) => c.hasTranslation).length} / {cues.length} · 仅原文 {cues.filter((c) => !c.hasTranslation).length}</b></div>
          <div><span>pill 来源</span><b>{pill.source}</b></div>
          <div><span>距控制条</span><b>{pill.gapToControlsPx}px · 宽上限 {pill.maxWidthPct}%</b></div>
          <div><span>播放头</span><b>{fmtPrecise(playMs)} · 第 {Math.min(selected + 1, cues.length)} / {cues.length} 句</b></div>
          {#if degraded}<div class="warn">全链失败 → 只显示原文，播放不阻塞</div>{/if}
        </div>
      {/if}
    </div>
  </div>
</section>

<style>
  /* 颜色走 shell.css 语义令牌；字号只用 11/12/14/17（§7A.2）。
     视频框（.frame）刻意保持深色——它代表画面，不随主题变浅。 */
  .subtitle { margin-top: 4px; color: var(--text-1); }
  .tools { gap: 6px; flex-wrap: wrap; justify-content: flex-end; }
  .stage { display: grid; grid-template-columns: minmax(0, 1.4fr) minmax(280px, 1fr); gap: 14px; align-items: start; }
  /* §8.5 裁定：视频框是「内容面」例外，三主题下固定深色；画布内取色统一走 --vid-* 局部变量，
     同一语义（占位字 / 控制条字 / 播放键字符 / 进度蓝）不再各写各的 hex。 */
  .frame {
    --vid-bg-hi: #2a3b57;
    --vid-bg-lo: #0d1420;
    --vid-edge: #22304a;
    --vid-ink-dim: #8b9bb4;
    --vid-ink: #a9b6cc;
    --vid-ink-bright: #e8edf4;
    --vid-accent: #4b8dff;
    position: relative; aspect-ratio: 16 / 9; border-radius: 12px; overflow: hidden;
    background: radial-gradient(120% 120% at 30% 20%, var(--vid-bg-hi), var(--vid-bg-lo) 70%);
    border: 1px solid var(--vid-edge);
  }
  .video { position: absolute; inset: 0; display: grid; place-items: center; color: var(--vid-ink-dim); font-size: var(--fs-12); }
  .controls {
    position: absolute; left: 0; right: 0; bottom: 0; height: 40px; display: flex; gap: 10px;
    align-items: center; padding: 0 14px; color: var(--vid-ink); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace;
    background: linear-gradient(transparent, rgba(0, 0, 0, .62));
  }
  .play-dot {
    display: grid; place-items: center; width: 22px; height: 22px; padding: 0;
    border: 0; border-radius: 50%; background: rgba(255, 255, 255, .14); color: var(--vid-ink-bright);
    font-size: var(--fs-11); cursor: pointer;
  }
  .play-dot:hover { background: rgba(255, 255, 255, .26); }
  .bar-track {
    flex: 1; height: 10px; padding: 0; border: 0; border-radius: 999px; background: transparent;
    cursor: pointer; display: flex; align-items: center;
  }
  .bar-track {
    background: linear-gradient(rgba(255, 255, 255, .22), rgba(255, 255, 255, .22)) center / 100% 4px no-repeat;
  }
  .bar-track i {
    display: block; height: 4px; border-radius: 2px; background: var(--vid-accent);
  }
  .tc { font-variant-numeric: tabular-nums; }
  /* pill 锚在控制条上方 gap，宽度受 §7.5 maxWidthPct 约束 */
  .pill {
    position: absolute; bottom: calc(40px + var(--pill-gap)); left: 50%; transform: translateX(-50%);
    background: var(--pill-bg); border-radius: var(--pill-radius); padding: 8px 14px;
    color: var(--subtitle-fg-bright); text-align: center;
  }
  .pill .orig { font-size: var(--fs-17); font-weight: 600; line-height: 1.35; }
  .pill .trans { font-size: var(--fs-14); color: var(--subtitle-fg-c); margin-top: 4px; line-height: 1.3; }
  .pill .fallback { font-size: var(--fs-11); color: var(--subtitle-fg-dark); margin-top: 4px; }

  .import-panel {
    display: flex; gap: 10px; margin-bottom: 10px; padding: 10px 12px;
    border: 1px solid var(--card-border); border-radius: 12px; background: var(--card-bg);
  }
  .imp-main { flex: 1; min-width: 0; display: grid; gap: 8px; }
  .imp-row { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
  .seg { display: inline-flex; gap: 2px; padding: 2px; border: 1px solid var(--card-border); border-radius: 8px; background: var(--bg-app); }
  .seg .v-btn { border-color: transparent; background: transparent; min-height: var(--ctl-h); }
  .seg .v-btn.on { background: var(--accent); color: var(--text-on-accent); }
  .imp-tip { color: var(--text-2); font-size: var(--fs-11); margin-left: 4px; }
  .ghost-sample { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }
  .import-panel textarea {
    width: 100%; min-height: 84px; resize: vertical; padding: 8px 10px;
    border: 1px solid var(--btn-border); border-radius: 8px; background: var(--bg-app);
    color: var(--text-1); font: var(--fs-11)/1.6 ui-monospace, SFMono-Regular, Menlo, monospace;
  }
  .import-panel textarea::placeholder { color: var(--text-2); }
  .import-panel textarea:focus { outline: none; border-color: var(--accent); }
  .import-actions { display: flex; flex-direction: column; gap: 6px; flex: none; }

  .side { min-width: 0; background: var(--card-bg); border: 1px solid var(--card-border); border-radius: 12px; padding: 14px; }
  .section-title { display: flex; justify-content: space-between; align-items: baseline; gap: 8px; margin-bottom: 10px; }
  .section-title h4 { margin: 0; font-size: var(--fs-14); font-weight: 600; }
  .section-title span { color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .cuelist { display: grid; gap: 6px; max-height: 260px; overflow: auto; padding-right: 2px; }
  .cue {
    display: flex; gap: 8px; align-items: flex-start; text-align: left; min-height: 36px;
    padding: 7px 10px; border-radius: 8px; background: var(--bg-app);
    border: 1px solid transparent; color: var(--text-1); font: inherit; cursor: pointer;
  }
  .cue:hover { border-color: var(--card-border-strong); }
  .cue.active { background: var(--chip-bg); border-color: var(--accent); }
  .cue.playing { box-shadow: inset 2px 0 0 var(--accent); }
  .cue .time { flex: none; padding-top: 1px; color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; }
  .cue .txt { display: grid; gap: 2px; flex: 1; min-width: 0; }
  .cue .orig-line { font-size: var(--fs-12); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .cue .trans-line { font-size: var(--fs-11); color: var(--text-2); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .cue .dur { flex: none; color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; padding-top: 1px; }
  .tag { flex: none; padding: 1px 7px; border-radius: 999px; font-size: var(--fs-11); line-height: 1.5; }
  .tag.ok { color: var(--ok-fg); background: var(--ok-soft); }
  .tag.miss { color: var(--warn-fg); background: var(--warn-soft); }
  .muted { margin: 0; color: var(--text-2); font-size: var(--fs-12); }
  .audit {
    margin-top: 12px; padding-top: 12px; border-top: 1px solid var(--divider);
    display: grid; gap: 6px; color: var(--text-2); font-size: var(--fs-11); line-height: 1.55;
  }
  .audit > div { display: flex; gap: 8px; }
  .audit span { flex: 0 0 76px; color: var(--text-2); }
  .audit b { min-width: 0; color: var(--text-1); font-weight: 500; font-family: ui-monospace, SFMono-Regular, Menlo, monospace; overflow-wrap: anywhere; }
  .warn { color: var(--warn-fg); }
  @media (max-width: 860px) {
    .stage { grid-template-columns: 1fr; }
    .import-panel { flex-direction: column; }
    .import-actions { flex-direction: row; }
  }

  /* ── 视觉打磨层：画面/侧栏层次、字幕句与导入面板反馈 ── */
  .frame { box-shadow: 0 10px 30px rgba(0, 0, 0, .34); }
  .side {
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  :global([data-theme="C"]) .side { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .import-panel {
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  :global([data-theme="C"]) .import-panel { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .import-panel textarea { transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease); }
  .import-panel textarea:focus { box-shadow: 0 0 0 3px var(--accent-soft); }
  .cue {
    transition: border-color 140ms var(--ease), background-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .cue:hover { box-shadow: 0 2px 6px rgba(0, 0, 0, .14); }
  :global([data-theme="C"]) .cue:hover { box-shadow: 0 2px 6px rgba(11, 18, 32, .08); }
  .cue.active { background: linear-gradient(90deg, var(--accent-soft) 0%, var(--chip-bg) 72%); }
  .cue.playing { box-shadow: inset 2px 0 0 var(--accent), 0 2px 6px rgba(0, 0, 0, .14); }
  :global([data-theme="C"]) .cue.playing { box-shadow: inset 2px 0 0 var(--accent), 0 2px 6px rgba(11, 18, 32, .08); }
  .play-dot { transition: background-color 140ms var(--ease); }
  .bar-track i { transition: width 120ms linear; }
  .pill { box-shadow: 0 2px 10px rgba(0, 0, 0, .34); }
  .tag { transition: background-color 140ms var(--ease), color 140ms var(--ease); }
</style>
