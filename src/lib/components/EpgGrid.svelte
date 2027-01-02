<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { globalJump, takeGlobalJump } from '../stores/globalSearch';
  import {
    epgChannels,
    epgProgrammes,
    epgDayStart,
    epgError,
    epgLoading,
    loadEpgDay,
    importEpgXml,
    importEpgFileBase64,
    importEpgFromUrl,
    clearEpg,
    enrichEpg,
    epgHighlights,
    loadEpgHighlights,
    localMidnight,
    programmeGeometry,
    type EpgChannel,
    type EpgProgramme,
  } from '../stores/epgStore';
  import { sampleXmltv } from '../stores/epgDemo';
  import { epgAirtimeHint, matchPlaylistForChannel } from '../stores/epgMatch';
  import { switchToChannel } from '../stores/channelSwitch';
  import { channelNoOf } from '../stores/channelFold';
  import { playlistSession } from '../stores/playlistSession';
  import { settings } from '../stores/settingsStore';
  import { fileTooLargeMessage, fmtClock as fmt, readBase64, stripHostPrefix } from '../format';
  import UiIcon from './UiIcon.svelte';
  import { tooltip as tip } from '../a11y/tooltip';

  // §7 EPG 网格令牌：频道列 190、行高 62（ROW_H = 62 × 字号档位）、时间轴 40、每小时一格。
  const HOUR_W = 120;
  // 62 是「节目名 + 时间」两行按 14/11 排出来的。字号放大后两行合起来会顶破
  // 块内 48px（标题被块边裁掉半行），所以行高跟着档位长。位置全由 ROW_H 推出来
  // （top / gridHeight / 虚拟化窗口），一处改，全表对齐。
  const ROW_H_BASE = 62;   // ROW_H = 62 基准（单档）
  // 密度（P2 接线）：紧凑档把基准行高按 0.9 收紧到 56，字号档位照旧乘上去；
  // 虚拟化窗口 / gridHeight / 定位全由 ROW_H 推出，一处改全表对齐。
  const ROW_H_COMPACT = 56;
  let zoom = $derived($settings.appearance.textScale);
  let rowBase = $derived($settings.appearance.density === 'compact' ? ROW_H_COMPACT : ROW_H_BASE);
  const ROW_H = $derived(Math.round(rowBase * zoom));
  const CHANNEL_W = 190;
  const AXIS_H = 40;
  const GRID_W = 24 * HOUR_W;
  /** 横向渲染缓冲（像素）：与 30px 分桶配合，最坏情况仍有 1 个节目块的提前量。 */
  const X_BUFFER = HOUR_W / 2;
  const hours = Array.from({ length: 24 }, (_, i) => i);

  let scrollTop = $state(0);
  let viewportH = $state(420);
  let viewportW = $state(900);
  /** 横向虚拟化窗口的左边界（按 30px 分桶更新，避免每像素重算节目块）。 */
  let scrollLeftState = $state(0);
  let scrollXKey = 0;
  let rowWindowKey = '';
  /** 左侧频道栏内层：随网格 scrollTop 用 transform 同步，不让每个滚动像素都触发 Svelte 重渲染。 */
  let sidebarRowsEl: HTMLDivElement | undefined = $state();
  let selected = $state<EpgProgramme | null>(null);
  let now = $state(Date.now());
  let showImport = $state(false);
  let xmlText = $state('');
  let urlInput = $state('');
  let importing = $state(false);
  // 清空是不可撤销操作：第一次点击只展开确认条，二次显式确认才真正调 epg_clear。
  let confirmClear = $state(false);
  let clearing = $state(false);
  let fileInput: HTMLInputElement | undefined = $state();
  /** 清空确认条本体 + 打开前的焦点（关条后还给触发按钮，不落回 body）。 */
  let clearEl: HTMLDivElement | undefined = $state();
  let clearReturn: HTMLElement | null = null;
  let notice = $state('');
  let channelQuery = $state('');
  let gridEl: HTMLDivElement | undefined = $state();
  let enriching = $state(false);
  let timer: ReturnType<typeof setInterval> | undefined;
  /** 全局搜索定位计数：挂载时的 `jumpNow()` 不得覆盖刚定位的节目。 */
  let globalFocusSeq = 0;

  /** 与宿主 epg_import 的原始载荷上限同值（32 MiB）：更大的文件在读出字节前就拦住。 */
  const MAX_EPG_FILE_BYTES = 32 * 1024 * 1024;
  const EPG_FILE_ACCEPT = /\.(xml|gz)$/i;

  onMount(() => {
    void loadEpgDay().then(() => {
      if ($epgChannels.length && globalFocusSeq === 0) jumpNow();
      void loadEpgHighlights();
    });
    timer = setInterval(() => { now = Date.now(); }, 30_000);
    return () => { if (timer) clearInterval(timer); };
  });

  let byChannel = $derived.by(() => {
    const m = new Map<string, EpgProgramme[]>();
    for (const p of $epgProgrammes) {
      const arr = m.get(p.channel_id) ?? [];
      arr.push(p);
      m.set(p.channel_id, arr);
    }
    return m;
  });

  let channels = $derived($epgChannels);
  // 频道筛选：只影响「显示哪些行」，虚拟化与行号都按筛选后的列表算。
  let shownChannels = $derived.by(() => {
    const q = channelQuery.trim().toLowerCase();
    if (!q) return channels;
    return channels.filter((c) => c.name.toLowerCase().includes(q) || c.id.toLowerCase().includes(q));
  });
  // 千频道只渲染可视区 ±3 行（§7）。
  let first = $derived(Math.max(0, Math.floor(scrollTop / ROW_H) - 3));
  let last = $derived(Math.min(shownChannels.length, Math.ceil((scrollTop + viewportH) / ROW_H) + 3));
  let gridHeight = $derived(AXIS_H + shownChannels.length * ROW_H);
  let isToday = $derived(Math.abs($epgDayStart - localMidnight()) < 1000);
  let nowX = $derived(((now - $epgDayStart) / 3_600_000) * HOUR_W);

  function isCurrent(p: EpgProgramme): boolean {
    return now >= p.start_ms && now < p.stop_ms;
  }

  /** 每个频道当前正在播的节目：按 now 变更时扫一遍，代替模板里逐行 find 扫描。 */
  let currentByChannel = $derived.by(() => {
    const m = new Map<string, EpgProgramme>();
    for (const [cid, arr] of byChannel) {
      const cur = arr.find(isCurrent);
      if (cur) m.set(cid, cur);
    }
    return m;
  });

  type ProgrammeCell = { p: EpgProgramme; g: { x: number; width: number }; k: string; timeText: string };
  type EpgRowView = { ch: EpgChannel; row: number; programmes: ProgrammeCell[] };

  /** 每频道节目块的几何与时间文案只随数据/日期算一次（不随滚动重算）。 */
  let cellsByChannel = $derived.by(() => {
    const m = new Map<string, ProgrammeCell[]>();
    for (const [cid, arr] of byChannel) {
      m.set(
        cid,
        arr.map((p) => ({
          p,
          g: programmeGeometry(p, $epgDayStart, HOUR_W),
          k: key(p),
          timeText: `${fmt(p.start_ms)}–${fmt(p.stop_ms)}`,
        })),
      );
    }
    return m;
  });

  /**
   * 二维虚拟化：纵向只渲染可视行 ±3；横向只渲染当前视口 ±1 小时内的节目块。
   * 行对象按「频道:绝对行号 + 当前横向窗口」缓存：纵向滚动时未变化的行引用不变，
   * Svelte keyed each 不会重算这些行的节目块，只有新进入可视区的行做 DOM 创建。
   */
  let lastCells: Map<string, ProgrammeCell[]> | null = null;
  let lastShownChannels: EpgChannel[] | null = null;
  let lastLeft = NaN;
  let lastRight = NaN;
  let rowCache = new Map<string, EpgRowView>();
  let visibleRows = $derived.by(() => {
    const left = scrollLeftState - X_BUFFER;
    const right = scrollLeftState + viewportW + X_BUFFER;
    if (
      cellsByChannel !== lastCells ||
      shownChannels !== lastShownChannels ||
      left !== lastLeft ||
      right !== lastRight
    ) {
      rowCache = new Map();
      lastCells = cellsByChannel;
      lastShownChannels = shownChannels;
      lastLeft = left;
      lastRight = right;
    }
    const out: EpgRowView[] = [];
    for (let row = first; row < last; row++) {
      const ch = shownChannels[row];
      if (!ch) continue;
      const cacheKey = `${ch.id}:${row}`;
      let cached = rowCache.get(cacheKey);
      if (!cached) {
        const programmes: ProgrammeCell[] = [];
        for (const cell of cellsByChannel.get(ch.id) ?? []) {
          if (cell.g.x + cell.g.width >= left && cell.g.x <= right) programmes.push(cell);
        }
        cached = { ch, row, programmes };
        rowCache.set(cacheKey, cached);
      }
      out.push(cached);
    }
    return out;
  });

  let selectedKey = $derived(selected ? key(selected) : '');

  function onGridScroll(event: Event): void {
    const el = event.currentTarget as HTMLElement;
    // 左侧频道栏跟随纵向滚动：直接改 transform，不经过响应式状态。
    if (sidebarRowsEl) sidebarRowsEl.style.transform = `translateY(${-el.scrollTop}px)`;
    // 纵向只在虚拟窗口行号变化时更新状态，滚动过程不再逐像素重渲染节目块。
    const f = Math.max(0, Math.floor(el.scrollTop / ROW_H) - 3);
    const l = Math.min(shownChannels.length, Math.ceil((el.scrollTop + viewportH) / ROW_H) + 3);
    const key = `${f}:${l}`;
    if (key !== rowWindowKey) {
      rowWindowKey = key;
      scrollTop = el.scrollTop;
    }
    // 横向按 30px 分桶（X_BUFFER 远大于分桶步长，新露出列必已提前渲染）。
    const bx = Math.floor(el.scrollLeft / 30);
    if (bx !== scrollXKey) {
      scrollXKey = bx;
      scrollLeftState = el.scrollLeft;
    }
  }

  function key(p: EpgProgramme): string {
    return `${p.channel_id}:${p.start_ms}`;
  }

  /** 派生看点只挂在选中详情，不塞进 62px 节目块（阅读优先、不遮挡标题）。 */
  function highlightOf(p: EpgProgramme | null): string {
    return p ? ($epgHighlights[key(p)] ?? '') : '';
  }

  /** 候选 A：显式按钮触发，无 Key / 离线时后端只回计数，原始节目单不受影响。 */
  async function doEnrich(): Promise<void> {
    if (enriching || $epgProgrammes.length === 0) return;
    enriching = true;
    try {
      const r = await enrichEpg($epgDayStart);
      notice = r.scanned === 0
        ? '当天没有可整理的节目'
        : `AI 看点：扫描 ${r.scanned} · 新整理 ${r.fresh} · 命中缓存 ${r.cached} · 未配置/失败 ${r.unavailable + r.failed}`;
    } catch (error) {
      notice = `看点整理未完成（原始节目单不变）：${reason(error)}`;
    } finally {
      enriching = false;
    }
  }

  function listOf(channelId: string): EpgProgramme[] {
    return byChannel.get(channelId) ?? [];
  }

  /** 频道当前正在播的节目（没有则 undefined）。 */
  function currentOf(channelId: string): EpgProgramme | undefined {
    return currentByChannel.get(channelId);
  }

  /** 选中节目在所属频道里的下一个节目。 */
  function nextOf(p: EpgProgramme | null): EpgProgramme | undefined {
    if (!p) return undefined;
    const arr = listOf(p.channel_id);
    return arr[arr.findIndex((x) => x.start_ms === p.start_ms) + 1];
  }

  function durationMin(p: EpgProgramme): number {
    return Math.max(1, Math.round((p.stop_ms - p.start_ms) / 60_000));
  }

  /** 正在播节目的已播百分比（0–100）；非当前节目返回 null。 */
  function progressPct(p: EpgProgramme): number | null {
    if (!isCurrent(p)) return null;
    return Math.max(0, Math.min(100, ((now - p.start_ms) / (p.stop_ms - p.start_ms)) * 100));
  }

  /** 全局搜索定位到频道/节目：必要时清掉频道筛选，选中并滚到该节目。 */
  async function focusGlobalProgramme(j: { channelId: string; startMs?: number }): Promise<void> {
    globalFocusSeq++;
    if (channelQuery && !shownChannels.some((c) => c.id === j.channelId)) {
      channelQuery = '';
      await tick();
    }
    const arr = listOf(j.channelId);
    const p =
      (j.startMs !== undefined ? arr.find((x) => x.start_ms === j.startMs) : undefined) ??
      currentOf(j.channelId) ??
      arr[0];
    if (!p) {
      notice = '节目单中没有该频道的节目';
      return;
    }
    selected = p;
    await tick();
    scrollToProgramme(p, true);
    notice = `已定位：${p.title}`;
  }

  $effect(() => {
    if ($globalJump?.kind === 'epg') {
      const j = takeGlobalJump('epg');
      if (j) void focusGlobalProgramme(j);
    }
  });

  /** 把某个节目块滚进可视区（横向按时间、纵向按所在频道行）。 */
  function scrollToProgramme(p: EpgProgramme, center = false): void {
    if (!gridEl) return;
    const g = programmeGeometry(p, $epgDayStart, HOUR_W);
    const row = shownChannels.findIndex((c) => c.id === p.channel_id);
    const maxX = Math.max(0, GRID_W - gridEl.clientWidth);
    const wantX = center ? g.x - gridEl.clientWidth / 2 + g.width / 2 : g.x - 48;
    gridEl.scrollLeft = Math.max(0, Math.min(maxX, wantX));
    if (row >= 0) {
      const maxY = Math.max(0, gridHeight - gridEl.clientHeight);
      gridEl.scrollTop = Math.max(0, Math.min(maxY, row * ROW_H));
    }
  }

  /** 回到现在：切回今天（如不在今天）、横轴落在 now 线左侧、纵轴落到有当前节目的第一行。 */
  async function jumpNow(): Promise<void> {
    const today = localMidnight();
    if (Math.abs($epgDayStart - today) >= 1000) await loadEpgDay(today);
    if ($epgChannels.length === 0) return;
    now = Date.now();
    requestAnimationFrame(() => {
      if (!gridEl) return;
      const x = ((now - $epgDayStart) / 3_600_000) * HOUR_W;
      const maxX = Math.max(0, GRID_W - gridEl.clientWidth);
      gridEl.scrollLeft = Math.max(0, Math.min(maxX, x - 160));
      const row = shownChannels.findIndex((c) => !!currentOf(c.id));
      const maxY = Math.max(0, gridHeight - gridEl.clientHeight);
      gridEl.scrollTop = Math.max(0, Math.min(maxY, Math.max(0, row) * ROW_H));
      const cur = row >= 0 ? currentOf(shownChannels[row].id) : undefined;
      selected = cur ?? null;
      notice = cur ? `已定位到现在：${shownChannels[row].name} ·「${cur.title}」` : '当前时间没有正在播的节目';
    });
  }

  /** 同频道跳上/下一个节目（键盘 ← → 与详情按钮共用）。 */
  function stepProgramme(dir: -1 | 1): void {
    if (!selected) {
      notice = '先点一个节目，再用上一节目 / 下一节目切换';
      return;
    }
    const arr = listOf(selected.channel_id);
    const i = arr.findIndex((x) => x.start_ms === selected!.start_ms);
    const next = arr[i + dir];
    if (!next) {
      notice = dir < 0 ? '已是本频道当天第一个节目' : '已是本频道当天最后一个节目';
      return;
    }
    selected = next;
    notice = '';
    scrollToProgramme(next, true);
    // 焦点原本在节目块上（键盘/读屏）：跟着选中项走，否则焦点留在已被替换的按钮上。
    if ((document.activeElement as HTMLElement | null)?.closest('.grid-scroll')) focusProgramme(next);
  }

  /** 上下换频道行（↑↓ 单行 / PgUp.PgDn 一屏）：同一时刻在相邻行找覆盖它的节目，
      没有就取该行第一个不早于当前节目的，再没有退回该行最后一个。 */
  function stepChannel(delta: number): void {
    if (!selected) {
      notice = '先用 ← → 选一个节目，再用 ↑ ↓ 换频道行';
      return;
    }
    const cur = shownChannels.findIndex((c) => c.id === selected!.channel_id);
    const nextRow = cur + delta;
    if (cur < 0 || nextRow < 0 || nextRow >= shownChannels.length) {
      notice = delta < 0 ? '已是第一行频道' : '已是最后一行频道';
      return;
    }
    const ch = shownChannels[nextRow];
    const arr = listOf(ch.id);
    if (arr.length === 0) {
      notice = `「${ch.name}」当天没有节目`;
      return;
    }
    const same = arr.find((p) => p.start_ms <= selected!.start_ms && selected!.stop_ms <= p.stop_ms);
    const next = same ?? arr.find((p) => p.start_ms >= selected!.start_ms) ?? arr[arr.length - 1];
    selected = next;
    notice = '';
    scrollToProgramme(next, true);
    focusProgramme(next);
  }

  /** 把 DOM 焦点落到某个节目块上（等虚拟窗口把它渲染出来，下一帧再找）。
      不用属性选择器拼 pid：channel_id 来自 XMLTV，含引号/方括号时选择器会直接抛错。 */
  function focusProgramme(p: EpgProgramme): void {
    const pid = key(p);
    requestAnimationFrame(() => {
      const btns = gridEl?.querySelectorAll<HTMLButtonElement>('.programme[data-pid]');
      if (!btns) return;
      for (const btn of btns) {
        if (btn.dataset.pid === pid) {
          btn.focus({ preventScroll: true });
          return;
        }
      }
    });
  }

  function selectCurrentOf(ch: EpgChannel): void {
    const cur = currentOf(ch.id);
    if (!cur) {
      notice = `「${ch.name}」当天没有正在播出的节目`;
      return;
    }
    selected = cur;
    notice = '';
    scrollToProgramme(cur, true);
  }

  /** 全局键盘：←/→ 换节目、↑/↓ 换频道行（焦点在网格内才吃）、PgUp/PgDn 翻屏、Esc 收起详情；
      输入框与下拉里不抢键。 */
  function onKey(event: KeyboardEvent): void {
    const el = event.target as HTMLElement | null;
    if (el && el.closest('input, textarea, select')) return;
    if (event.key === 'ArrowLeft') { event.preventDefault(); stepProgramme(-1); }
    if (event.key === 'ArrowRight') { event.preventDefault(); stepProgramme(1); }
    if (event.key === 'Escape') { selected = null; notice = ''; }
    // 上下换行只在网格获得焦点时生效：否则焦点停在页头按钮上按 ↑↓ 会莫名换行并抢走滚动。
    if (!el?.closest('.grid-scroll')) return;
    if (event.key === 'ArrowUp' || event.key === 'ArrowDown' || event.key === 'PageUp' || event.key === 'PageDown') {
      event.preventDefault();
      const page = Math.max(1, Math.floor(viewportH / ROW_H) - 1);
      const step =
        event.key === 'ArrowUp' ? -1
        : event.key === 'ArrowDown' ? 1
        : event.key === 'PageUp' ? -page
        : page;
      stepChannel(step);
    }
  }

  function shiftDay(delta: number): void {
    selected = null;
    notice = '';
    void loadEpgDay($epgDayStart + delta * 86_400_000);
  }

  /** 宿主错误带 `epg_import:` / `epg_fetch:` 前缀，界面上只留原因。 */
  const reason = (error: unknown): string => stripHostPrefix(error, /^epg_(import|fetch|clear):\s*/);

  function importDone(r: { stored: number; channels: number }, how: string): void {
    notice = `${how}导入 ${r.stored} 条节目 · ${r.channels} 个频道（全量替换当前节目单）`;
    showImport = false;
    xmlText = '';
    urlInput = '';
    selected = null;
  }

  async function doImport(): Promise<void> {
    if (!xmlText.trim()) {
      notice = '请先粘贴 XMLTV 文本';
      return;
    }
    if (importing) return;
    importing = true;
    try {
      const r = await importEpgXml(xmlText);
      importDone(r, '已');
    } catch (error) {
      notice = `导入失败：${reason(error)}`;
    } finally {
      importing = false;
    }
  }

  /** 从地址导入：Windows 壳 `epg_fetch` 用 WinHTTP 下载（.xml / .xml.gz 均可）。 */
  async function doUrlImport(): Promise<void> {
    const u = urlInput.trim();
    if (!u) {
      notice = '请先填写 XMLTV 地址（http:// 或 https://）';
      return;
    }
    if (!/^https?:\/\//i.test(u)) {
      notice = '地址需以 http:// 或 https:// 开头';
      return;
    }
    if (importing) return;
    importing = true;
    try {
      const r = await importEpgFromUrl(u);
      importDone(r, '已从地址');
    } catch (error) {
      notice = `导入失败：${reason(error)}`;
    } finally {
      importing = false;
    }
  }

  async function onEpgFile(e: Event): Promise<void> {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    if (!EPG_FILE_ACCEPT.test(file.name)) {
      notice = `「${file.name}」不是 .xml / .xml.gz 文件`;
      return;
    }
    if (file.size > MAX_EPG_FILE_BYTES) {
      notice = fileTooLargeMessage(file.size, MAX_EPG_FILE_BYTES);
      return;
    }
    if (importing) return;
    importing = true;
    try {
      const base64 = await readBase64(file);
      const r = await importEpgFileBase64(base64, file.name);
      importDone(r, `已从「${file.name}」`);
    } catch (error) {
      notice = `导入失败：${reason(error)}`;
    } finally {
      importing = false;
    }
  }

  /** 清空确认条开合：打开前记住触发按钮，确认后校验焦点是否掉到 body 再还回去。 */
  async function toggleClearConfirm(): Promise<void> {
    if (confirmClear) {
      confirmClear = false;
      return;
    }
    clearReturn = (document.activeElement as HTMLElement | null) ?? null;
    confirmClear = true;
    await tick();
    // 不可撤销操作：首焦点给「取消」，避免 Enter 连拍直接清空。
    clearEl?.querySelector<HTMLButtonElement>('[data-confirm-cancel]')?.focus();
  }

  /** 确认条消失（确认 / 取消 / 清空成功）后把焦点还给触发按钮，键盘用户不会掉到 body。 */
  $effect(() => {
    if (confirmClear) return;
    const back = clearReturn;
    clearReturn = null;
    if (back?.isConnected && (document.activeElement === document.body || document.activeElement === null)) {
      back.focus();
    }
  });

  /** 二次确认后的真正清空：失败时保留确认条，便于重试或取消。 */
  async function doClear(): Promise<void> {
    if (clearing) return;
    clearing = true;
    try {
      const deleted = await clearEpg();
      notice = `已清空节目单（${deleted} 条）`;
      confirmClear = false;
      selected = null;
      showImport = false;
      channelQuery = '';
    } catch (error) {
      notice = `清空失败：${reason(error)}`;
    } finally {
      clearing = false;
    }
  }

  async function loadSample(): Promise<void> {
    if (importing) return;
    importing = true;
    try {
      const r = await importEpgXml(sampleXmltv($epgDayStart));
      notice = `示例节目单已导入 ${r.stored} 条（经 epg_import → 去重事务 → 跨零点裁剪）`;
      selected = null;
      jumpNow();
    } catch (error) {
      notice = `加载失败：${String(error)}`;
    } finally {
      importing = false;
    }
  }

  let playing = $state(false);

  /**
   * 选中节目 → 能起播的那条播放列表条目（R75）。
   *
   * 为什么不是「点了就播」：EPG 插件只解析时间与标题，**手里没有任何地址**。
   * 地址只能来自播放列表，所以起播的前提是「这个频道能在播放列表里认出来」——
   * 认法复用 R71 的 `matchPlaylistForChannel`（身份键优先、名字兜底），
   * 与首页卡片吃的是同一套判定，不另起一份比较逻辑。
   *
   * 为什么过播的节目不给播：EPG 没有回看地址，点「已过播」的节目只会播出**当前**画面，
   * 却在 UI 上标着「正在播《…》」——那是把事实说错，比不给播更糟。
   */
  let playTarget = $derived.by(() => {
    const p = selected;
    if (!p) return null;
    // 时段先判（未开始 / 在播 / 已过播三种文案由 `epgAirtimeHint` 一处决定）。
    const airtime = epgAirtimeHint(p, now);
    if (airtime) return { item: null, no: null, why: airtime };
    const items = $playlistSession?.data?.items ?? [];
    if (items.length === 0) return { item: null, no: null, why: '尚未导入播放列表：EPG 里没有地址，起播要靠播放列表' };
    const name = channels.find((c) => c.id === p.channel_id)?.name ?? '';
    const hit = matchPlaylistForChannel({ id: p.channel_id, name }, items);
    if (!hit) {
      return { item: null, no: null, why: `频道「${name || p.channel_id}」不在当前播放列表里：先给这个台补一条源` };
    }
    // R80：落点必须是「频道号」（按台折叠后的号），不是条目序号——同台多线路只占一个号。
    const no = channelNoOf(items, hit);
    return no === null
      ? { item: null, no: null, why: `频道「${name || p.channel_id}」在播放列表里定位不到频道号` }
      : { item: hit, no, why: '' };
  });

  async function playSelected(): Promise<void> {
    if (playing) return;
    const t = playTarget;
    if (!selected || !t?.item || t.no === null) {
      if (t?.why) notice = t.why;
      return;
    }
    playing = true;
    notice = '';
    try {
      // 与遥控频道号走同一条落点：在播 → 原地 `player_cmd load`；未在播 → 默认形态 `play_open`。
      // 不另写一套起播，免得「从节目单起播」和「按频道号起播」两边行为各自演化。
      const r = await switchToChannel(t.no);
      notice = r.ok
        ? `正在播放「${r.title}」${r.how === 'external' ? '（外置播放器）' : ''}`
        : `起播失败：${r.message}`;
    } catch (e) {
      notice = `起播失败：${String((e as Error)?.message ?? e)}`;
    } finally {
      playing = false;
    }
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="epg">
  <div class="vhead">
    <div class="v-title">
      <p class="v-eyebrow">节目单 · GUIDE</p>
      <h3>EPG 节目单 <small>com.acme.epg-xmltv · {shownChannels.length}/{channels.length} 频道 · {$epgProgrammes.length} 个节目{#if $epgLoading}<span role="status"> · 载入中</span>{/if}</small></h3>
    </div>
    <div class="v-hud tools">
      <div class="day-nav">
        <button class="v-btn sm" onclick={() => shiftDay(-1)}><UiIcon name="chevron-left" size={14} /> 前一天</button>
        <span class="date" aria-live="polite">{new Date($epgDayStart).toLocaleDateString('zh-CN', { month: 'long', day: 'numeric', weekday: 'short' })}</span>
        <button class="v-btn sm" onclick={() => shiftDay(1)}>后一天 <UiIcon name="chevron-right" size={14} /></button>
        <button class="v-btn sm" onclick={() => { selected = null; notice = ''; void loadEpgDay(localMidnight()); }}>今天</button>
        <button class="v-btn sm" onclick={() => void jumpNow()}>回到现在</button>
      </div>
      <button class="v-btn sm" class:on={showImport} aria-expanded={showImport} onclick={() => (showImport = !showImport)}>导入 XMLTV</button>
      <button
        class="v-btn sm danger"
        disabled={channels.length === 0 || clearing}
        aria-expanded={confirmClear}
        onclick={() => void toggleClearConfirm()}
      >清空节目单</button>
    </div>
  </div>

  {#if confirmClear}
    <div class="v-banner err clear-confirm" role="alertdialog" aria-label="确认清空节目单" bind:this={clearEl}>
      <span>将删除全部 {channels.length} 个频道 / {$epgProgrammes.length} 条节目，且不可撤销。</span>
      <button class="v-btn sm primary" disabled={clearing} onclick={() => void doClear()}>确认清空</button>
      <button class="v-btn sm" data-confirm-cancel disabled={clearing} onclick={() => (confirmClear = false)}>取消</button>
    </div>
  {/if}

  {#if channels.length > 0}
    <div class="v-toolbar epg-bar">
      <div class="search-box v-field">
        <svg viewBox="0 0 24 24" width="14" height="14" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round">
          <circle cx="10.5" cy="10.5" r="6" /><path d="M15 15l4.5 4.5" />
        </svg>
        <input placeholder="筛选频道 / 频道 id" bind:value={channelQuery} aria-label="筛选频道" />
        {#if channelQuery}<button class="qclear" onclick={() => (channelQuery = '')} aria-label="清除频道筛选" use:tip={{ text: '清除频道筛选', placement: 'bottom' }}><UiIcon name="close" size={12} /></button>{/if}
      </div>
      <button
        class="v-btn sm"
        disabled={enriching || $epgProgrammes.length === 0}
        onclick={() => void doEnrich()}
        use:tip={{ text: '用已配置的 AI 端点整理当天节目看点（只读派生，不写回节目单）', placement: 'bottom' }}
      >{enriching ? '整理中…' : 'AI 看点'}</button>
      <span class="hint">点频道名跳到该频道正在播的节目 · ← → 换节目 · Esc 收起详情</span>
    </div>
  {/if}

  {#if showImport}
    <div class="import-panel">
      <div class="import-url">
        <input
          class="url-input v-input mono"
          type="url"
          placeholder="XMLTV 地址，例如 http://epg.51zmt.top:8000/e1.xml.gz（支持 .xml / .xml.gz）"
          aria-label="XMLTV 地址"
          bind:value={urlInput}
          onkeydown={(e) => { if (e.key === 'Enter') { e.preventDefault(); void doUrlImport(); } }}
        />
        <button class="v-btn primary" disabled={importing} onclick={() => void doUrlImport()}>从地址导入</button>
        <button class="v-btn" disabled={importing} onclick={() => fileInput?.click()}>选择文件…</button>
        <input
          class="file-hidden"
          type="file"
          accept=".xml,.gz,application/xml,application/gzip"
          bind:this={fileInput}
          onchange={onEpgFile}
          aria-label="选择 XMLTV 文件"
        />
      </div>
      <div class="import-paste">
        <textarea class="v-input area mono" bind:value={xmlText} placeholder="或粘贴 XMLTV &lt;tv&gt;…&lt;/tv&gt; 文本（全量替换当前节目单）" aria-label="XMLTV 文本"></textarea>
        <div class="import-actions">
          <button class="v-btn" disabled={importing} onclick={() => void doImport()}>粘贴导入</button>
          <button class="v-btn" onclick={() => (showImport = false)}>取消</button>
        </div>
      </div>
      <p class="import-hint">
        三种来源都全量替换当前节目单。地址导入走系统网络栈（跟随跳转、走系统代理）；.xml.gz 自动解压；文本 UTF-8 优先、GB18030 兜底{importing ? ' · 正在导入…' : ''}。
      </p>
    </div>
  {/if}

  {#if $epgError}<div class="v-banner err">{$epgError}</div>{/if}
  {#if notice}<div class="v-banner ok">{notice}</div>{/if}

  {#if channels.length === 0 && !$epgLoading && !$epgError}
    <div class="v-empty lg">
      <div class="v-empty-ico" aria-hidden="true">
        <svg viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">
          <rect x="3" y="5" width="18" height="16" rx="2" /><path d="M3 10h18M8 3v4M16 3v4" />
        </svg>
      </div>
      <strong class="v-empty-title">尚无 EPG 数据</strong>
      <span class="v-empty-sub">原生壳未加载节目单。可从地址或本地 .xml / .xml.gz 导入 XMLTV，或加载内置示例走通导入链路。</span>
      <div class="v-empty-ops">
        <button class="v-btn" onclick={() => (showImport = true)}>导入 XMLTV</button>
        <button class="v-btn primary" disabled={importing} onclick={() => void loadSample()}>加载示例节目单</button>
      </div>
    </div>
  {:else if $epgLoading && channels.length === 0}
    <div class="v-empty lg"><span role="status">正在载入节目单…</span></div>
  {:else if shownChannels.length === 0}
    <!-- 筛选后无结果：整块换成空态卡，不保留一张 0 行的空网格（否则卡被挤到视口外） -->
    <div class="v-empty lg">
      <strong class="v-empty-title">没有匹配「{channelQuery}」的频道</strong>
      <span class="v-empty-sub">换个关键词，或者清掉筛选看全部 {channels.length} 个频道。</span>
      <div class="v-empty-ops"><button class="v-btn" onclick={() => (channelQuery = '')}>清除筛选</button></div>
    </div>
  {:else}
    <div class="epg-body">
      <div class="sidebar" style="width:{CHANNEL_W}px">
        <div class="side-axis" style="height:{AXIS_H}px">频道{shownChannels.length !== channels.length ? ` · 筛出 ${shownChannels.length}` : ''}</div>
        <div class="sidebar-rows" bind:this={sidebarRowsEl}>
          {#each visibleRows as rowData (rowData.ch.id)}
            {@const ch = rowData.ch}
            {@const cur = currentByChannel.get(ch.id)}
            <button
              class="channel v-row"
              class:active={selected?.channel_id === ch.id}
              style="top:{AXIS_H + rowData.row * ROW_H}px; height:{ROW_H}px"
              title={cur ? `${ch.name} · 正在播：${cur.title}` : `${ch.name} · 点一下看正在播的节目`}
              onclick={() => selectCurrentOf(ch)}
            >
              <span class="ch-name">{ch.name}</span>
              {#if cur}<span class="ch-now">{cur.title} · {fmt(cur.start_ms)}–{fmt(cur.stop_ms)}</span>{/if}
            </button>
          {/each}
        </div>
      </div>

      <!-- 可滚动网格：容器需要可聚焦才能接收键盘导航（←→/↑↓/PgUp/PgDn），role+aria-label 已给语义。 -->
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div
        class="grid-scroll"
        role="region"
        aria-label="节目单网格：← → 换节目，↑ ↓ 换频道行，PgUp / PgDn 翻屏"
        tabindex="0"
        bind:this={gridEl}
        onscroll={onGridScroll}
        bind:clientHeight={viewportH}
        bind:clientWidth={viewportW}
      >
        <div class="grid-inner" style="width:{GRID_W}px; height:{gridHeight}px">
          <div class="axis" style="width:{GRID_W}px; height:{AXIS_H}px">
            {#each hours as h}
              <div class="hour" style="left:{h * HOUR_W}px; width:{HOUR_W}px">{String(h).padStart(2, '0')}:00</div>
            {/each}
          </div>

          {#each visibleRows as rowData (rowData.ch.id)}
            {#each rowData.programmes as cell (cell.k)}
              <button
                class="programme"
                data-pid={cell.k}
                class:current={isCurrent(cell.p)}
                class:focused={selected !== null && cell.k === selectedKey}
                style="left:{cell.g.x}px; width:{cell.g.width}px; top:{AXIS_H + rowData.row * ROW_H + 7}px; height:{ROW_H - 14}px"
                onclick={() => (selected = cell.p)}
                title="{cell.p.title} {cell.timeText}"
              >
                <span class="p-title">{cell.p.title}</span>
                <span class="p-time">{cell.timeText}</span>
                {#if cell.p.continues_next}<span class="arrow" aria-hidden="true">›</span>{/if}
                {#if cell.p.continues_prev}<span class="arrow pre" aria-hidden="true">‹</span>{/if}
              </button>
            {/each}
          {/each}

          {#if isToday && nowX >= 0 && nowX <= GRID_W}
            <!-- 「现在」线只画当前虚拟窗口那段：整表 1.2 万像素高的竖线在滚动时要整段参与绘制，
                 而实际可见的只有几百像素。圆点仍固定在时间轴下方（内容坐标），行为与之前一致。 -->
            <div class="now-line" style="left:{nowX}px; top:{AXIS_H + first * ROW_H}px; height:{(last - first) * ROW_H}px"></div>
            <span class="now-dot" style="left:{nowX - 3.5}px; top:{AXIS_H - 4}px" aria-hidden="true"></span>
          {/if}
        </div>
      </div>

    </div>

    {#if selected}
      {@const up = progressPct(selected)}
      {@const nxt = nextOf(selected)}
      <div class="detail" role="dialog" aria-label="节目详情">
        <div class="detail-text">
          <strong>{selected.title}</strong>
          <span>
            {fmt(selected.start_ms)} – {fmt(selected.stop_ms)} · {durationMin(selected)} 分钟
            · {channels.find((c) => c.id === selected!.channel_id)?.name ?? selected.channel_id}
            {selected.continues_next ? ' · 跨零点续播' : ''}
          </span>
          {#if highlightOf(selected)}
            <span class="d-highlight" title="AI 派生看点（只读，不写回节目单）">看点 · {highlightOf(selected)}</span>
          {/if}
          {#if up !== null}
            <div class="d-progress" aria-label="已播进度">
              <div class="bar"><i style="width:{up.toFixed(1)}%"></i></div>
              <em>正在播 · 已播 {Math.round(up)}% · 还剩 {Math.max(1, Math.round((selected.stop_ms - now) / 60_000))} 分钟</em>
            </div>
          {/if}
          {#if nxt}
            <span class="d-next">接下来 {fmt(nxt.start_ms)} 「{nxt.title}」 · {durationMin(nxt)} 分钟</span>
          {:else if !selected.continues_next}
            <span class="d-next">本频道当天节目到此结束</span>
          {/if}
          {#if playTarget && !playTarget.item}
            <span class="d-play-why">{playTarget.why}</span>
          {/if}
        </div>
        <div class="detail-acts">
          <button class="v-btn sm" onclick={() => stepProgramme(-1)} use:tip={{ text: '同频道上一个节目', key: '←', placement: 'top' }}><UiIcon name="chevron-left" size={14} /> 上一节目</button>
          <button class="v-btn sm" onclick={() => stepProgramme(1)} use:tip={{ text: '同频道下一个节目', key: '→', placement: 'top' }}>下一节目 <UiIcon name="chevron-right" size={14} /></button>
          <button
            class="v-btn sm primary"
            onclick={() => void playSelected()}
            disabled={!playTarget?.item || playing}
            use:tip={{ text: playTarget?.item ? '切到该频道播放（在播则原地切台）' : 'EPG 没有回看地址，只有正在播的节目能起播', placement: 'top' }}
          >{playing ? '起播中…' : '播放该台'}</button>
        </div>
      </div>
    {/if}
  {/if}
</div>

<style>
  /* 颜色全部走 shell.css 语义令牌——早先这里整套写死深色 hex，
     切到 B 柔光 / C 浅色时节目单仍是黑底，和壳体的两套语言对不上。 */
  .epg { max-width: 1120px; }
  .tools { gap: 8px; flex-wrap: wrap; }
  /* 工具条里的「清空节目单」是低频危险操作：常态描边红字、悬停才实底，
     不能吃 shell 的 .v-btn.danger 实底（实底会把红字压在红底上变成一块无字红砖）。 */
  .v-btn.danger:not(:disabled) { background: transparent; color: var(--err-fg); border-color: var(--err-fg); }
  .v-btn.danger:not(:disabled):hover { background: var(--danger); border-color: var(--danger); color: var(--text-on-accent); }
  .clear-confirm { display: flex; align-items: center; gap: 8px; margin-bottom: 10px; }
  .clear-confirm span { flex: 1; min-width: 0; }
  .day-nav { display: inline-flex; align-items: center; gap: 4px; }
  .date {
    min-width: 108px; padding: 0 4px; text-align: center;
    color: var(--text-1); font-size: var(--fs-12); white-space: nowrap;
  }
  .epg-bar { gap: 8px; align-items: center; }
  /* 筛选框走 shell 的 .v-field（容器描边 + 焦点环），这里只留宽度。 */
  .search-box { width: 220px; }
  .qclear {
    flex: none; display: grid; place-items: center; width: 18px; height: 18px; padding: 0; border: 0; border-radius: 50%;
    background: var(--chip-bg); color: var(--text-2); font: inherit; font-size: var(--fs-12);
    line-height: 1; cursor: pointer;
  }
  .qclear:hover { background: var(--surface-3); color: var(--text-1); }
  .hint { color: var(--text-2); font-size: var(--fs-11); margin-left: auto; }

  .import-panel {
    display: flex; flex-direction: column; gap: 8px; margin-bottom: 10px; padding: 10px 12px;
    border: 1px solid var(--card-border); border-radius: 12px; background: var(--card-bg);
  }
  .import-url { display: flex; gap: 8px; align-items: center; }
  /* 地址框/粘贴框走 shell 的 .v-input（.mono / .area），这里只留弹性布局。 */
  .url-input { flex: 1 1 auto; min-width: 0; }
  .file-hidden { position: absolute; width: 1px; height: 1px; opacity: 0; pointer-events: none; }
  .import-paste { display: flex; gap: 10px; }
  .import-panel textarea { flex: 1; min-width: 0; }
  .import-actions { display: flex; flex-direction: column; gap: 6px; flex: none; }
  .import-hint { margin: 0; color: var(--text-2); font-size: var(--fs-11); line-height: 1.6; }

  /* 空态卡与图标/标题/说明/操作行全部走 shell.css 的 .v-empty 家族，这里不再本地定义。 */

  .epg-body {
    position: relative;
    display: flex;
    align-items: stretch;
    border: 1px solid var(--card-border);
    border-radius: 12px;
    background: var(--bg-base);
    overflow: hidden;
  }
  .sidebar {
    flex: 0 0 auto;
    position: relative;
    height: max(260px, calc(100vh - 424px));
    background: var(--bg-app);
    border-right: 1px solid var(--divider);
    overflow: hidden;
  }
  .sidebar-rows { position: absolute; inset: 0; will-change: transform; }
  .side-axis {
    position: relative; z-index: 3;
    display: flex; align-items: center; padding-left: 12px;
    background: var(--bg-app);
    color: var(--text-2); font-size: var(--fs-11);
    border-bottom: 1px solid var(--divider);
  }
  .channel {
    position: absolute; left: 0; right: 0;
    display: flex; flex-direction: column; justify-content: center; gap: 2px;
    padding: 0 10px 0 12px; width: 100%;
    border: 0; border-bottom: 1px solid var(--divider); background: transparent;
    color: var(--text-2); font: inherit; text-align: left; cursor: pointer;
    white-space: nowrap; overflow: hidden;
  }
  /* 行派选中态走 shell 的 .v-row；这里只保留「选中/悬停时字色提亮」这一层。 */
  .channel:hover { color: var(--text-1); }
  .channel.active { color: var(--text-1); }
  .ch-name { font-size: var(--fs-12); overflow: hidden; text-overflow: ellipsis; }
  .ch-now { font-size: var(--fs-11); color: var(--text-2); overflow: hidden; text-overflow: ellipsis; }

  .grid-scroll {
    flex: 1 1 auto;
    height: max(260px, calc(100vh - 424px));
    overflow: auto;
    position: relative;
    min-width: 0;
  }
  .grid-inner { position: relative; will-change: transform; }
  .axis {
    position: sticky; top: 0; z-index: 5;
    background: var(--bg-app);
    border-bottom: 1px solid var(--divider);
  }
  .hour {
    position: absolute; top: 0; height: 100%;
    display: flex; align-items: center; padding-left: 8px;
    color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace;
    border-left: 1px solid var(--divider);
  }
  .programme {
    position: absolute; z-index: 2;
    display: flex; flex-direction: column; justify-content: center; gap: 2px;
    padding: 0 9px;
    border: 1px solid transparent; border-radius: 8px;
    background: var(--chip-bg); color: var(--text-1);
    text-align: left; overflow: hidden; cursor: pointer;
    font: inherit;
    transition: border-color 140ms var(--ease), background-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .programme:hover { border-color: var(--card-border-strong); background: var(--surface-3); }
  /* 「正在播」不再占一圈 accent 边（与焦点环打架，一屏看着全是框）：软底 + 左侧 3px 竖条，
     边让位给 .focused 的 2px 焦点环。 */
  .programme.current { background: var(--accent-soft); border-color: transparent; color: var(--text-1); font-weight: 600; box-shadow: inset 3px 0 0 var(--accent); }
  .programme.focused { outline: 2px solid var(--accent); outline-offset: 1px; z-index: 4; }
  .p-title { font-size: var(--fs-12); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .p-time { font-size: var(--fs-11); color: var(--text-2); white-space: nowrap; font-variant-numeric: tabular-nums; }
  .programme.current .p-time { color: var(--text-2); }
  .arrow { position: absolute; right: 3px; top: 50%; transform: translateY(-50%); color: var(--text-2); font-size: var(--fs-15); line-height: 1; }
  .arrow.pre { left: 3px; right: auto; }
  .now-line { position: absolute; width: 2px; margin-left: -1px; background: var(--accent); z-index: 4; pointer-events: none; }
  .now-dot { position: absolute; width: 7px; height: 7px; border-radius: 50%; background: var(--accent); z-index: 4; pointer-events: none; }

  .detail {
    display: flex; align-items: center; justify-content: space-between; gap: 12px;
    margin-top: 10px; padding: 9px 14px;
    background: var(--card-bg); border: 1px solid var(--card-border); border-radius: 12px;
  }
  .detail-text { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .detail strong { font-size: var(--fs-12); font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .detail span { font-size: var(--fs-11); color: var(--text-2); font-variant-numeric: tabular-nums; }
  .detail .d-next { color: var(--text-2); }
  .detail .d-highlight { color: var(--accent); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .d-progress { display: grid; gap: 4px; margin: 4px 0 2px; width: min(420px, 100%); }
  .d-progress .bar { height: 6px; border-radius: 999px; background: var(--surface-3); overflow: hidden; }
  .d-progress .bar i { display: block; height: 100%; border-radius: 999px; background: var(--accent); }
  .d-progress em { font-style: normal; font-size: var(--fs-11); color: var(--text-2); white-space: nowrap; }
  .detail:has(.d-progress) { align-items: flex-start; }
  .detail-acts { display: flex; gap: 6px; flex: none; flex-wrap: wrap; justify-content: flex-end; }
  /* 「为什么不能播」写在详情里而不是只挂 tooltip：置灰按钮的 tooltip 在多数环境下不可达。 */
  .d-play-why { color: var(--muted-fg); font-size: 12px; }

  @media (max-width: 860px) {
    .hint { margin-left: 0; flex-basis: 100%; }
    .epg-bar { flex-wrap: wrap; }
  }
  @media (max-width: 760px) {
    .import-panel { flex-direction: column; }
    .import-url, .import-paste { flex-direction: column; align-items: stretch; }
    .import-actions { flex-direction: row; }
    .sidebar { width: 120px !important; }
    .search-box { width: 100%; }
  }
  /* 触控形态（≤1279 平板 / ≤767 手机）：清空键用透明命中层扩到 44/48（视觉仍是 18 圆点，不撑破 30 高的搜索框）。 */
  @media (max-width: 1279px) {
    .qclear { position: relative; }
    .qclear::after { content: ''; position: absolute; left: 50%; top: 50%; width: var(--ctl-h); height: var(--ctl-h); transform: translate(-50%, -50%); }
  }

  /* ── 视觉打磨层：节目单容器深度、频道选中态与表单反馈 ── */
  .epg-body, .import-panel, .detail, .v-empty {
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
  }
  :global([data-theme="C"]) .epg-body,
  :global([data-theme="C"]) .import-panel,
  :global([data-theme="C"]) .detail,
  :global([data-theme="C"]) .v-empty { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  /* 输入框的 hover / focus 反馈由 shell 的 .v-input / .v-field 统一给出。 */
  .channel {
    transition: background-color 140ms var(--ease), color 140ms var(--ease), border-color 140ms var(--ease);
  }
  .channel.active {
    background: linear-gradient(90deg, var(--accent-soft) 0%, var(--surface-2) 72%);
  }
  .channel.active:hover {
    background: linear-gradient(90deg, var(--accent-soft) 0%, var(--surface-2) 72%);
  }
  .qclear, .import-panel .v-btn, .detail .v-btn {
    transition: background-color 140ms var(--ease), border-color 140ms var(--ease), color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .programme {
    transition: border-color 140ms var(--ease), background-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .programme:hover { box-shadow: 0 2px 6px rgba(0, 0, 0, .18); }
  .programme.focused { box-shadow: 0 0 0 4px var(--accent-soft); }
  .programme.current.focused { box-shadow: inset 3px 0 0 var(--accent), 0 0 0 4px var(--accent-soft); }
  :global([data-theme="C"]) .programme:hover { box-shadow: 0 2px 6px rgba(11, 18, 32, .10); }
  .now-dot { box-shadow: 0 0 0 2px var(--accent-soft); }
  .d-progress .bar i { transition: width 200ms var(--ease); }
</style>
