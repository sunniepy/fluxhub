<script lang="ts">
  /**
   * 播放列表（S5 · 三区工作台，设计定稿 2026-12-16）。
   *
   * 数据全部来自宿主命令 `m3u_import`（`shell/playlist.rs`）：这里不算条目、不做分组，
   * 只负责「路径/拖入 → 列表 → 选中 → 播放」。解析、编码判定与上限只有后端一份实现。
   *
   * 界面分四块：
   * - 页头 + 提示条（驱动停用预告 / 截断警告 / 起播提示）；
   * - 无源态：拖放区 + 路径输入 + 最近导入（同一条内联错误条承接解析失败与解析器停用）；
   * - 有源态：左侧分组栏（≤1 组收起吃满）＋ 工具条 ＋ 虚拟滚动两行式列表 ＋ 定高详情条；
   * - 窄屏退让：768–1023 分组收进下拉、行高 56；<768 行高 60、选中行原地展开、无底部详情条。
   *
   * 播放走各壳自己的 `play_open`。失败分三类（定稿）：
   * - `play_open` 被拒（如播放驱动停用）→ 只写全局 `playbackDenied` 提示条，卡片内静默；
   * - 起播后失败（外置窗口 `player:error`）→ 卡片内非模态错误条（重试 / 复制地址 / ✕）；
   * - `m3u_import` 被拒（M3U 解析器停用）→ 导入区内联错误条 + 去启用 / 重试。
   *
   * 队列：内置形态起播时按「当前完整筛选结果」写 `playQueue`；外置清空队列；
   * 清空列表 / 换源 / 导入新列表都同步清队列与「上次」会话态。
   */
  import { onMount, tick } from 'svelte';
  import { get } from 'svelte/store';
  import { bridge } from '../bridge';
  import { bridgeStore } from '../stores/bridgeStore';
  import { pluginStore, scanPlugins } from '../stores/pluginStore';
  import { settings, setSettings } from '../stores/settingsStore';
  import { playerMode, setPlayerMode, type PlayMode } from '../stores/playerMode';
  import { cancelVoiceForPlayback } from '../stores/remote';
  import { setPlayerContext } from '../stores/playerContext';
  import { watchKindForUrl } from '../stores/watchStore';
  import { denyPlayback, clearPlaybackDenied } from '../stores/playbackDenied';
  import { setPlayQueue, clearPlayQueue } from '../stores/playQueue';
  import { favorites, toggleFavorite } from '../stores/favoritesStore';
  import UiIcon from './UiIcon.svelte';
  import { tooltip as tip } from '../a11y/tooltip';
  import { fileTooLargeMessage, readBase64 } from '../format';
  import DownloadPanel from './DownloadPanel.svelte';
  import {
    lastPlayed,
    setLastPlayed,
    clearLastPlayed,
    playlistSession,
    rememberPlaylist,
    clearPlaylistSession,
    type PlaylistImportResult,
  } from '../stores/playlistSession';
  import {
    baseName,
    buildPlaylistView,
    createHighlighter,
    isHiddenRecentPath,
    itemInitial,
    splitPath,
    splitTerms,
    SORT_LABELS,
    titleIsUrl,
    visibleWindow,
    type PlaylistGroup,
    type PlaylistItem,
    type PlaylistSort,
  } from '../stores/playlistModel';

  let { onGoPlugins = () => {} }: { onGoPlugins?: () => void } = $props();

  type Item = PlaylistItem;
  type Group = PlaylistGroup;
  type ImportResult = PlaylistImportResult;

  const RECENTS_MAX = 5;
  /** 起播超过这个时间仍未返回才出慢提示（正常源 1~3 秒就出画，不制造噪音）。 */
  const PLAY_SLOW_MS = 3000;
  /** 与 shell/playlist.rs 的 MAX_BYTES 同值：超大文件在读取成 base64 之前就拦住。 */
  const MAX_IMPORT_BYTES = 16 * 1024 * 1024;
  const SORT_OPTIONS: PlaylistSort[] = ['original', 'name', 'group'];
  const ACCEPT = /\.(m3u8?|M3U8?)$/;

  // 组件会随内置播放页的打开而卸载（App 的 `{#if player}` 整屏切走）：列表与工作态
  // 从模块级会话快照恢复，mpv 退出回来不丢；没有快照才是空态。
  const restored = get(playlistSession);
  let path = $state(restored?.path ?? '');
  let loading = $state(false);
  let loadingSlow = $state(false);
  let error = $state('');
  let errorTitle = $state('');
  /** 本地媒体目录扫描（com.acme.local-file）：独立输入框，不污染 m3u 的 path。 */
  let localPath = $state('');
  /** 有列表时「直链下载」以抽屉形式展开在列表上方（无列表时面板常驻导入卡里）。 */
  let dlOpen = $state(false);
  // 列表导入后整份替换、绝不原地改条目：raw 免去对最多 5000 条 × 多字段的深层代理，
  // 也避免筛选取值把每条每个字段都登记成响应式依赖。
  let data = $state.raw<ImportResult | null>(restored?.data ?? null);
  let queryInput = $state(restored?.query ?? '');
  let queryApplied = $state(restored?.query ?? '');
  let composing = false;
  let group = $state<string | null>(restored?.group ?? null);
  let sortBy = $state<PlaylistSort>(restored?.sortBy ?? 'original');
  let selectedIndex = $state<number | null>(restored?.selectedIndex ?? null);
  // 用户主动取消选中（点列表空白处）：此时不再自动落回第一条，直到筛选 / 选中发生变化。
  let deselected = $state(restored?.deselected ?? false);
  let notice = $state('');
  let playing = $state<number | null>(null);
  /** 起播请求序号：取消/被顶替后晚到的 `play_open` 结果不再改界面。 */
  let playSeq = 0;
  /** 等待超过 PLAY_SLOW_MS 仍在起播：给慢提示与取消入口（开中继时最长约 30 秒）。 */
  let playSlow = $state(false);
  let playRelay = $state(false);
  // logo 加载失败（源站挂了 / 防盗链）的行回退成首字，而不是留一个空方块。
  let logoFailed = $state<Record<number, boolean>>({});
  let playError = $state<{ title: string; url: string; reason: string } | null>(null);
  let copiedUrl = $state('');
  let copyTimer: ReturnType<typeof setTimeout> | null = null;

  let sortOpen = $state(false);
  let outputOpen = $state(false);
  let groupOpen = $state(false);
  let clearConfirm = $state(false);
  /* 视图说明：页头轻量面板，导入规格与播放口径集中放这里，不占页面行高。 */
  let showHelp = $state(false);
  function onHelpKey(e: KeyboardEvent): void {
    if (e.key === 'Escape' && showHelp) showHelp = false;
  }
  let playMode = $state<PlayMode>(get(playerMode));
  let rememberDefault = $state(false);

  let dragging = $state(false);
  let searchInput = $state<HTMLInputElement | null>(null);
  let rowsEl = $state<HTMLDivElement | null>(null);
  let fileInput = $state<HTMLInputElement | null>(null);

  let scrollTop = $state(0);
  let viewportH = $state(480);
  let rowH = $state(52);
  let phone = $state(false);

  type Attempt =
    | { kind: 'path'; path: string }
    | { kind: 'file'; file: File };
  let lastAttempt = $state.raw<Attempt | null>(null);
  // 慢提示横幅要显示正在起播的标题：模板读取，必须是响应式状态。
  let lastRequest = $state<{ title: string; url: string } | null>(null);
  let importSeq = 0;

  // ── 派生视图 ──────────────────────────────────────────────
  const hasGroups = $derived((data?.groups.length ?? 0) > 1);
  const view = $derived(
    data
      ? buildPlaylistView(data.items, data.groups, group, queryApplied, sortBy)
      : { visible: [] as Item[], allHits: 0, groups: [] },
  );
  const visible = $derived(view.visible);
  const terms = $derived(splitTerms(queryApplied));
  // 正则只按「当前搜索词」编译一次；渲染每行每个字段都复用它。
  const highlight = $derived(createHighlighter(terms));
  const groupsShown = $derived(view.groups);
  const total = $derived(data?.count ?? 0);
  const selected = $derived(
    selectedIndex === null ? null : visible.find((i) => i.index === selectedIndex) ?? null,
  );
  const selectedPos = $derived(selected ? visible.indexOf(selected) + 1 : 0);
  const win = $derived(visibleWindow(visible.length, scrollTop, viewportH, rowH, 6));
  const rendered = $derived(visible.slice(win.start, win.end));
  /** roving tabindex 的不动点：选中行可 Tab 进入；选中行滚出虚拟窗口时用窗口首行兜底。 */
  const rowTabStop = $derived(
    rendered.some((v) => v.index === selectedIndex) ? selectedIndex : (rendered[0]?.index ?? -1),
  );
  const hitLabel = $derived(
    queryApplied.trim()
      ? `命中 ${visible.length}/${total}`
      : group !== null
        ? `组内 ${visible.length}`
        : `命中 ${visible.length}/${total}`,
  );
  const groupAllCount = $derived(queryApplied.trim() ? view.allHits : total);
  const currentGroupName = $derived(group ?? '全部');
  const driverOff = $derived($pluginStore.some((p) => p.playDriver && !p.enabled));
  const recents = $derived($settings.playlist.recents);

  // 工作台快照同步到会话 store：清空 / 换源 / 导入失败统一在这里落成 null。
  $effect(() => {
    const cur = data;
    if (!cur) {
      clearPlaylistSession();
      return;
    }
    rememberPlaylist({
      data: cur,
      path,
      group,
      sortBy,
      query: queryApplied,
      selectedIndex,
      deselected,
    });
  });

  // 选中项永远落在当前可见结果里：筛选/排序/搜索后原选中消失就落到第一条；
  // 0 命中或用户点了列表空白处时为「未选中」（详情条只显示 #—）。
  $effect(() => {
    if (!data) {
      if (selectedIndex !== null) selectedIndex = null;
      return;
    }
    if (visible.length === 0) {
      if (selectedIndex !== null) selectedIndex = null;
      return;
    }
    if (selectedIndex !== null && visible.some((i) => i.index === selectedIndex)) return;
    if (deselected) return;
    selectedIndex = visible[0].index;
  });

  function measure(): void {
    if (!rowsEl) return;
    const h = rowsEl.clientHeight;
    if (h > 0) viewportH = h;
    const sample =
      rowsEl.querySelector<HTMLElement>('.row:not(.on)') ?? rowsEl.querySelector<HTMLElement>('.row');
    if (sample) {
      const rh = sample.getBoundingClientRect().height;
      if (rh > 0) rowH = rh;
    }
  }

  $effect(() => {
    // 数据、筛选、排序或字号变化后重新按首行实测高度
    void data;
    void queryApplied;
    void group;
    void sortBy;
    void visible.length;
    void hasGroups;
    void $settings.appearance.textScale;
    void tick().then(measure);
  });

  $effect(() => {
    const el = rowsEl;
    if (!el) return;
    viewportH = el.clientHeight || viewportH;
    const ro = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(() => measure()) : null;
    ro?.observe(el);
    return () => ro?.disconnect();
  });

  onMount(() => {
    if ($bridgeStore.ready && get(pluginStore).length === 0) void scanPlugins();
    const mq = window.matchMedia('(max-width: 767px)');
    phone = mq.matches;
    const onMq = (e: MediaQueryListEvent) => {
      phone = e.matches;
      void tick().then(measure);
    };
    mq.addEventListener('change', onMq);
    const offEvent = bridge.onNativeEvent((event) => {
      if (event.topic !== 'player:error') return;
      const req = lastRequest;
      if (!req || playMode !== 'external' || !data) return;
      const msg = String((event.payload as { message?: unknown })?.message ?? '播放出错');
      playError = {
        title: req.title,
        url: req.url,
        reason: `地址不可达 ${req.url}${msg ? ` · ${msg}` : ''}`,
      };
    });
    const onKey = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement | null;
      const typing = !!el?.closest('input, textarea, select, [contenteditable="true"]');
      if (e.key === 'Escape') {
        if (sortOpen || outputOpen || groupOpen) {
          sortOpen = outputOpen = groupOpen = false;
          return;
        }
        if (clearConfirm) {
          clearConfirm = false;
          return;
        }
        if (playError) {
          playError = null;
          return;
        }
        if (playing !== null) {
          cancelPlay();
          return;
        }
        if (loading) {
          cancelImport();
          return;
        }
      } else if (e.key === '/' && data && !typing) {
        e.preventDefault();
        sortOpen = outputOpen = groupOpen = false;
        clearConfirm = false;
        searchInput?.focus();
      }
    };
    const onResize = () => measure();
    window.addEventListener('keydown', onKey);
    window.addEventListener('resize', onResize);
    return () => {
      mq.removeEventListener('change', onMq);
      offEvent();
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('resize', onResize);
      if (copyTimer) clearTimeout(copyTimer);
    };
  });

  function onWindowClick(e: MouseEvent): void {
    const el = e.target as Element | null;
    if (!el?.closest('.menu-wrap')) {
      sortOpen = false;
      outputOpen = false;
      groupOpen = false;
    }
    if (!el?.closest('.confirm-wrap')) clearConfirm = false;
  }

  // ── 列表筛选 / 分组 / 排序 ──────────────────────────────
  function resetScroll(): void {
    scrollTop = 0;
    if (rowsEl) rowsEl.scrollTop = 0;
  }

  function setGroup(name: string | null): void {
    group = name;
    groupOpen = false;
    deselected = false;
    resetScroll();
  }

  function setSort(next: PlaylistSort): void {
    sortBy = next;
    sortOpen = false;
    deselected = false;
    resetScroll();
  }

  /** 工具条三个菜单互斥；打开任一菜单也收起清空确认框。 */
  function toggleMenu(name: 'sort' | 'output' | 'group'): void {
    const cur = name === 'sort' ? sortOpen : name === 'output' ? outputOpen : groupOpen;
    sortOpen = name === 'sort' && !cur;
    outputOpen = name === 'output' && !cur;
    groupOpen = name === 'group' && !cur;
    clearConfirm = false;
  }

  function onQueryInput(e: Event): void {
    const v = (e.currentTarget as HTMLInputElement).value;
    queryInput = v;
    if (!composing) {
      queryApplied = v;
      deselected = false;
      resetScroll();
    }
  }

  function onCompositionStart(): void {
    composing = true;
  }

  function onCompositionEnd(e: CompositionEvent): void {
    composing = false;
    const v = (e.currentTarget as HTMLInputElement).value;
    queryInput = v;
    queryApplied = v;
    deselected = false;
    resetScroll();
  }

  function clearSearch(): void {
    queryInput = '';
    queryApplied = '';
    deselected = false;
    resetScroll();
    searchInput?.focus();
  }

  /** 搜索框按 ↓：进入列表并选中第一条命中（focus 稿）。 */
  async function enterRows(): Promise<void> {
    if (!visible.length) return;
    deselected = false;
    resetScroll();
    selectedIndex = visible[0].index;
    await tick();
    rowsEl?.querySelector<HTMLElement>('.row')?.focus();
  }

  function onRowsScroll(e: Event): void {
    const next = (e.currentTarget as HTMLElement).scrollTop;
    // 可见窗口只取决于「首个可见行号」= floor(scrollTop / rowH)：行内像素滚动不触发重算。
    const step = rowH > 0 ? rowH : 1;
    if (Math.floor(next / step) === Math.floor(scrollTop / step)) return;
    scrollTop = next;
  }

  // ── 导入 ──────────────────────────────────────────────────
  function normalizeReason(raw: string): string {
    return raw.replace(/^m3u_import:\s*/, '').trim() || raw;
  }

  function clearTransient(): void {
    error = '';
    errorTitle = '';
    notice = '';
    playError = null;
  }

  function applyResult(result: ImportResult): void {
    data = result;
    logoFailed = {};
    group = null;
    queryInput = '';
    queryApplied = '';
    sortBy = 'original';
    selectedIndex = result.items[0]?.index ?? null;
    deselected = false;
    clearTransient();
    clearPlayQueue();
    clearLastPlayed();
    resetScroll();
  }

  function remember(p: string): void {
    // 隐藏目录（仓库测试临时目录 `.tap-verify` 等）不进「最近导入」——它们不属于用户内容源。
    if (isHiddenRecentPath(p)) return;
    const cur = get(settings).playlist.recents;
    const next = [p, ...cur.filter((r) => r !== p)].slice(0, RECENTS_MAX);
    setSettings({ playlist: { recents: next } });
  }

  /** 移除一条「最近导入」（行尾 ✕）。 */
  function removeRecent(p: string): void {
    const cur = get(settings).playlist.recents;
    if (!cur.includes(p)) return;
    setSettings({ playlist: { recents: cur.filter((r) => r !== p) } });
  }

  /** 清空「最近导入」记录（不动当前已加载的列表）。 */
  function clearRecents(): void {
    if (get(settings).playlist.recents.length === 0) return;
    setSettings({ playlist: { recents: [] } });
  }

  /** 路径已不存在（文件被移动/删除）的导入失败：惰性把它从最近记录里剔掉。 */
  function looksLikeMissingFile(reason: string): boolean {
    return /no such file|os error 2\b|找不到(指定的)?文件|cannot find the file|系统找不到/i.test(reason);
  }

  function startSlowTimer(seq: number): ReturnType<typeof setTimeout> {
    return setTimeout(() => {
      if (seq === importSeq) loadingSlow = true;
    }, 3000);
  }

  async function importList(target = path): Promise<void> {
    const p = target.trim();
    if (!p) {
      errorTitle = '无法导入';
      error = '请先填播放列表路径（例如 ~/直播源.m3u）';
      return;
    }
    path = p;
    const seq = ++importSeq;
    loading = true;
    loadingSlow = false;
    error = '';
    errorTitle = '';
    notice = '';
    playError = null;
    const slow = startSlowTimer(seq);
    try {
      const result = await bridge.sendCommand<ImportResult>('m3u_import', { path: p });
      if (seq !== importSeq) return;
      applyResult(result);
      remember(p);
      lastAttempt = { kind: 'path', path: p };
    } catch (e) {
      if (seq !== importSeq) return;
      data = null;
      errorTitle = `无法导入 ${baseName(p)}`;
      error = normalizeReason(String((e as Error)?.message ?? e));
      lastAttempt = { kind: 'path', path: p };
      // 最近导入里的旧路径若已被移走/删除，这次失败后自动从记录里剔除，不再反复点空。
      if (looksLikeMissingFile(error)) removeRecent(p);
    } finally {
      clearTimeout(slow);
      if (seq === importSeq) {
        loading = false;
        loadingSlow = false;
      }
    }
  }

  /** 扫描本地媒体目录（com.acme.local-file）→ 结果与 m3u 导入同形，直接走同一个工作台。 */
  async function scanLocalDir(): Promise<void> {
    const p = localPath.trim();
    if (!p) {
      errorTitle = '无法扫描';
      error = '请先填本地媒体目录路径（例如 D:////Movies）';
      return;
    }
    const seq = ++importSeq;
    loading = true;
    loadingSlow = false;
    error = '';
    errorTitle = '';
    notice = '';
    playError = null;
    const slow = startSlowTimer(seq);
    try {
      const result = await bridge.sendCommand<ImportResult>('local_scan', { path: p });
      if (seq !== importSeq) return;
      applyResult(result);
      if (result.truncated) notice = '目录条目超过上限，已截断：缩小扫描目录或减少层级后再试。';
      lastAttempt = null;
    } catch (e) {
      if (seq !== importSeq) return;
      data = null;
      errorTitle = `无法扫描 ${baseName(p)}`;
      error = normalizeReason(String((e as Error)?.message ?? e));
      lastAttempt = null;
    } finally {
      clearTimeout(slow);
      if (seq === importSeq) {
        loading = false;
        loadingSlow = false;
      }
    }
  }

  /**
   * 下载完成「入库」（com.acme.download-direct → com.acme.local-file）：
   * `local_scan` 单文件分支与目录扫描同形；已有列表时按 url 去重追加，不冲掉当前工作台。
   */
  async function importDownloadedFile(filePath: string): Promise<void> {
    const p = filePath.trim();
    if (!p) throw new Error('缺少已完成文件的保存路径');
    const result = await bridge.sendCommand<ImportResult>('local_scan', { path: p });
    const incoming = result.items ?? [];
    if (!incoming.length) throw new Error('文件不在播放列表支持的类型内');
    if (!data) {
      applyResult(result);
      notice = `已入库：${incoming[0].title}`;
      return;
    }
    const seen = new Set(data.items.map((it) => it.url));
    const fresh = incoming.filter((it) => !seen.has(it.url));
    if (!fresh.length) {
      notice = `列表里已有：${incoming[0].title}`;
      return;
    }
    const items: PlaylistItem[] = [
      ...data.items,
      ...fresh.map((it, k) => ({ ...it, index: data.items.length + k })),
    ];
    const counts = new Map<string, number>();
    for (const it of items) counts.set(it.group, (counts.get(it.group) ?? 0) + 1);
    const groups = [...counts.entries()]
      .map(([name, count]) => ({ name, count }))
      .sort((a, b) => b.count - a.count || a.name.localeCompare(b.name));
    data = { ...data, items, count: items.length, total: items.length, groups };
    selectedIndex = data.items.length - 1;
    deselected = false;
    notice = `已入库：${fresh.map((it) => it.title).join('、')}（共 ${items.length} 条）`;
  }

  // ── 拖拽 / 选文件导入 ─────────────────────────────────────
  // File → base64（format.readBase64）→ 后端 base64 分支解码 → playlist::from_bytes，
  // 编码判定/上限全部复用后端唯一实现。

  async function importFile(file: File): Promise<void> {
    if (!ACCEPT.test(file.name)) {
      errorTitle = '无法导入';
      error = `「${file.name}」不是 .m3u / .m3u8 文件`;
      return;
    }
    // 与后端 from_bytes 同一口径（向下取整的 MiB 文案）：16 MiB 以上不读进内存。
    if (file.size > MAX_IMPORT_BYTES) {
      errorTitle = `无法导入 ${file.name}`;
      error = fileTooLargeMessage(file.size, MAX_IMPORT_BYTES);
      return;
    }
    const seq = ++importSeq;
    loading = true;
    loadingSlow = false;
    error = '';
    errorTitle = '';
    notice = '';
    playError = null;
    const slow = startSlowTimer(seq);
    try {
      const base64 = await readBase64(file);
      if (seq !== importSeq) return;
      const result = await bridge.sendCommand<ImportResult>('m3u_import', {
        base64,
        fileName: file.name,
      });
      if (seq !== importSeq) return;
      applyResult(result);
      // 拖拽/选文件不写进「最近」（没有可复用的路径），只把文件名显示在路径位。
      path = file.name;
      lastAttempt = { kind: 'file', file };
    } catch (e) {
      if (seq !== importSeq) return;
      data = null;
      errorTitle = `无法导入 ${file.name}`;
      error = normalizeReason(String((e as Error)?.message ?? e));
      lastAttempt = { kind: 'file', file };
    } finally {
      clearTimeout(slow);
      if (seq === importSeq) {
        loading = false;
        loadingSlow = false;
      }
    }
  }

  function onFilePick(e: Event): void {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (file) void importFile(file);
    input.value = '';
  }

  function onDragOver(e: DragEvent): void {
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = 'copy';
    dragging = true;
  }

  function onDragLeave(): void {
    dragging = false;
  }

  async function onDrop(e: DragEvent): Promise<void> {
    e.preventDefault();
    dragging = false;
    const file = e.dataTransfer?.files?.[0];
    if (file) await importFile(file);
  }

  function retryImport(): void {
    const a = lastAttempt;
    if (!a) return;
    if (a.kind === 'path') void importList(a.path);
    else void importFile(a.file);
  }

  function cancelImport(): void {
    importSeq++;
    loading = false;
    loadingSlow = false;
  }

  // ── 播放 / 复制 ───────────────────────────────────────────
  async function play(item: Item): Promise<void> {
    // 一次只允许一个在途起播：开中继时最长可等 ~30 秒，等待中再点别的条目会并发发
    // 第二个 play_open（宿主先把前一个顶掉/报已在播放），界面看起来像点了没反应或乱跳。
    if (playing !== null) return;
    const seq = ++playSeq;
    playing = item.index;
    playSlow = false;
    notice = '';
    playError = null;
    lastRequest = { title: item.title, url: item.url };
    const embedded = playMode === 'embedded';
    // FFmpeg 本地中继开关来自设置；只对网络地址有实际作用，宿主侧按 http(s) 判定。
    const relay = get(settings).playback.relay;
    // 只有内置形态 + 开关开 + http(s) 地址才可能走中继（与宿主 `should_relay` 同口径）。
    playRelay = embedded && relay && /^https?:\/\//i.test(item.url);
    const slow = setTimeout(() => {
      if (seq === playSeq) playSlow = true;
    }, PLAY_SLOW_MS);
    try {
      // X1′：m3u 直播/点播混排，按扩展名判型（视频扩展名 → 'vod'，其余 'unknown' 不猜）。
      // 只在内置形态写上下文（外置不挂播放页）；写 url 前先于 play_open，App 收到 player:opened 后浅合并保留 watch。
      if (embedded) {
        setPlayerContext({ title: item.title, url: item.url, startMs: 0, watch: watchKindForUrl(item.url) });
      }
      // P0-A：点播起播前先取消在听的语音（本地作废 + 壳侧 cancel）；壳侧 play_open 也兜底。
      await cancelVoiceForPlayback();
      await bridge.sendCommand('play_open', { path: item.url, title: item.title, embedded, relay });
      if (seq !== playSeq) return; // 等待中已被取消/被顶替：晚到的成功不再改界面
      clearPlaybackDenied();
      setLastPlayed(item.url, item.title);
      if (embedded) {
        // 当前筛选（分组 + 搜索 + 排序）后的完整结果入队；不是可见窗口。
        const list = visible;
        const items = list.map((v) => ({ title: v.title, url: v.url }));
        const pos = Math.max(0, list.findIndex((v) => v.index === item.index));
        setPlayQueue(items, pos);
      } else {
        clearPlayQueue();
        notice = `已请求起播：${item.title}（独立播放窗口，失败原因见宿主日志）`;
      }
    } catch (e) {
      if (seq !== playSeq) return; // 我们主动取消的等待：宿主回来的「起播已取消」不必报错
      const reason = String((e as Error)?.message ?? e);
      // 被拒（如驱动停用）：只写全局提示条，卡片内静默、文案照抄宿主。
      denyPlayback(reason);
    } finally {
      clearTimeout(slow);
      if (seq === playSeq) {
        playing = null;
        playSlow = false;
        playRelay = false;
      }
    }
  }

  /** 取消等待中的起播：本地先解锁并让晚到的结果失效，再请宿主在下一个检查点中止
   *  （宿主侧只递增取消令牌、不取播放器锁，所以立即返回；中继 ffmpeg/视频子窗口由它自己收）。 */
  function cancelPlay(): void {
    if (playing === null) return;
    playSeq++;
    playing = null;
    playSlow = false;
    playRelay = false;
    void bridge.sendCommand('play_cancel').catch(() => {});
  }

  function playSelected(): void {
    if (selected) void play(selected);
  }

  function retryPlayError(): void {
    const pe = playError;
    if (!pe || !data) return;
    const item = visible.find((i) => i.url === pe.url) ?? data.items.find((i) => i.url === pe.url);
    playError = null;
    if (item) void play(item);
  }

  async function writeClipboard(text: string): Promise<boolean> {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      try {
        const ta = document.createElement('textarea');
        ta.value = text;
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        document.body.appendChild(ta);
        ta.select();
        const ok = document.execCommand('copy');
        ta.remove();
        return ok;
      } catch {
        return false;
      }
    }
  }

  async function copyUrl(url: string): Promise<void> {
    const ok = await writeClipboard(url);
    if (!ok) return;
    copiedUrl = url;
    if (copyTimer) clearTimeout(copyTimer);
    copyTimer = setTimeout(() => {
      if (copiedUrl === url) copiedUrl = '';
    }, 1600);
  }

  // ── 列表操作 / 菜单 ───────────────────────────────────────
  function clearList(): void {
    data = null;
    logoFailed = {};
    group = null;
    sortBy = 'original';
    selectedIndex = null;
    deselected = false;
    queryInput = '';
    queryApplied = '';
    clearConfirm = false;
    clearTransient();
    clearPlayQueue();
    clearLastPlayed();
    resetScroll();
  }

  function changeSource(): void {
    data = null;
    logoFailed = {};
    group = null;
    sortBy = 'original';
    selectedIndex = null;
    deselected = false;
    queryInput = '';
    queryApplied = '';
    clearTransient();
    clearPlayQueue();
    clearLastPlayed();
    resetScroll();
  }

  function choosePlayMode(mode: PlayMode): void {
    playMode = mode;
    if (rememberDefault) setPlayerMode(mode);
  }

  function toggleRememberDefault(): void {
    rememberDefault = !rememberDefault;
    if (rememberDefault) setPlayerMode(playMode);
  }

  function selectItem(item: Item): void {
    deselected = false;
    selectedIndex = item.index;
  }

  /** 点列表空白处取消选中（详情条回到「#—」）；筛选 / 搜索 / 排序后才重新自动选中。 */
  function deselect(): void {
    if (selectedIndex === null) return;
    deselected = true;
    selectedIndex = null;
  }

  function onRowsClick(e: MouseEvent): void {
    const el = e.target as Element | null;
    if (!el?.closest('.row')) deselect();
  }

  function onRowDblClick(e: MouseEvent, item: Item): void {
    // 双击落在行内按钮上时不要顺手起播（例如双击「复制地址」）。
    if ((e.target as Element | null)?.closest('button')) return;
    void play(item);
  }

  function onRowKey(e: KeyboardEvent, item: Item): void {
    if (e.target !== e.currentTarget) return;
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      selectItem(item);
      return;
    }
    // U3：虚拟列表键盘导航——↑↓ 逐行、PgUp/PgDn 翻屏、Home/End 到两端；
    // 选中即移动（不另立光标），并把目标行滚进渲染窗再落焦点。
    const keys = ['ArrowDown', 'ArrowUp', 'PageDown', 'PageUp', 'Home', 'End'];
    if (!keys.includes(e.key)) return;
    e.preventDefault();
    const pos = visible.findIndex((v) => v.index === item.index);
    if (pos < 0 || visible.length === 0) return;
    const page = Math.max(1, Math.floor(viewportH / (rowH || 1)) - 1);
    const delta =
      e.key === 'ArrowDown' ? 1 : e.key === 'ArrowUp' ? -1 : e.key === 'PageDown' ? page : e.key === 'PageUp' ? -page : 0;
    const nextPos =
      e.key === 'Home' ? 0 : e.key === 'End' ? visible.length - 1 : Math.max(0, Math.min(visible.length - 1, pos + delta));
    const next = visible[nextPos];
    if (!next || next.index === selectedIndex) return;
    deselected = false;
    selectedIndex = next.index;
    void focusRow(next.index, nextPos);
  }

  /** 滚到目标行（改 scrollTop 触发虚拟窗口重算）后把焦点落到该行。 */
  async function focusRow(rowIndex: number, pos: number): Promise<void> {
    if (!rowsEl) return;
    const top = pos * rowH;
    const bottom = top + rowH;
    if (top < rowsEl.scrollTop) rowsEl.scrollTop = top;
    else if (bottom > rowsEl.scrollTop + rowsEl.clientHeight) rowsEl.scrollTop = bottom - rowsEl.clientHeight;
    await tick();
    await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    rowsEl?.querySelector<HTMLElement>(`.row[data-row="${rowIndex}"]`)?.focus({ preventScroll: true });
  }

  function onPlayBtnKey(e: KeyboardEvent): void {
    e.stopPropagation();
  }
</script>

<svelte:window onclick={onWindowClick} onkeydown={onHelpKey} />

<section class="playlist">
  <div class="vhead playlist-head">
    <div class="v-title">
      <h3>播放列表</h3>
      <p class="v-sub">导入本地播放列表或媒体目录，选台播放</p>
    </div>
    <div class="v-hud playlist-hud">
      {#if data}
        <span class="v-pill" class:warn={data.truncated}
          title={`${data.path} · ${data.encoding} · ${data.truncated ? `共 ${data.total} 条，已截断` : '未截断'}`}>
          {data.count} 条
        </span>
        {#if data.preview}<span class="v-pill warn">浏览器预览 · 演示数据</span>{/if}
        <button class="v-btn sm" onclick={() => (dlOpen = !dlOpen)} aria-expanded={dlOpen}>直链下载</button>
        <button class="v-btn sm" onclick={changeSource}>换源</button>
        <div class="menu-wrap confirm-wrap">
          <button class="v-btn sm ghost" onclick={() => { clearConfirm = !clearConfirm; sortOpen = outputOpen = groupOpen = false; }}>清空列表</button>
          {#if clearConfirm}
            <div class="confirm" role="alertdialog" aria-label="清空列表确认">
              <b>清空当前列表？</b>
              <p>移除 {data.count} 条频道与当前播放队列；源文件不受影响，可随时重新导入。</p>
              <div class="acts">
                <button class="v-btn sm ghost" onclick={() => (clearConfirm = false)}>取消 <kbd>Esc</kbd></button>
                <button class="v-btn sm btn-danger" onclick={clearList}>清空</button>
              </div>
            </div>
          {/if}
        </div>
      {:else if !$bridgeStore.ready}
        <span class="v-pill warn">HostBridge 未连接</span>
      {/if}
      <button class="v-btn sm playlist-help" aria-expanded={showHelp} aria-controls="playlist-help" onclick={() => (showHelp = !showHelp)}>说明</button>
    </div>
    {#if showHelp}
      <div class="info-backdrop" onclick={() => (showHelp = false)} role="presentation"></div>
      <div class="playlist-help-panel" id="playlist-help" role="dialog" aria-label="播放列表说明">
        <header class="info-head">
          <div><strong>使用播放列表</strong><span>导入、筛选与播放</span></div>
          <button class="help-x" onclick={() => (showHelp = false)} aria-label="关闭说明">×</button>
        </header>
        <p>导入本地 .m3u / .m3u8 文件或扫描媒体目录后，按分组、搜索与排序选台；全程本地解析，不上传。</p>
        <dl>
          <dt>本地导入</dt><dd>拖入或粘贴路径；支持 ~ 开头，UTF-8 直读、GBK 转码，上限 16 MiB / 5000 条。</dd>
          <dt>媒体目录</dt><dd>填入本地目录递归扫描视频/音频（深度 4、上限 5000 条），由本地文件源插件提供。</dd>
          <dt>播放形态</dt><dd>内置在主窗口视频区播放，当前筛选组成为播放队列；外置另开独立原生窗口，关窗即停。</dd>
          <dt>直链下载</dt><dd>需要时展开下载面板，下载后可导入为播放列表。</dd>
          <dt>快捷键</dt><dd>/ 搜索、Esc 清空搜索或取消起播、方向键与 Enter 操作列表。</dd>
        </dl>
        <div class="info-acts"><button class="v-btn sm" onclick={() => (showHelp = false)}>知道了</button></div>
      </div>
    {/if}
  </div>

  {#if driverOff || (data && (data.truncated || data.warning)) || notice || (playing !== null && playSlow)}
    <div class="notices">
      {#if playing !== null && playSlow}
        <div class="banner warn col" role="status">
          <span class="msg">
            <b>正在起播{lastRequest?.title ? `：${lastRequest.title}` : ''}…</b>
            <span>
              {playRelay
                ? '源响应较慢：正在建立本地中继（最长约 30 秒，失败会自动回退直连）。'
                : '源响应较慢，正在等待播放器就绪。'}
              可点「取消」或按 Esc 停止本次起播。
            </span>
          </span>
          <div class="bacts">
            <button class="v-btn sm ghost" onclick={cancelPlay}>取消</button>
          </div>
        </div>
      {/if}
      {#if driverOff}
        <div class="prewarn" role="status">
          <span class="mark" aria-hidden="true">!</span>
          <span class="t">播放驱动已停用，起播会失败</span>
          <button class="go" onclick={onGoPlugins}>去启用</button>
        </div>
      {/if}
      {#if data?.truncated}
        <div class="banner warn">
          <span class="msg">
            <b>文件共 {data.total} 条，已导入前 {data.count} 条</b>
            <span>超出上限的部分未导入；已导入条目仍可搜索与播放</span>
          </span>
        </div>
      {/if}
      {#if data?.warning}
        <div class="banner warn">
          <span class="msg"><span title={data.warning}>{data.warning}</span></span>
        </div>
      {/if}
      {#if notice}
        <div class="banner ok">{notice}</div>
      {/if}
    </div>
  {/if}

  {#if !data}
    <div class="import-card" aria-busy={loading}>
      {#if loading}
        <div class="sk-head">
          <b>正在解析…</b>
          <span>{path ? baseName(path) : '拖入的文件'}</span>
        </div>
        <div class="skeleton" aria-hidden="true">
          {#each Array(4) as _, i}
            <div class="skrow" class:last={i === 3}>
              <span class="sk a"></span><span class="sk b"></span>
              <span class="c"><i class="sk"></i><i class="sk"></i></span>
              <span class="sk d"></span>
            </div>
          {/each}
        </div>
        {#if loadingSlow}
          <div class="delay">
            <b>正在解析订阅…</b>
            <span>超过 3 秒仍在解析，可取消这次导入</span>
            <button class="link" onclick={cancelImport}>取消</button>
          </div>
        {/if}
      {:else}
        <div
          class="drop"
          class:dragging
          role="button"
          tabindex="0"
          aria-label="拖放或点击选择播放列表文件导入"
          ondragover={onDragOver}
          ondragleave={onDragLeave}
          ondrop={(e) => void onDrop(e)}
          onclick={() => fileInput?.click()}
          onkeydown={(e) => {
            if (e.key === 'Enter' || e.key === ' ') {
              e.preventDefault();
              fileInput?.click();
            }
          }}
        >
          <span class="ico" aria-hidden="true">
            <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round">
              <path d="M8 6h12M8 12h12M8 18h12" />
              <circle cx="4" cy="6" r="1.3" fill="currentColor" stroke="none" />
              <circle cx="4" cy="12" r="1.3" fill="currentColor" stroke="none" />
              <circle cx="4" cy="18" r="1.3" fill="currentColor" stroke="none" />
            </svg>
          </span>
          <b>{dragging ? '松开即可导入' : '还没有内容源，导入本地播放列表或选择文件'}</b>
          <span class="sub">拖入文件，或点击选择</span>
        </div>

        <input
          bind:this={fileInput}
          class="file-in"
          type="file"
          accept=".m3u,.m3u8,audio/x-mpegurl,application/vnd.apple.mpegurl"
          tabindex="-1"
          aria-hidden="true"
          onchange={onFilePick}
        />

        <div class="pathrow">
          <input
            class="path"
            bind:value={path}
            placeholder="粘贴播放列表路径…"
            spellcheck="false"
            aria-label="播放列表文件路径"
            onkeydown={(e) => {
              if (e.key === 'Enter') void importList();
            }}
          />
          <button class="v-btn sm primary import-btn" onclick={() => void importList()} disabled={loading || !$bridgeStore.ready}>
            导入
          </button>
        </div>

        <div class="pathrow localrow">
          <input
            class="path"
            bind:value={localPath}
            placeholder="或填本地媒体目录…"
            spellcheck="false"
            aria-label="本地媒体目录路径"
            onkeydown={(e) => {
              if (e.key === 'Enter') void scanLocalDir();
            }}
          />
          <button class="v-btn sm local-btn" onclick={() => void scanLocalDir()} disabled={loading || !$bridgeStore.ready}
            title="由「本地文件源」（com.acme.local-file）递归扫描目录（深度 4、上限 5000 条）">扫描目录</button>
        </div>

        <DownloadPanel onImport={importDownloadedFile} />

        {#if error}
          <div class="banner err col" role="alert">
            <span class="msg">
              <b>{errorTitle || '无法导入'}</b>
              <span>{error}</span>
            </span>
            <div class="bacts">
              {#if error.includes('解析器已停用')}
                <button class="v-btn sm primary" onclick={onGoPlugins}>去启用</button>
              {/if}
              {#if lastAttempt}
                <button class="v-btn sm ghost" onclick={retryImport}>重试</button>
              {/if}
            </div>
          </div>
        {/if}

        {#if recents.length > 0}
          <div class="recent">
            <div class="recent-head">
              <span class="recent-lbl">最近导入（点击重新导入）</span>
              <button class="recent-clear focus-corner" onclick={clearRecents} title="清空最近导入记录">清空记录</button>
            </div>
            {#each recents as r (r)}
              {@const parts = splitPath(r)}
              <div class="ritem-row">
                <button class="ritem" title={r} onclick={() => void importList(r)}>
                  <span class="rtext">
                    <span class="rname">{parts.name}</span>
                    {#if parts.dir}<span class="rdir">{parts.dir}</span>{/if}
                  </span>
                  <span class="rgo">导入</span>
                </button>
                <button
                  class="rremove focus-corner"
                  onclick={() => removeRecent(r)}
                  title="移除这条记录"
                  aria-label={`移除最近导入：${parts.name}`}
                ><UiIcon name="close" size={12} /></button>
              </div>
            {/each}
          </div>
        {/if}
      {/if}
    </div>
  {:else}
    {#if playError}
      <div class="banner err stage-banner" role="status">
        <span class="ico" aria-hidden="true">!</span>
        <div class="msg">
          <b>无法播放：{playError.title}</b>
          <span title={playError.reason}>{playError.reason}</span>
        </div>
        <div class="bacts">
          <button class="v-btn sm ghost" onclick={retryPlayError}>重试</button>
          <button
            class="v-btn sm ghost"
            class:btn-ok={copiedUrl === playError.url}
            aria-live="polite"
            onclick={() => void copyUrl(playError.url)}
          >{copiedUrl === playError.url ? '已复制 ✓' : '复制地址'}</button>
          <button class="bx" aria-label="关闭错误提示" use:tip={{ text: '关闭', key: 'Esc', placement: 'top' }} onclick={() => (playError = null)}><UiIcon name="close" size={12} /></button>
        </div>
      </div>
    {/if}

    {#if dlOpen}
      <div class="dl-drawer"><DownloadPanel onImport={importDownloadedFile} /></div>
    {/if}

    <div class="bench" class:noside={!hasGroups}>
      {#if hasGroups}
        <aside class="side">
          <p class="side-lbl">分组</p>
          <div class="glist">
            <button class="grp" class:on={group === null} onclick={() => setGroup(null)}>
              <span>全部</span><span class="n">{groupAllCount}</span>
            </button>
            {#each groupsShown as g (g.name)}
              <button
                class="grp"
                class:on={group === g.name}
                class:zero={g.zero}
                title={`${g.name} · ${queryApplied.trim() ? `${g.hits} 条命中` : `${g.hits} 条`}`}
                onclick={() => setGroup(g.name)}
              >
                <span>{g.name}</span><span class="n">{g.hits}</span>
              </button>
            {/each}
          </div>
          <div class="src">
            <b title={data.path}>{baseName(data.path)}</b>
            <details class="src-meta">
              <summary>{data.count} 条 · {data.truncated ? `共 ${data.total}（已截断）` : '未截断'}</summary>
              <span>编码 {data.encoding} · {data.path}</span>
            </details>
          </div>
        </aside>
      {/if}

      <div class="stage">
        <div class="tbar">
          <div class="sbox">
            <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true">
              <circle cx="10.5" cy="10.5" r="6" /><path d="M15 15l4.5 4.5" />
            </svg>
            <input
              bind:this={searchInput}
              type="search"
              class="q"
              value={queryInput}
              placeholder="搜索频道 / 分组 / 地址"
              spellcheck="false"
              aria-label="搜索频道"
              oninput={onQueryInput}
              oncompositionstart={onCompositionStart}
              oncompositionend={onCompositionEnd}
              onkeydown={(e) => {
                if (e.key === 'Escape') {
                  e.stopPropagation();
                  if (queryInput) clearSearch();
                  else e.currentTarget.blur();
                } else if (e.key === 'ArrowDown') {
                  e.preventDefault();
                  void enterRows();
                }
              }}
            />
            {#if queryInput}
              <button class="x" aria-label="清除搜索" use:tip={{ text: '清除搜索', key: 'Esc', placement: 'top' }} onclick={clearSearch}><UiIcon name="close" size={12} /></button>
            {/if}
          </div>
          <span class="cnt" title="当前显示 / 列表总数">{hitLabel}</span>

          <div class="menu-wrap group-menu">
            <button class="v-btn sm" onclick={() => toggleMenu('group')}>分组：{currentGroupName} ▾</button>
            {#if groupOpen}
              <div class="menu" role="menu" aria-label="选择分组">
                <button class="mi" class:sel={group === null} role="menuitemradio" aria-checked={group === null} onclick={() => setGroup(null)}>
                  <span>全部</span><span class="ck">{groupAllCount}</span>
                </button>
                {#each groupsShown as g (g.name)}
                  <button class="mi" class:sel={group === g.name} class:zero={g.zero} role="menuitemradio" aria-checked={group === g.name} onclick={() => setGroup(g.name)}>
                    <span>{g.name}</span><span class="ck">{g.hits}</span>
                  </button>
                {/each}
              </div>
            {/if}
          </div>

          <div class="menu-wrap">
            <button class="v-btn sm" onclick={() => toggleMenu('sort')}>排序：{SORT_LABELS[sortBy].replace('原始顺序', '原始').replace('按分组', '分组').replace('按名称 A→Z', '名称 A→Z')} ▾</button>
            {#if sortOpen}
              <div class="menu" role="menu" aria-label="排序方式">
                {#each SORT_OPTIONS as opt (opt)}
                  <button class="mi" class:sel={sortBy === opt} role="menuitemradio" aria-checked={sortBy === opt} onclick={() => setSort(opt)}>
                    <span>{SORT_LABELS[opt]}</span>{#if sortBy === opt}<span class="ck">✓</span>{/if}
                  </button>
                {/each}
              </div>
            {/if}
          </div>

          <div class="menu-wrap">
            <button class="v-btn sm" onclick={() => toggleMenu('output')}>输出：{playMode === 'embedded' ? '内置' : '外置'} ▾</button>
            {#if outputOpen}
              <div class="menu wide" role="menu" aria-label="输出形态">
                <button class="mi" class:sel={playMode === 'embedded'} role="menuitemradio" aria-checked={playMode === 'embedded'} onclick={() => choosePlayMode('embedded')}>
                  <span>内置页面</span>{#if playMode === 'embedded'}<span class="ck">✓</span>{/if}
                </button>
                <button class="mi" class:sel={playMode === 'external'} role="menuitemradio" aria-checked={playMode === 'external'} onclick={() => choosePlayMode('external')}>
                  <span>独立窗口</span>{#if playMode === 'external'}<span class="ck">✓</span>{/if}
                </button>
                <div class="msep"></div>
                <button class="mi" role="menuitemcheckbox" aria-checked={rememberDefault} onclick={toggleRememberDefault}>
                  <span class="box" class:checked={rememberDefault} aria-hidden="true">{rememberDefault ? '✓' : ''}</span>
                  <span>记住为默认</span>
                </button>
                <p class="mnote">「记住为默认」勾选后，下次导入沿用此输出形态；不勾选只影响本次。</p>
              </div>
            {/if}
          </div>
        </div>

        <!-- 列表空白处点击 = 取消选中（纯鼠标便利）；键盘用户用行 / 详情条按钮操作 -->
        <!-- svelte-ignore a11y_click_events_have_key_events -->
        <div class="rows" bind:this={rowsEl} onscroll={onRowsScroll} onclick={onRowsClick} role="listbox" tabindex="-1" aria-label="播放列表频道">
          {#if visible.length === 0}
            <div class="empty">
              <div class="in">
                <span class="ico" aria-hidden="true">
                  <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round">
                    <path d="M8 6h12M8 12h12M8 18h12" />
                    <circle cx="4" cy="6" r="1.3" fill="currentColor" stroke="none" />
                    <circle cx="4" cy="12" r="1.3" fill="currentColor" stroke="none" />
                    <circle cx="4" cy="18" r="1.3" fill="currentColor" stroke="none" />
                  </svg>
                </span>
                <b>这个分组还没有频道</b>
                {#if queryApplied.trim()}
                  <span>当前搜索「<em>{queryApplied.trim()}</em>」无匹配，清空搜索可看全部</span>
                  <div class="acts">
                    <button class="v-btn sm" onclick={clearSearch}>清空搜索 <kbd>Esc</kbd></button>
                  </div>
                {:else if group !== null}
                  <span>换一个分组或回到「全部」看看</span>
                  <div class="acts">
                    <button class="v-btn sm" onclick={() => setGroup(null)}>查看全部</button>
                  </div>
                {:else}
                  <span>选一个文件重新导入，或点上方「重试」</span>
                {/if}
              </div>
            </div>
          {:else}
            <div class="rows-inner" style={`padding-top:${win.topPad}px;padding-bottom:${win.bottomPad}px`}>
              {#each rendered as item, i (item.index)}
                {@const displayPos = win.start + i + 1}
                {@const fav = $favorites.some((f) => f.url === item.url)}
                <div
                  class="row"
                  data-row={item.index}
                  class:on={selectedIndex === item.index}
                  role="option"
                  aria-selected={selectedIndex === item.index}
                  tabindex={rowTabStop === item.index ? 0 : -1}
                  title={titleIsUrl(item) ? '' : item.title}
                  onclick={() => selectItem(item)}
                  ondblclick={(e) => onRowDblClick(e, item)}
                  onkeydown={(e) => onRowKey(e, item)}
                >
                  <span class="idx">{displayPos}</span>
                  <span class="lg">
                    {#if item.logo && !logoFailed[item.index]}
                      <img
                        src={item.logo}
                        alt=""
                        loading="lazy"
                        decoding="async"
                        onerror={() => {
                          logoFailed[item.index] = true;
                        }}
                      />
                    {:else}
                      {itemInitial(item)}
                    {/if}
                  </span>
                  <span class="body">
                    {#if titleIsUrl(item)}
                      <span class="tt">
                        <b class="mono-title" title={item.url}>
                          {#each highlight(item.url) as part, k (k)}{#if part.hit}<mark>{part.text}</mark>{:else}{part.text}{/if}{/each}
                        </b>
                        {#if $lastPlayed?.url === item.url}<span class="tag last">上次</span>{/if}
                        {#if hasGroups && group === null}<span class="chip">{item.group}</span>{/if}
                      </span>
                    {:else}
                      <span class="tt">
                        <b title={item.title}>
                          {#each highlight(item.title) as part, k (k)}{#if part.hit}<mark>{part.text}</mark>{:else}{part.text}{/if}{/each}
                        </b>
                        {#if $lastPlayed?.url === item.url}<span class="tag last">上次</span>{/if}
                        {#if hasGroups && group === null}<span class="chip">{item.group}</span>{/if}
                      </span>
                      <span class="url" title={item.url}>
                        {#each highlight(item.url) as part, k (k)}{#if part.hit}<mark>{part.text}</mark>{:else}{part.text}{/if}{/each}
                      </span>
                    {/if}
                    <span class="ph-acts">
                      <button class="v-btn sm ghost" aria-live="polite" onclick={(e) => { e.stopPropagation(); void copyUrl(item.url); }}>{copiedUrl === item.url ? '已复制 ✓' : '复制地址'}</button>
                      <button class="v-btn sm primary" onclick={(e) => { e.stopPropagation(); void play(item); }} disabled={playing !== null}>{playing === item.index ? '起播…' : '播放'}</button>
                    </span>
                  </span>
                  <span class="racts">
                    <button
                      class="fav-btn"
                      class:on={fav}
                      aria-pressed={fav}
                      aria-label={`${fav ? '取消收藏' : '收藏'} ${item.title || item.url}`}
                      title={fav ? '取消收藏' : '收藏'}
                      onclick={(e) => { e.stopPropagation(); toggleFavorite(item.url, item.title || item.url); }}
                      onkeydown={onPlayBtnKey}
                    >
                      <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M8 2.2 9.8 5.9 13.8 6.5 10.9 9.3 11.6 13.3 8 11.4 4.4 13.3 5.1 9.3 2.2 6.5 6.2 5.9z" /></svg>
                    </button>
                    <button
                      class="v-btn sm ghost pbtn"
                      class:on={selectedIndex === item.index}
                      onclick={(e) => { e.stopPropagation(); void play(item); }}
                      onkeydown={onPlayBtnKey}
                      disabled={playing !== null}
                      aria-label={`播放 ${item.title || item.url}`}
                      title={playing !== null ? '正在起播另一条，请稍候或取消' : `播放（队列 ${visible.length} 条）`}
                    >{#if playing === item.index}…{:else if phone}<UiIcon name="play" size={13} />{:else}播放{/if}</button>
                  </span>
                </div>
              {/each}
            </div>
          {/if}
        </div>

        <div class="detail" class:none={!selected}>
          {#if selected}
            {@const noTitle = titleIsUrl(selected)}
            <div class="d-main">
              <div class="d1">
                <span class="cnt">#{selectedPos}</span>
                {#if noTitle}
                  <b class="mono-title" title={selected.url}>
                    {#each highlight(selected.url) as part, k (k)}{#if part.hit}<mark>{part.text}</mark>{:else}{part.text}{/if}{/each}
                  </b>
                {:else}
                  <b title={selected.title}>
                    {#each highlight(selected.title) as part, k (k)}{#if part.hit}<mark>{part.text}</mark>{:else}{part.text}{/if}{/each}
                  </b>
                {/if}
                {#if $lastPlayed?.url === selected.url}<span class="tag last">上次</span>{/if}
                {#if hasGroups}<span class="chip">{selected.group}</span>{/if}
                {#if selected.index + 1 !== selectedPos}<span class="orig">原始 #{selected.index + 1}</span>{/if}
              </div>
              {#if !noTitle}
                <div class="d2" title={selected.url}>
                  {#each highlight(selected.url) as part, k (k)}{#if part.hit}<mark>{part.text}</mark>{:else}{part.text}{/if}{/each}
                </div>
              {/if}
            </div>
            <div class="d-acts">
              <button
                class="v-btn sm ghost"
                class:btn-ok={copiedUrl === selected.url}
                aria-live="polite"
                onclick={() => void copyUrl(selected.url)}
              >{copiedUrl === selected.url ? '已复制 ✓' : '复制地址'}</button>
              <button
                class="v-btn sm primary"
                onclick={playSelected}
                disabled={playing !== null}
                title={playing !== null ? '正在起播另一条，请稍候或取消' : `播放（队列 ${visible.length} 条）`}
              >{playing === selected.index ? '起播…' : '播放'}</button>
            </div>
          {:else}
            <div class="d-main"><div class="d1"><span class="cnt">#—</span></div></div>
          {/if}
        </div>
      </div>
    </div>
  {/if}
</section>

<style>
  /* 全部颜色走 shell.css 语义令牌；字号只用 11/12/13/14/18；圆角 6/8/12。
     行与详情条用 min-height（不用定高）：120% / 150% 字号由内容撑开，
     虚拟滚动按首行实测高度（见 measure()）。 */
  .playlist {
    display: flex; flex-direction: column; gap: 10px;
    height: calc(100vh - 168px); min-height: 0; box-sizing: border-box;
    padding: 4px 0 8px; color: var(--text-1);
  }
  .vhead { margin-bottom: 0; flex: none; }
  .playlist-head { position: relative; align-items: center; }
  .playlist .vhead h3 { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .playlist .v-sub { margin: 4px 0 0; color: var(--text-2); font-size: var(--fs-12); line-height: 1.5; }
  .playlist-hud { gap: 8px; justify-content: flex-end; }
  .playlist-help { flex: none; }
  /* 页头说明：轻量弹出，技术口径集中放这里，不占页面行高 */
  .info-backdrop { position: fixed; inset: 0; z-index: 20; background: transparent; }
  .playlist-help-panel {
    position: absolute; right: 0; top: calc(100% + 8px); z-index: 21;
    width: min(420px, calc(100vw - 40px)); display: grid; gap: 14px; padding: 20px;
    border: 1px solid var(--card-border-strong); border-radius: 14px; background: var(--card-bg); color: var(--text-1);
  }
  .info-head { display: flex; align-items: flex-start; justify-content: space-between; gap: 12px; }
  .info-head > div { display: grid; gap: 3px; }
  .info-head strong { font-size: var(--fs-14); font-weight: 600; }
  .info-head span { font-size: var(--fs-11); color: var(--text-2); }
  .playlist-help-panel > p { margin: 0; color: var(--text-2); font-size: var(--fs-12); line-height: 1.65; }
  .playlist-help-panel dl { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 7px 12px; margin: 0; font-size: var(--fs-11); line-height: 1.55; }
  .playlist-help-panel dt { color: var(--text-2); }
  .playlist-help-panel dd { margin: 0; color: var(--text-1); }
  .help-x { flex: none; width: 26px; height: 26px; padding: 0; border: 1px solid var(--btn-border); border-radius: 8px; background: var(--btn-bg); color: var(--text-2); cursor: pointer; }
  .info-acts { display: flex; justify-content: flex-end; }

  .notices { flex: none; display: flex; flex-direction: column; gap: 6px; }
  .prewarn {
    flex: none; display: flex; align-items: center; gap: 6px;
    padding: 5px 8px; border-radius: 7px;
    background: var(--warn-soft); color: var(--warn-fg);
    font-size: var(--fs-11); line-height: 1.4;
  }
  .prewarn .mark {
    flex: none; display: grid; place-items: center; width: 15px; height: 15px;
    border-radius: 50%; border: 1.2px solid currentColor;
    font: 700 var(--fs-10) ui-monospace, Menlo, monospace;
  }
  .prewarn .t { flex: 1 1 auto; min-width: 0; }
  .prewarn .go {
    flex: none; padding: 0 6px; border-radius: 5px; border: 1px solid currentColor;
    background: transparent; color: inherit; font: inherit; font-weight: 600; cursor: pointer;
  }
  .prewarn .go:hover { background: var(--chip-bg); }

  .banner {
    display: flex; flex-wrap: wrap; align-items: center; gap: 5px 6px;
    padding: 7px 8px; border-radius: 8px; font-size: var(--fs-12); line-height: 1.45;
  }
  .notices .banner { flex: none; }
  .stage-banner { flex: none; margin: 8px 10px 0; }
  .banner.err { background: var(--err-soft); color: var(--err-fg); }
  .banner.warn { background: var(--warn-soft); color: var(--warn-fg); }
  .banner.ok { background: var(--ok-soft); color: var(--ok-fg); }
  .banner .ico {
    flex: none; display: grid; place-items: center; width: 18px; height: 18px;
    border-radius: 50%; border: 1px solid currentColor;
    font: 700 11px ui-monospace, Menlo, monospace;
  }
  .banner .msg { flex: 1 1 160px; min-width: 0; }
  .banner .msg b { display: block; font-weight: 600; font-size: var(--fs-12); }
  .banner .msg span { display: block; font-size: var(--fs-11); opacity: .94; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; line-height: 1.5; }
  .banner:not(.col) .msg b { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .banner.col { flex-direction: column; align-items: stretch; gap: 6px; }
  /* 纵向错误条：.msg 在横向布局里的 flex-basis 160px 会变成高度，撑出半个卡片并把「最近导入」挤出视口 */
  .banner.col .msg { flex: none; }
  .banner.col .msg span { white-space: normal; overflow: visible; overflow-wrap: anywhere; }
  .banner .bacts { display: flex; align-items: center; gap: 6px; flex: none; }
  .stage-banner .bacts { margin-left: auto; }
  .bx {
    flex: none; border: 0; background: transparent; color: inherit; cursor: pointer;
    font: inherit; font-size: var(--fs-12); opacity: .9; padding: 0 2px;
  }
  .bx:hover { opacity: 1; }

  /* ── 无源态：导入区 ─────────────────────────────────────── */
  .import-card {
    flex: 1 1 auto; min-height: 0; display: flex; flex-direction: column; gap: 10px;
    padding: 14px; border: 1px solid var(--card-border); border-radius: 12px; background: var(--card-bg);
  }
  .file-in { display: none; }
  .drop {
    flex: 1 1 auto; min-height: 160px; display: grid; place-items: center; align-content: center;
    gap: 4px; padding: 16px; text-align: center; cursor: pointer;
    border: 1px dashed var(--card-border-strong); border-radius: 10px;
    background: var(--bg-app); transition: border-color 120ms var(--ease), background-color 120ms var(--ease);
  }
  .drop:hover { border-color: var(--accent); }
  /* 拖拽移过子元素时浏览器会补发 dragleave：让子元素不接收指针事件，避免高亮闪烁 */
  .drop > * { pointer-events: none; }
  .drop.dragging { border: 1px solid var(--accent); background: var(--surface-2); }
  .drop.dragging b { color: var(--accent); }
  .drop .ico {
    display: grid; place-items: center; width: 38px; height: 38px; margin-bottom: 4px;
    border-radius: 10px; background: var(--surface-2); color: var(--text-2);
  }
  .drop b { font-size: var(--fs-13); font-weight: 600; }
  .drop .sub { color: var(--text-2); font-size: var(--fs-11); }

  .pathrow { display: flex; gap: 6px; flex: none; }
  .path {
    flex: 1 1 auto; min-width: 0; height: 34px; padding: 0 10px;
    border: 1px solid var(--btn-border); border-radius: 8px;
    background: var(--bg-app); color: var(--text-1);
    font: var(--fs-12) ui-monospace, SFMono-Regular, Menlo, monospace;
  }
  .path::placeholder { color: var(--text-2); }
  .path:hover { border-color: var(--card-border-strong); }
  .path:focus { border-color: var(--accent); }
  .import-btn { min-height: 34px; padding: 0 18px; }
  .localrow { margin-top: 2px; align-items: center; }
  .local-btn { min-height: 34px; padding: 0 14px; white-space: nowrap; }
  .dl-drawer { flex: none; margin-bottom: 8px; }

  .recent { display: flex; flex-direction: column; gap: 2px; flex: none; max-height: 156px; overflow: auto; }
  .recent-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 0 4px 2px; }
  .recent-lbl { color: var(--text-2); font-size: var(--fs-11); font-weight: 600; letter-spacing: .6px; }
  .recent-clear {
    flex: none; padding: 1px 6px; border: 0; border-radius: 6px; background: transparent;
    color: var(--text-2); font: inherit; font-size: var(--fs-11); cursor: pointer;
  }
  .recent-clear:hover { color: var(--text-1); background: var(--row-hover); }
  .ritem-row { display: flex; align-items: center; gap: 2px; border-radius: 6px; }
  .ritem-row:hover { background: var(--row-hover); }
  .ritem {
    flex: 1 1 auto; min-width: 0; display: flex; align-items: center; gap: 8px; min-height: 36px; padding: 2px 4px;
    border: 0; border-radius: 6px; background: transparent; color: var(--text-1);
    font: inherit; text-align: left; cursor: pointer;
  }
  .ritem:hover { background: transparent; }
  .ritem .rtext { flex: 1 1 auto; min-width: 0; display: flex; flex-direction: column; gap: 1px; }
  .ritem .rname { color: var(--text-1); font-size: var(--fs-12); font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .ritem .rdir { color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .ritem .rgo { flex: none; color: var(--accent); font-size: var(--fs-11); font-weight: 600; }
  /* 行尾移除键：平时低对比，悬停/键盘聚焦才点亮；触屏无 hover，常显但保持克制。 */
  .rremove {
    flex: none; width: 28px; height: 28px; display: grid; place-items: center; margin-right: 2px;
    border: 0; border-radius: 6px; background: transparent; color: var(--text-2); cursor: pointer; opacity: .55;
  }
  .ritem-row:hover .rremove, .rremove:focus-visible { opacity: 1; color: var(--text-1); }
  .rremove:hover { background: var(--surface-3); color: var(--err-fg); }
  @media (hover: none) { .rremove { opacity: .85; } }

  /* 解析中：骨架屏 */
  .sk-head { display: flex; align-items: baseline; gap: 8px; padding: 0 2px; }
  .sk-head b { font-size: var(--fs-13); font-weight: 600; }
  .sk-head span { color: var(--text-2); font-size: var(--fs-11); }
  .skeleton { flex: 1 1 auto; min-height: 0; border: 1px solid var(--card-border); border-radius: 10px; overflow: hidden; background: var(--card-bg); }
  .sk { background: var(--surface-2); border-radius: 6px; }
  .skrow {
    display: grid; grid-template-columns: 18px 28px minmax(0, 1fr) 44px; align-items: center;
    column-gap: 7px; height: 56px; padding: 0 12px; border-bottom: 1px solid var(--divider);
  }
  .skrow.last { border-bottom: 0; }
  .skrow .a { height: 10px; width: 12px; justify-self: end; }
  .skrow .b { width: 28px; height: 28px; border-radius: 7px; }
  .skrow .c { display: flex; flex-direction: column; gap: 6px; min-width: 0; }
  .skrow .c i { display: block; height: 10px; border-radius: 4px; }
  .skrow .c i:first-child { width: 46%; }
  .skrow .c i:last-child { width: 72%; opacity: .65; }
  .skrow .d { height: 26px; border-radius: 7px; }
  .delay {
    flex: none; display: flex; align-items: center; gap: 8px; padding: 6px 9px;
    border-radius: 8px; background: var(--surface-2); color: var(--text-2); font-size: var(--fs-11);
  }
  .delay b { color: var(--text-1); font-weight: 600; }
  .delay .link {
    margin-left: auto; border: 0; background: transparent; color: var(--accent);
    font: inherit; font-weight: 600; cursor: pointer;
  }

  /* ── 三区工作台 ─────────────────────────────────────────── */
  .bench {
    flex: 1 1 auto; min-height: 0; display: grid;
    grid-template-columns: 160px minmax(0, 1fr);
    border: 1px solid var(--card-border); border-radius: 12px;
    background: var(--card-bg); overflow: hidden;
  }
  .bench.noside { grid-template-columns: minmax(0, 1fr); }

  .side {
    min-height: 0; display: flex; flex-direction: column;
    padding: 10px 6px 8px; background: var(--bg-base); border-right: 1px solid var(--divider);
  }
  .side-lbl { margin: 0 0 6px; padding: 0 8px; color: var(--text-2); font-size: var(--fs-11); font-weight: 600; letter-spacing: .8px; }
  .glist { flex: 1 1 auto; min-height: 0; overflow: auto; display: flex; flex-direction: column; gap: 1px; }
  .grp {
    display: flex; align-items: center; justify-content: space-between; gap: 8px;
    min-height: 32px; padding: 0 8px; border: 0; border-left: 2px solid transparent;
    border-radius: 0 6px 6px 0; background: transparent; color: var(--text-2);
    font: inherit; font-size: var(--fs-12); text-align: left; white-space: nowrap; cursor: pointer;
  }
  .grp:hover { background: var(--surface-1); color: var(--text-1); }
  .grp.on { background: var(--surface-2); border-left-color: var(--accent); color: var(--text-1); font-weight: 600; }
  .grp.zero { opacity: .42; }
  .grp.on.zero { opacity: 1; }
  .grp .n { color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; font-variant-numeric: tabular-nums; }
  .grp.on .n { color: var(--accent); }
  .grp span:first-child { overflow: hidden; text-overflow: ellipsis; }
  .src {
    margin-top: 8px; padding: 10px 8px 2px; border-top: 1px solid var(--divider);
    color: var(--text-2); font-size: var(--fs-11); line-height: 1.7;
  }
  .src b { display: block; color: var(--text-1); font-size: var(--fs-12); font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .src-meta summary { cursor: pointer; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .src-meta span { display: block; margin-top: 4px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  .stage { min-width: 0; min-height: 0; display: flex; flex-direction: column; }
  .tbar {
    flex: none; display: flex; align-items: center; gap: 8px;
    padding: 8px 10px; border-bottom: 1px solid var(--divider); min-width: 0;
  }
  .sbox {
    flex: 1 1 180px; min-width: 0; display: flex; align-items: center; gap: 6px;
    height: 30px; padding: 0 8px; border: 1px solid var(--card-border); border-radius: 8px;
    background: var(--bg-app); color: var(--text-2);
  }
  .sbox:hover { border-color: var(--card-border-strong); }
  .sbox:focus-within { border-color: var(--accent); }
  .sbox .q {
    flex: 1 1 auto; min-width: 0; height: 100%; padding: 0; border: 0; outline: none;
    background: transparent; color: var(--text-1); font: inherit; font-size: var(--fs-12);
  }
  .sbox .q::-webkit-search-cancel-button { display: none; }
  .sbox .q::placeholder { color: var(--text-2); }
  .sbox .q:focus-visible { outline: none; }
  .sbox .x {
    flex: none; display: grid; place-items: center; width: 18px; height: 18px;
    border: 0; border-radius: 5px; background: var(--surface-2); color: var(--text-2);
    font: inherit; font-size: var(--fs-11); cursor: pointer;
  }
  .sbox .x:hover { color: var(--text-1); }
  .cnt { flex: none; color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; font-variant-numeric: tabular-nums; white-space: nowrap; }
  .tbar .v-btn.sm { min-height: 30px; flex: none; }

  .menu-wrap { position: relative; flex: none; }
  .group-menu { display: none; }
  .menu {
    position: absolute; top: calc(100% + 4px); right: 0; z-index: 30;
    min-width: 150px; display: flex; flex-direction: column; gap: 1px; padding: 4px;
    border: 1px solid var(--card-border-strong); border-radius: 8px;
    background: var(--surface-1); box-shadow: 0 8px 22px rgba(0, 0, 0, .28);
  }
  .group-menu .menu { left: 0; right: auto; }
  .mi {
    display: flex; align-items: center; gap: 6px; min-height: 28px; padding: 0 8px;
    border: 0; border-radius: 5px; background: transparent; color: var(--text-1);
    font: inherit; font-size: var(--fs-12); text-align: left; white-space: nowrap; cursor: pointer;
  }
  .mi:hover { background: var(--surface-2); }
  .mi.sel { background: var(--surface-2); }
  .mi.zero { opacity: .42; }
  .mi .ck { margin-left: auto; color: var(--accent); font-size: var(--fs-11); font-weight: 700; }
  .mi .box {
    flex: none; display: grid; place-items: center; width: 14px; height: 14px;
    border: 1px solid var(--card-border-strong); border-radius: 3px;
    font-size: var(--fs-10); line-height: 1; color: var(--text-on-accent);
  }
  .mi .box.checked { background: var(--accent); border-color: var(--accent); }
  .menu.wide { min-width: 232px; }
  .mnote { margin: 2px 4px 3px; color: var(--text-2); font-size: var(--fs-11); line-height: 1.5; white-space: normal; }
  .msep { height: 1px; margin: 3px 4px; background: var(--divider); }

  .confirm-wrap .confirm {
    position: absolute; top: calc(100% + 6px); right: 0; z-index: 30; width: 268px;
    padding: 9px 10px; border: 1px solid var(--card-border-strong); border-radius: 10px;
    background: var(--surface-1); box-shadow: 0 10px 26px rgba(0, 0, 0, .34);
  }
  .confirm b { display: block; font-size: var(--fs-13); font-weight: 600; }
  .confirm p { margin: 3px 0 7px; color: var(--text-2); font-size: var(--fs-11); line-height: 1.5; }
  .confirm .acts { display: flex; justify-content: flex-end; gap: 6px; }
  .confirm kbd { font: var(--fs-10) ui-monospace, SFMono-Regular, Menlo, monospace; padding: 0 4px; border: 1px solid var(--card-border); border-radius: 4px; color: var(--text-2); margin-left: 4px; }
  .btn-danger { background: var(--danger); border-color: var(--danger); color: var(--text-on-accent); }
  .btn-danger:hover:not(:disabled) { background: var(--danger); border-color: var(--danger); filter: brightness(1.08); }
  .btn-ok { border-color: var(--ok-fg); background: var(--ok-soft); color: var(--ok-fg); }

  .rows { position: relative; flex: 1 1 auto; min-height: 0; overflow-y: auto; scrollbar-gutter: stable; }
  .rows-inner { display: flex; flex-direction: column; }
  .row {
    display: grid; grid-template-columns: 28px 32px minmax(0, 1fr) auto;
    align-items: center; column-gap: 10px; min-height: var(--density-list-row);
    padding: 4px 16px 4px 10px; border-bottom: 1px solid var(--divider);
    border-left: 2px solid transparent; box-sizing: border-box; outline: none;
  }
  .row:hover { background: var(--row-hover); }
  .row.on { background: var(--surface-2); border-left-color: var(--accent); }
  .row:focus-visible { box-shadow: inset 0 0 0 2px var(--focus-ring); }
  .idx { color: var(--text-2); text-align: right; font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; font-variant-numeric: tabular-nums; }
  .row.on .idx { color: var(--text-1); font-weight: 600; }
  .lg {
    display: grid; place-items: center; width: 32px; height: 32px; border-radius: 8px;
    border: 1px solid var(--card-border); background: var(--chip-bg); color: var(--text-2);
    font-size: var(--fs-12); font-weight: 600; box-sizing: border-box; overflow: hidden;
  }
  .lg img { width: 100%; height: 100%; object-fit: contain; border-radius: 8px; }
  .row.on .lg { border-color: transparent; color: var(--accent); }
  .body { min-width: 0; display: flex; flex-direction: column; justify-content: center; }
  .tt { display: flex; align-items: center; gap: 6px; min-width: 0; }
  .tt b { color: var(--text-1); font-size: var(--fs-13); font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; line-height: 1.35; }
  .tt b.mono-title { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: var(--fs-11); font-weight: 500; color: var(--text-2); }
  .url { margin-top: 1px; color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; line-height: 1.45; }
  mark { background: transparent; color: var(--accent-weak); font-weight: 700; }
  .tag {
    flex: none; display: inline-flex; align-items: center; gap: 4px; padding: 1px 6px;
    border-radius: 4px; font-size: var(--fs-11); line-height: 1.5; white-space: nowrap;
  }
  /* 自带宽 1px 边：只改边色 + 软底 + text-1 字（accent 作 11px 文字压 chip-bg 仅 4.23:1）。 */
  .tag.last { background: var(--accent-soft); color: var(--text-1); border: 1px solid var(--accent-edge); }
  .chip {
    flex: none; padding: 1px 7px; border-radius: 6px; background: var(--chip-bg); color: var(--text-2);
    font-size: var(--fs-11); line-height: 1.5; white-space: nowrap; overflow: hidden;
    text-overflow: ellipsis; max-width: 120px;
  }
  .row.on .chip { background: var(--surface-3); color: var(--text-1); }
  .racts { justify-self: end; display: inline-flex; align-items: center; gap: 4px; }
  /* 收藏星标：每条频道右侧常显（已收藏实心高亮），不随 hover 出现，状态一眼可见。 */
  .fav-btn {
    flex: none; display: inline-grid; place-items: center; width: 28px; height: 28px; padding: 0;
    border: 1px solid transparent; border-radius: 6px; background: transparent; color: var(--text-2);
    cursor: pointer;
  }
  .fav-btn svg { width: 15px; height: 15px; fill: none; stroke: currentColor; stroke-width: 1.4; stroke-linejoin: round; }
  .fav-btn:hover { color: var(--text-1); background: var(--surface-2); }
  .fav-btn:focus-visible { outline: 2px solid var(--focus-ring); outline-offset: -2px; }
  .fav-btn.on { color: var(--accent); }
  .fav-btn.on svg { fill: currentColor; }
  .pbtn {
    justify-self: end; min-width: 52px; opacity: 0; pointer-events: none;
    transition: opacity 120ms var(--ease);
  }
  .row:not(.on) .pbtn { background: transparent; }
  .row.on .pbtn, .row:hover .pbtn, .row:focus-within .pbtn { opacity: 1; pointer-events: auto; }
  .ph-acts { display: none; }
  @media (hover: none) {
    .pbtn { opacity: 1; pointer-events: auto; }
  }

  .empty { min-height: 100%; display: grid; place-items: center; padding: 24px 16px; text-align: center; }
  .empty .in { display: grid; justify-items: center; gap: 3px; }
  .empty .ico {
    display: grid; place-items: center; width: 38px; height: 38px; margin-bottom: 4px;
    border-radius: 10px; background: var(--surface-2); color: var(--text-2);
  }
  .empty b { font-size: var(--fs-13); font-weight: 600; }
  .empty span { color: var(--text-2); font-size: var(--fs-11); }
  .empty span em { font-style: normal; color: var(--text-1); }
  .empty .acts { display: flex; align-items: center; gap: 8px; margin-top: 8px; }
  .empty kbd { font: var(--fs-10) ui-monospace, SFMono-Regular, Menlo, monospace; padding: 0 4px; border: 1px solid var(--card-border); border-radius: 4px; color: var(--text-2); margin-left: 4px; }

  .detail {
    flex: none; display: flex; align-items: center; gap: 12px;
    min-height: var(--density-list-detail); padding: 6px 12px; box-sizing: border-box;
    border-top: 1px solid var(--divider); border-left: 2px solid var(--accent);
    background: var(--bg-base);
  }
  .detail.none { border-left-color: transparent; }
  .d-main { flex: 1 1 auto; min-width: 0; }
  .d1 { display: flex; align-items: center; gap: 6px; min-width: 0; }
  .d1 b { color: var(--text-1); font-size: var(--fs-13); font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; line-height: 1.4; }
  .d1 b.mono-title { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: var(--fs-11); font-weight: 500; color: var(--text-2); }
  .d1 .orig { flex: none; margin-left: auto; color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; white-space: nowrap; }
  .d2 {
    margin-top: 1px; color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace;
    word-break: break-all; line-height: 1.55;
    display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden;
  }
  .d-acts { flex: none; display: flex; align-items: center; gap: 6px; }
  .detail .cnt { flex: none; }

  /* ── 中窄屏 768–1023：分组收进下拉、行高 56、侧栏不显示 ── */
  @media (max-width: 1023px) {
    .bench { grid-template-columns: minmax(0, 1fr); }
    .side { display: none; }
    .group-menu { display: block; }
    .row { min-height: 56px; }
  }

  /* ── 手机 <768：行高 60、选中行原地展开、无底部详情条 ── */
  @media (max-width: 767px) {
    .playlist { height: auto; min-height: 0; padding-bottom: 4px; }
    .bench { flex: none; }
    .rows { max-height: 58vh; }
    .tbar { flex-wrap: wrap; padding: 7px 8px; }
    .sbox { flex: 1 1 140px; }
    .row {
      grid-template-columns: 20px 28px minmax(0, 1fr) auto; column-gap: 7px;
      min-height: 60px; padding: 6px 10px 6px 8px; align-items: center;
    }
    .row.on { grid-template-columns: 20px 28px minmax(0, 1fr) auto; align-items: start; }
    .row.on .idx { margin-top: 6px; }
    .lg { width: 28px; height: 28px; border-radius: 7px; }
    .row .chip, .row .url { display: none; }
    .row.on .url { display: block; }
    .row.on .pbtn { display: none; }
    .row.on .ph-acts { display: flex; gap: 6px; margin-top: 6px; }
    .detail { display: none; }
    .cnt { display: none; }
    .confirm-wrap .confirm { right: -8px; }
  }
  /* 触控形态（≤1279 平板 / ≤767 手机）：说明关闭键撑到 44/48 触控目标；桌面保持 26。 */
  @media (max-width: 1279px) {
    .help-x { width: var(--ctl-h); height: var(--ctl-h); }
  }

  /* ── 视觉打磨层：工作台层级、分组选中态与列表/搜索反馈 ── */
  .playlist-help-panel { box-shadow: 0 14px 36px rgba(0, 0, 0, .42); }
  :global([data-theme="C"]) .playlist-help-panel { box-shadow: 0 14px 36px rgba(11, 18, 32, .16); }
  .import-card, .bench, .skeleton {
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
  }
  :global([data-theme="C"]) .import-card,
  :global([data-theme="C"]) .bench,
  :global([data-theme="C"]) .skeleton { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .import-card, .bench { transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease); }
  .import-card:hover, .bench:hover { border-color: var(--card-border-strong); }
  .path, .sbox { transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease); }
  .sbox:focus-within, .path:focus { box-shadow: 0 0 0 3px var(--accent-soft); }
  .drop { transition: border-color 140ms var(--ease), background-color 140ms var(--ease), box-shadow 140ms var(--ease); }
  .drop:hover { box-shadow: 0 0 0 3px var(--accent-soft); }
  .grp {
    transition: background-color 140ms var(--ease), color 140ms var(--ease), border-color 140ms var(--ease);
  }
  .grp.on, .grp.on:hover {
    background: linear-gradient(90deg, var(--accent-soft) 0%, var(--surface-2) 72%);
  }
  .ritem-row, .mi, .row, .fav-btn, .recent-clear {
    transition: background-color 140ms var(--ease), color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .row.on, .row.on:hover {
    background: linear-gradient(90deg, var(--accent-soft) 0%, var(--surface-2) 45%);
  }
  .detail { transition: border-color 140ms var(--ease); }
</style>
