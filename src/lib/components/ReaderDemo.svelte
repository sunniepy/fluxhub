<script lang="ts">
  // ReaderDemo —— S8 阅读器演示视图（规格 §7 阅读器 / §7B.1 阅读轨进度色）。
  // 布局：目录栏 250px · 正文左右 56px 内距 · 侧栏 330px（朗读卡 + AI 卡）· 底栏 64px。
  // 暖色阅读主题与播放主题「独立记忆」（看书暖色、观影纯黑）。
  // 但独立 ≠ 自建落点：值仍然进 `settings.reader.theme`，只是不与
  // `appearance.theme` 共用一个字段。早先组件内直接读写 localStorage，
  // 与设置页各存一份，谁也不知道对方改了——P0-4 收掉了这条旁路。
  import { bridge } from '../bridge';
  import { setSettings, settings } from '../stores/settingsStore';
  // P3a R1 / D7：时间轴阅读轨的 navigate 目标（书 / 章 / 字符偏移）。
  import { readerTarget, takeReaderTarget, type ReaderTarget } from '../stores/readerTarget';

  type BookMeta = {
    bookId: string; title: string; author: string; cover: string | null;
    kind: string; language: string | null; chapterCount: number;
  };
  type CatalogEntry = { chapterId: string; index: number; title: string };
  type Block = {
    kind: 'heading' | 'paragraph' | 'rich' | 'image';
    text?: string; indent?: boolean; nodes?: unknown[];
    src?: string; alt?: string; width?: number | null; height?: number | null;
  };
  type Translation = {
    text: string; translated: string; hasTranslation: boolean;
    degraded: boolean; hint: string; chain: string[];
  };
  type Reading = { topic: string; engine: string; rate: number; voice: string; pending: number };
  /** com.acme.tts 的真实发声状态（原生壳 SAPI / 浏览器 Web Speech）。 */
  type TtsStatus = { speaking: boolean; engine: string; voice: string; rate: number; chars: number; elapsedMs: number; available: boolean };
  type TtsVoice = { name: string; culture: string };

  // 阅读主题的旧 localStorage key 已废弃（P0-4 收敛到 fluxhub.settings.v1），
  // 老用户的值由 settingsStore.migrateLegacy 搬过来，这里不再读。

  let book = $state<BookMeta | null>(null);
  let catalog = $state<CatalogEntry[]>([]);
  let blocks = $state<Block[]>([]);
  let rendererId = $state('');
  let chapterTitle = $state('');
  let currentChapter = $state('');
  let progress = $state<{ bookId: string; chapterId: string; offset: number; updatedAt: number } | null>(null);
  let translation = $state<Translation | null>(null);
  let reading = $state<Reading | null>(null);
  let error = $state('');
  let busy = $state(false);
  // 朗读（com.acme.tts）：read_chapter 出指令，tts_speak 真正发声；状态轮询到结束为止。
  let ttsPlaying = $state(false);
  let ttsDone = $state(false);
  let ttsEngine = $state('');
  let ttsVoice = $state('default');
  let ttsRate = $state(1);
  let ttsChars = $state(0);
  let ttsVoices = $state<TtsVoice[]>([]);
  let ttsAvail = $state<boolean | null>(null);
  let ttsPoll: ReturnType<typeof setInterval> | null = null;
  // 阅读主题不再是组件局部状态：从设置里读，改也改设置（单一真值）。
  const theme = $derived($settings.reader.theme);
  // 正文字号同样从设置读（reader.fontScale 0.8–1.6），A− / A+ 改设置，全壳一致。
  const fontScale = $derived($settings.reader.fontScale);
  /** 当前章内已读字数（0..本章字数），由底部进度滑块/翻章更新；命令的 offset 就是它。 */
  let offset = $state(0);
  /** 各章上次读到的偏移，翻回来接着读。 */
  let offsets = $state<Record<string, number>>({});
  let contentEl: HTMLElement | undefined = $state();

  // 阅读主题与播放主题互不覆盖，但共用同一个落点；切一次只改 reader.theme。
  function toggleTheme() {
    setSettings({ reader: { theme: theme === 'warm' ? 'night' : 'warm' } });
  }

  function stepFont(delta: number): void {
    const next = Math.round(Math.min(1.6, Math.max(0.8, fontScale + delta)) * 100) / 100;
    if (next !== fontScale) setSettings({ reader: { fontScale: next } });
  }

  async function openBook(kind: 'text' | 'comic' = 'text') {
    busy = true; error = '';
    try {
      const r = await bridge.sendCommand<{
        book: BookMeta; catalog: CatalogEntry[]; progressTable: string; theme: string;
      }>('book_open', { kind, ...(kind === 'comic' ? { book_id: 'comic-xinghai' } : { book_id: 'local-shanju' }) });
      book = r.book; catalog = r.catalog;
      if (r.catalog.length) await openChapter(r.catalog[0].chapterId, kind === 'comic');
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  /** P3a R1：按时间轴阅读轨的目标（bookId + chapterId + offset）直接定位。
   *  先以真实 book_id 打开书，再把目标偏移写进本章 offsets，openChapter 请求带 offset
   *  落库回显（book_chapter persisted）。目标章不在目录里时退回第一章并给出提示。 */
  async function openTarget(t: ReaderTarget) {
    const comic = t.bookId.startsWith('comic-');
    const off = Math.max(0, Math.round(Number(t.offset) || 0));
    offsets = { ...offsets, [t.chapterId]: off };
    busy = true; error = '';
    try {
      const r = await bridge.sendCommand<{
        book: BookMeta; catalog: CatalogEntry[]; progressTable: string; theme: string;
      }>('book_open', { kind: comic ? 'comic' : 'text', book_id: t.bookId });
      book = r.book; catalog = r.catalog;
      if (r.catalog.some((c) => c.chapterId === t.chapterId)) {
        await openChapter(t.chapterId, comic, true);
      } else if (r.catalog.length) {
        error = `未找到章节 ${t.chapterId}，已打开第一章`;
        await openChapter(r.catalog[0].chapterId, comic, true);
      }
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  async function openChapter(chapterId: string, comic = false, reveal = false) {
    if (ttsPlaying) void stopReading(); // 换章即停朗读，避免念的还是上一章
    busy = true; error = '';
    const off = offsets[chapterId] ?? 0;
    try {
      const r = await bridge.sendCommand<{
        chapter: { bookId: string; chapterId: string; title: string };
        rendererId: string; blocks: Block[]; progress: typeof progress;
      }>('book_chapter', {
        // 以当前已打开书的真实 bookId 为准（时间轴阅读轨可定位到非默认书），回退才用演示书。
        book_id: book?.bookId ?? (comic ? 'comic-xinghai' : 'local-shanju'),
        chapter_id: chapterId,
        renderer: (book?.bookId ?? (comic ? 'comic-xinghai' : 'local-shanju')).startsWith('comic-') ? 'plain' : 'epub-rich',
        offset: off,
      });
      blocks = r.blocks; rendererId = r.rendererId; chapterTitle = r.chapter.title;
      currentChapter = chapterId; progress = r.progress;
      offset = off;
      translation = null; reading = null;
      if (reveal) {
        requestAnimationFrame(() => {
          // 减动效（系统偏好或设置里「强制减动效」）：长文滚动不做平滑动画。
          const reduce =
            window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ||
            document.documentElement.dataset.motion === 'reduce';
          contentEl?.scrollIntoView({ block: 'start', behavior: reduce ? 'auto' : 'smooth' });
        });
      }
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  let chapterIndex = $derived(catalog.findIndex((c) => c.chapterId === currentChapter));

  /** 本章正文总字数（标题 + 段落 + 富文本），用来算本章进度与滑块上限。 */
  function blockText(b: Block): string {
    if (b.text) return b.text;
    if (Array.isArray(b.nodes)) {
      return b.nodes
        .map((n) => (typeof n === 'object' && n !== null ? Object.values(n as Record<string, unknown>)[0] : ''))
        .join('');
    }
    return '';
  }
  let chapterChars = $derived(blocks.reduce((n, b) => n + blockText(b).length, 0));
  let bookPct = $derived.by(() => {
    const total = Math.max(1, catalog.length);
    const i = Math.max(0, chapterIndex);
    const frac = chapterChars > 0 ? Math.min(1, offset / chapterChars) : 0;
    return ((i + frac) / total) * 100;
  });
  let chapterPct = $derived(chapterChars > 0 ? Math.round(Math.min(1, offset / chapterChars) * 100) : 0);

  /** 上一章 / 下一章：按目录顺序翻，翻完把视图带回正文顶部。 */
  function goChapter(dir: -1 | 1): void {
    if (busy || catalog.length === 0) return;
    const i = Math.max(0, chapterIndex) + dir;
    if (i < 0 || i >= catalog.length) {
      error = dir < 0 ? '已经是第一章' : '已经是最后一章';
      return;
    }
    void openChapter(catalog[i].chapterId, book?.kind === 'comic', true);
  }

  function scrub(value: number): void {
    offset = value;
    if (currentChapter) offsets = { ...offsets, [currentChapter]: value };
  }

  /** 全局键盘：←/→ 与 PageUp/PageDown 翻章；输入控件与滑块上不抢键。 */
  function onKey(event: KeyboardEvent): void {
    const el = event.target as HTMLElement | null;
    if (el && el.closest('input, textarea, select')) return;
    if (event.key === 'ArrowLeft' || event.key === 'PageUp') { event.preventDefault(); goChapter(-1); }
    if (event.key === 'ArrowRight' || event.key === 'PageDown') { event.preventDefault(); goChapter(1); }
  }

  // 选中文字 → translate_provider。失效只留原文（degraded 时 translated==text）。
  async function translateSelection(override?: string) {
    const picked = override ?? (typeof window !== 'undefined' ? window.getSelection()?.toString().trim() : '') ?? '';
    const text = picked || 'hello';
    error = '';
    try {
      const r = await bridge.sendCommand<Translation>('translate_selection', { text, from: 'en', to: 'zh' });
      translation = r;
    } catch (e) {
      error = String(e);
    }
  }

  // 章节文本 → tts_provider（只订阅 book:text_for_read）→ 交给平台发声（SAPI / Web Speech）。
  // 文库默认走 epub-rich 渲染器：纯文本行会变成 `rich` 块而不是 `paragraph`，所以按
  // blockText 汇总所有有文字的块（跳过与章节标题重复的 heading 与图片块），不能只取 paragraph。
  async function readChapter() {
    const text =
      blocks
        .filter((b) => b.kind !== 'image')
        .map((b) => blockText(b).trim())
        .filter((s) => s && s !== chapterTitle)
        .join('。') || chapterTitle;
    error = '';
    try {
      const directive = await bridge.sendCommand<Reading>('read_chapter', { text });
      reading = directive;
      const r = await bridge.sendCommand<{
        speaking: boolean; engine: string; voice: string; rate: number; chars: number;
      }>('tts_speak', { text, rate: ttsRate, voice: ttsVoice });
      ttsPlaying = r.speaking; ttsDone = false; ttsEngine = r.engine; ttsChars = r.chars; ttsAvail = true;
      startTtsPoll();
    } catch (e) {
      error = String(e);
      ttsPlaying = false;
    }
  }

  async function stopReading() {
    try {
      await bridge.sendCommand('tts_stop', {});
    } catch (e) {
      error = String(e);
    }
    stopTtsPoll();
    ttsPlaying = false;
    ttsDone = true;
  }

  function stopTtsPoll() {
    if (ttsPoll !== null) { clearInterval(ttsPoll); ttsPoll = null; }
  }

  function startTtsPoll() {
    stopTtsPoll();
    ttsPoll = setInterval(() => {
      void (async () => {
        try {
          const s = await bridge.sendCommand<TtsStatus>('tts_status', {});
          if (!s.speaking) { stopTtsPoll(); ttsPlaying = false; ttsDone = true; }
        } catch {
          stopTtsPoll(); ttsPlaying = false;
        }
      })();
    }, 400);
  }

  async function loadTtsInfo() {
    try {
      const v = await bridge.sendCommand<{ engine: string; voices: TtsVoice[] }>('tts_voices', {});
      ttsVoices = v.voices ?? [];
      ttsEngine = v.engine;
      const s = await bridge.sendCommand<TtsStatus>('tts_status', {});
      ttsAvail = s.available !== false;
      if (s.speaking) { ttsPlaying = true; startTtsPoll(); }
    } catch {
      // 没有该命令的环境（旧壳）：按钮禁用并说明原因，不给一个点了没反应的按钮。
      ttsAvail = false;
    }
  }

  $effect(() => {
    void loadTtsInfo();
    return () => stopTtsPoll();
  });

  // 载入一次：时间轴阅读轨的定位目标优先（P3a R1），否则打开默认书籍
  // （浏览器预览与原生壳都走同一命令链）。
  let booted = false;
  $effect(() => {
    if ($readerTarget) {
      const t = takeReaderTarget();
      if (t) { booted = true; void openTarget(t); }
      return;
    }
    if (!booted) { booted = true; void openBook(); }
  });
</script>

<svelte:window onkeydown={onKey} />

<section class="reader" class:night={theme === 'night'}>
  <div class="vhead">
    <div class="v-title">
      <p class="v-eyebrow">阅读 · READER</p>
      <h3>阅读器 <small>{book ? `${book.title} · ${book.author} · ${book.chapterCount} 章` : '尚未载入书籍'} · 暖色主题独立记忆</small></h3>
    </div>
    <div class="v-hud tools">
      <button class="v-btn sm" class:on={book?.kind === 'text'} onclick={() => void openBook('text')} disabled={busy}>文本书</button>
      <button class="v-btn sm" class:on={book?.kind === 'comic'} onclick={() => void openBook('comic')} disabled={busy}>漫画</button>
      <div class="font-scale" role="group" aria-label="正文字号">
        <button class="v-btn sm" onclick={() => stepFont(-0.1)} disabled={fontScale <= 0.8} title="缩小正文（存 settings.reader.fontScale）">A−</button>
        <span class="fs-val" title="settings.reader.fontScale">{fontScale.toFixed(2)}×</span>
        <button class="v-btn sm" onclick={() => stepFont(0.1)} disabled={fontScale >= 1.6} title="放大正文（存 settings.reader.fontScale）">A+</button>
      </div>
      <button class="v-btn sm" onclick={toggleTheme} title="切换阅读底色（与播放主题互不覆盖）">
        阅读底色：{theme === 'warm' ? '暖色' : '夜间'}
      </button>
    </div>
  </div>

  {#if error}<p class="v-banner err">{error}</p>{/if}

  <div class="layout">
    <!-- 目录栏 250px：书卡封面 44×60 + 章行 30h -->
    <aside class="catalog">
      {#if book}
        <div class="bookcard">
          <div class="cover">{book.title.slice(0, 1)}</div>
          <div class="bookinfo">
            <b>{book.title}</b>
            <span>{book.author} · {book.chapterCount} 章</span>
          </div>
        </div>
      {/if}
      <div class="cat-title"><h4>目录</h4><span>{catalog.length} 章</span></div>
      <div class="chapters">
        {#each catalog as c (c.chapterId)}
          <button class="chapter" class:active={c.chapterId === currentChapter}
            onclick={() => void openChapter(c.chapterId, book?.kind === 'comic')}>
            <span class="idx">{String(c.index + 1).padStart(2, '0')}</span>
            <span class="ct">{c.title}</span>
          </button>
        {:else}
          <p class="muted">尚未载入目录。</p>
        {/each}
      </div>
    </aside>

    <!-- 正文：左右 56px 内距、标题 19px、正文 15px / 行高 2.05 / 首行缩进 2em / 两端对齐 -->
    <article class="content" bind:this={contentEl} style:--rfs={fontScale}>
      {#if chapterTitle}<h2 class="chapter-title">{chapterTitle}</h2>{/if}
      <div class="body">
        {#each blocks as b, i (i)}
          {#if b.kind === 'heading'}
            <!-- host_api 的章节块里，首个 heading 就是章节标题本身。
                 上方 h2 已经写了一次，再画一次就成了「第一章 · 初雪」重复。
                 只有正文中途的小标题（≠ 章节标题）才落到 h3。 -->
            {#if b.text && b.text !== chapterTitle}<h3 class="head">{b.text}</h3>{/if}
          {:else if b.kind === 'paragraph'}
            <p class="para" class:indent={b.indent}>{b.text}</p>
          {:else if b.kind === 'rich'}
            <p class="para indent">{#if b.nodes}{#each b.nodes as n}{#if typeof n === 'object' && n !== null}{Object.values(n as Record<string, unknown>)[0]}{/if}{/each}{/if}</p>
          {:else if b.kind === 'image'}
            <figure class="page">
              <div class="ph">图片页 · {b.src ?? ''}</div>
              <figcaption>{b.alt ?? ''}</figcaption>
            </figure>
          {/if}
        {:else}
          <p class="muted">点击左侧目录载入章节。</p>
        {/each}
      </div>
      {#if blocks.length}
        <div class="annotate">
          <!-- 批注划线底 --hl-soft + 下划 1px --hl -->
          <mark class="note">hello world</mark>
          <button onclick={() => void translateSelection('hello')}>翻译选中「hello」</button>
          <button onclick={() => void translateSelection('生僻句子')}>试一个翻不出的</button>
        </div>
      {/if}
    </article>

    <!-- 侧栏 330px：朗读卡 + AI 卡 -->
    <aside class="side">
      <div class="card">
        <div class="section-title"><h4>朗读卡</h4><span>tts_provider</span></div>
        <p class="plugin-id" title="插件 ID"><code>com.acme.tts</code></p>
        <button class="wide" onclick={() => void (ttsPlaying ? stopReading() : readChapter())}
          disabled={busy || ttsAvail === false}>
          {ttsPlaying ? '停止朗读' : '朗读本章'}
        </button>
        <div class="tts-opts">
          <label>语速
            <select bind:value={ttsRate} disabled={ttsPlaying} aria-label="朗读语速">
              <option value={0.75}>0.75×</option>
              <option value={1}>1.0×</option>
              <option value={1.25}>1.25×</option>
              <option value={1.5}>1.5×</option>
              <option value={2}>2.0×</option>
            </select>
          </label>
          <label>音色
            <select bind:value={ttsVoice} disabled={ttsPlaying} aria-label="朗读音色">
              <option value="default">系统默认</option>
              {#each ttsVoices as v (v.name)}
                <option value={v.name}>{v.name}</option>
              {/each}
            </select>
          </label>
        </div>
        {#if ttsPlaying}
          <p class="tts-state" role="status">正在朗读 · {ttsEngine === 'sapi' ? '系统语音 SAPI' : ttsEngine === 'web' ? '浏览器语音' : ttsEngine} · {ttsChars} 字 · 语速 {ttsRate}×</p>
        {:else if ttsDone}
          <p class="tts-state" role="status">朗读结束</p>
        {/if}
        {#if ttsAvail === false}
          <p class="muted">当前环境没有可用的系统语音，朗读已停用。</p>
        {/if}
        {#if reading}
          <div class="audit">
            <div><b>主题</b> {reading.topic}</div>
            <div><b>引擎</b> {reading.engine} · <b>语速</b> {reading.rate}</div>
            <div><b>音色</b> {reading.voice} · <b>队列</b> {reading.pending}</div>
          </div>
        {:else}
          <p class="muted">章节文本送 TTS，订阅 book:text_for_read。</p>
        {/if}
      </div>
      <div class="card">
        <div class="section-title"><h4>AI 卡</h4><span>translate_provider</span></div>
        <p class="plugin-id" title="插件 ID"><code>com.acme.translate</code></p>
        {#if translation}
          <div class="sel"><b>选中</b> {translation.text}</div>
          {#if translation.degraded}
            <div class="fallback">翻译失效 · 仅原文（不伪造译文）</div>
            <div class="orig">{translation.text}</div>
          {:else}
            <div class="trans">{translation.translated}</div>
            <div class="hint">hint: {translation.hint} · chain: {translation.chain.join(' → ')}</div>
          {/if}
        {:else}
          <p class="muted">在正文选中文字，或点上方批注词翻译。</p>
        {/if}
      </div>
    </aside>
  </div>

  <!-- 底栏 64px：阅读轨进度用 --warning；进度由「章序号 + 本章字数占比」算，不再写死 38% -->
  <div class="bottom">
    <button class="navch" onclick={() => goChapter(-1)} disabled={busy || chapterIndex <= 0} title="上一章（← / PageUp）">‹ 上一章</button>
    <div class="track-wrap">
      <div class="progress-track" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow={Math.round(bookPct)} aria-label="全书进度">
        <div class="progress-fill" style:width={`${bookPct.toFixed(1)}%`}></div>
      </div>
      <input
        class="scrub"
        type="range"
        min="0"
        max={Math.max(1, chapterChars)}
        step={Math.max(1, Math.round(chapterChars / 100))}
        value={offset}
        oninput={(e) => scrub(Number(e.currentTarget.value))}
        aria-label="本章阅读位置（字数偏移）"
        title="拖动调整本章阅读位置"
      />
      <span class="pos">
        {chapterTitle || '未打开'} · 全书 {bookPct.toFixed(0)}% · 本章 {chapterPct}% · 偏移 {offset} / {chapterChars} 字
      </span>
    </div>
    <span class="rnd">{rendererId || '—'}</span>
    <button class="navch" onclick={() => goChapter(1)} disabled={busy || chapterIndex < 0 || chapterIndex >= catalog.length - 1} title="下一章（→ / PageDown）">下一章 ›</button>
  </div>
</section>

<style>
  /* 阅读主题（暖色）独立于播放主题（纯黑）；--warning 是 B 主题 #D98F3E 阅读轨进度色。 */
  .reader {
    --warning: #D98F3E;
    --paper: #F6EFE3; --ink: #2B2A28; --ink-2: #6B6257; --line: #E4D9C6;
    --card: #FFFBF3; --accent: #C98F3C;
    /* 纸面色只在这一个调色板块里出现；批注高亮与强调淡底是纸面主题自己的语义，
       不再散在 .note / .chapter.active 里各写一份字面量（§8.5 同语义只留一个取值）。 */
    --accent-soft: rgba(201, 143, 60, .16);
    --hl: #E0A458;
    --hl-soft: rgba(224, 164, 88, .22);
    /* 页头是壳体的一部分（深底），纸面才是阅读主题（暖色）。早先把 --ink 写在
       根节点上，页头标题「山居笔记」就成了深字压深底——几乎看不见。 */
    margin-top: 4px; color: var(--text-1);
    font-family: 'Noto Serif SC', 'Songti SC', Georgia, serif;
    /* 整页定高：三栏各自内滚，底栏（上一章 / 进度 / 下一章）始终在屏内。
       放大字号（A+ 到 1.6×）后正文变长，旧版会把底栏顶到首屏之外。 */
    display: flex; flex-direction: column;
    height: calc(100vh - 180px);
  }
  .reader.night { --paper: #201C17; --ink: #E9DFCE; --ink-2: #A99C88; --line: #3A322A; --card: #29231C; }
  .reader .vhead { font-family: system-ui, -apple-system, 'Noto Sans SC', sans-serif; }
  .tools { gap: 6px; flex-wrap: wrap; justify-content: flex-end; }
  .tools button { font-family: system-ui, -apple-system, 'Noto Sans SC', sans-serif; }
  .font-scale { display: inline-flex; align-items: center; gap: 4px; }
  .fs-val { min-width: 42px; text-align: center; color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; }
  button:disabled { opacity: .5; cursor: not-allowed; }

  /* 三列：目录 250px / 正文 / 侧栏 330px */
  .layout { display: grid; grid-template-columns: 250px minmax(0, 1fr) 330px; gap: 16px; align-items: stretch; flex: 1; min-height: 0; }
  .catalog, .side, .content { background: var(--paper); border: 1px solid var(--line); border-radius: 12px; overflow: auto; min-height: 0; }
  .catalog, .side, .content, .bottom { color: var(--ink); }
  .catalog { padding: 14px; }
  .bookcard { display: flex; gap: 10px; align-items: center; padding-bottom: 12px; border-bottom: 1px solid var(--line); }
  .cover {
    width: 44px; height: 60px; flex: 0 0 44px; border-radius: 4px;
    display: grid; place-items: center; background: var(--accent); color: var(--text-on-accent); font-size: var(--fs-20);
  }
  .bookinfo { display: grid; gap: 4px; min-width: 0; }
  .bookinfo b { font-size: var(--fs-13); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .bookinfo span { color: var(--ink-2); font-size: var(--fs-11); }
  .cat-title, .section-title { display: flex; justify-content: space-between; align-items: center; margin: 12px 0 8px; }
  .cat-title h4, .section-title h4 { margin: 0; font-size: var(--fs-13); }
  .cat-title span, .section-title span { color: var(--ink-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; }
  /* 信息性小字（带语义色的也是文字）统一 11 档；10 档只留给装饰性 caret / kbd。 */
  .plugin-id { margin: -4px 0 8px; color: var(--ink-2); font-size: var(--fs-11); }
  .plugin-id code { font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; }
  .chapters { display: grid; gap: 2px; }
  /* 章行 30h */
  .chapter {
    display: flex; gap: 8px; align-items: center; width: 100%; height: 30px; padding: 0 8px;
    text-align: left; border: none; background: transparent; border-radius: 6px;
    color: var(--ink); font: inherit; font-size: var(--fs-12); cursor: pointer;
  }
  .chapter:hover { background: var(--card); }
  .chapter.active { background: var(--accent-soft); color: var(--accent); }
  .chapter .idx { color: var(--ink-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; }
  .chapter .ct { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  /* 正文：左右 56px 内距、标题 19px、正文 15px / 行高 2.05 / 首行缩进 2em / 两端对齐 */
  .content { padding: 22px 56px 28px; min-width: 0; }
  .chapter-title { font-size: calc(var(--fs-19) * var(--rfs, 1)); margin: 0 0 18px; }
  .body { max-width: 36em; margin: 0 auto; } /* 行宽 32–38 字 */
  .body .head { font-size: calc(var(--fs-19) * var(--rfs, 1)); margin: 0 0 14px; }
  .para { font-size: calc(var(--fs-15) * var(--rfs, 1)); line-height: 2.05; text-align: justify; text-justify: inter-ideograph; margin: 0 0 6px; }
  .para.indent { text-indent: 2em; }
  .page { margin: 14px 0; }
  .page .ph { background: var(--card); border: 1px dashed var(--line); border-radius: 8px; padding: 30px; text-align: center; color: var(--ink-2); font-size: var(--fs-12); }
  .page figcaption { color: var(--ink-2); font-size: var(--fs-11); text-align: center; margin-top: 6px; }
  .annotate { margin-top: 20px; padding-top: 14px; border-top: 1px solid var(--line); display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
  /* 批注划线底 --hl-soft + 下划 1px --hl */
  .note { background: var(--hl-soft); border-bottom: 1px solid var(--hl); padding: 1px 3px; }
  .content button, .side button {
    border: 1px solid var(--line); background: var(--card); color: var(--ink);
    border-radius: 8px; padding: 6px 11px; font: inherit; font-family: system-ui, sans-serif;
    font-size: var(--fs-12); cursor: pointer;
  }
  .side { padding: 14px; display: grid; gap: 12px; align-content: start; }
  .card { background: var(--card); border: 1px solid var(--line); border-radius: 10px; padding: 12px; }
  .tts-opts { display: grid; grid-template-columns: 1fr 1fr; gap: 6px; margin-top: 8px; }
  .tts-opts label { display: grid; gap: 3px; font-size: var(--fs-11); color: var(--ink-2); }
  .tts-opts select {
    width: 100%; min-width: 0; border: 1px solid var(--line); border-radius: 6px; background: var(--card);
    color: var(--ink); padding: 4px 6px; font: inherit; font-size: var(--fs-11);
  }
  .tts-state { margin: 8px 0 0; font-size: var(--fs-11); color: var(--accent); }
  .audit { margin-top: 10px; display: grid; gap: 4px; color: var(--ink-2); font: var(--fs-11)/1.5 ui-monospace, SFMono-Regular, Menlo, monospace; }
  .audit b { color: var(--ink); }
  .sel { font-size: var(--fs-12); margin-bottom: 8px; }
  .trans { font-size: var(--fs-16); color: var(--accent); }
  .fallback { color: var(--ink-2); font-size: var(--fs-11); }
  .orig { font-size: var(--fs-14); margin-top: 4px; }
  .hint { color: var(--ink-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; margin-top: 8px; line-height: 1.6; overflow-wrap: anywhere; }
  .muted { color: var(--ink-2); font-size: var(--fs-12); line-height: 1.7; }
  button.wide { width: 100%; }

  /* 底栏 64h；进度用 --warning */
  .bottom {
    flex: none;
    height: 64px; margin-top: 14px; padding: 0 16px; display: flex; gap: 12px; align-items: center;
    background: var(--paper); border: 1px solid var(--line); border-radius: 12px;
  }
  .track-wrap { flex: 1; min-width: 0; display: grid; gap: 3px; }
  .progress-track { height: 6px; background: var(--line); border-radius: 999px; overflow: hidden; }
  .progress-fill { height: 100%; background: var(--warning); border-radius: 999px; transition: width 140ms var(--ease); }
  .scrub { width: 100%; height: 12px; margin: 0; accent-color: var(--warning); cursor: pointer; }
  .pos, .rnd { color: var(--ink-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; white-space: nowrap; }
  .pos { overflow: hidden; text-overflow: ellipsis; }
  .rnd { flex: 0 1 auto; min-width: 0; max-width: 170px; overflow: hidden; text-overflow: ellipsis; }
  .navch {
    flex: none; padding: 5px 10px; border: 1px solid var(--line); border-radius: 8px;
    background: var(--card); color: var(--ink); font: inherit; font-family: system-ui, sans-serif;
    font-size: var(--fs-11); cursor: pointer;
  }
  .navch:hover:not(:disabled) { border-color: var(--accent); color: var(--accent); }

  /* 1120 左右的窗口主区只有 ~880：250+330 两栏会把正文压到每行十来个字。
     收窄两侧并减内距，正文恢复 20 字+/行；再窄就把正文提到最上、两侧并排。 */
  @media (max-width: 1279px) {
    .layout { grid-template-columns: 200px minmax(0, 1fr) 260px; gap: 12px; }
    .content { padding: 20px 28px 26px; }
  }
  @media (max-width: 1100px) {
    /* 窄窗：三栏改两行，整页回归自然高度由页面滚（别把三块都压成半屏高的小滚动框）。 */
    .reader { height: auto; }
    .layout { grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); flex: none; }
    .catalog, .side, .content { overflow: visible; }
    .content { grid-column: 1 / -1; order: -1; padding: 20px 24px 24px; min-height: 380px; }
  }
  @media (max-width: 760px) {
    .layout { grid-template-columns: 1fr; }
    .content { padding: 18px 18px 22px; }
  }

  /* ── 视觉打磨层：纸面层次、章节目录与纸面控件反馈 ── */
  .catalog, .side, .content, .bottom {
    box-shadow: 0 2px 10px rgba(0, 0, 0, .16);
  }
  .reader.night .catalog,
  .reader.night .side,
  .reader.night .content,
  .reader.night .bottom {
    box-shadow: 0 2px 12px rgba(0, 0, 0, .32);
  }
  .cover { box-shadow: 0 2px 6px rgba(0, 0, 0, .18); }
  .chapter, .navch, .content button, .side button {
    transition: background-color 140ms var(--ease), border-color 140ms var(--ease), color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .chapter:hover { box-shadow: inset 0 0 0 1px var(--line); }
  .chapter.active { box-shadow: inset 2px 0 0 var(--accent); }
  .content button:hover:not(:disabled), .side button:hover:not(:disabled) {
    border-color: var(--accent);
    box-shadow: 0 1px 4px rgba(0, 0, 0, .12);
  }
  .card {
    box-shadow: 0 1px 3px rgba(0, 0, 0, .07);
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .card:hover { border-color: var(--accent); }
  .chapter-title { letter-spacing: .02em; }
  .body .head { letter-spacing: .02em; }
  .para { letter-spacing: .01em; }
</style>
