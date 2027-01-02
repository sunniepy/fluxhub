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
  import { onMount, onDestroy, tick } from 'svelte';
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
  import { globalJump, takeGlobalJump } from '../stores/globalSearch';
  import UiIcon from './UiIcon.svelte';
  import { tooltip as tip } from '../a11y/tooltip';
  import { fileTooLargeMessage, readBase64 } from '../format';
  import { copyText } from '../clipboard';
  import DownloadPanel from './DownloadPanel.svelte';
  import {
    lastPlayed,
    setLastPlayed,
    clearLastPlayed,
    playlistSession,
    rememberPlaylist,
    clearPlaylistSession,
    type PlaylistImportResult,
    type PlaylistSourceKind,
  } from '../stores/playlistSession';
  import { planPlaylistReload } from '../stores/playlistReload';
  import {
    playlistLibrary,
    libraryKindLabel,
    librarySourceName,
    isPlaylistUrl,
    isSensitivePlaylistUrl,
    savePlaylistToLibrary,
    syncPlaylistLibraryCount,
    markPlaylistLibraryOpened,
    markPlaylistLibraryFailed,
    renamePlaylistInLibrary,
    deletePlaylistFromLibrary,
    undoRemoveFromLibrary,
    buildLibraryBackup,
    mergeLibraryEntries,
    importPlaylistLibrary,
    planRestoreLibrary,
    restorePlaylistLibrary,
    libraryImportNote,
    libraryExportNote,
    libraryReplaceImpact,
    libraryRestoreNote,
    sensitiveLibraryCount,
    LIBRARY_MAX,
    LIBRARY_NAME_MAX,
    LIBRARY_BACKUP_MAX_BYTES,
    type PlaylistLibraryEntry,
    type PlaylistLibKind,
  } from '../stores/playlistLibrary';
  import { downloadJson } from '../download';
  import {
    baseName,
    buildPlaylistView,
    createHighlighter,
    foldView,
    isHiddenRecentPath,
    itemInitial,
    planFavoriteJump,
    rowKeyOf,
    splitPath,
    splitTerms,
    SORT_LABELS,
    titleIsUrl,
    visibleWindow,
    type PlaylistGroup,
    type PlaylistItem,
    type PlaylistSort,
  } from '../stores/playlistModel';
  import { channelCount, channelNoOf } from '../stores/channelFold';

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
  /** 移除来源后的撤销窗口：只删记录不删源文件，给一次反悔机会就够。 */
  const LIB_UNDO_MS = 6000;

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
  // 只看已收藏频道：与分组/搜索/排序叠加，分组计数与播放队列都按同一口径收窄。
  let favOnly = $state(restored?.favOnly ?? false);
  // 当前列表来源（m3u 路径 / 本地目录 / 拖拽文件 / 下载入库）：只有可重读磁盘的来源才出「重新加载」。
  let sourceKind = $state<PlaylistSourceKind | null>(restored?.sourceKind ?? null);
  let reloading = $state(false);
  let reloadSeq = 0;
  let notice = $state('');
  /** 路径/目录导入成功后是否保存到「我的播放列表」（只存来源引用，默认开）。 */
  let saveToLibrary = $state(true);
  const initialLibrary = get(playlistLibrary);
  let libOpen = $state(initialLibrary.length > 0 && !restored?.data);
  let libEditingId = $state<string | null>(null);
  let libEditName = $state('');
  let libError = $state('');
  let openingLibraryId = $state<string | null>(null);
  let libFileInput = $state<HTMLInputElement | null>(null);
  type LibPendingImport = {
    name: string;
    raw: unknown;
    merge: { added: number; duplicate: number; invalid: number; overflow: number };
    replace: { imported: number; duplicate: number; invalid: number; overflow: number };
    /** 覆盖恢复时会移除的现有来源数（只删记录，不删源文件）。 */
    replaceDropped: number;
  };
  let libPending = $state.raw<LibPendingImport | null>(null);
  /** 导出前确认：含 token/密钥地址时先提示「明文落盘」，确认后才写文件。 */
  let libExportConfirm = $state(false);
  /** 覆盖恢复二次确认：第一次点击只进入确认态，再点才替换整库。 */
  let libReplaceConfirm = $state(false);
  /** 读取备份文件期间禁用面板工具，避免重复选文件。 */
  let libBusy = $state(false);
  let libConfirmTimer: ReturnType<typeof setTimeout> | null = null;
  let libImportBtn = $state<HTMLButtonElement | null>(null);
  let libToggleBtn = $state<HTMLButtonElement | null>(null);
  let libPanelEl = $state<HTMLDivElement | null>(null);
  /** 移除后的撤销窗口：只留最后一条，6 秒后自动收回。 */
  let libUndo = $state.raw<PlaylistLibraryEntry | null>(null);
  let libUndoTimer: ReturnType<typeof setTimeout> | null = null;
  /** 库为空时「收起」会让切换按钮一并卸载：焦点回落到页头「说明」按钮。 */
  let helpBtn = $state<HTMLButtonElement | null>(null);
  let libAutoRestored = false;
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
  const favUrls = $derived(new Set($favorites.map((f) => f.url)));
  const favCount = $derived(data ? data.items.filter((it) => favUrls.has(it.url)).length : 0);
  const view = $derived(
    data
      ? buildPlaylistView(data.items, data.groups, group, queryApplied, sortBy, favOnly ? favUrls : null)
      : { visible: [] as Item[], allMatches: [] as Item[], allHits: 0, groups: [] },
  );
  const visible = $derived(view.visible);
  /**
   * 视图行：一台一行（R82）。`visible` 仍是条目级（搜索命中、队列都按条目算），
   * 只把**渲染与选中**折到行上；行键取主线路 `index`，所以 `data-row` / roving tabindex
   * 仍是一套坐标，不用引入第二套映射。
   */
  const rowsView = $derived(foldView(visible));
  const terms = $derived(splitTerms(queryApplied));
  // 正则只按「当前搜索词」编译一次；渲染每行每个字段都复用它。
  const highlight = $derived(createHighlighter(terms));
  const groupsShown = $derived(view.groups);
  /** 当前结果里有几台（折叠后），与条目数的区别：同台多条线路只算一台。 */
  const rowCount = $derived(rowsView.length);
  /** 当前结果里几条线路被折掉了（＝条目数 − 台数），有的话在页头如实说明一句。 */
  const foldedLines = $derived(visible.length - rowsView.length);
  const selected = $derived(
    selectedIndex === null ? null : rowsView.find((r) => r.key === selectedIndex)?.main ?? null,
  );
  const selectedRow = $derived(
    selectedIndex === null ? null : rowsView.find((r) => r.key === selectedIndex) ?? null,
  );
  const selectedPos = $derived(selectedRow ? rowsView.indexOf(selectedRow) + 1 : 0);
  const win = $derived(visibleWindow(rowsView.length, scrollTop, viewportH, rowH, 6));
  const rendered = $derived(rowsView.slice(win.start, win.end));
  /** roving tabindex 的不动点：选中行可 Tab 进入；选中行滚出虚拟窗口时用窗口首行兜底。 */
  const rowTabStop = $derived(
    rendered.some((r) => r.key === selectedIndex) ? selectedIndex : (rendered[0]?.key ?? -1),
  );
  /**
   * 计数口径跟随视图：**按台算**（一台一行，说「命中 3/12」时 12 是台数）。
   * 导入诊断（`data.count` / `data.total` 那些「共 N 条」）仍按条目——那是文件的真实行数。
   */
  const chTotal = $derived(data ? channelCount(data.items) : 0);
  const chFav = $derived(favOnly && data ? foldView(data.items.filter((it) => favUrls.has(it.url))).length : 0);
  const chAllHits = $derived(foldView(view.allMatches).length);
  const baseTotal = $derived(favOnly ? chFav : chTotal);
  const hitLabel = $derived(
    queryApplied.trim()
      ? `命中 ${rowCount}/${baseTotal} 台`
      : group !== null
        ? `组内 ${rowCount} 台`
        : favOnly
          ? `收藏 ${rowCount} 台`
          : `共 ${rowCount} 台`,
  );
  const groupAllCount = $derived(queryApplied.trim() || favOnly ? chAllHits : chTotal);
  const currentGroupName = $derived(group ?? '全部');
  const driverOff = $derived($pluginStore.some((p) => p.playDriver && !p.enabled));
  const recents = $derived($settings.playlist.recents);
  const canReload = $derived(
    !!data && !data.preview && (sourceKind === 'm3u' || sourceKind === 'local' || sourceKind === 'url'),
  );
  const pathIsUrl = $derived(isPlaylistUrl(path));
  const pathSensitive = $derived(pathIsUrl && isSensitivePlaylistUrl(path));
  const pathLabel = $derived(path ? (isPlaylistUrl(path) ? librarySourceName(path) : baseName(path)) : '');
  let pathSensitivePrev = false;
  // 带 token/密钥的订阅地址默认仅本次使用；离开敏感地址后恢复默认保存。
  $effect(() => {
    const sensitive = pathSensitive;
    if (sensitive && !pathSensitivePrev) saveToLibrary = false;
    else if (!sensitive && pathSensitivePrev) saveToLibrary = true;
    pathSensitivePrev = sensitive;
  });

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
      favOnly,
      sourceKind: sourceKind ?? undefined,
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
    if (selectedIndex !== null) {
      // 选中值可能是**备线**的 index（上次播的是第二条线、收藏定位命中备线）：
      // 收敛到该台行键，否则详情条按行键找不到人，界面上等于「没选中」。
      const k = rowKeyOf(rowsView, selectedIndex);
      if (k !== null) {
        if (k !== selectedIndex) selectedIndex = k;
        return;
      }
    }
    if (deselected) return;
    selectedIndex = rowsView[0]?.key ?? null;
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
    void rowsView.length;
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

  // 全局搜索结果跳转：普通播放列表结果按标题/关键词过滤；收藏结果优先按 URL 精确选中并滚到所在行。
  $effect(() => {
    if ($globalJump?.kind === 'playlist') {
      const j = takeGlobalJump('playlist');
      if (j) {
        group = null;
        favOnly = false;
        deselected = false;
        playError = null;
        if (j.url) {
          const plan = planFavoriteJump(data?.items ?? null, j.url, j.query);
          queryInput = plan.query;
          queryApplied = plan.query;
          notice = plan.notice;
          if (plan.mode === 'url' && plan.index !== null) {
            const target = plan.index;
            selectedIndex = target;
            void (async () => {
              await tick();
              // 命中的可能是**备线**：行键只有主线路那一个，所以先按行找键，再滚到那一行。
              const key = rowKeyOf(rowsView, target) ?? target;
              const pos = rowsView.findIndex((r) => r.key === key);
              if (pos >= 0) await focusRow(key, pos);
            })();
          } else {
            selectedIndex = null;
            resetScroll();
          }
        } else {
          queryInput = j.query;
          queryApplied = j.query;
          selectedIndex = null;
        }
      }
    }
  });

  // 全局搜索「我的播放列表」结果：展开面板并重新读取该来源；当前工作台已是它时只定位不重读。
  $effect(() => {
    if ($globalJump?.kind !== 'library') return;
    const j = takeGlobalJump('library');
    if (!j) return;
    libOpen = true;
    libError = '';
    resetLibConfirms();
    const entry = get(playlistLibrary).find((e) => e.id === j.id);
    if (!entry) {
      libError = `我的播放列表里已没有「${j.name}」`;
      return;
    }
    // 当前工作台已来自该来源：只展开面板定位，不重复读一遍（预览态也能用）。
    if (isActiveEntry(entry)) {
      notice = `已定位当前来源「${entry.name}」`;
      void focusLibraryEntry(entry.id);
      return;
    }
    onLibraryClick(entry);
  });

  // 启动恢复上次打开：会话没有播放列表时自动重读「我的播放列表」最近一条；只尝试一次。
  $effect(() => {
    if (libAutoRestored || !$bridgeStore.ready) return;
    libAutoRestored = true;
    if (data) return;
    const first = get(playlistLibrary)[0];
    if (first) void openLibraryEntry(first);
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
        if (libExportConfirm || libReplaceConfirm) {
          resetLibConfirms();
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

  // 撤销窗口的定时器随组件卸载一起收掉（切到内置播放页会整屏卸载本视图）。
  onDestroy(() => {
    if (libUndoTimer) clearTimeout(libUndoTimer);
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

  function setFavOnly(next: boolean): void {
    favOnly = next;
    deselected = false;
    resetScroll();
  }

  /** 收藏筛选空态：一键退出收藏筛选并清掉分组/搜索，回到全部频道。 */
  function showAllFromFavEmpty(): void {
    favOnly = false;
    group = null;
    queryInput = '';
    queryApplied = '';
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
    return raw.replace(/^(?:m3u_import|m3u_url_import|local_scan):\s*/, '').trim() || raw;
  }

  function clearTransient(): void {
    error = '';
    errorTitle = '';
    notice = '';
    playError = null;
    libError = '';
  }

  function applyResult(result: ImportResult, kind: PlaylistSourceKind): void {
    reloadSeq++;
    reloading = false;
    sourceKind = kind;
    data = result;
    logoFailed = {};
    group = null;
    queryInput = '';
    queryApplied = '';
    sortBy = 'original';
    favOnly = false;
    selectedIndex = result.items[0]?.index ?? null;
    deselected = false;
    libOpen = false;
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
      error = '请先填播放列表路径或 http(s) 订阅地址（例如 ~/直播源.m3u）';
      return;
    }
    const urlImport = isPlaylistUrl(p);
    const sensitive = urlImport && isSensitivePlaylistUrl(p);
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
      const result = await bridge.sendCommand<ImportResult>(
        urlImport ? 'm3u_url_import' : 'm3u_import',
        urlImport ? { url: p } : { path: p },
      );
      if (seq !== importSeq) return;
      applyResult(result, urlImport ? 'url' : 'm3u');
      if (!sensitive) remember(p);
      lastAttempt = { kind: 'path', path: p };
      const libSource = result.path || p;
      if (saveToLibrary && !sensitive && !isHiddenRecentPath(p)) {
        const saved = savePlaylistToLibrary({
          kind: urlImport ? 'url' : 'm3u',
          source: libSource,
          count: result.count,
        });
        const tail = saved.evicted
          ? `；已达上限 ${LIBRARY_MAX}，已移除最久未打开的「${saved.evicted}」`
          : '';
        notice = `已保存到我的播放列表：${librarySourceName(libSource)}（打开时重新${urlImport ? '读取订阅地址' : '读取源文件'}）${tail}`;
      } else {
        notice = sensitive
          ? '仅本次使用：地址含 token/密钥参数，默认不保存到我的播放列表'
          : '仅本次使用：未保存到我的播放列表';
      }
    } catch (e) {
      if (seq !== importSeq) return;
      data = null;
      errorTitle = `无法导入 ${urlImport ? librarySourceName(p) : baseName(p)}`;
      error = normalizeReason(String((e as Error)?.message ?? e));
      lastAttempt = { kind: 'path', path: p };
      // 最近导入里的旧路径若已被移走/删除，这次失败后自动从记录里剔除，不再反复点空。
      if (!urlImport && looksLikeMissingFile(error)) removeRecent(p);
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
      applyResult(result, 'local');
      lastAttempt = null;
      const parts: string[] = [];
      if (result.truncated) parts.push('目录条目超过上限，已截断：缩小扫描目录或减少层级后再试。');
      const libSource = result.path || p;
      if (saveToLibrary && !isHiddenRecentPath(p)) {
        const saved = savePlaylistToLibrary({ kind: 'local', source: libSource, count: result.count });
        parts.push(
          saved.evicted
            ? `已保存到我的播放列表（已达上限 ${LIBRARY_MAX}，已移除最久未打开的「${saved.evicted}」）`
            : '已保存到我的播放列表',
        );
      } else {
        parts.push('仅本次使用：未保存到我的播放列表');
      }
      notice = parts.join(' ');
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
      applyResult(result, 'local');
      const libSource = result.path || p;
      if (saveToLibrary && !isHiddenRecentPath(p)) {
        const saved = savePlaylistToLibrary({ kind: 'local', source: libSource, count: result.count });
        notice = saved.evicted
          ? `已入库：${incoming[0].title} · 已保存到我的播放列表（已达上限 ${LIBRARY_MAX}，已移除「${saved.evicted}」）`
          : `已入库：${incoming[0].title} · 已保存到我的播放列表`;
      } else {
        notice = `已入库：${incoming[0].title}（仅本次使用）`;
      }
      return;
    }
    const seen = new Set(data.items.map((it) => it.url));
    const fresh = incoming.filter((it) => !seen.has(it.url));
    if (!fresh.length) {
      notice = `列表里已有：${incoming[0].title}`;
      return;
    }
    const baseItems = data.items;
    const items: PlaylistItem[] = [
      ...baseItems,
      ...fresh.map((it, k) => ({ ...it, index: baseItems.length + k })),
    ];
    const counts = new Map<string, number>();
    for (const it of items) counts.set(it.group, (counts.get(it.group) ?? 0) + 1);
    const groups = [...counts.entries()]
      .map(([name, count]) => ({ name, count }))
      .sort((a, b) => b.count - a.count || a.name.localeCompare(b.name));
    data = { ...data, items, count: items.length, total: items.length, groups };
    // 混入下载文件后不再是原始单源，隐藏「重新加载」避免刷新后丢掉刚入库的条目。
    sourceKind = 'download';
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
      applyResult(result, 'file');
      // 拖拽/选文件不写进「最近」（没有可复用的路径），只把文件名显示在路径位。
      path = file.name;
      lastAttempt = { kind: 'file', file };
      notice = '仅本次使用：拖入/选择的文件没有固定路径；永久保存请用路径或目录导入';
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

  /**
   * 重新读取当前 m3u 文件 / 本地目录 / 订阅地址：保留分组、搜索、排序、收藏筛选与选中（按 URL 找回），
   * 成功后提示条目增删；失败时保留旧列表并在卡片内给错误条，不把工作台清空。
   */
  async function reloadCurrent(): Promise<void> {
    if (!data || reloading || !canReload) return;
    const prev = data;
    const sourcePath = prev.path;
    const kind = sourceKind;
    const prevUrl = selected?.url ?? null;
    const seq = ++reloadSeq;
    reloading = true;
    error = '';
    errorTitle = '';
    notice = '';
    playError = null;
    try {
      const result =
        kind === 'local'
          ? await bridge.sendCommand<ImportResult>('local_scan', { path: sourcePath })
          : kind === 'url'
            ? await bridge.sendCommand<ImportResult>('m3u_url_import', { url: sourcePath })
            : await bridge.sendCommand<ImportResult>('m3u_import', { path: sourcePath });
      if (seq !== reloadSeq) return;
      const plan = planPlaylistReload(
        { items: prev.items, group, selectedUrl: prevUrl, deselected },
        { items: result.items, groups: result.groups, count: result.count },
      );
      data = result;
      logoFailed = {};
      group = plan.group;
      selectedIndex = plan.selectedIndex;
      notice = plan.notice;
      const libKind = kind === 'local' ? 'local' : kind === 'url' ? 'url' : 'm3u';
      syncPlaylistLibraryCount(libKind, result.path || sourcePath, result.count);
      syncPlaylistLibraryCount(libKind, sourcePath, result.count);
    } catch (e) {
      if (seq !== reloadSeq) return;
      const reason = normalizeReason(String((e as Error)?.message ?? e));
      errorTitle = `无法重新加载 ${kind === 'url' ? librarySourceName(sourcePath) : baseName(sourcePath)}`;
      error = reason;
      const libKind = kind === 'local' ? 'local' : kind === 'url' ? 'url' : 'm3u';
      const hit = get(playlistLibrary).find(
        (entry) => entry.kind === libKind && (entry.source === sourcePath || entry.source === sourcePath.trim()),
      );
      if (hit) markPlaylistLibraryFailed(hit.id, reason);
    } finally {
      if (seq === reloadSeq) reloading = false;
    }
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
      // X1′：m3u 直播/点播混排。v2.19 起条目自带 `kind`（中枢 export 的 tvg 类型），
      // 有类型就以它为准——HLS 点播是 `.m3u8`，扩展名永远判不出来；没类型才退回扩展名判型。
      // 只在内置形态写上下文（外置不挂播放页）；写 url 前先于 play_open，App 收到 player:opened 后浅合并保留 watch。
      if (embedded) {
        setPlayerContext({
          title: item.title,
          url: item.url,
          startMs: 0,
          watch: watchKindForUrl(item.url, item.kind),
          kind: item.kind,
        });
      }
      // P0-A：点播起播前先取消在听的语音（本地作废 + 壳侧 cancel）；壳侧 play_open 也兜底。
      await cancelVoiceForPlayback();
      await bridge.sendCommand('play_open', { path: item.url, title: item.title, embedded, relay });
      if (seq !== playSeq) return; // 等待中已被取消/被顶替：晚到的成功不再改界面
      clearPlaybackDenied();
      setLastPlayed(item.url, item.title);
      if (embedded) {
        // 当前筛选（分组 + 搜索 + 排序）后的完整结果入队；不是可见窗口。
        // 一台一项（R82，与遥控队列同口径）：同台多条线路只占一项，失败时按 `id` 回查备线。
        // 每条带自己的 `kind`：切上/下一条要按新条目的类型重新判型。
        const list = rowsView;
        const items = list.map((row) => ({
          title: row.main.title,
          url: row.main.url,
          id: row.main.id,
          ch: channelNoOf(data?.items ?? [], row.main) ?? undefined,
          kind: row.main.kind,
        }));
        const pos = Math.max(0, list.findIndex((row) => row.lines.some((l) => l.index === item.index)));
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

  async function copyUrl(url: string): Promise<void> {
    const ok = await copyText(url);
    if (!ok) return;
    copiedUrl = url;
    if (copyTimer) clearTimeout(copyTimer);
    copyTimer = setTimeout(() => {
      if (copiedUrl === url) copiedUrl = '';
    }, 1600);
  }

  // ── 我的播放列表（来源引用） ──────────────────────────────
  function resetLibConfirms(): void {
    libExportConfirm = false;
    libReplaceConfirm = false;
    if (libConfirmTimer) {
      clearTimeout(libConfirmTimer);
      libConfirmTimer = null;
    }
  }

  /** 确认态 5 秒后自动收回：避免误点后一直停在「确认导出 / 确认覆盖」。 */
  function armLibConfirmReset(): void {
    if (libConfirmTimer) clearTimeout(libConfirmTimer);
    libConfirmTimer = setTimeout(() => {
      libExportConfirm = false;
      libReplaceConfirm = false;
      libConfirmTimer = null;
    }, 5000);
  }

  /** 确认条关闭后焦点回到「导入」按钮，避免落到 body。 */
  async function focusLibraryImport(): Promise<void> {
    await tick();
    libImportBtn?.focus();
  }

  /** 面板内按条目 id 找行：id 可能来自备份且含引号等字符，统一比对 dataset，不拼选择器。 */
  function libRowEl(id: string): HTMLElement | null {
    const rows = libPanelEl?.querySelectorAll<HTMLElement>('.lib-row') ?? [];
    for (const row of Array.from(rows)) if (row.dataset.libId === id) return row;
    return null;
  }

  /** 焦点回到指定条目（重命名/撤销后），条目已不在时回落到面板「导入」按钮。 */
  async function focusLibraryEntry(id: string, selector = '.lib-open'): Promise<void> {
    await tick();
    const target = libRowEl(id)?.querySelector<HTMLElement>(selector) ?? libImportBtn;
    target?.focus();
  }

  async function toggleLibrary(): Promise<void> {
    const next = !libOpen;
    libOpen = next;
    libError = '';
    resetLibConfirms();
    if (!next) {
      libEditingId = null;
      libEditName = '';
      libPending = null;
      clearLibraryUndo();
      void tick().then(() => (libToggleBtn ?? helpBtn)?.focus());
      return;
    }
    // 库里条目按最近打开排序：打开面板先把「当前」这条滚进可视区，20 条时不用自己找。
    await tick();
    const current = get(playlistLibrary).find((e) => isActiveEntry(e));
    const row = current ? libRowEl(current.id) : null;
    row?.scrollIntoView({ block: 'nearest' });
  }

  /** 面板内 Esc：先收确认条，再退出重命名，最后才收起面板（不冒泡去关别的抽屉）。 */
  function onLibraryKey(e: KeyboardEvent): void {
    if (e.key !== 'Escape') return;
    if (libPending) {
      e.stopPropagation();
      cancelLibraryImport();
      return;
    }
    if (libExportConfirm) {
      e.stopPropagation();
      cancelExportLibrary();
      return;
    }
    if (libEditingId) return;
    e.stopPropagation();
    void toggleLibrary();
  }

  async function startRename(entry: PlaylistLibraryEntry): Promise<void> {
    libEditingId = entry.id;
    libEditName = entry.name;
    libError = '';
    await tick();
    // 「重命名」按钮被输入框替换后会卸载，不主动聚焦焦点就会掉到 body。
    const input = libRowEl(entry.id)?.querySelector<HTMLInputElement>('.lib-name-input');
    input?.focus();
    input?.select();
  }

  async function cancelRename(): Promise<void> {
    const id = libEditingId;
    libEditingId = null;
    libEditName = '';
    if (id) await focusLibraryEntry(id, '.lib-rename-btn');
  }

  async function commitRename(id: string): Promise<void> {
    const next = libEditName.trim().slice(0, LIBRARY_NAME_MAX);
    if (!next) {
      await cancelRename();
      return;
    }
    renamePlaylistInLibrary(id, next);
    await cancelRename();
  }

  function clearLibraryUndo(): void {
    if (libUndoTimer) clearTimeout(libUndoTimer);
    libUndoTimer = null;
    libUndo = null;
  }

  function removeLibrary(entry: PlaylistLibraryEntry): void {
    const list = get(playlistLibrary);
    const idx = list.findIndex((e) => e.id === entry.id);
    const neighbour = list[idx + 1] ?? list[idx - 1] ?? null;
    deletePlaylistFromLibrary(entry.id);
    libEditingId = null;
    libEditName = '';
    libError = '';
    notice =
      entry.kind === 'url'
        ? `已从我的播放列表移除：${entry.name}（仅移除记录，不影响订阅源）`
        : `已从我的播放列表移除：${entry.name}（源文件未删除）`;
    clearLibraryUndo();
    libUndo = entry;
    libUndoTimer = setTimeout(() => {
      libUndo = null;
      libUndoTimer = null;
    }, LIB_UNDO_MS);
    // 被移除的那一行连同按钮一起卸载：焦点交给相邻行，不留到 body。
    if (neighbour) void focusLibraryEntry(neighbour.id);
    else void focusLibraryImport();
  }

  function undoLibraryRemove(): void {
    const entry = libUndo;
    clearLibraryUndo();
    if (!entry) return;
    if (undoRemoveFromLibrary(entry)) {
      libError = '';
      notice = `已恢复「${entry.name}」到我的播放列表（源文件未改动）`;
      void focusLibraryEntry(entry.id);
      return;
    }
    libError = `无法恢复「${entry.name}」：我的播放列表已满或该来源已在列表中`;
  }

  function exportLibrary(): void {
    const list = get(playlistLibrary);
    if (list.length === 0) {
      libError = '还没有可导出的播放列表来源';
      return;
    }
    // 含 token/密钥地址时先确认：备份是明文 JSON，导出前必须让用户知情。
    if (sensitiveLibraryCount(list) > 0 && !libExportConfirm) {
      libExportConfirm = true;
      libReplaceConfirm = false;
      libError = '';
      armLibConfirmReset();
      return;
    }
    downloadJson('fluxhub-playlists.json', buildLibraryBackup(list, __APP_VERSION__));
    resetLibConfirms();
    libError = '';
    notice = libraryExportNote(list);
  }

  function cancelExportLibrary(): void {
    resetLibConfirms();
  }

  /** File.text() 在老 WebKitGTK 上不稳定，FileReader 是这套壳里验证过的路径。 */
  function readTextFile(file: File): Promise<string> {
    return new Promise<string>((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result ?? ''));
      reader.onerror = () => reject(reader.error ?? new Error('读取失败'));
      reader.readAsText(file);
    });
  }

  function cancelLibraryImport(): void {
    libPending = null;
    resetLibConfirms();
    void focusLibraryImport();
  }

  /** 读取备份文件后先预览「合并新增 / 覆盖恢复」两边计数，确认后再真正改库。 */
  async function pickLibraryFile(event: Event): Promise<void> {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (!file || libBusy) return;
    libBusy = true;
    try {
      if (file.size > LIBRARY_BACKUP_MAX_BYTES) {
        throw new Error('文件过大（播放列表库备份应小于 256KB）');
      }
      const text = await readTextFile(file);
      let parsed: unknown;
      try {
        parsed = JSON.parse(text);
      } catch {
        throw new Error('文件不是有效 JSON');
      }
      const merged = mergeLibraryEntries(get(playlistLibrary), parsed);
      const restored = planRestoreLibrary(parsed);
      const impact = libraryReplaceImpact(get(playlistLibrary), restored.list);
      libPending = {
        name: file.name,
        raw: parsed,
        merge: {
          added: merged.added,
          duplicate: merged.duplicate,
          invalid: merged.invalid,
          overflow: merged.overflow,
        },
        replace: {
          imported: restored.imported,
          duplicate: restored.duplicate,
          invalid: restored.invalid,
          overflow: restored.overflow,
        },
        replaceDropped: impact.dropped,
      };
      resetLibConfirms();
      libError = '';
    } catch (error) {
      libPending = null;
      resetLibConfirms();
      libError = `导入我的播放列表失败：${String((error as Error)?.message ?? error)}`;
    } finally {
      input.value = '';
      libBusy = false;
    }
  }

  function confirmLibraryImport(): void {
    const p = libPending;
    if (!p) return;
    libPending = null;
    resetLibConfirms();
    try {
      const res = importPlaylistLibrary(p.raw);
      libError = '';
      notice = `我的播放列表：${libraryImportNote(res)}（现有库未清空）`;
    } catch (error) {
      libError = `导入我的播放列表失败：${String((error as Error)?.message ?? error)}`;
    }
    void focusLibraryImport();
  }

  /** 覆盖恢复会替换整库：第一次点击只进入确认态，第二次才真正恢复。 */
  function replaceLibraryFromBackup(): void {
    const p = libPending;
    if (!p) return;
    if (!libReplaceConfirm) {
      libReplaceConfirm = true;
      libExportConfirm = false;
      armLibConfirmReset();
      return;
    }
    libPending = null;
    resetLibConfirms();
    try {
      const plan = restorePlaylistLibrary(p.raw);
      libError = '';
      cancelRename();
      notice = libraryRestoreNote(plan);
    } catch (error) {
      libError = `恢复我的播放列表失败：${String((error as Error)?.message ?? error)}`;
    }
    void focusLibraryImport();
  }

  function libraryKindOfSource(): PlaylistLibKind | null {
    if (!data || !sourceKind) return null;
    if (sourceKind === 'local') return 'local';
    if (sourceKind === 'url') return 'url';
    if (sourceKind === 'm3u') return 'm3u';
    return null;
  }

  /** 当前工作台列表是否正来自该库条目（用于面板「当前」标记与「刷新」语义）。 */
  function isActiveEntry(entry: PlaylistLibraryEntry): boolean {
    const kind = libraryKindOfSource();
    return !!kind && !!data && entry.kind === kind && entry.source === data.path;
  }

  function onLibraryClick(entry: PlaylistLibraryEntry): void {
    if (isActiveEntry(entry) && canReload) {
      libOpen = false;
      void reloadCurrent();
      return;
    }
    void openLibraryEntry(entry);
  }

  /** 打开库里的来源：按 kind 重新读路径/目录/订阅地址，成功后顶上工作台并记录最近打开；失败只标失效，不清当前列表。 */
  async function openLibraryEntry(entry: PlaylistLibraryEntry): Promise<void> {
    if (loading || openingLibraryId) return;
    const source = entry.source.trim();
    if (!source) return;
    const seq = ++importSeq;
    loading = true;
    loadingSlow = false;
    error = '';
    errorTitle = '';
    notice = '';
    playError = null;
    libError = '';
    openingLibraryId = entry.id;
    const slow = startSlowTimer(seq);
    try {
      const result =
        entry.kind === 'local'
          ? await bridge.sendCommand<ImportResult>('local_scan', { path: source })
          : entry.kind === 'url'
            ? await bridge.sendCommand<ImportResult>('m3u_url_import', { url: source })
            : await bridge.sendCommand<ImportResult>('m3u_import', { path: source });
      if (seq !== importSeq) return;
      applyResult(result, entry.kind);
      const resolved = result.path || source;
      if (entry.kind === 'local') {
        localPath = resolved;
        lastAttempt = null;
      } else {
        path = resolved;
        if (!(entry.kind === 'url' && isSensitivePlaylistUrl(resolved))) remember(resolved);
        lastAttempt = { kind: 'path', path: resolved };
      }
      markPlaylistLibraryOpened(entry.id, result.count);
      notice = `已打开「${entry.name}」：${result.count} 条`;
      libOpen = false;
      cancelRename();
    } catch (e) {
      if (seq !== importSeq) return;
      const reason = normalizeReason(String((e as Error)?.message ?? e));
      markPlaylistLibraryFailed(entry.id, reason);
      libError = `无法打开「${entry.name}」：${reason}`;
      if (!data) {
        errorTitle = `无法打开 ${entry.name}`;
        error = reason;
        lastAttempt = entry.kind === 'local' ? null : { kind: 'path', path: source };
      }
    } finally {
      clearTimeout(slow);
      if (seq === importSeq) {
        loading = false;
        loadingSlow = false;
        openingLibraryId = null;
      }
    }
  }

  // ── 列表操作 / 菜单 ───────────────────────────────────────
  function clearList(): void {
    reloadSeq++;
    reloading = false;
    sourceKind = null;
    data = null;
    logoFailed = {};
    group = null;
    sortBy = 'original';
    favOnly = false;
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
    reloadSeq++;
    reloading = false;
    sourceKind = null;
    data = null;
    logoFailed = {};
    group = null;
    sortBy = 'original';
    favOnly = false;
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
    const pos = rowsView.findIndex((r) => r.key === item.index);
    if (pos < 0 || rowsView.length === 0) return;
    const page = Math.max(1, Math.floor(viewportH / (rowH || 1)) - 1);
    const delta =
      e.key === 'ArrowDown' ? 1 : e.key === 'ArrowUp' ? -1 : e.key === 'PageDown' ? page : e.key === 'PageUp' ? -page : 0;
    const nextPos =
      e.key === 'Home' ? 0 : e.key === 'End' ? rowsView.length - 1 : Math.max(0, Math.min(rowsView.length - 1, pos + delta));
    const next = rowsView[nextPos];
    if (!next || next.key === selectedIndex) return;
    deselected = false;
    selectedIndex = next.key;
    void focusRow(next.key, nextPos);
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
  <div class="vhead playlist-head" data-focus-group="playlist-head">
    <div class="v-title">
      <h3>播放列表</h3>
      <p class="v-sub">导入本地播放列表、订阅地址或媒体目录，选台播放</p>
    </div>
    <div class="v-hud playlist-hud">
      {#if $playlistLibrary.length > 0 || libOpen}
        <button
          class="v-btn sm lib-toggle"
          class:on={libOpen}
          bind:this={libToggleBtn}
          aria-expanded={libOpen}
          aria-controls="playlist-library"
          onclick={toggleLibrary}
        >我的播放列表{$playlistLibrary.length > 0 ? ` ${$playlistLibrary.length}` : ''}</button>
      {/if}
      {#if data}
        <span class="v-pill" class:warn={data.truncated}
          title={`${data.path} · ${data.encoding} · ${data.truncated ? `共 ${data.total} 条，已截断` : '未截断'}`}>
          {data.count} 条
        </span>
        {#if data.preview}<span class="v-pill warn">浏览器预览 · 演示数据</span>{/if}
        {#if canReload}
          <button
            class="v-btn sm"
            onclick={() => void reloadCurrent()}
            disabled={reloading}
            title="重新读取当前源文件/目录/订阅地址；保留分组、搜索、排序、收藏筛选与选中"
          >{reloading ? '刷新中…' : '重新加载'}</button>
        {/if}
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
      <button class="v-btn sm playlist-help" bind:this={helpBtn} aria-expanded={showHelp} aria-controls="playlist-help" onclick={() => (showHelp = !showHelp)}>说明</button>
    </div>
    {#if showHelp}
      <div class="info-backdrop" onclick={() => (showHelp = false)} role="presentation"></div>
      <div class="playlist-help-panel" id="playlist-help" role="dialog" aria-label="播放列表说明">
        <header class="info-head">
          <div><strong>使用播放列表</strong><span>导入、筛选与播放</span></div>
          <button class="help-x" onclick={() => (showHelp = false)} aria-label="关闭说明">×</button>
        </header>
        <p>导入本地 .m3u / .m3u8 文件、http(s) 订阅地址或扫描媒体目录后，按分组、搜索与排序选台；本地文件全程本地解析，不上传。</p>
        <dl>
          <dt>本地导入</dt><dd>拖入或粘贴路径；支持 ~ 开头，UTF-8 直读、GBK 转码，上限 16 MiB / 5000 条。也可粘贴 http(s) 订阅地址由宿主下载解析。</dd>
          <dt>媒体目录</dt><dd>填入本地目录递归扫描视频/音频（深度 4、上限 5000 条），由本地文件源插件提供。</dd>
          <dt>播放形态</dt><dd>内置在主窗口视频区播放，当前筛选组成为播放队列；外置另开独立原生窗口，关窗即停。</dd>
          <dt>我的播放列表</dt><dd>默认只保存本地文件/目录路径或订阅地址（上限 20 个），重启后自动恢复上次列表；打开时重新读取来源。拖入或临时选择的文件仅本次使用，不保存；带 token/密钥参数的订阅地址默认仅本次使用。移除记录不会删除源文件，移除后 6 秒内可撤销；面板可导出/导入 fluxhub-playlists.json（含 token 地址的导出会先确认明文落盘，覆盖恢复需二次确认），设置备份也会附带来源元数据。面板内按 Esc 收起。</dd>
          <dt>直链下载</dt><dd>需要时展开下载面板，下载后可导入为播放列表。</dd>
          <dt>重新加载</dt><dd>保留当前分组、搜索、排序、收藏筛选与选中，重新读取磁盘上的源文件、目录或订阅地址，并提示新增/移除数量。</dd>
          <dt>快捷键</dt><dd>/ 搜索、Esc 清空搜索或取消起播、方向键与 Enter 操作列表。</dd>
        </dl>
        <div class="info-acts"><button class="v-btn sm" onclick={() => (showHelp = false)}>知道了</button></div>
      </div>
    {/if}
  </div>

  {#if driverOff || (data && (data.truncated || data.warning)) || notice || (playing !== null && playSlow)}
    <div class="notices">
      {#if playing !== null && playSlow}
        <div class="banner v-banner warn col flush" role="status">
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
        <div class="banner v-banner warn flush">
          <span class="msg">
            <b>文件共 {data.total} 条，已导入前 {data.count} 条</b>
            <span>超出上限的部分未导入；已导入条目仍可搜索与播放</span>
          </span>
        </div>
      {/if}
      {#if data?.warning}
        <div class="banner v-banner warn flush">
          <span class="msg"><span title={data.warning}>{data.warning}</span></span>
        </div>
      {/if}
      {#if notice}
        <div class="banner v-banner ok flush" role="status">{notice}</div>
      {/if}
    </div>
  {/if}

  {#if libOpen}
    <div
      class="lib-panel"
      id="playlist-library"
      role="region"
      aria-label="我的播放列表"
      data-focus-group="playlist-library"
      bind:this={libPanelEl}
      onkeydown={onLibraryKey}
    >
      <div class="lib-head">
        <b>我的播放列表</b>
        <span class="lib-sub">只保存来源路径或订阅地址（上限 {LIBRARY_MAX} 个），打开时重新读取；移除不会删除源文件</span>
        <span class="lib-tools">
          <button
            class="v-btn sm ghost"
            onclick={exportLibrary}
            disabled={$playlistLibrary.length === 0 || libBusy}
            aria-label="导出我的播放列表来源备份到 fluxhub-playlists.json"
            title="导出我的播放列表到 fluxhub-playlists.json（只含来源引用元数据）"
          >导出</button>
          <button
            class="v-btn sm ghost"
            bind:this={libImportBtn}
            onclick={() => libFileInput?.click()}
            disabled={libBusy}
            aria-label="从 fluxhub-playlists.json 导入我的播放列表来源"
            title="导入 fluxhub-playlists.json（按来源去重合并，不覆盖现有库）"
          >{libBusy ? '读取中…' : '导入'}</button>
          <button class="v-btn sm ghost lib-close" onclick={toggleLibrary}>收起</button>
        </span>
        <input
          bind:this={libFileInput}
          type="file"
          accept=".json,application/json"
          onchange={(e) => void pickLibraryFile(e)}
          hidden
        />
      </div>
      {#if libExportConfirm}
        <div class="lib-confirm" role="alertdialog" aria-label="确认导出我的播放列表">
          <span class="lib-confirm-text">
            备份为明文 JSON：将写入 {$playlistLibrary.length} 个来源，其中
            <b>{sensitiveLibraryCount($playlistLibrary)}</b> 个订阅地址带 token/密钥参数，请妥善保管备份文件。
          </span>
          <span class="lib-tools">
            <button class="v-btn sm primary" onclick={exportLibrary}>确认导出</button>
            <button class="v-btn sm ghost" onclick={cancelExportLibrary}>取消</button>
          </span>
        </div>
      {/if}
      {#if libError}
        <div class="banner v-banner err flush" role="alert">
          <span class="msg"><b>我的播放列表</b><span title={libError}>{libError}</span></span>
        </div>
      {/if}
      {#if libPending}
        <div class="lib-confirm" role="alertdialog" aria-label="确认导入我的播放列表">
          <span class="lib-confirm-text">
            「{libPending.name}」：合并导入可新增 {libPending.merge.added} 个（重复 {libPending.merge.duplicate} / 无效 {libPending.merge.invalid} / 超限 {libPending.merge.overflow}）；
            覆盖恢复得到 {libPending.replace.imported} 个来源（重复 {libPending.replace.duplicate} / 无效 {libPending.replace.invalid} / 超限 {libPending.replace.overflow}）{libPending.replaceDropped > 0 ? `，将移除现有 ${libPending.replaceDropped} 个来源` : ''}。覆盖不会删除源文件。
          </span>
          <span class="lib-tools">
            <button class="v-btn sm primary" onclick={confirmLibraryImport} disabled={libPending.merge.added === 0}>合并导入</button>
            <button
              class="v-btn sm ghost lib-danger"
              class:confirming={libReplaceConfirm}
              onclick={replaceLibraryFromBackup}
              disabled={libPending.replace.imported === 0}
            >{libReplaceConfirm ? `确认覆盖${libPending.replaceDropped > 0 ? `（移除 ${libPending.replaceDropped}）` : ''}` : '覆盖恢复'}</button>
            <button class="v-btn sm ghost" onclick={cancelLibraryImport}>取消</button>
          </span>
        </div>
      {/if}
      {#if libUndo}
        <div class="lib-undo" role="status">
          <span class="lib-undo-text">已移除「{libUndo.name}」（源文件未删除）</span>
          <button class="v-btn sm ghost lib-undo-btn" onclick={undoLibraryRemove}>撤销</button>
        </div>
      {/if}
      {#if $playlistLibrary.length === 0}
        <p class="v-empty-inline">还没有保存的播放列表。用路径、目录或订阅地址导入并勾选「保存到我的播放列表」即可常驻这里。</p>
      {:else}
        <div class="lib-list">
          {#each $playlistLibrary as entry (entry.id)}
            {@const active = isActiveEntry(entry)}
            <div class="lib-row v-tile plain" data-lib-id={entry.id} class:failed={!!entry.lastError} class:current={active}>
              {#if libEditingId === entry.id}
                <form class="lib-rename" onsubmit={(e) => { e.preventDefault(); void commitRename(entry.id); }}>
                  <input
                    class="path v-input mono lib-name-input"
                    bind:value={libEditName}
                    maxlength={LIBRARY_NAME_MAX}
                    aria-label={`重命名 ${entry.name}`}
                    onkeydown={(e) => {
                      if (e.key === 'Escape') {
                        e.stopPropagation();
                        void cancelRename();
                      }
                    }}
                  />
                  <button class="v-btn sm primary" type="submit">保存</button>
                  <button class="v-btn sm ghost" type="button" onclick={() => void cancelRename()}>取消</button>
                </form>
              {:else}
                <button
                  class="lib-open"
                  onclick={() => onLibraryClick(entry)}
                  disabled={loading || reloading}
                  title={active && canReload ? `重新读取并保留当前筛选与选中：${entry.source}` : `打开 ${entry.source}`}
                >
                  <span class="lib-main">
                    <span class="lib-title">
                      <b>{entry.name}</b>
                      {#if active}<span class="lib-current">当前</span>{/if}
                      <span class="lib-kind">{libraryKindLabel(entry.kind)}</span>
                      {#if entry.lastError}
                        <span class="lib-badge">源不可用</span>
                      {:else if entry.lastCount !== null}
                        <span class="lib-count">{entry.lastCount} 条</span>
                      {/if}
                    </span>
                    <span class="lib-src" title={entry.source}>{entry.source}</span>
                    {#if entry.lastError}
                      <span class="lib-err" title={entry.lastError}>最近打开失败：{entry.lastError}</span>
                    {/if}
                  </span>
                  <span class="lib-go">
                    {openingLibraryId === entry.id ? '打开中…' : active && canReload ? '刷新' : '打开'}
                  </span>
                </button>
                <div class="lib-acts">
                  <button
                    class="v-btn sm ghost lib-rename-btn"
                    onclick={() => void startRename(entry)}
                    disabled={loading}
                    aria-label={`重命名 ${entry.name}`}
                  >重命名</button>
                  <button
                    class="v-btn sm ghost lib-del"
                    onclick={() => removeLibrary(entry)}
                    disabled={loading}
                    aria-label={`从我的播放列表移除 ${entry.name}`}
                  >移除</button>
                </div>
              {/if}
            </div>
          {/each}
        </div>
      {/if}
    </div>
  {/if}

  {#if !data}
    <div class="import-card" aria-busy={loading}>
      {#if loading}
        <div class="sk-head">
          <b>正在解析…</b>
          <span>{path ? pathLabel : '拖入的文件'}</span>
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
          <b>{dragging ? '松开即可导入' : '还没有内容源，导入本地播放列表、订阅地址或选择文件'}</b>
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
            class="path v-input mono"
            bind:value={path}
            placeholder="粘贴播放列表路径或 http(s) 订阅地址…"
            spellcheck="false"
            aria-label="播放列表文件路径或订阅地址"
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
            class="path v-input mono"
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

        <label
          class="lib-save"
          class:warn={pathSensitive}
          title="只保存来源引用，不复制频道；打开时重新读取源文件/目录/订阅地址"
        >
          <input type="checkbox" bind:checked={saveToLibrary} />
          <span>
            {#if pathSensitive}
              检测到地址含 token/密钥参数，默认仅本次使用（不写入最近导入和我的播放列表）；确认本机安全可手动勾选保存
            {:else if pathIsUrl}
              导入成功后保存到「我的播放列表」（只存订阅地址，最多 {LIBRARY_MAX} 个；取消勾选则仅本次使用）
            {:else}
              导入成功后保存到「我的播放列表」（只存来源路径，最多 {LIBRARY_MAX} 个；取消勾选则仅本次使用）
            {/if}
          </span>
        </label>

        <DownloadPanel onImport={importDownloadedFile} />

        {#if error}
          <div class="banner v-banner err col flush" role="alert">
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
              {@const urlRecent = isPlaylistUrl(r)}
              {@const parts = splitPath(r)}
              {@const rName = urlRecent ? librarySourceName(r) : parts.name}
              <div class="ritem-row">
                <button class="ritem" title={r} onclick={() => void importList(r)}>
                  <span class="rtext">
                    <span class="rname">{rName}</span>
                    {#if urlRecent}<span class="rdir">网络订阅</span>{:else if parts.dir}<span class="rdir">{parts.dir}</span>{/if}
                  </span>
                  <span class="rgo">导入</span>
                </button>
                <button
                  class="rremove focus-corner"
                  onclick={() => removeRecent(r)}
                  title="移除这条记录"
                  aria-label={`移除最近导入：${rName}`}
                ><UiIcon name="close" size={12} /></button>
              </div>
            {/each}
          </div>
        {/if}
      {/if}
    </div>
  {:else}
    {#if playError}
      <div class="banner v-banner err stage-banner" role="status">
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
            onclick={() => {
              if (playError) void copyUrl(playError.url);
            }}
          >{copiedUrl === playError.url ? '已复制 ✓' : '复制地址'}</button>
          <button class="bx" aria-label="关闭错误提示" use:tip={{ text: '关闭', key: 'Esc', placement: 'top' }} onclick={() => (playError = null)}><UiIcon name="close" size={12} /></button>
        </div>
      </div>
    {/if}

    {#if error}
      <div class="banner v-banner err stage-banner" role="alert">
        <span class="ico" aria-hidden="true">!</span>
        <div class="msg">
          <b>{errorTitle || '无法重新加载'}</b>
          <span title={error}>{error}</span>
        </div>
        <div class="bacts">
          {#if canReload}
            <button class="v-btn sm ghost" onclick={() => void reloadCurrent()}>重试</button>
          {/if}
          <button class="bx" aria-label="关闭错误提示" use:tip={{ text: '关闭', key: 'Esc', placement: 'top' }} onclick={clearTransient}><UiIcon name="close" size={12} /></button>
        </div>
      </div>
    {/if}

    {#if dlOpen}
      <div class="dl-drawer"><DownloadPanel onImport={importDownloadedFile} /></div>
    {/if}

    <div class="bench" class:noside={!hasGroups}>
      {#if hasGroups}
        <aside class="side" data-focus-group="playlist-groups">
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
        <div class="tbar" data-focus-group="playlist-tools">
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
          <button
            class="v-btn sm fav-toggle"
            class:on={favOnly}
            aria-pressed={favOnly}
            title={favOnly ? '正在只看收藏，点击显示全部频道' : `只看已收藏频道（当前列表 ${favCount} 条）`}
            onclick={() => setFavOnly(!favOnly)}
          >
            <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M8 2.2 9.8 5.9 13.8 6.5 10.9 9.3 11.6 13.3 8 11.4 4.4 13.3 5.1 9.3 2.2 6.5 6.2 5.9z" /></svg>
            收藏{favCount > 0 ? ` ${favCount}` : ''}
          </button>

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
        <div class="rows" bind:this={rowsEl} onscroll={onRowsScroll} onclick={onRowsClick} role="listbox" tabindex="-1" aria-label="播放列表频道" data-focus-group="playlist-rows">
          {#if visible.length === 0}
            <div class="v-empty fill">
              <span class="v-empty-ico" aria-hidden="true">
                <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round">
                  <path d="M8 6h12M8 12h12M8 18h12" />
                  <circle cx="4" cy="6" r="1.3" fill="currentColor" stroke="none" />
                  <circle cx="4" cy="12" r="1.3" fill="currentColor" stroke="none" />
                  <circle cx="4" cy="18" r="1.3" fill="currentColor" stroke="none" />
                </svg>
              </span>
              <b class="v-empty-title">{favOnly ? '没有已收藏的频道' : '这个分组还没有频道'}</b>
              {#if favOnly}
                <span class="v-empty-sub">
                  {group !== null || queryApplied.trim()
                    ? '当前分组或搜索条件下没有已收藏的频道'
                    : '还没有收藏的频道：点频道右侧的星标即可收藏'}
                </span>
                <div class="v-empty-ops">
                  <button class="v-btn sm" onclick={showAllFromFavEmpty}>查看全部频道</button>
                </div>
              {:else if queryApplied.trim()}
                <span class="v-empty-sub">当前搜索「<em>{queryApplied.trim()}</em>」无匹配，清空搜索可看全部</span>
                <div class="v-empty-ops">
                  <button class="v-btn sm" onclick={clearSearch}>清空搜索 <kbd>Esc</kbd></button>
                </div>
              {:else if group !== null}
                <span class="v-empty-sub">换一个分组或回到「全部」看看</span>
                <div class="v-empty-ops">
                  <button class="v-btn sm" onclick={() => setGroup(null)}>查看全部</button>
                </div>
              {:else}
                <span class="v-empty-sub">选一个文件重新导入，或点上方「重试」</span>
              {/if}
            </div>
          {:else}
            <div class="rows-inner" style={`padding-top:${win.topPad}px;padding-bottom:${win.bottomPad}px`}>
              {#each rendered as row, i (row.key)}
                {@const item = row.main}
                {@const displayPos = win.start + i + 1}
                {@const fav = favUrls.has(item.url)}
                <div
                  class="row v-row"
                  data-row={row.key}
                  class:on={selectedIndex === row.key}
                  role="option"
                  aria-selected={selectedIndex === row.key}
                  tabindex={rowTabStop === row.key ? 0 : -1}
                  title={titleIsUrl(item) ? '' : item.title}
                  onclick={() => selectItem(item)}
                  ondblclick={(e) => onRowDblClick(e, item)}
                  onkeydown={(e) => onRowKey(e, item)}
                >
                  <span class="idx">{displayPos}</span>
                  <span class="lg">
                    {#if item.logo && !logoFailed[row.key]}
                      <img
                        src={item.logo}
                        alt=""
                        loading="lazy"
                        decoding="async"
                        onerror={() => {
                          logoFailed[row.key] = true;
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
                        {#if row.lines.length > 1}<span class="chip alt" title={`同台 ${row.lines.length} 条线路：起播失败会自动换线`}>{row.lines.length} 线</span>{/if}
                        {#if row.lines.some((l) => l.url === $lastPlayed?.url)}<span class="v-tag pill accent">上次</span>{/if}
                        {#if hasGroups && group === null}<span class="chip">{item.group}</span>{/if}
                      </span>
                    {:else}
                      <span class="tt">
                        <b title={item.title}>
                          {#each highlight(item.title) as part, k (k)}{#if part.hit}<mark>{part.text}</mark>{:else}{part.text}{/if}{/each}
                        </b>
                        {#if row.lines.length > 1}<span class="chip alt" title={`同台 ${row.lines.length} 条线路：起播失败会自动换线`}>{row.lines.length} 线</span>{/if}
                        {#if row.lines.some((l) => l.url === $lastPlayed?.url)}<span class="v-tag pill accent">上次</span>{/if}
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
                      class:on={selectedIndex === row.key}
                      onclick={(e) => { e.stopPropagation(); void play(item); }}
                      onkeydown={onPlayBtnKey}
                      disabled={playing !== null}
                      aria-label={`播放 ${item.title || item.url}`}
                      title={playing !== null ? '正在起播另一条，请稍候或取消' : `播放（队列 ${rowCount} 台）`}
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
                {#if $lastPlayed?.url === selected.url}<span class="v-tag pill accent">上次</span>{/if}
                {#if hasGroups}<span class="chip">{selected.group}</span>{/if}
                {#if selectedRow && selectedRow.lines.length > 1}
                  <span class="orig" title={`该台在列表里共 ${selectedRow.lines.length} 条线路，起播失败按顺序换线`}>#{selected.index + 1} 起 · {selectedRow.lines.length} 线</span>
                {:else if selected.index + 1 !== selectedPos}
                  <span class="orig">原始 #{selected.index + 1}</span>
                {/if}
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
                title={playing !== null ? '正在起播另一条，请稍候或取消' : `播放（队列 ${rowCount} 台）`}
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

  /* 富提示条：底色/语义字/左侧 3px 等级色条走 shell 的 .v-banner，这里只保留「标题 + 说明 + 操作」的排布。 */
  .banner {
    margin: 0;
    display: flex; flex-wrap: wrap; align-items: center; gap: 5px 6px;
    padding: 7px 8px; border-radius: 8px; font-size: var(--fs-12); line-height: 1.45;
  }
  .notices .banner { flex: none; }
  .stage-banner { flex: none; margin: 8px 10px 0; }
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
  /* 路径框视觉走 shell 的 .v-input（.mono 等宽），这里只留「占满剩余宽度」。 */
  .path { flex: 1 1 auto; min-width: 0; }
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
  /* 行尾「清空」是 19px 高的次级文字按钮：视觉保持小，命中区纵向扩到 --ctl-h-sm，
     免得在收起状态下一行两三个字只有 19px 可点（实测是整页唯一低于 24px 的目标）。 */
  .recent-clear { position: relative; }
  .recent-clear::after {
    content: '';
    position: absolute;
    left: 0;
    top: 50%;
    width: 100%;
    height: var(--ctl-h-sm);
    transform: translateY(-50%);
  }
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
  .fav-toggle { display: inline-flex; align-items: center; gap: 4px; }
  .fav-toggle svg { width: 13px; height: 13px; fill: none; stroke: currentColor; stroke-width: 1.4; stroke-linejoin: round; }
  .fav-toggle.on { border-color: var(--accent-edge); background: var(--accent-soft); color: var(--text-1); }
  .fav-toggle.on svg { fill: var(--accent); stroke: var(--accent); }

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
    box-sizing: border-box; outline: none;
  }
  /* 行派选中态（灰底 + 左侧 3px 强调条）与焦点环走 shell 的 .v-row。 */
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
  /* 「上次」标签走 shell 的 .v-tag.pill.accent；.chip 是行内键名，样式不同义，保留。 */
  .chip {
    flex: none; padding: 1px 7px; border-radius: 6px; background: var(--chip-bg); color: var(--text-2);
    font-size: var(--fs-11); line-height: 1.5; white-space: nowrap; overflow: hidden;
    text-overflow: ellipsis; max-width: 120px;
  }
  .row.on .chip { background: var(--surface-3); color: var(--text-1); }
  /* 同台多线路徽标（R82）：与分组键名同用 .chip，靠颜色区分「这是线路数，不是组名」。 */
  .chip.alt { background: var(--chip-bg); color: var(--accent-weak); font-variant-numeric: tabular-nums; }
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

  /* 空态卡面走 shell 的 .v-empty 家族，这里只保留搜索词高亮与键帽这两处局部细节。 */
  .v-empty-sub em { font-style: normal; color: var(--text-1); }
  .v-empty-ops kbd { font: var(--fs-10) ui-monospace, SFMono-Regular, Menlo, monospace; padding: 0 4px; border: 1px solid var(--card-border); border-radius: 4px; color: var(--text-2); margin-left: 4px; }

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

  /* ── 我的播放列表（来源引用库） ─────────────────────────── */
  .lib-panel {
    flex: none; display: flex; flex-direction: column; gap: 8px;
    padding: 10px 12px; border: 1px solid var(--card-border); border-radius: 12px;
    background: var(--card-bg);
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
  }
  :global([data-theme="C"]) .lib-panel { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .lib-head { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .lib-head b { flex: none; font-size: var(--fs-13); font-weight: 600; }
  .lib-sub { flex: 1 1 auto; min-width: 0; color: var(--text-2); font-size: var(--fs-11); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .lib-close { flex: none; }
  .lib-tools { flex: none; display: flex; align-items: center; gap: 2px; }
  .lib-confirm {
    display: flex; align-items: center; gap: 8px; flex-wrap: wrap;
    padding: 8px 10px; border: 1px solid var(--warn-border, var(--card-border)); border-radius: 8px;
    background: var(--surface-2);
  }
  .lib-confirm-text { flex: 1 1 220px; min-width: 0; color: var(--text-1); font-size: var(--fs-11); line-height: 1.55; }
  .lib-danger:hover:not(:disabled) { color: var(--err-fg); }
  .lib-danger.confirming {
    color: var(--err-fg);
    border-color: var(--err-border, var(--card-border-strong));
    background: var(--err-bg, var(--surface-2));
  }
  /* 移除后的撤销条：只占一行，与确认条同底色，不抢列表视线。 */
  .lib-undo {
    display: flex; align-items: center; gap: 8px;
    padding: 4px 4px 4px 10px; border: 1px solid var(--card-border); border-radius: 8px;
    background: var(--surface-2);
  }
  .lib-undo-text { flex: 1 1 auto; min-width: 0; color: var(--text-1); font-size: var(--fs-11); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .lib-undo-btn { flex: none; }
  /* 空态一句话走 shell 的 .v-empty-inline。 */
  .lib-list { display: flex; flex-direction: column; gap: 4px; max-height: 236px; overflow: auto; }
  .lib-row {
    display: flex; align-items: center; gap: 4px; padding: 2px 4px 2px 2px;
  }
  /* 边/底/选中态走 shell 的 .v-tile；failed / current 是本地状态名，映射到同一口径。 */
  .lib-row.failed { border-color: var(--err-border, var(--card-border-strong)); }
  .lib-row.current { background: var(--accent-soft); border-color: var(--accent-edge, var(--card-border)); }
  .lib-open {
    flex: 1 1 auto; min-width: 0; display: flex; align-items: center; gap: 8px;
    padding: 4px 6px; border: 0; border-radius: 6px; background: transparent;
    color: var(--text-1); font: inherit; text-align: left; cursor: pointer;
  }
  .lib-open:disabled { opacity: .55; cursor: default; }
  .lib-main { flex: 1 1 auto; min-width: 0; display: flex; flex-direction: column; gap: 2px; }
  .lib-title { display: flex; align-items: center; gap: 6px; min-width: 0; }
  .lib-title b { min-width: 0; font-size: var(--fs-12); font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .lib-kind, .lib-count, .lib-badge, .lib-current {
    flex: none; padding: 0 5px; border-radius: 4px; font-size: var(--fs-10); line-height: 1.6;
    background: var(--surface-2); color: var(--text-2);
  }
  .lib-current { background: var(--accent); color: var(--text-on-accent); font-weight: 600; }
  .lib-badge { background: var(--err-bg, var(--surface-2)); color: var(--err-fg, var(--text-1)); }
  .lib-src { color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .lib-err { color: var(--err-fg, var(--text-2)); font-size: var(--fs-11); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .lib-go { flex: none; color: var(--accent); font-size: var(--fs-11); font-weight: 600; }
  .lib-acts { flex: none; display: flex; align-items: center; gap: 2px; }
  .lib-del:hover:not(:disabled) { color: var(--err-fg); }
  .lib-rename { flex: 1 1 auto; display: flex; align-items: center; gap: 6px; min-width: 0; }
  .lib-name-input { height: 30px; }
  .lib-save {
    flex: none; display: flex; align-items: flex-start; gap: 7px;
    padding: 0 2px; color: var(--text-2); font-size: var(--fs-11); line-height: 1.5; cursor: pointer;
  }
  .lib-save input { flex: none; margin: 2px 0 0; accent-color: var(--accent); }
  .lib-save.warn { color: var(--warn-fg, var(--warning)); }
  .lib-save.warn input { accent-color: var(--warning); }
  @media (max-width: 767px) {
    .lib-sub { display: none; }
    .lib-acts { flex-direction: column; gap: 0; }
  }
</style>
