<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { get } from 'svelte/store';
  import { bridgeStore, initBridge } from './lib/stores/bridgeStore';
  import { pluginStore, pluginError, scanPlugins } from './lib/stores/pluginStore';
  import { bridge } from './lib/bridge';
  import { readStorage, writeStorage } from './lib/storage';
  import { copyText } from './lib/clipboard';
  import { modalFocus } from './lib/a11y/modalFocus';
  import { jumpFocusGroup, moveFocusSpatial, cycleFocusGroup, type Dir } from './lib/a11y/spatialFocus';
  import { theme, cycleTheme, applyStoredAppearance, THEME_NAMES } from './lib/stores/themeStore';
  import { getSettings, setSettings } from './lib/stores/settingsStore';
  import { initSettingsSync } from './lib/stores/settingsSync';
  import EpgGrid from './lib/components/EpgGrid.svelte';
  import SubtitleDemo from './lib/components/SubtitleDemo.svelte';
  import ReaderDemo from './lib/components/ReaderDemo.svelte';
  import ChronoRail from './lib/components/ChronoRail.svelte';
  import FluxField from './lib/components/FluxField.svelte';
  import ThemeDemo from './lib/components/ThemeDemo.svelte';
  import SettingsView from './lib/components/SettingsView.svelte';
  import StateMemoryDemo from './lib/components/StateMemoryDemo.svelte';
  import MarketView from './lib/components/MarketView.svelte';
  import SourceManager from './lib/components/SourceManager.svelte';
  import VodHub from './lib/components/VodHub.svelte';
  import CrashNotice from './lib/components/CrashNotice.svelte';
  import PlaylistImport from './lib/components/PlaylistImport.svelte';
  import { playerMode } from './lib/stores/playerMode';
  import SlotHost from './lib/components/SlotHost.svelte';
  import { setPlayerContext, clearPlayerContext, playerContext, type RelayHint } from './lib/stores/playerContext';
  import { clearPlayQueue } from './lib/stores/playQueue';
  import { denyPlayback, clearPlaybackDenied } from './lib/stores/playbackDenied';
  import PlaybackDeniedNotice from './lib/components/PlaybackDeniedNotice.svelte';
  import { installRemote, showOsd, showOsdLevel, cancelVoiceForPlayback } from './lib/stores/remote';
  import { chronoSearchRequest } from './lib/stores/chronoSearch';
  import { globalSearchRequest } from './lib/stores/globalSearchRequest';
  import { remoteBackRequest, remoteHomeRequest } from './lib/stores/remoteNav';
  import { globalSearchIndex, epgSearchEntries, ensureMarketSearchRepo, requestGlobalJump } from './lib/stores/globalSearch';
  import { epgChannels, epgProgrammes } from './lib/stores/epgStore';
  import {
    DEFAULT_SEARCH_LIMIT, KIND_META, KIND_ORDER, normalizeRecentQueries, pushRecentQuery, searchGlobal,
    type GlobalAction, type GlobalEntry, type GlobalKind,
  } from './lib/stores/globalSearchModel';
  import { createHighlighter } from './lib/stores/playlistModel';
  import { requestReader } from './lib/stores/readerTarget';
  import { runVodSearch } from './lib/stores/vodStore';
  import {
    sourceConfig, initSourceStore, applySourceProgress, applySourceAlert,
    consumeStartupRefresh, consumePendingRefresh, sourcePendingNotice,
  } from './lib/stores/sourceStore';
  import { alertDetail, alertText, badgeFromConfig } from './lib/stores/sourceModel';
  import RemoteOsd from './lib/components/RemoteOsd.svelte';
  import UiIcon from './lib/components/UiIcon.svelte';
  import ShortcutHelp from './lib/components/ShortcutHelp.svelte';
  import { tooltip as tip } from './lib/a11y/tooltip';
  import { matchViewShortcut, viewShortcut, type ViewId } from './lib/shortcuts';

  /* 视图清单即左导航（§7A.3 区域 4：150w · 项高 38 · 13px/500 · 选中左 2px 蓝条）。
     顺序按「日常主路径」排：先看（时间轴/播放列表/内容场），再管（市场/节目单/字幕/阅读），
     最后是演示与调试。 */
  const NAV: { id: ViewId; label: string; hint: string; icon: string; group: string }[] = [
    { id: 'chrono', label: '时间轴', hint: '主页 · 今日内容安排', icon: 'timeline', group: '主页' },
    { id: 'playlist', label: '播放列表', hint: '导入 m3u / m3u8', icon: 'list', group: '观看' },
    { id: 'vod', label: '点播', hint: '点播源与片库', icon: 'film', group: '观看' },
    { id: 'flux', label: '内容场', hint: '语义图谱', icon: 'nodes', group: '观看' },
    { id: 'market', label: '插件市场', hint: '安装与启停', icon: 'grid', group: '管理' },
    { id: 'epg', label: '节目单', hint: 'XMLTV 网格', icon: 'calendar', group: '管理' },
    { id: 'source', label: '源管理', hint: '直播源爬取', icon: 'broadcast', group: '管理' },
    { id: 'subtitle', label: '双语字幕', hint: '译文与字幕轨', icon: 'captions', group: '管理' },
    { id: 'reader', label: '阅读器', hint: '书籍与批注', icon: 'book', group: '管理' },
    { id: 'memory', label: '状态记忆', hint: '五域还原', icon: 'history', group: '系统' },
    { id: 'theme', label: '主题', hint: '三主题 / 双密度', icon: 'sun', group: '系统' },
    { id: 'settings', label: '设置', hint: '外观 / 播放 / 存储', icon: 'sliders', group: '系统' },
    { id: 'debug', label: '调试壳', hint: 'Bridge 与播放', icon: 'terminal', group: '系统' },
  ];

  /** 全局搜索的视图条目（与左导航同一份 NAV，改导航文案时搜索同步跟随）。 */
  const GSEARCH_RECENT_KEY = 'fluxhub.gsearch.recent';
  function readGsearchRecent(): string[] {
    try {
      const raw = readStorage(GSEARCH_RECENT_KEY);
      return raw ? normalizeRecentQueries(JSON.parse(raw)) : [];
    } catch {
      return [];
    }
  }

  const GLOBAL_VIEW_ENTRIES: GlobalEntry[] = NAV.map((item) => ({
    key: `view:${item.id}`,
    kind: 'view',
    title: item.label,
    titleLower: item.label.toLowerCase(),
    subtitle: `${item.group} · ${item.hint}`,
    search: `${item.label} ${item.group} ${item.hint}`.toLowerCase(),
    action: { type: 'view', view: item.id },
  }));

  /* 侧栏线性图标（24 网格 / 1.7 描边）：与手机页签同一套画法，不依赖字体字形（WebKit 缺 emoji）。 */
  const NAV_ICONS: Record<string, string[]> = {
    timeline: ['M3 12h18', 'M15 7.5v9', 'M19 9.5v5'],
    list: ['M8 6h12', 'M8 12h12', 'M8 18h12'],
    film: ['M3 5h18v14H3z', 'M7 5v14', 'M17 5v14', 'M3 10h4', 'M3 14h4', 'M17 10h4', 'M17 14h4'],
    nodes: ['M16.6 11.2l-4 4.4', 'M9 8.6L15 8.8', 'M8.2 9.2l1.3 6.1'],
    grid: ['M11 4H5.6A1.6 1.6 0 0 0 4 5.6V11h7z', 'M20 4h-5.4A1.6 1.6 0 0 0 13 5.6V11h7z', 'M11 13H4v5.4A1.6 1.6 0 0 0 5.6 20H11z', 'M20 13h-7v7h5.4A1.6 1.6 0 0 0 20 18.4z'],
    calendar: ['M3 5h18v15a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1z', 'M3 10h18', 'M8 3v4', 'M16 3v4'],
    broadcast: ['M8.4 8.4a5 5 0 0 0 0 7.2', 'M15.6 8.4a5 5 0 0 1 0 7.2', 'M5.6 5.6a9 9 0 0 0 0 12.8', 'M18.4 5.6a9 9 0 0 1 0 12.8', 'M12 10.6a1.4 1.4 0 1 0 0 2.8 1.4 1.4 0 0 0 0-2.8z'],
    captions: ['M3 5h18v14H3z', 'M7 15h4', 'M13 15h4', 'M7 11h10'],
    book: ['M4 5.5A2.5 2.5 0 0 1 6.5 3H20v16H6.5A2.5 2.5 0 0 0 4 21.5z', 'M4 19a2.5 2.5 0 0 1 2.5-2.5H20'],
    history: ['M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17z', 'M12 7.5V12l3 2'],
    sun: ['M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8z', 'M12 2.5v2', 'M12 19.5v2', 'M4.9 4.9l1.4 1.4', 'M17.7 17.7l1.4 1.4', 'M2.5 12h2', 'M19.5 12h2', 'M4.9 19.1l1.4-1.4', 'M17.7 6.3l1.4-1.4'],
    sliders: ['M4 7h10', 'M18 7h2', 'M4 12h4', 'M12 12h8', 'M4 17h10', 'M18 17h2'],
    terminal: ['M3 4h18v16H3z', 'M7 9l3 3-3 3', 'M13 15h4'],
  };

  function navMark(id: string): string {
    return NAV_ICONS[id]?.join(' ') ?? '';
  }

  /* 调试壳调用记录：最近在前，带时间与成败（失败行标红）。上限 30 条，
     早先 8 条且只有字符串——多打几条命令就把关键那条挤掉了。 */
  type LogRow = { t: string; text: string; err?: boolean; ms?: number };
  let log = $state<LogRow[]>([{ t: '', text: '等待宿主就绪…' }]);
  let busy = $state(false);
  /* 调试台：命令名 + JSON 参数（真发 bridge.sendCommand）；事件探测走 bridge.probeNativeEvents。 */
  let dbgCmd = $state('host_info');
  let dbgArgs = $state('{}');
  let dbgErr = $state('');
  let copied = $state(false);
  /* 第二轮加强：耗时、命令历史（↑↓ 回溯）、只看失败。 */
  let onlyErr = $state(false);
  let cmdHistory = $state<string[]>([]);
  let histAt = $state(-1);
  let errCount = $derived(log.filter((l) => l.err).length);
  let shownLog = $derived(onlyErr ? log.filter((l) => l.err) : log);
  const DBG_COMMANDS = [
    'host_info', 'ping', 'plugin_scan_all', 'settings_get', 'plugin_config_list',
    'plugin_config_export', 'epg_channels', 'input_state', 'slots_resolve', 'subtitle_query',
    'relay_status',
  ];
  let view = $state<ViewId>('chrono');
  /** 视图返回栈（R36）：遥控「返回」按停留顺序回退到上一个视图，上限 20。
      同一视图重复 go 不入栈——否则返回要按两次才动，遥控用户会以为键坏了。 */
  const VIEW_STACK_CAP = 20;
  let viewHistory = $state<ViewId[]>([]);
  /** 方向键 → 空间方向（遥控四方向与物理键盘同一条路径）。 */
  const ARROW_DIR: Record<string, Dir | undefined> = {
    ArrowLeft: 'left',
    ArrowRight: 'right',
    ArrowUp: 'up',
    ArrowDown: 'down',
  };
  /** 全局搜索关键词（跨视图/播放列表/节目单/点播/插件/设置/源/阅读）。 */
  let query = $state('');
  let gsearchOpen = $state(false);
  let gsearchActive = $state(0);
  let gsearchExpanded = $state<GlobalKind | null>(null);
  let gsearchRecent = $state<string[]>(readGsearchRecent());
  let phoneSearchOpen = $state(false);
  let phoneSearchEl = $state<HTMLInputElement | null>(null);
  // 左导航单一焦点组里当前停靠的条目：视图 id（如 'settings'）或分组标题键（`grp:管理`）。
  let railFocused = $state<string>('chrono');
  /* 快捷键面板（? / 顶栏键盘按钮）与顶栏搜索输入框句柄（Ctrl+K 聚焦）。 */
  let helpOpen = $state(false);
  let searchEl = $state<HTMLInputElement | null>(null);

  /* ── 三套骨架容器（§7.2 断点表 / §898 三形态映射）────────────────────────
     桌面 ≥1280：顶 56 + 左 150 + 底 76；平板 768–1279：左导航 200 + 60/40 可拖拽
     （中缝 6px 抓手，比例钳制 40/60–70/30 并记忆）；手机 <768：顶 44 避刘海 +
     底部四页签 + 抽屉 92%。**只改容器与密度**——圆角、六态、图标网格、文案、
     焦点环条件三形态共用同一令牌与组件。 */
  type Form = 'desktop' | 'tablet' | 'phone';
  let form = $state<Form>('desktop');
  let splitRatio = $state(0.6);
  /* 768–1023 平板竖屏是单栏 + 抽屉；1024–1279 横屏才走 60/40 双栏（§679–681）。 */
  let splitAvail = $state(true);
  let moreOpen = $state(false);
  /* 平板竖屏 768–1023（§680「单栏+抽屉」）：一根竖栏都放不下，导航与说明各走抽屉。
     两者互斥——同一时刻只允许一层抽屉，否则关闭顺序会乱。 */
  let portrait = $state(false);
  let drawer = $state<'none' | 'nav' | 'info'>('none');

  /* 手机底部四页签（§7.2「底部四页签」只给四个位置，其余视图走顶栏「更多」抽屉）。
     图标用内联 SVG：这台机器的 WebKit 缺 emoji 字形，靠字体渲染会出豆腐块。 */
  const PHONE_TABS: { id: ViewId; label: string; icon: string }[] = [
    { id: 'chrono', label: '时间轴', icon: 'timeline' },
    { id: 'flux', label: '内容场', icon: 'nodes' },
    { id: 'market', label: '市场', icon: 'grid' },
    { id: 'settings', label: '设置', icon: 'sliders' },
  ];

  /* 平板右栏（「解释/配置/详情」）逐视图的说明与常用操作——
     这一栏不是装饰：规格要求平板双栏的右 40% 承担解释职责，桌面则由浮层承担。 */
  const META: Record<ViewId, { about: string; ops: [string, string][] }> = {
    chrono: {
      about: '全局主页：同一时间坐标上并列直播、点播、阅读与音频安排，可从这里检索内容、直达各模块、把待处理内容加入意图队列。',
      ops: [['移动焦点', '← → ↑ ↓'], ['打开', 'Enter / Space'], ['加入意图队列', 'I'], ['回到现在', 'T']],
    },
    playlist: {
      about: '导入 m3u / m3u8 后在这里核对频道名、分组与可用性；解析失败会逐行标出原因。',
      ops: [['搜索频道', '/'], ['换行', '↑ ↓ / PgUp / PgDn'], ['双击试播', '双击行 / 行内播放'], ['关闭浮层 / 取消导入', 'Esc']],
    },
    vod: {
      about: '点播：配置 Xtream / LibreTV 点播源（不内置任何源），探活入库后浏览片库、跨源搜索、看剧集分集；观看进度记入观看记录，可续播或接下一集。',
      ops: [['搜索片名', '搜索框 Enter'], ['打开详情', '点击海报卡'], ['起播 / 下一集', '详情底部主按钮'], ['关闭抽屉', 'Esc']],
    },
    flux: {
      about: '语义图谱：节点按语义半径分层、再按屏幕扇区轮转分页；方向键在节点间移动，Enter 看详情。',
      ops: [['移动节点', '方向键'], ['详情弹层', 'Enter / Space'], ['翻页', 'PgUp / PgDn'], ['收起详情', 'Esc']],
    },
    market: {
      about: '插件市场：从本地仓库或 .fxp 文件安装，安装前检查权限与签名（未签名 / 危险权限 / 主版本更新先二次确认），新插件默认停用；详情里给权限人话解释与版本信息。',
      ops: [['搜索插件', '/'], ['打开详情', '点击插件名'], ['启用 / 停用', '开关（Enter / Space）'], ['关闭详情', 'Esc']],
    },
    epg: {
      about: 'XMLTV 节目单网格：当天各频道的节目排在同一时间轴上，正在播的用软底 + 左侧竖条标出，焦点只用描边。',
      ops: [['换节目', '← →'], ['换频道行', '↑ ↓'], ['翻屏', 'PgUp / PgDn'], ['收起详情', 'Esc']],
    },
    source: {
      about: '直播源爬取：发现源 → 采集 → 验效 → 择优 → 发布，多源聚合成一份播放列表；失败保留上一版并可回滚。',
      ops: [['添加发现源', '输入框 Enter'], ['刷新并发布 / 回滚', '点击按钮（二次确认）'], ['关闭说明', 'Esc']],
    },
    subtitle: {
      about: '双语字幕与字幕轨：主字幕轨与译文 pill 互斥显示，可整份导入 SRT / VTT / ASS 解析并翻译；字幕失效时降级只留原文。',
      ops: [['播放 / 暂停', 'Space'], ['上一句 / 下一句', '← →'], ['关闭导入面板', 'Esc']],
    },
    reader: {
      about: '阅读器三栏：左目录、中间正文、右侧朗读与 AI 卡。纸面主题独立，切观影主题不会把纸面染黑。',
      ops: [['上一章', '← / PgUp'], ['下一章', '→ / PgDn'], ['切换章节', '点击目录条目']],
    },
    memory: {
      about: '五域状态记忆：主页焦点、内容场权重、图谱视图、播放器、侧栏开合；写入快照后重启逐项还原，并有冲突兜底。',
      ops: [['写入快照', 'S'], ['还原快照', 'L'], ['清空', 'Del']],
    },
    theme: {
      about: 'A 纯黑 / B 柔光 / C 浅色。切主题只切令牌与透明度，版面不重排。',
      ops: [['循环主题', 'T'], ['切换密度（单档 / 紧凑）', 'D'], ['导出令牌', 'E']],
    },
    settings: {
      about: '外观、播放、语音播报、桌宠、阅读、翻译与 AI、插件、存储与诊断八组设置；改动即时写入并同步内核库，换壳后仍能恢复。',
      ops: [['搜索设置', 'Ctrl+K'], ['恢复默认', 'R'], ['只看已改', 'F'], ['导出配置', 'E']],
    },
    debug: {
      about: '调试壳：命令往返、事件订阅、插件清单都走真链路，不是演示数据。',
      ops: [['探测宿主', 'Enter'], ['命令台发送', 'Enter / ↑↓ 历史'], ['播放测试片', 'P'], ['扫描插件 / 只看失败', 'S / F']],
    },
  };

  function measure() {
    const w = window.innerWidth;
    const next: Form = w < 768 ? 'phone' : w < 1280 ? 'tablet' : 'desktop';
    // 离开手机形态时必须收掉抽屉，否则回到桌面会留一层无主浮层。
    if (next !== 'phone') moreOpen = false;
    portrait = w >= 768 && w < 1024;
    if (!portrait) drawer = 'none';
    splitAvail = w >= 1024;
    form = next;
    /* 五档字号缩放（§856）：≥1920 ×1.15；768–1023 ×0.95；其余 ×1。
       挂在根元素而不是 .shell 上——播放页整屏切走后不在 .shell 里，
       字号若跟着壳体走，进出播放页会跳一次大小。 */
    document.documentElement.dataset.typeScale = w >= 1920 ? '115' : w >= 768 && w < 1024 ? '95' : '100';
  }

  /* 平板中缝拖拽：钳制 .4–.7（§898「比例钳制 40/60–70/30」），松手才写盘。 */
  let dragStartX = 0;
  let dragStartRatio = 0.6;

  function splitDown(e: PointerEvent) {
    dragStartX = e.clientX;
    dragStartRatio = splitRatio;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }
  function splitMove(e: PointerEvent) {
    if ((e.buttons & 1) === 0) return;
    const host = (e.currentTarget as HTMLElement).parentElement;
    if (!host) return;
    const usable = Math.max(1, host.clientWidth - 6);
    const next = dragStartRatio + (e.clientX - dragStartX) / usable;
    splitRatio = Math.min(0.7, Math.max(0.4, next));
  }
  function splitUp() {
    writeStorage('fluxhub.splitRatio', String(splitRatio));
  }

  /* 内置播放页：宿主起原生视频面后推 `player:opened`，这里整屏切过去——
     视频区要尽量大，左边导航与底栏都让位；关播后回到进来前的视图。

     `component` 由宿主从 `view` 插槽的解析结果里带回来（core.mpv 的 manifest 声明），
     本文件不再硬编码「播放页就是 PlayerView」——那正是插件化的关键一步。 */
  let player = $state<{ title: string; url: string; component: string; plugin: string } | null>(null);
  let beforePlayer = $state<ViewId>('playlist');
  /** 主区滚动容器（所有视图共用同一个 `<main>`，切视图必须同步回顶）。 */
  let mainEl = $state<HTMLElement | null>(null);

  let current = $derived(NAV.find((n) => n.id === view) ?? NAV[0]);
  let providersOn = $derived($pluginStore.filter((p) => p.enabled).length);

  /** 扫描插件并留一条调用记录：工具条按钮与键盘 S 共用，按下去要在日志里看得到结果。 */
  async function rescanPlugins(): Promise<void> {
    await scanPlugins();
    const list = get(pluginStore);
    record(`plugin_scan_all → ${list.length} 个插件 · 启用 ${list.filter((p) => p.enabled).length}`);
  }
  /* 自带第二栏/多列的宽视图（时间轴队列 / 播放列表 / 点播 / 内容场图谱 / 市场网格 / EPG 时间轴 / 阅读器侧栏）：
     平板再套 40% 会变成三栏并把内容切断，所以它们占满全宽。
     60/40 分栏只给单栏视图（source / subtitle / memory / theme / settings / debug）——
     右栏是「说明 / 常用操作 / 环境」，与竖屏说明抽屉同源。 */
  const WIDE_VIEWS: ViewId[] = [
    'chrono', 'playlist', 'vod', 'flux', 'market', 'epg', 'reader',
  ];
  let wideView = $derived(WIDE_VIEWS.includes(view));
  /** 源管理的失效提醒徽标：由配置里 `health[].notified` 派生，不另存一份状态。 */
  const sourceBadge = $derived(badgeFromConfig($sourceConfig));
  let splitOn = $derived(form === 'tablet' && splitAvail && !wideView);

  // ── 左导航分组：分组可折叠（持久化到 localStorage）；顶栏搜索已升级为全局搜索，不再过滤左栏 ──
  type NavItem = (typeof NAV)[number];
  const NAV_GROUP_ORDER: string[] = Array.from(new Set(NAV.map((n) => n.group)));
  const NAV_COLLAPSE_KEY = 'fluxhub.nav.collapsed';
  function readCollapsedGroups(): string[] {
    try {
      const raw = localStorage.getItem(NAV_COLLAPSE_KEY);
      if (!raw) return [];
      const parsed: unknown = JSON.parse(raw);
      if (!Array.isArray(parsed)) return [];
      // 初始视图在「主页」组：启动时该组保持展开，避免当前页在导航里不可见。
      return NAV_GROUP_ORDER.filter((g) => parsed.includes(g) && g !== NAV[0].group);
    } catch {
      return [];
    }
  }
  let collapsedGroups = $state<string[]>(readCollapsedGroups());
  function persistCollapsedGroups(): void {
    try {
      localStorage.setItem(NAV_COLLAPSE_KEY, JSON.stringify(collapsedGroups));
    } catch {
      // 存储不可用时折叠只在当前会话生效。
    }
  }
  /** 完整分组（左栏、竖屏导航抽屉与手机「全部视图」共用；折叠只隐藏桌面左栏的子项）。 */
  let navGroupedAll = $derived(
    NAV_GROUP_ORDER.map((group) => ({ group, gi: NAV_GROUP_ORDER.indexOf(group), items: NAV.filter((n) => n.group === group) })).filter(
      (g) => g.items.length > 0,
    ),
  );
  /** 桌面左栏渲染用分组：折叠组只留标题按钮。 */
  let railGrouped = $derived.by(() => {
    const out: Array<{ group: string; gi: number; items: NavItem[]; collapsed: boolean; count: number; active: boolean }> = [];
    for (const g of navGroupedAll) {
      const collapsed = collapsedGroups.includes(g.group);
      out.push({
        group: g.group,
        gi: g.gi,
        items: collapsed ? [] : g.items,
        collapsed,
        count: g.items.length,
        active: g.items.some((n) => n.id === view),
      });
    }
    return out;
  });
  type RailEntry = { key: string; group: string; kind: 'group' | 'item'; id?: ViewId };
  /** 左栏可聚焦条目（分组标题 + 视图项），方向键/Home/End/翻组都在这上面走。 */
  let railEntries = $derived.by(() => {
    const out: RailEntry[] = [];
    for (const g of railGrouped) {
      out.push({ key: `grp:${g.group}`, group: g.group, kind: 'group' });
      for (const item of g.items) out.push({ key: item.id, group: g.group, kind: 'item', id: item.id });
    }
    return out;
  });
  /** 当前可 Tab 进入的那一项（roving tabindex 的不动点）：焦点被筛掉/折叠时优先回当前视图，
      再退首个条目——否则整组按钮全 -1，键盘就再也进不了左导航。 */
  let railStop = $derived.by(() => {
    const keys = railEntries.map((e) => e.key);
    if (keys.includes(railFocused)) return railFocused;
    const active = railEntries.find((e) => e.id === view);
    return active?.key ?? keys[0] ?? railFocused;
  });
  function toggleGroup(group: string): void {
    collapsedGroups = collapsedGroups.includes(group)
      ? collapsedGroups.filter((g) => g !== group)
      : [...collapsedGroups, group];
    persistCollapsedGroups();
  }
  function expandGroup(group: string): void {
    if (!collapsedGroups.includes(group)) return;
    collapsedGroups = collapsedGroups.filter((g) => g !== group);
    persistCollapsedGroups();
  }
  function railEntryEl(key: string): HTMLElement | null {
    if (key.startsWith('grp:')) {
      const gi = NAV_GROUP_ORDER.indexOf(key.slice(4));
      return gi >= 0 ? document.getElementById(`nav-grp-${gi}`) : null;
    }
    return document.getElementById(`nav-${key}`);
  }
  /** 竖屏导航抽屉 / 手机「全部视图」打开时把当前视图行滚进可视区（焦点由 modalFocus 落在 .active 行）。 */
  $effect(() => {
    if (drawer !== 'nav' && !moreOpen) return;
    requestAnimationFrame(() => {
      const row = document.querySelector<HTMLElement>(
        drawer === 'nav' ? '.nav-drawer .drawer-row.active' : '.sheet .sheet-row.active',
      );
      row?.scrollIntoView({ block: 'center', behavior: 'auto' });
    });
  });

  // ── 全局搜索（跨视图/频道/节目单/点播/插件/设置/源/阅读）─────────────────
  // 节目单索引按需拼接：面板关闭且无关键词时不读 EPG store，EPG 数据加载不会提前构造 2 万条搜索条目。
  // R34：拼接结果与分类条数按「基座索引 + 节目单索引 + 是否并入节目单」三键缓存。
  // 早先每次按键都重建 2.9 万条数组并全量统计一遍分类条数（实测约 1.7ms/按键），
  // 现在输入词变化只重跑检索本身。
  const NO_EPG_ENTRIES: GlobalEntry[] = [];
  type GsearchIndexView = {
    base: GlobalEntry[];
    epg: GlobalEntry[];
    withEpg: boolean;
    list: GlobalEntry[];
    stats: { kind: GlobalKind; label: string; count: number }[];
  };
  let gsearchIndexCache: GsearchIndexView | null = null;
  function gsearchIndexView(base: GlobalEntry[], epg: GlobalEntry[], withEpg: boolean): GsearchIndexView {
    const cached = gsearchIndexCache;
    if (cached && cached.base === base && cached.epg === epg && cached.withEpg === withEpg) return cached;
    const list = withEpg ? [...base, ...epg] : base;
    const counts = new Map<GlobalKind, number>();
    for (const e of list) counts.set(e.kind, (counts.get(e.kind) ?? 0) + 1);
    const stats = KIND_ORDER.map((kind) => ({ kind, label: KIND_META[kind].label, count: counts.get(kind) ?? 0 }));
    gsearchIndexCache = { base, epg, withEpg, list, stats };
    return gsearchIndexCache;
  }
  const gsearchBaseEntries = $derived([...GLOBAL_VIEW_ENTRIES, ...$globalSearchIndex]);
  const gsearchView = $derived.by(() => {
    const withEpg = gsearchOpen || query.trim() !== '';
    const epg = withEpg ? epgSearchEntries($epgChannels, $epgProgrammes) : NO_EPG_ENTRIES;
    return gsearchIndexView(gsearchBaseEntries, epg, withEpg);
  });
  const gsearchAllEntries = $derived(gsearchView.list);
  const globalResult = $derived.by(() => {
    const res = searchGlobal(gsearchAllEntries, query, DEFAULT_SEARCH_LIMIT, gsearchExpanded ?? undefined);
    return { ...res, flat: res.groups.flatMap((g) => g.items) };
  });
  const gsearchCursor = $derived(Math.min(gsearchActive, Math.max(0, globalResult.flat.length - 1)));
  const gsearchHl = $derived(createHighlighter(globalResult.terms));
  const globalScopeStats = $derived(gsearchView.stats);
  // 输入词或打开状态变化时，键盘游标回落到首条，并把「展开全部」收回到默认。
  $effect(() => {
    query;
    gsearchOpen;
    gsearchActive = 0;
    gsearchExpanded = null;
  });

  function persistGsearchRecent(): void {
    try {
      writeStorage(GSEARCH_RECENT_KEY, JSON.stringify(gsearchRecent));
    } catch {
      // 存储不可用时最近搜索只在当前会话生效。
    }
  }
  function useRecentQuery(q: string): void {
    query = q;
    gsearchExpanded = null;
    gsearchActive = 0;
    gsearchOpen = true;
    (phoneSearchOpen ? phoneSearchEl : searchEl)?.focus();
  }
  function clearRecentSearches(): void {
    gsearchRecent = [];
    persistGsearchRecent();
  }
  function clearSearchQuery(): void {
    query = '';
    gsearchExpanded = null;
    gsearchActive = 0;
    gsearchOpen = true;
    (phoneSearchOpen ? phoneSearchEl : searchEl)?.focus();
  }

  function openGlobalSearch(): void {
    gsearchOpen = true;
    void ensureMarketSearchRepo();
  }
  function focusGlobalSearch(): void {
    if (form === 'phone') {
      void openPhoneSearch();
      return;
    }
    openGlobalSearch();
    if (searchEl) {
      searchEl.focus();
      searchEl.select();
    }
  }
  async function openPhoneSearch(): Promise<void> {
    phoneSearchOpen = true;
    gsearchOpen = true;
    void ensureMarketSearchRepo();
    await tick();
    phoneSearchEl?.focus();
  }
  function closeGlobalSearch(clearQuery = true, restorePhoneFocus = false): void {
    const wasPhone = phoneSearchOpen;
    gsearchOpen = false;
    phoneSearchOpen = false;
    gsearchActive = 0;
    if (clearQuery) query = '';
    if (wasPhone && restorePhoneFocus) {
      requestAnimationFrame(() => document.getElementById('phone-search-btn')?.focus());
    }
  }
  function onGlobalSearchInput(): void {
    gsearchOpen = true;
    void ensureMarketSearchRepo();
  }
  function moveGlobalSearch(delta: number): void {
    const len = globalResult.flat.length;
    if (!len) return;
    gsearchActive = (gsearchCursor + delta + len) % len;
  }
  function onGlobalSearchKey(e: KeyboardEvent): void {
    if (e.isComposing) return;
    const flat = globalResult.flat;
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      moveGlobalSearch(1);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      moveGlobalSearch(-1);
    } else if (e.key === 'Home' && flat.length) {
      e.preventDefault();
      gsearchActive = 0;
    } else if (e.key === 'End' && flat.length) {
      e.preventDefault();
      gsearchActive = flat.length - 1;
    } else if (e.key === 'Enter') {
      e.preventDefault();
      const hit = flat[gsearchCursor];
      if (hit) void executeGlobalAction(hit.action);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      closeGlobalSearch(true, true);
    } else if (e.key === 'Tab') {
      // 失焦走 Tab 时收起面板（不拦截默认焦点移动）；鼠标点击则由 window pointerdown 兜底。
      gsearchOpen = false;
    }
  }
  function onGlobalSearchPointer(e: PointerEvent): void {
    if (!gsearchOpen && !phoneSearchOpen) return;
    const target = e.target as Element | null;
    if (target && target.closest('.search, .phone-search-layer')) return;
    closeGlobalSearch(true, false);
  }
  async function goSettingsGroup(groupId: string): Promise<void> {
    go('settings');
    await tick();
    requestAnimationFrame(() => {
      const head = document.getElementById(groupId);
      const card = head?.closest<HTMLElement>('section.card') ?? head?.closest<HTMLElement>('section') ?? head;
      if (card) scrollMainToElement(card);
    });
  }
  async function executeGlobalAction(action: GlobalAction): Promise<void> {
    const wasPhone = phoneSearchOpen;
    const picked = query.trim();
    if (picked) {
      gsearchRecent = pushRecentQuery(gsearchRecent, picked);
      persistGsearchRecent();
    }
    closeGlobalSearch(true, false);
    switch (action.type) {
      case 'view':
        go(action.view);
        break;
      case 'settings':
        await goSettingsGroup(action.groupId);
        break;
      case 'playlist':
        requestGlobalJump({ kind: 'playlist', query: action.query });
        go('playlist');
        break;
      case 'favorite':
        requestGlobalJump({ kind: 'playlist', query: action.title, url: action.url });
        go('playlist');
        break;
      case 'library':
        requestGlobalJump({ kind: 'library', id: action.id, name: action.name });
        go('playlist');
        break;
      case 'market':
        requestGlobalJump({ kind: 'market', query: action.query });
        go('market');
        break;
      case 'epg':
        requestGlobalJump({ kind: 'epg', channelId: action.channelId, startMs: action.startMs });
        go('epg');
        break;
      case 'source':
        go('source');
        break;
      case 'vod':
        go('vod');
        void runVodSearch(action.query);
        break;
      case 'book':
        requestReader({ bookId: action.bookId, chapterId: action.chapterId, offset: action.offset });
        go('reader');
        break;
    }
    if (wasPhone) requestAnimationFrame(() => document.getElementById('phone-search-btn')?.focus());
  }

  function record(message: string, err = false, ms?: number) {
    log = [{ t: new Date().toLocaleTimeString(), text: message, err, ms }, ...log].slice(0, 30);
  }

  async function run(name: string, args: Record<string, unknown> = {}) {
    busy = true;
    const t0 = performance.now();
    try {
      // P0-A：起播前先取消在听的语音（本地作废 + 壳侧 cancel）；壳侧 play_open 也一样兜底。
      if (name === 'play_open') await cancelVoiceForPlayback();
      const result = await bridge.sendCommand(name, args);
      record(`${name} → ${JSON.stringify(result)}`, false, Math.round(performance.now() - t0));
      // 起播成功后撤掉上一次的拒绝提示——否则提示条会一直挂着误导人。
      if (name === 'play_open') clearPlaybackDenied();
    } catch (error) {
      const reason = String((error as Error)?.message ?? error);
      record(`${name} → ${reason}`, true, Math.round(performance.now() - t0));
      // 播放被拒不能只写进底部日志（用户根本看不到）：提到全局提示条，
      // 原因照抄宿主、并给一键去设置的回退路径。
      if (name === 'play_open') denyPlayback(reason);
    } finally {
      busy = false;
    }
  }

  /** 调试台发送：先校验参数是 JSON 对象，再走与按钮同一条 run（真往返、同日志）。 */
  async function runConsole(): Promise<void> {
    const name = dbgCmd.trim();
    if (!name) {
      dbgErr = '先填命令名（或从下拉里选一条）';
      return;
    }
    let args: Record<string, unknown> = {};
    const raw = dbgArgs.trim();
    if (raw) {
      try {
        const parsed: unknown = JSON.parse(raw);
        if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) {
          dbgErr = '参数必须是 JSON 对象，例如 {"path":"E:/video/test.mp4"}';
          return;
        }
        args = parsed as Record<string, unknown>;
      } catch (error) {
        dbgErr = `参数不是合法 JSON：${String((error as Error)?.message ?? error)}`;
        return;
      }
    }
    dbgErr = '';
    // 历史留最近 20 条、去连续重复；发出去才记（校验失败不算一条命令）。
    if (cmdHistory[cmdHistory.length - 1] !== name) {
      cmdHistory = [...cmdHistory, name].slice(-20);
    }
    histAt = -1;
    await run(name, args);
  }

  /** 命令名输入框：↑↓ 回溯历史，Enter 直接发送（不必先点按钮）。 */
  function cmdKey(e: KeyboardEvent): void {
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      if (cmdHistory.length === 0) return;
      histAt = histAt < 0 ? cmdHistory.length - 1 : Math.max(0, histAt - 1);
      dbgCmd = cmdHistory[histAt];
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      if (histAt < 0) return;
      histAt += 1;
      if (histAt >= cmdHistory.length) {
        histAt = -1;
        dbgCmd = '';
      } else {
        dbgCmd = cmdHistory[histAt];
      }
    } else if (e.key === 'Enter') {
      e.preventDefault();
      void runConsole();
    }
  }

  /** 原生事件探测：订阅早已建立（onMount），这里让壳回发一条真实事件，看它是否进日志。 */
  async function probeEvents(): Promise<void> {
    if (!bridge.probeNativeEvents) {
      record('native_event_probe 不可用：当前壳没有该能力', true);
      return;
    }
    try {
      await bridge.probeNativeEvents();
      record('native_event_probe → 已发出，等待事件回流（见下一条 event 记录）');
    } catch (error) {
      record(`native_event_probe → ${String((error as Error)?.message ?? error)}`, true);
    }
  }

  function clearLog(): void {
    onlyErr = false;
    log = [{ t: new Date().toLocaleTimeString(), text: '日志已清空' }];
  }

  async function copyLog(): Promise<void> {
    const text = log.map((l) => `${l.t} ${l.text}`.trim()).join('\n');
    if (!(await copyText(text))) {
      record('复制失败：剪贴板不可用', true);
      return;
    }
    copied = true;
    setTimeout(() => (copied = false), 1600);
  }

  /** 全栈快捷键：全局导航（Ctrl+数字 / Ctrl+K / Ctrl+, / Ctrl+Shift+T / ?）先于输入态判定，
      组字中不抢键；单键（[ ] 与调试壳 Enter/P/S/F）仍只在非输入态、非修饰键下生效。
      R37 扩出的 Alt 族（← / Home / = / - / 0）与 F1 也不产生文本，同样放在输入态之前——
      在搜索框里调字号、退一层是常见诉求，不该先让用户点出输入框。
      R38 只加了 F6 / Shift+F6（切换焦点分组）：不产生文本，放在输入态之前；
      组内移动不另设键，交给 Tab（原生）与 ←↑↓→（R36 的空间导航）。 */
  function onAppKey(event: KeyboardEvent): void {
    // 遥控「返回」给组件补的那次合成 Esc（见 dispatchEscapeToComponents）只给组件用：
    // App 自己看到它必须让路，否则就成了「替组件关浮层」+「自己退一层」。
    if ((event as KeyboardEvent & { __fluxhubSynth?: boolean }).__fluxhubSynth) return;
    // 快捷键面板打开时只收口（Esc / ? / F1），背后视图按键一律不响应。
    if (helpOpen) {
      if (event.key === 'Escape' || event.key === 'F1' || (!event.ctrlKey && !event.metaKey && !event.altKey && event.key === '?')) {
        event.preventDefault();
        helpOpen = false;
      }
      return;
    }
    if (player) return;
    const el = event.target as HTMLElement | null;
    const typing = !!el && !!el.closest('input, textarea, select, [contenteditable="true"]');
    const mod = event.ctrlKey || event.metaKey;
    /* F1 与 `?` 同义（笔记本键盘没有 shift+/ 的直觉路径）：不产生文本，输入框内也认。 */
    if (event.key === 'F1' && !mod && !event.altKey) {
      event.preventDefault();
      helpOpen = true;
      return;
    }
    /* F6 / Shift+F6（R38）：按 DOM 顺序在焦点分组之间循环——浏览器与读屏里
       "切换区域"的通用键位。与遥控 ←/→ 的几何整组跳互补：竖排单列里
       "右边没有东西"不等于"没有下一块"。 */
    if (event.key === 'F6' && !mod && !event.altKey) {
      if (cycleFocusGroup(event.shiftKey ? -1 : 1)) event.preventDefault();
      return;
    }
    if (!event.isComposing && mod && !event.altKey) {
      const jump = matchViewShortcut(event);
      if (jump) {
        event.preventDefault();
        go(jump);
        return;
      }
      if (event.shiftKey && event.key.toLowerCase() === 't') {
        event.preventDefault();
        cycleTheme();
        return;
      }
      if (event.shiftKey && event.key.toLowerCase() === 'd') {
        event.preventDefault();
        toggleDensity();
        return;
      }
      if (event.shiftKey && event.key.toLowerCase() === 'm') {
        event.preventDefault();
        toggleMotion();
        return;
      }
      if (!event.shiftKey && (event.key === ',' || event.code === 'Comma')) {
        event.preventDefault();
        go('settings');
        return;
      }
      if (!event.shiftKey && event.key.toLowerCase() === 'k') {
        // 设置页的 Ctrl+K 归设置搜索（SettingsView 自己处理），这里让路不重复抢焦点。
        if (view === 'settings') return;
        event.preventDefault();
        focusGlobalSearch();
        return;
      }
    }
    /* Alt 族（R37）：返回 / 主页 / 文字缩放三档。
       不碰 Ctrl+ +/- / Ctrl+0——那是 WebView2 自带的整页缩放加速键，页面拦不住，
       同一组键两边都会响应，看起来就是「按一下缩两次」。AltGr 在 Windows 上是
       Ctrl+Alt，外层 `!mod` 已经把它挡掉。 */
    if (event.altKey && !mod && !event.isComposing) {
      if (event.key === 'ArrowLeft') {
        event.preventDefault();
        goBack(false, true);
        return;
      }
      if (event.key === 'Home') {
        event.preventDefault();
        goHome();
        return;
      }
      if (event.key === '0' || event.code === 'Digit0') {
        event.preventDefault();
        setTextScale(1);
        return;
      }
      if (event.key === '=' || event.key === '+' || event.code === 'Equal') {
        event.preventDefault();
        stepTextScale(1);
        return;
      }
      if (event.key === '-' || event.key === '_' || event.code === 'Minus') {
        event.preventDefault();
        stepTextScale(-1);
        return;
      }
    }
    /* 原生滑杆的取舍（R36）：range 上 ←/→ 调值（原生语义），↑/↓ 用来"离开这个控件"。
       不单独放行的话 `typing` 会把方向键全交给原生控件，遥控一旦停到滑杆上就再也走不掉
       （遥控没有 Tab）。 */
    if (
      el?.closest('input[type="range"]') &&
      !mod && !event.altKey && !event.shiftKey && !event.isComposing && !event.defaultPrevented
    ) {
      const dir = ARROW_DIR[event.key];
      if (dir === 'up' || dir === 'down') {
        event.preventDefault();
        moveFocusSpatial(dir) || jumpFocusGroup(dir);
        return;
      }
    }
    if (typing) return;
    /* 视图循环（R37）：[ / ] 在非输入态按左栏顺序前后走一屏（两端绕回）。
       用 code 兜底——中文输入法或非 US 布局下 key 不一定给到方括号。 */
    if (!mod && !event.altKey && !event.shiftKey && !event.isComposing && !event.defaultPrevented) {
      const bracket = event.key === '[' || event.code === 'BracketLeft' ? -1
        : event.key === ']' || event.code === 'BracketRight' ? 1
        : 0;
      if (bracket) {
        event.preventDefault();
        cycleView(bracket as 1 | -1);
        return;
      }
    }
    /* 遥控四方向（R36）：组件自己处理过的键已经 preventDefault，全局层只补位。
       ←/→ 先整组跳（跨卡片/面板），组内没有可跳的再退化成同组内空间移动；
       ↑/↓ 反过来——先在作用域里找上方/下方的邻居，到顶/到底才整组跳。
       所有分支都尊重 defaultPrevented，一次按键永远只产生一次焦点移动。 */
    if (!mod && !event.altKey && !event.shiftKey && !event.isComposing && !event.defaultPrevented && !gsearchOpen) {
      const dir = ARROW_DIR[event.key];
      if (dir) {
        const moved =
          dir === 'left' || dir === 'right'
            ? jumpFocusGroup(dir) || moveFocusSpatial(dir)
            : moveFocusSpatial(dir) || jumpFocusGroup(dir);
        if (moved) {
          event.preventDefault();
          return;
        }
      }
    }
    /* 返回键（R36）：与遥控「返回」同一套逐层逻辑。放在输入态之后——输入框里的 Esc
       归控件自己（面板收起 / 清空关键词），别在这一层把整页退走。
       判定必须**同步**：App 的 window 监听比组件早跑，此刻浮层还开着 → `goBack` 让路；
       同一事件的后续监听（组件自己的 Esc）随后把它收掉。等一拍再看反而会误判成"没浮层"。 */
    if (event.key === 'Escape' && !mod && !event.altKey && !event.shiftKey && !event.defaultPrevented) {
      if (goBack()) event.preventDefault();
      return;
    }
    if (!mod && !event.altKey && (event.key === '?' || (event.code === 'Slash' && event.shiftKey))) {
      event.preventDefault();
      helpOpen = true;
      return;
    }
    if (view !== 'debug') return;
    if (mod || event.altKey) return;
    if (event.key === 'Enter') {
      if (el && el.closest('button')) return; // 让按钮自己响应 Enter
      event.preventDefault();
      void run('host_info');
    } else if (event.key === 'p' || event.key === 'P') {
      event.preventDefault();
      void run('play_open', { path: '', embedded: $playerMode === 'embedded' });
    } else if (event.key === 's' || event.key === 'S') {
      event.preventDefault();
      void rescanPlugins();
    } else if (event.key === 'f' || event.key === 'F') {
      event.preventDefault();
      onlyErr = !onlyErr;
    }
  }

  /** 切视图。`record=false` 只用于「返回」自身——回退那一步不能再把自己压进栈里。 */
  function go(id: ViewId, record = true) {
    if (record && id !== view) viewHistory = [...viewHistory, view].slice(-VIEW_STACK_CAP);
    view = id;
    railFocused = id;
    // 切视图时收起全局搜索面板（含手机层），避免离开后浮层/关键词残留。
    if (query) query = '';
    gsearchOpen = false;
    phoneSearchOpen = false;
    // 通过快捷键/状态栏/指令跳到被折叠分组里的视图时自动展开，当前页在左栏必须可见。
    const target = NAV.find((n) => n.id === id);
    if (target) expandGroup(target.group);
    helpOpen = false;
    // 抽屉里选中即关（§898「关时禁用」：抽屉关闭后内部焦点组整体不可达）。
    drawer = 'none';
    // 十二个视图共用同一个 `<main>` 滚动容器：切视图不回顶，新视图页头会被继承的
    // 滚动位置裁掉。同步置 0（不 await tick / 不用 smooth）：`goSettingsPlugins`
    // 在 go() 之后自己 await tick + rAF 再滚动到插件分组，异步复位会与它打架。
    if (mainEl) mainEl.scrollTop = 0;
  }

  /** 组件级浮层的选择器：说明面板 / 插件详情 / 操作菜单 / 确认条都落在这四类里。 */
  const OVERLAY_SELECTOR = '[role="dialog"], [role="alertdialog"], [role="menu"], [aria-modal="true"]';

  /**
   * 视图内部是否还有开着的浮层（按**可见性**判定，不看焦点）。
   *
   * 为什么不看焦点：插件详情这类内联面板打开时焦点仍停在触发它的「详情」按钮上，
   * 焦点判定会漏掉它们。App 自己的层（帮助/搜索/抽屉/更多/播放页）在这个函数之前
   * 已经处理完并且节点已移除，所以扫到的都是组件自己的浮层。
   */
  function overlayVisible(): boolean {
    const list = document.querySelectorAll<HTMLElement>(OVERLAY_SELECTOR);
    for (const el of list) {
      if (el.getClientRects().length > 0) return true;
    }
    return false;
  }

  /**
   * 给组件级浮层补一次 Esc：遥控「返回」不经过真实按键，而说明面板 / 插件详情这些
   * 浮层只认自己的 keydown。合成事件带上 `__fluxhubSynth`，App 自己的监听看到它就
   * 让路，免得"替组件按一次 Esc"再触发一遍返回逻辑。
   */
  function dispatchEscapeToComponents(): void {
    const ev = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true });
    (ev as KeyboardEvent & { __fluxhubSynth?: boolean }).__fluxhubSynth = true;
    document.dispatchEvent(ev);
  }

  /**
   * 逐层返回（R36）：遥控「返回」键与 Esc 共用一套层级，顺序按"从最表面往里退"——
   * 快捷键面板 → 全局搜索 → 抽屉 / 更多 → 播放页 → 组件浮层 → 视图返回栈 → 已在主页。
   * 返回 `true` = 消费了这次返回（退掉了一层）；`false` = 已经无层可退。
   * 只在遥控路径上回显 OSD：Esc 是键盘用户，屏幕上再弹一条"返回"反而吵。
   *
   * `synthComponents`（R37）：Alt+← 也是"返回"，但它不是 Esc——组件浮层只认自己的
   * keydown，所以这一路要替它补一次合成 Esc（与遥控返回同一个做法），否则按下去
   * 什么都不发生，看起来像键坏了。
   */
  function goBack(fromRemote = false, synthComponents = fromRemote): boolean {
    if (helpOpen) {
      helpOpen = false;
      return true;
    }
    if (gsearchOpen || phoneSearchOpen) {
      closeGlobalSearch(true, true);
      return true;
    }
    if (drawer !== 'none') {
      drawer = 'none';
      return true;
    }
    if (moreOpen) {
      moreOpen = false;
      return true;
    }
    if (player) {
      closePlayer();
      return true;
    }
    /* 视图内部的浮层（说明 / 详情 / 菜单 / 确认条）归各自组件收。键盘 Esc 走
       `onAppKey` 的延后判定，到这里时浮层通常已经关掉了；遥控返回没有真实按键，
       需要在这里补一次 Esc；补完仍然开着就到此为止，绝不越过它去退视图。 */
    if (overlayVisible()) {
      if (synthComponents) dispatchEscapeToComponents();
      return true;
    }
    const prev = viewHistory[viewHistory.length - 1];
    if (prev) {
      viewHistory = viewHistory.slice(0, -1);
      go(prev, false);
      /* 回退后旧视图的节点已被卸载，焦点会掉到 body——遥控看不到焦点环就等于"失灵"。
         等新视图挂载完，把焦点交给主区第一个可聚焦项（与导航交接同一套口径）。 */
      void tick().then(() => {
        const active = document.activeElement as HTMLElement | null;
        if (!active || active === (document.body as HTMLElement) || !active.isConnected) moveFocusSpatial('down');
      });
      if (fromRemote) showOsd('返回', NAV.find((n) => n.id === prev)?.label ?? prev, 'back');
      return true;
    }
    if (fromRemote) showOsd('返回', '已在主页', 'back');
    return false;
  }

  /** 遥控「主页」：先收掉所有浮层，再回时间轴；本来就在主页时只回显一行，不动焦点。 */
  function goHome(): void {
    helpOpen = false;
    if (gsearchOpen || phoneSearchOpen) closeGlobalSearch(true, false);
    if (drawer !== 'none') drawer = 'none';
    if (moreOpen) moreOpen = false;
    if (player) closePlayer();
    if (view === 'chrono') {
      showOsd('主页', '已在时间轴主页', 'home');
      return;
    }
    go('chrono');
    showOsd('主页', '时间轴', 'home');
  }

  /** 视图按左栏顺序循环（R37 的 `[` / `]`）：到两端绕回，与 Ctrl+1…9 共用同一份 NAV。 */
  function cycleView(delta: 1 | -1): void {
    const i = NAV.findIndex((n) => n.id === view);
    if (i < 0) return;
    const next = NAV[(i + delta + NAV.length) % NAV.length];
    if (next) go(next.id);
  }

  /* ── 外观快捷键（R37）：文字缩放三档 / 密度 / 动效 ──────────────────────
     只经 `setSettings` 写（唯一写入点）：themeStore 的 settings 订阅会把
     dataset.density / motion / textScale 落到根元素，和设置页、深链同一条路径。
     这里自己再碰一次 DOM 就会分裂成两套真值——那正是早先「切了没用」的成因。 */
  const TEXT_SCALES = [1, 1.2, 1.5] as const;

  function setTextScale(next: (typeof TEXT_SCALES)[number]): void {
    setSettings({ appearance: { textScale: next } });
  }

  /** 档位间上/下走一档，到头就停（不绕回：放大到头再按仍然是 150%，比跳回 100% 可预期）。 */
  function stepTextScale(delta: 1 | -1): void {
    const cur = getSettings().appearance.textScale;
    const i = TEXT_SCALES.indexOf(cur);
    const at = i < 0
      ? (delta > 0 ? 1 : 0)
      : Math.min(TEXT_SCALES.length - 1, Math.max(0, i + delta));
    setTextScale(TEXT_SCALES[at]);
  }

  function toggleDensity(): void {
    const cur = getSettings().appearance.density;
    setSettings({ appearance: { density: cur === 'compact' ? 'single' : 'compact' } });
  }

  function toggleMotion(): void {
    const cur = getSettings().appearance.motion;
    setSettings({ appearance: { motion: cur === 'reduce' ? 'system' : 'reduce' } });
  }

  /** 主页快捷入口：组件用 string 承接视图 id，在这里收敛回 ViewId（设计 v0.2 §7 / 复评 R3）。 */
  async function goFromRail(view: string) {
    go(view as ViewId);
    await tick();
    /* 遥控没有 Tab：在导航里"选中即进入"之后，焦点必须跟着进内容区，否则方向键会一直
       困在导航条里（↑↓ 在导航组内循环，←→ 又是折叠分组），用户会觉得换了页面却动不了。 */
    const active = document.activeElement as HTMLElement | null;
    if (active && active.closest('.rail')) moveFocusSpatial('down');
  }

  /* P3c R5 / D11：语音检索时间轴——白名单动作 x.fluxhub.chrono.search 只写请求 store；
     这里负责「无论在哪个视图都切回时间轴主页」一次（query 写入与命中 OSD 由 ChronoRail 做，
     不改 DOM 焦点归属）。按 seq 只处理新请求，用户随后手动离开主页不会被拉回。 */
  let handledSearchSeq = 0;
  $effect(() => {
    const seq = $chronoSearchRequest?.seq ?? 0;
    if (seq > handledSearchSeq) {
      handledSearchSeq = seq;
      if (view !== 'chrono') go('chrono');
    }
  });

  /* R47：语音全局搜索——白名单动作 x.fluxhub.search 只写请求 store；这里把关键词填进顶栏搜索框
     并展开结果面板（浮层，不切视图），随后方向键 + OK 沿用既有全局搜索交互。 */
  let handledGlobalSearchSeq = 0;
  $effect(() => {
    const req = $globalSearchRequest;
    if (!req || req.seq <= handledGlobalSearchSeq) return;
    handledGlobalSearchSeq = req.seq;
    query = req.kw;
    gsearchActive = 0;
    gsearchExpanded = null;
    if (form === 'phone') {
      void openPhoneSearch();
    } else {
      focusGlobalSearch();
    }
  });

  /* R36：遥控「主页 / 返回」与语音检索同款——遥控层只写请求，页面层按 seq 消费。
     遥控层不认识视图栈与浮层层级，这里才是"逐层"的唯一真值。 */
  let handledHomeSeq = 0;
  $effect(() => {
    const seq = $remoteHomeRequest?.seq ?? 0;
    if (seq > handledHomeSeq) {
      handledHomeSeq = seq;
      goHome();
    }
  });
  let handledBackSeq = 0;
  $effect(() => {
    const seq = $remoteBackRequest?.seq ?? 0;
    if (seq > handledBackSeq) {
      handledBackSeq = seq;
      goBack(true);
    }
  });

  /** 主区滚动到指定卡片：手写 rAF 缓动（部分 WebView/自动化环境会忽略 scrollTo smooth）。 */
  function scrollMainToElement(el: HTMLElement, offset = 8): void {
    const host = mainEl;
    if (!host) {
      el.scrollIntoView({ block: 'start', behavior: 'auto' });
      return;
    }
    const target = Math.max(0, el.getBoundingClientRect().top - host.getBoundingClientRect().top + host.scrollTop - offset);
    const reduce =
      window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ||
      document.documentElement.dataset.motion === 'reduce';
    if (reduce) {
      host.scrollTop = target;
      return;
    }
    const from = host.scrollTop;
    const delta = target - from;
    if (Math.abs(delta) < 2) {
      host.scrollTop = target;
      return;
    }
    const started = performance.now();
    const duration = Math.min(260, 140 + Math.abs(delta) / 24);
    const step = (now: number): void => {
      const t = Math.min(1, (now - started) / duration);
      host.scrollTop = from + delta * (1 - Math.pow(1 - t, 3));
      if (t < 1) requestAnimationFrame(step);
      else host.scrollTop = target;
    };
    requestAnimationFrame(step);
  }

  /** 「去启用」统一落点：设置 → 插件（等视图挂载后滚到插件分组）。 */
  async function goSettingsPlugins(): Promise<void> {
    go('settings');
    await tick();
    requestAnimationFrame(() => {
      const head = document.getElementById('grp-plugin');
      const card = head?.closest<HTMLElement>('section.card') ?? head;
      if (card) scrollMainToElement(card);
    });
  }

  /* 左导航是单一焦点组（§7.7 focusGroup.railGroup）：上下键在组内移动，
     不靠 Tab 逐个穿（十个视图要按十次），Tab 直接进主区。
     分组标题也在这条焦点链上：←/→ 折叠/展开所在分组，PgUp/PgDn 按分组跳。 */
  function moveRailFocus(key: string): void {
    railFocused = key;
    railEntryEl(key)?.focus();
  }
  function onRailKey(e: KeyboardEvent, key: string) {
    const list = railEntries;
    const idx = list.findIndex((x) => x.key === key);
    if (idx < 0 || list.length === 0) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      const step = e.key === 'ArrowDown' ? 1 : -1;
      moveRailFocus(list[(idx + step + list.length) % list.length].key);
      return;
    }
    if (e.key === 'Home' || e.key === 'End') {
      e.preventDefault();
      moveRailFocus((e.key === 'Home' ? list[0] : list[list.length - 1]).key);
      return;
    }
    if (e.key === 'PageDown' || e.key === 'PageUp') {
      e.preventDefault();
      const cur = list[idx];
      const gi = railGrouped.findIndex((g) => g.group === cur.group);
      const target = railGrouped[gi + (e.key === 'PageDown' ? 1 : -1)];
      if (!target) return;
      const targetKey = target.collapsed
        ? `grp:${target.group}`
        : (target.items[0]?.id ?? `grp:${target.group}`);
      if (targetKey) moveRailFocus(targetKey);
      return;
    }
    if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
      const entry = list[idx];
      if (entry.kind === 'group') {
        e.preventDefault();
        if (e.key === 'ArrowLeft') toggleGroup(entry.group);
        else expandGroup(entry.group);
      } else if (e.key === 'ArrowLeft') {
        // 在视图项上按左：收起所在分组，焦点交给分组标题，避免焦点落到被隐藏的项上。
        e.preventDefault();
        toggleGroup(entry.group);
        moveRailFocus(`grp:${entry.group}`);
      }
    }
  }

  /** 打开播放页前记住触发元素：关闭后焦点还回原视图的按钮，不落回 body。 */
  let playerReturnFocus: HTMLElement | null = null;

  function openPlayer(
    title: string,
    url: string,
    component = 'core.player.view',
    plugin = 'com.fluxhub.core.mpv',
    relay?: RelayHint,
  ) {
    if (!player) playerReturnFocus = (document.activeElement as HTMLElement | null) ?? null;
    beforePlayer = view;
    // 上下文写 store：插槽渲染本组件时不传 props，靠 store 拿「在播什么」。
    // `kind` 显式清空：这是新会话的起点，绝不能沿用上一个会话残留的条目类型去判直播/点播。
    setPlayerContext({ title, url, onClose: closePlayer, relay, kind: undefined });
    player = { title, url, component, plugin };
  }

  function closePlayer() {
    player = null;
    clearPlayerContext();
    clearPlayQueue();
    view = beforePlayer;
    const back = playerReturnFocus;
    playerReturnFocus = null;
    if (!back) return;
    // 等原视图重新挂载后再还焦点；这期间用 rAF 等一帧，避免 focus 落在已卸载节点上。
    requestAnimationFrame(() => {
      if (back.isConnected && (document.activeElement === document.body || document.activeElement === null)) {
        back.focus({ preventScroll: true });
      }
    });
  }

  onMount(() => {
    // 形态判定放 mount 内：SSR/构建期没有 window，直接读 innerWidth 会炸。
    const stored = Number(readStorage('fluxhub.splitRatio'));
    if (stored >= 0.4 && stored <= 0.7) splitRatio = stored;
    measure();
    window.addEventListener('resize', measure);
    applyStoredAppearance();
    // 首帧用 localStorage（同步、无闪烁）；随后与内核库对账，
    // 把上次退出时写进库里的设置搬回来（换壳/清缓存后仍能恢复）。
    initSettingsSync();
    // 源管理配置：首帧先读 localStorage 缓存（同步、不闪），随后回源对账；
    // 早于进入源管理页加载，是为了让左导航的失效徽标重启后就能按 notified 还原。
    initSourceStore();
    void initBridge().then(() => {
      void scanPlugins();
      void ensureMarketSearchRepo();
    });
    // 启动一次性事件（master §4.6 / §6.2）：拉配置后按后端判定触发启动刷新；
    // 若上次刷新崩溃留下标记，弹浮层提示并可到源管理页回滚。两件事各自消费一次。
    void consumeStartupRefresh().then((fired) => {
      if (fired) record('source: 启动刷新已触发');
      if (consumePendingRefresh()) {
        sourcePendingNotice.set(true);
        showOsd('上次更新未完成', '可到「源管理」回滚到上次好列表，或继续手动刷新');
      }
    });
    const offEvent = bridge.onNativeEvent((event) => {
      record(`event ${event.topic}`);
      if (event.topic === 'player:opened') {
        const p = event.payload as {
          title?: string;
          url?: string;
          embedded?: boolean;
          component?: string;
          plugin?: string;
          relay?: boolean;
          relay_requested?: boolean;
          relay_ffmpeg?: boolean | null;
          relay_error?: string | null;
        };
        // `embedded === false` 是外置播放窗口，页面不切；其余字段缺失时回落到 core.mpv 的声明。
        if (p.embedded !== false) {
          const relay: RelayHint = {
            requested: p.relay_requested === true,
            active: p.relay === true,
            ffmpeg: typeof p.relay_ffmpeg === 'boolean' ? p.relay_ffmpeg : undefined,
            error: typeof p.relay_error === 'string' ? p.relay_error : undefined,
          };
          openPlayer(p.title ?? 'FluxHub 播放', p.url ?? '', p.component ?? 'core.player.view', p.plugin ?? 'com.fluxhub.core.mpv', relay);
        }
      } else if (event.topic === 'player:track') {
        // 播放页切集（上一集/下一集）：只换在播标题/地址，播放页不重挂载。
        const p = event.payload as {
          title?: string;
          url?: string;
          relay?: boolean;
          relay_requested?: boolean;
          relay_error?: string | null;
        };
        const relay: RelayHint = {
          requested: p.relay_requested === true,
          active: p.relay === true,
          // `player:track` 不再探测 FFmpeg：沿用起播时已知的那次结论。
          ffmpeg: get(playerContext).relay?.ffmpeg,
          error: typeof p.relay_error === 'string' ? p.relay_error : undefined,
        };
        if (player) {
          const title = p.title ?? player.title;
          const url = p.url ?? player.url;
          player = { ...player, title, url };
          setPlayerContext({ title, url, relay });
        } else {
          const title = p.title ?? 'FluxHub 播放';
          const url = p.url ?? '';
          openPlayer(title, url, undefined, undefined, relay);
        }
      } else if (event.topic === 'player:closed') {
        player = null;
        clearPlayerContext();
        clearPlayQueue();
      } else if (event.topic === 'pet:cmd') {
        // 桌宠请求（独立进程经宿主管道转发）：主窗口已由宿主前置，这里只做页内导航。
        const p = event.payload as { cmd?: string; view?: string };
        if (p.view === 'settings') {
          if (player) player = null;
          go('settings');
        }
      } else if (event.topic === 'source:progress') {
        // 进度只进 sourceRuntime（store 内 rAF 合并 + 阶段/5% 去重），不触发整页重绘。
        applySourceProgress(event.payload as { stage?: string; done?: number; total?: number });
      } else if (event.topic === 'source:alert') {
        // 失效提醒双路径之一：浮层瞬时（OSD）；另一路徽标由落盘 notified 派生（这里只回源）。
        const p = event.payload as { level?: number; sourceIds?: unknown };
        const level = Number(p.level ?? 0);
        // D9：L2 强提醒升 critical（≥4s、抢占一切）；徽标仍由落盘 notified 派生，OSD 不写它。
        showOsdLevel(alertText(level) || '源失效提醒', alertDetail(level), 'critical', 'source:alert');
        applySourceAlert(p);
      }
    });
    // Windows：订阅已经建立，主动让后端发一次真实 Tauri 事件。
    // `RunEvent::Ready` 早于页面 listen，等不到——探测必须由前端发起。
    if (bridge.platform === 'windows-tauri' && bridge.probeNativeEvents) {
      void bridge.probeNativeEvents().catch((error) => record(`event probe failed: ${String(error)}`));
    }
    const offHole = bridge.onHoleRect((rect) => record(`hole ${rect.width}×${rect.height}`));
    // 抽屉的 Esc 收口并入 `goBack()`（R36 统一层级），这里不再单独挂监听——
    // 两处都拦会让同一次按键关两层（抽屉关完又把视图退走）。
    // 遥控入口：只接管页面没处理的键（音量/静音/媒体/数字/菜单），翻译在宿主。
    const offRemote = installRemote();
    return () => { offEvent(); offHole(); offRemote(); window.removeEventListener('resize', measure); };
  });
</script>

<svelte:window onkeydown={onAppKey} onpointerdown={onGlobalSearchPointer} />

{#snippet navIcon(icon: string)}
  <svg class="nav-ico" viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
    {#if icon === 'timeline'}
      <path d="M3 12h18" /><circle cx="8.5" cy="12" r="2.6" fill="currentColor" stroke="none" /><path d="M15 7.5v9M19 9.5v5" />
    {:else if icon === 'nodes'}
      <circle cx="7" cy="7" r="2.4" /><circle cx="17" cy="9" r="2.4" /><circle cx="10" cy="17.5" r="2.4" />
      <path d="M9 8.6 15 8.8M8.2 9.2l1.3 6.1M15.6 11.2l-4 4.4" />
    {:else if icon === 'grid'}
      <rect x="4" y="4" width="7" height="7" rx="1.6" /><rect x="13" y="4" width="7" height="7" rx="1.6" />
      <rect x="4" y="13" width="7" height="7" rx="1.6" /><rect x="13" y="13" width="7" height="7" rx="1.6" />
    {:else if icon === 'list'}
      <path d="M8 6h12M8 12h12M8 18h12" />
      <circle cx="4" cy="6" r="1.2" fill="currentColor" stroke="none" />
      <circle cx="4" cy="12" r="1.2" fill="currentColor" stroke="none" />
      <circle cx="4" cy="18" r="1.2" fill="currentColor" stroke="none" />
    {:else if icon === 'sliders'}
      <path d="M4 7h10M18 7h2M4 12h4M12 12h8M4 17h10M18 17h2" />
      <circle cx="16" cy="7" r="1.8" fill="currentColor" stroke="none" />
      <circle cx="10" cy="12" r="1.8" fill="currentColor" stroke="none" />
      <circle cx="16" cy="17" r="1.8" fill="currentColor" stroke="none" />
    {:else if icon === 'sun'}
      <circle cx="12" cy="12" r="4" /><path d="M12 2.5v2M12 19.5v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2.5 12h2M19.5 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4" />
    {:else}
      <path d={navMark(icon)} />
    {/if}
  </svg>
{/snippet}

{#if player}
  <!-- 播放页由 `view` 插槽贡献：这里只按 component id 找组件，不认具体是哪个组件。 -->
  <SlotHost
    item={{
      slot: 'view',
      key: 'player',
      plugin_id: player.plugin,
      component: player.component,
      payload: null,
      priority: 0,
      pinned: false,
    }}
  />
{:else}
<div class="shell" data-form={form} class:portrait>
  <!-- 平板竖屏的「说明/配置」抽屉内容：与 60/40 右栏同源，只换容器（§720 允许分化=只改容器与密度）。 -->
  {#snippet inspectorBody()}
    <p class="ins-eyebrow">{current.label}</p>
    <p class="ins-about">{META[view].about}</p>

    <h3 class="ins-h">常用操作</h3>
    <ul class="ins-ops">
      {#each META[view].ops as [name, key]}
        <li><span>{name}</span><kbd>{key}</kbd></li>
      {/each}
    </ul>

    <h3 class="ins-h">环境</h3>
    <dl class="ins-env">
      <div><dt>主题</dt><dd>{THEME_NAMES[$theme]}</dd></div>
      <div><dt>输入</dt><dd>触屏优先 · 无 hover</dd></div>
      <div><dt>宿主</dt><dd>{$bridgeStore.ready ? '已连接' : '未连接'}</dd></div>
    </dl>

    {#if portrait}
      <p class="ins-note">竖屏单栏：右栏收成抽屉，主区回到 100% 宽；抽屉关闭时内部焦点组整体不可达。</p>
    {:else}
      <p class="ins-note">分栏默认 60/40，可拖拽或按 ← → 微调（钳制 40/60–70/30），下次启动沿用上次比例。</p>
    {/if}
  {/snippet}

  {#snippet gsearchPanel()}
    <div class="gsearch-panel" id="gsearch-panel" role="listbox" tabindex="-1" aria-label="全局搜索结果" onmousedown={(e) => e.preventDefault()}>
      {#if !query.trim()}
        <div class="gs-head">
          <strong>全局搜索</strong>
          <span>一次搜遍视图、播放列表与来源库、节目单、点播、插件、设置、直播源与阅读</span>
        </div>
        {#if gsearchRecent.length}
          <div class="gs-sec-head">
            <span>最近搜索</span>
            <button type="button" class="gs-link" onmousedown={(e) => e.preventDefault()} onclick={clearRecentSearches}>清空</button>
          </div>
          <div class="gsearch-recent">
            {#each gsearchRecent as q (q)}
              <button type="button" class="gs-recent" onmousedown={(e) => e.preventDefault()} onclick={() => useRecentQuery(q)} title={`搜索：${q}`}>{q}</button>
            {/each}
          </div>
        {/if}
        <div class="gs-sec-head"><span>搜索范围</span></div>
        <div class="gsearch-scopes">
          {#each globalScopeStats as s (s.kind)}
            <span class="gs-scope"><span>{s.label}</span><em class="num">{s.count}</em></span>
          {/each}
        </div>
        <p class="gs-hint">输入关键词开始搜索 · ↑↓ 选择 · Enter 打开 · Esc 关闭</p>
      {:else if globalResult.flat.length === 0}
        <div class="gs-empty">
          <strong>没有找到「{query.trim()}」相关结果</strong>
          <span>试试频道名、节目名、片名、插件名、设置项（如「语音播报」「备份」）或视图名。</span>
        </div>
      {:else}
        <div class="gs-summary">
          <span>共 <b class="num">{globalResult.total}</b> 条结果</span>
          {#if globalResult.total > globalResult.shown}<span>显示前 {globalResult.shown} 条</span>{/if}
          <span>{globalResult.groups.length} 个分类</span>
        </div>
        <div class="gs-scroll">
          {#each globalResult.groups as group (group.kind)}
            <section class="gs-group" aria-label={group.label}>
              <header class="gs-group-head">
                <span class="gs-kind">{group.label}</span>
                <span class="gs-count num">{group.total}</span>
              </header>
              {#each group.items as item (item.key)}
                {@const idx = globalResult.flat.indexOf(item)}
                <button
                  type="button"
                  id={`gsearch-opt-${idx}`}
                  class="gs-row focus-corner"
                  class:active={idx === gsearchCursor}
                  role="option"
                  aria-selected={idx === gsearchCursor}
                  tabindex="-1"
                  onclick={() => void executeGlobalAction(item.action)}
                  onmouseenter={() => (gsearchActive = idx)}
                >
                  <span class="gs-row-main">
                    <span class="gs-title">{#each gsearchHl(item.title) as part}<span class:mark={part.hit}>{part.text}</span>{/each}</span>
                    {#if item.subtitle}
                      <span class="gs-sub">{#each gsearchHl(item.subtitle) as part}<span class:mark={part.hit}>{part.text}</span>{/each}</span>
                    {/if}
                  </span>
                  <span class="gs-arrow" aria-hidden="true">↵</span>
                </button>
              {/each}
              {#if group.total > group.items.length || (gsearchExpanded === group.kind && group.total > DEFAULT_SEARCH_LIMIT)}
                <div class="gs-more-row">
                  {#if group.total > group.items.length}
                    {#if gsearchExpanded === group.kind}
                      <span class="gs-more-note">已显示 {group.items.length} / {group.total} 条，继续输入关键词可缩小范围</span>
                    {:else}
                      <button type="button" class="gs-more" onmousedown={(e) => e.preventDefault()} onclick={() => (gsearchExpanded = group.kind)}>显示全部 {group.total} 条</button>
                    {/if}
                  {/if}
                  {#if gsearchExpanded === group.kind && group.total > DEFAULT_SEARCH_LIMIT}
                    <button type="button" class="gs-more" onmousedown={(e) => e.preventDefault()} onclick={() => (gsearchExpanded = null)}>收起</button>
                  {/if}
                </div>
              {/if}
            </section>
          {/each}
        </div>
        <p class="gs-hint">↑↓ 选择 · Enter 打开 · Esc 关闭</p>
      {/if}
    </div>
  {/snippet}

  <!-- 顶栏：桌面/平板 56，手机 44（§669 避刘海） -->
  <header class="topbar">
    {#if portrait}
      <!-- 竖屏单栏：导航没有常驻位置，入口回到顶栏 -->
      <button
        class="icon-btn focus-corner"
        onclick={() => (drawer = drawer === 'nav' ? 'none' : 'nav')}
        use:tip={{ text: '视图导航', placement: 'bottom' }}
        aria-label="视图导航"
        aria-expanded={drawer === 'nav'}
      ><UiIcon name="menu" size={17} /></button>
    {/if}
    <button class="brand focus-corner" onclick={() => go('chrono')} use:tip={{ text: '回到时间轴', key: viewShortcut('chrono'), placement: 'bottom' }}>
      <span class="mark" aria-hidden="true"><UiIcon name="play" size={12} /></span>
      <span class="wordmark">FluxHub</span>
    </button>

    <div
      class="search v-field"
      class:gs-open={gsearchOpen}
      role="search"
      use:tip={{ text: '全局搜索：视图 / 播放列表 / 我的播放列表 / 节目单 / 点播 / 插件 / 设置 / 直播源 / 阅读', key: 'Ctrl+K', placement: 'bottom' }}
      onfocusin={openGlobalSearch}
    >
      <UiIcon name="search" size={16} />
      <input
        bind:this={searchEl}
        bind:value={query}
        oninput={onGlobalSearchInput}
        onkeydown={onGlobalSearchKey}
        placeholder="搜索视图、频道、节目、插件、设置…"
        aria-label="全局搜索"
        role="combobox"
        aria-expanded={gsearchOpen}
        aria-controls="gsearch-panel"
        aria-autocomplete="list"
        aria-activedescendant={gsearchOpen && globalResult.flat.length ? `gsearch-opt-${gsearchCursor}` : undefined}
        spellcheck="false"
        autocomplete="off"
      />
      {#if query.trim()}
        <span class="hit num" role="status" title="全局命中条数">{globalResult.total}</span>
        <button type="button" class="search-clear" aria-label="清空搜索词" onmousedown={(e) => e.preventDefault()} onclick={clearSearchQuery}><UiIcon name="close" size={12} /></button>
      {:else}
        <kbd class="search-key" aria-hidden="true">Ctrl K</kbd>
      {/if}
      {#if form !== 'phone' && gsearchOpen}{@render gsearchPanel()}{/if}
    </div>

    <div class="top-actions">
      {#if form === 'phone'}
        <button
          id="phone-search-btn"
          class="icon-btn focus-corner"
          onclick={() => void openPhoneSearch()}
          use:tip={{ text: '全局搜索', placement: 'bottom' }}
          aria-label="全局搜索"
        ><UiIcon name="search" size={17} /></button>
        <button
          class="icon-btn focus-corner"
          onclick={() => (moreOpen = !moreOpen)}
          use:tip={{ text: '全部视图', placement: 'bottom' }}
          aria-label="全部视图"
          aria-expanded={moreOpen}
        ><UiIcon name="more" size={17} /></button>
      {/if}
      {#if portrait}
        <button
          class="icon-btn focus-corner"
          onclick={() => (drawer = drawer === 'info' ? 'none' : 'info')}
          use:tip={{ text: '视图说明与配置', placement: 'bottom' }}
          aria-label="视图说明与配置"
          aria-expanded={drawer === 'info'}
        ><UiIcon name="info" size={17} /></button>
      {/if}
      <button
        class="icon-btn focus-corner"
        onclick={() => (helpOpen = !helpOpen)}
        use:tip={{ text: '键盘快捷键', key: '?', placement: 'bottom' }}
        aria-label="键盘快捷键"
        aria-expanded={helpOpen}
      ><UiIcon name="keyboard" size={17} /></button>
      <button
        class="icon-btn focus-corner"
        onclick={cycleTheme}
        use:tip={{ text: '切换主题：A 纯黑 / B 柔光 / C 浅色', key: 'Ctrl+Shift+T', placement: 'bottom' }}
        aria-label={`当前主题 ${THEME_NAMES[$theme]}，点击切换到下一个`}
      ><UiIcon name="theme" size={17} /></button>
      <span class="badge" class:ok={$bridgeStore.ready} role="status">
        <span class="dot" aria-hidden="true"></span>
        {$bridgeStore.ready ? '宿主已连接' : '宿主未连接'}
      </span>
    </div>
  </header>

  {#if phoneSearchOpen}
    <div
      class="phone-search-layer"
      role="dialog"
      tabindex="-1"
      aria-modal="true"
      aria-label="全局搜索"
      onpointerdown={(e) => { if (e.target === e.currentTarget) closeGlobalSearch(true, true); }}
    >
      <div class="phone-search-box">
        <div class="search phone-search" class:gs-open={gsearchOpen} role="search">
          <UiIcon name="search" size={16} />
          <input
            bind:this={phoneSearchEl}
            bind:value={query}
            oninput={onGlobalSearchInput}
            onkeydown={onGlobalSearchKey}
            placeholder="搜索全部内容…"
            aria-label="全局搜索"
            role="combobox"
            aria-expanded={gsearchOpen}
            aria-controls="gsearch-panel"
            aria-autocomplete="list"
            aria-activedescendant={gsearchOpen && globalResult.flat.length ? `gsearch-opt-${gsearchCursor}` : undefined}
            spellcheck="false"
            autocomplete="off"
          />
          {#if query.trim()}
            <button type="button" class="search-clear" aria-label="清空搜索词" onmousedown={(e) => e.preventDefault()} onclick={clearSearchQuery}><UiIcon name="close" size={12} /></button>
          {/if}
          <button type="button" class="gs-cancel" onclick={() => closeGlobalSearch(true, true)} aria-label="关闭全局搜索">取消</button>
        </div>
        {#if gsearchOpen}{@render gsearchPanel()}{/if}
      </div>
    </div>
  {/if}

  <div class="body">
    <!-- 左 Rail：桌面 150 / 平板 200（§7A.3 区域 4）；手机改底部四页签、平板竖屏改抽屉，这里都不渲染 -->
    {#if form !== 'phone' && !portrait}
    <nav class="rail" aria-label="视图导航">
      {#each railGrouped as g (g.group)}
        <button
          id={`nav-grp-${g.gi}`}
          class="rail-group rail-group-btn focus-corner"
          type="button"
          tabindex={railStop === `grp:${g.group}` ? 0 : -1}
          aria-expanded={!g.collapsed}
          aria-label={`${g.group}，${g.count} 个视图，${g.collapsed ? '已折叠' : '已展开'}${g.active ? '，含当前视图' : ''}`}
          onkeydown={(e) => onRailKey(e, `grp:${g.group}`)}
          onfocus={() => (railFocused = `grp:${g.group}`)}
          onclick={() => toggleGroup(g.group)}
          title={`${g.group} · ${g.collapsed ? '点击展开' : '点击折叠'}（Enter / ← →）`}
        >
          <span class="rg-label">{g.group}</span>
          {#if g.collapsed && g.active}<span class="rg-active-dot" title="当前视图在此分组" aria-hidden="true"></span>{/if}
          {#if g.collapsed}<span class="rg-count num" title={`${g.count} 个视图`} aria-hidden="true">{g.count}</span>{/if}
          <span class="rg-caret" aria-hidden="true">{g.collapsed ? '▸' : '▾'}</span>
        </button>
        {#each g.items as item (item.id)}
          <button
            id={`nav-${item.id}`}
            class="rail-item focus-corner"
            class:active={view === item.id}
            tabindex={railStop === item.id ? 0 : -1}
            aria-current={view === item.id ? 'page' : undefined}
            use:tip={{ text: `${item.label} · ${item.hint}`, key: viewShortcut(item.id), placement: 'right' }}
            onclick={() => void goFromRail(item.id)}
            onkeydown={(e) => onRailKey(e, item.id)}
            onfocus={() => (railFocused = item.id)}
          >
            {@render navIcon(item.icon)}
            <span class="label">{item.label}</span>
            {#if item.id === 'source' && sourceBadge.count > 0}
              <span class="nav-badge" title={alertText(sourceBadge.level)} aria-label={`${alertText(sourceBadge.level)} · ${sourceBadge.count} 源`}>{sourceBadge.count}</span>
            {/if}
          </button>
        {/each}
      {/each}
      {#if railEntries.length === 0}
        <p class="rail-empty" role="status">没有匹配的视图</p>
      {/if}

      <div class="rail-foot" title="v{$bridgeStore.version || __APP_VERSION__} · {$bridgeStore.platform || 'linux'}">
        <span class="num">v{$bridgeStore.version || __APP_VERSION__}</span>
        <span class="plat">{$bridgeStore.platform || 'linux'}</span>
      </div>
    </nav>
    {/if}

    <div class="work" class:split={splitOn} style={splitOn ? `--split:${splitRatio}` : ''}>
    <main class:wide={wideView} class:flush={view === 'chrono'} bind:this={mainEl}>
      <CrashNotice />
      <PlaybackDeniedNotice onGoSettings={() => void goSettingsPlugins()} />

      {#if view === 'chrono'}
        <ChronoRail onNavigate={goFromRail} />
      {:else if view === 'playlist'}
        <PlaylistImport onGoPlugins={() => void goSettingsPlugins()} />
      {:else if view === 'vod'}
        <VodHub />
      {:else if view === 'flux'}
        <FluxField />
      {:else if view === 'theme'}
        <ThemeDemo />
      {:else if view === 'settings'}
        <SettingsView />
      {:else if view === 'memory'}
        <StateMemoryDemo />
      {:else if view === 'market'}
        <MarketView />
      {:else if view === 'epg'}
        <EpgGrid />
      {:else if view === 'source'}
        <SourceManager />
      {:else if view === 'subtitle'}
        <SubtitleDemo />
      {:else if view === 'reader'}
        <ReaderDemo />
      {:else}
        <section class="debug">
          <div class="vhead">
            <div class="v-title">
              <p class="v-eyebrow">调试 · DEBUG</p>
              <h3>调试壳 <small>命令台 · 事件订阅 · 插件清单 · 调用日志，全部走真链路</small></h3>
            </div>
            <div class="v-hud">
              <span class="v-pill" class:ok={$bridgeStore.ready}>
                <span class="dot" class:ok={$bridgeStore.ready} aria-hidden="true"></span>
                {$bridgeStore.ready ? '宿主已连接' : '宿主未连接'}
              </span>
              <span class="v-pill">{$pluginStore.length} providers · 启用 {providersOn}</span>
              <span class="v-pill">{log.length} 条记录{errCount > 0 ? ` · 失败 ${errCount}` : ''}</span>
            </div>
          </div>

          <div class="v-toolbar">
            <button class="v-btn" onclick={() => run('host_info')} disabled={busy || !$bridgeStore.ready}>探测宿主</button>
            <button
              class="v-btn primary"
              onclick={() => run('play_open', { path: '', embedded: $playerMode === 'embedded' })}
              disabled={busy || !$bridgeStore.ready}
            >播放测试片（{$playerMode === 'embedded' ? '内置' : '外置'}）</button>
            <button class="v-btn" onclick={() => void rescanPlugins()} disabled={busy}>扫描插件</button>
            {#if bridge.probeNativeEvents}
              <button class="v-btn" onclick={() => void probeEvents()} disabled={busy}>原生事件探测</button>
            {/if}
            <span class="muted">Enter 探测 · P 播放 · S 扫描 · F 仅失败</span>
          </div>

          <div class="dbg-grid">
            <div class="dbg-col">
              <div class="block">
                <div class="block-title"><h4>已装载插件</h4><span>{providersOn}/{ $pluginStore.length } 启用 · 清单来自 plugin_scan_all</span></div>
                {#if $pluginError}<p class="v-banner err">{$pluginError}</p>{/if}
                <div class="cards">
                  {#each $pluginStore as plugin (plugin.id)}
                    <article class="card">
                      <div class="card-icon">{plugin.name.slice(0, 1)}</div>
                      <div class="card-body">
                        <h4>
                          {plugin.name}
                          {#if plugin.playDriver}<em class="drv">播放驱动</em>{/if}
                        </h4>
                        <p class="mono" title={`${plugin.id} · v${plugin.version} · ${plugin.category}`}>
                          {plugin.id} · v{plugin.version}{plugin.category ? ` · ${plugin.category}` : ''}
                        </p>
                      </div>
                      <span class="pill" class:on={plugin.enabled}>{plugin.enabled ? '启用' : '停用'}</span>
                    </article>
                  {:else}
                    <p class="muted">没有插件，或当前宿主尚未返回清单。</p>
                  {/each}
                </div>
              </div>
            </div>

            <div class="dbg-col">
              <div class="block">
                <div class="block-title"><h4>命令台</h4><span>bridge.sendCommand 真往返</span></div>
                <div class="console">
                  <input
                    class="c-cmd"
                    list="dbg-cmds"
                    bind:value={dbgCmd}
                    onkeydown={cmdKey}
                    placeholder="命令名，如 host_info（↑↓ 历史 · Enter 发送）"
                    aria-label="命令名"
                    spellcheck="false"
                  />
                  <datalist id="dbg-cmds">
                    {#each DBG_COMMANDS as c (c)}<option value={c}></option>{/each}
                  </datalist>
                  <textarea
                    class="c-args"
                    rows="2"
                    bind:value={dbgArgs}
                    placeholder="参数 JSON 对象；留空即不带参数"
                    aria-label="参数 JSON"
                    spellcheck="false"
                  ></textarea>
                  <div class="c-row">
                    <button class="v-btn primary" onclick={() => void runConsole()} disabled={busy || !$bridgeStore.ready}>发送</button>
                    <span class="muted">参数必须是 JSON 对象；发出去的每一条都进下方调用记录。</span>
                  </div>
                  {#if dbgErr}<p class="c-err" role="alert">{dbgErr}</p>{/if}
                </div>
              </div>

              <div class="block">
                <div class="block-title">
                  <h4>Bridge 调用记录</h4>
                  <span class="log-meta">最近在前 · 上限 30 条</span>
                  <span class="log-acts">
                    <button class="v-btn sm" class:on={onlyErr} aria-pressed={onlyErr} onclick={() => (onlyErr = !onlyErr)}>仅失败{errCount > 0 ? ` ${errCount}` : ''}</button>
                    <button class="v-btn sm" onclick={() => void copyLog()}>{copied ? '已复制' : '复制'}</button>
                    <button class="v-btn sm" onclick={clearLog}>清空</button>
                  </span>
                </div>
                <div class="log" role="log" aria-label="Bridge 调用记录">
                  {#each shownLog as line, i (i)}
                    <code class:err={line.err}>
                      <span class="lt">{line.t}</span>
                      <span class="lx">{line.text}</span>
                      {#if line.ms !== undefined}<span class="ms">{line.ms} ms</span>{/if}
                    </code>
                  {:else}
                    <p class="log-empty">{onlyErr ? '没有失败记录（按 F 看全部）' : '暂无记录'}</p>
                  {/each}
                </div>
              </div>
            </div>
          </div>
        </section>
      {/if}
    </main>

    {#if splitOn}
      <!-- 平板 60/40：右 40% 承担「解释/配置/详情」，中缝 6px 抓手（§898） -->
      <!-- 分栏抓手按 WAI-ARIA window splitter 模式：role=separator + tabindex=0 + 方向键。
           编译器把 div+tabindex 判为非交互元素，属规则误报，故显式豁免两条。 -->
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
      <div
        class="gutter focus-corner"
        role="separator"
        aria-orientation="vertical"
        aria-label="拖动调整分栏比例"
        aria-valuenow={Math.round(splitRatio * 100)}
        aria-valuemin={40}
        aria-valuemax={70}
        tabindex="0"
        onpointerdown={splitDown}
        onpointermove={splitMove}
        onpointerup={splitUp}
        onkeydown={(e) => {
          if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
            e.preventDefault();
            splitRatio = Math.min(0.7, Math.max(0.4, splitRatio + (e.key === 'ArrowRight' ? -0.02 : 0.02)));
            splitUp();
          }
        }}
      ></div>

      <aside class="inspector" aria-label="视图说明">
        {@render inspectorBody()}
      </aside>
    {/if}
    </div>
  </div>

  {#if portrait && drawer !== 'none'}
    <!-- 竖屏单栏：导航抽屉 280 / 说明抽屉 320，均从侧边入栈；一次只开一层 -->
    <div class="drawer-scrim" role="presentation" onclick={() => (drawer = 'none')}></div>
    {#if drawer === 'nav'}
      <div class="drawer nav-drawer" role="dialog" aria-modal="true" aria-label="视图导航" use:modalFocus={{ initial: '.drawer-row.active' }}>
        <div class="drawer-head">
          <span class="drawer-title">视图</span>
          <button class="icon-btn focus-corner" onclick={() => (drawer = 'none')} use:tip={{ text: '关闭', key: 'Esc' }} aria-label="关闭"><UiIcon name="close" size={16} /></button>
        </div>
        <div class="drawer-list">
          {#each navGroupedAll as g (g.group)}
            <p class="rail-group">{g.group}</p>
            {#each g.items as item (item.id)}
              <button
                class="drawer-row focus-corner"
                class:active={view === item.id}
                aria-current={view === item.id ? 'page' : undefined}
                onclick={() => go(item.id)}
              >
                {@render navIcon(item.icon)}
                <span class="d-label">{item.label}</span>
                {#if item.id === 'source' && sourceBadge.count > 0}
                  <span class="nav-badge" title={alertText(sourceBadge.level)}>{sourceBadge.count}</span>
                {/if}
                <span class="d-hint">{item.hint}</span>
              </button>
            {/each}
          {/each}
        </div>
      </div>
    {:else}
      <div class="drawer info-drawer" role="dialog" aria-modal="true" aria-label="视图说明与配置" use:modalFocus>
        <div class="drawer-head">
          <span class="drawer-title">说明</span>
          <button class="icon-btn focus-corner" onclick={() => (drawer = 'none')} use:tip={{ text: '关闭', key: 'Esc' }} aria-label="关闭"><UiIcon name="close" size={16} /></button>
        </div>
        <div class="drawer-body">
          {@render inspectorBody()}
        </div>
      </div>
    {/if}
  {/if}

  <!-- 底栏 76（§7.2） -->
  <footer class="statusbar">
    <div class="sb-left">
      <span class="sb-theme">{THEME_NAMES[$theme]}</span>
      <span class="sb-sep" aria-hidden="true"></span>
      <span class="sb-view">{current.label} · {current.hint}</span>
    </div>
    <div class="sb-keys">
      <kbd>↑</kbd><kbd>↓</kbd><span>移动</span>
      <kbd>←</kbd><kbd>→</kbd><span>分组</span>
      <kbd>PgUp</kbd><kbd>PgDn</kbd><span>换组</span>
      <kbd>Enter</kbd><span>打开</span>
      <kbd>Tab</kbd><span>进主区</span>
      <kbd>Ctrl+1…9</kbd><span>切视图</span>
      <kbd>?</kbd><span>快捷键</span>
    </div>
  </footer>

  <!-- 手机：底部四页签（§7.2 / §669），桌面与平板不渲染 -->
  {#if form === 'phone'}
    <nav class="tabbar" aria-label="主导航">
      {#each PHONE_TABS as tab (tab.id)}
        <button
          class="tab focus-corner"
          class:active={view === tab.id}
          aria-current={view === tab.id ? 'page' : undefined}
          onclick={() => go(tab.id)}
        >
          <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round">
            {#if tab.icon === 'timeline'}
              <path d="M3 12h18" />
              <circle cx="8.5" cy="12" r="2.8" fill="currentColor" stroke="none" />
              <path d="M15 7.5v9M19 9.5v5" />
            {:else if tab.icon === 'nodes'}
              <circle cx="7" cy="7" r="2.4" /><circle cx="17" cy="9" r="2.4" /><circle cx="10" cy="17.5" r="2.4" />
              <path d="M9 8.6 15 8.8M8.2 9.2l1.3 6.1M15.6 11.2l-4 4.4" />
            {:else if tab.icon === 'grid'}
              <rect x="4" y="4" width="7" height="7" rx="1.6" /><rect x="13" y="4" width="7" height="7" rx="1.6" />
              <rect x="4" y="13" width="7" height="7" rx="1.6" /><rect x="13" y="13" width="7" height="7" rx="1.6" />
            {:else}
              <path d="M4 7h10M18 7h2M4 12h4M12 12h8M4 17h10M18 17h2" />
              <circle cx="16" cy="7" r="1.8" fill="currentColor" stroke="none" />
              <circle cx="10" cy="12" r="1.8" fill="currentColor" stroke="none" />
              <circle cx="16" cy="17" r="1.8" fill="currentColor" stroke="none" />
            {/if}
          </svg>
          <span class="tab-label">{tab.label}</span>
        </button>
      {/each}
    </nav>
  {/if}

  {#if form === 'phone' && moreOpen}
    <!-- 抽屉 92% 高 / r18 / 抓手 36×4 / 行 56（§898） -->
    <div class="sheet-scrim" role="presentation" onclick={() => (moreOpen = false)}></div>
    <div class="sheet" role="dialog" aria-modal="true" aria-label="全部视图" use:modalFocus={{ initial: '.sheet-row.active' }}>
      <div class="sheet-grab" aria-hidden="true"></div>
      <p class="sheet-title">全部视图</p>
      <div class="sheet-list">
        {#each navGroupedAll as g (g.group)}
          <p class="sheet-group">{g.group}</p>
          {#each g.items as item (item.id)}
            <button
              class="sheet-row focus-corner"
              class:active={view === item.id}
              aria-current={view === item.id ? 'page' : undefined}
              onclick={() => { go(item.id); moreOpen = false; }}
            >
              <span class="sheet-label">{item.label}</span>
              {#if item.id === 'source' && sourceBadge.count > 0}
                <span class="nav-badge" title={alertText(sourceBadge.level)}>{sourceBadge.count}</span>
              {/if}
              <span class="sheet-hint">{item.hint}</span>
            </button>
          {/each}
        {/each}
      </div>
    </div>
  {/if}
</div>
{/if}

{#if !player && helpOpen}
  <ShortcutHelp
    view={view}
    label={current.label}
    about={META[view].about}
    ops={META[view].ops}
    onClose={() => (helpOpen = false)}
  />
{/if}

<!-- 遥控 OSD：非播放页挂最外层（常规右下角）。播放页那份由 PlayerView 的
     `.banner-slot` 承载（D11 三族分层），避免压住控制条右侧的可交互按钮。 -->
{#if !player}<RemoteOsd />{/if}

<style>
  /* 壳体只允许用 shell.css 的语义变量与 theme.css 的主题令牌，禁止 hex。 */
  .shell {
    display: grid;
    /* 单列必须写成 minmax(0, 1fr)：默认 min-width:auto 会让「主区里超宽的内容」
       把整个网格撑开，于是顶栏右端（主题按钮/状态徽标）被推出窗口右侧——
       表现就是「右上角按钮不见了」，而 DOM 里其实一直在。 */
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: 56px 1fr 76px;
    height: 100vh;
    background: var(--bg-app);
    color: var(--text-1);
    /* 三形态只改容器与密度：导航宽/项高随形态变，其余令牌三形态共用（§898） */
    --nav-w: 150px;
    --nav-h: var(--density-row-h);
    /* 兜底：壳体本身永不横向滚动（横向滚动交给各视图自己的容器） */
    overflow: hidden;
  }
  .shell[data-form="tablet"] {
    --nav-w: 200px;
    --nav-h: 44px;   /* 触控目标 ≥44（§679–681） */
  }
  .shell[data-form="phone"] {
    --nav-h: 48px;   /* 触控目标 ≥48（§681） */
    grid-template-rows: 44px minmax(0, 1fr) 64px;  /* 顶 44 避刘海 + 底部四页签 64 */
  }

  /* ── 顶栏 ── */
  .topbar {
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 0 16px;
    background: var(--bg-base);
    border-bottom: 1px solid var(--divider);
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 8px;
    font: inherit;
    border: 0;
    border-radius: 8px;
    background: transparent;
    color: var(--text-1);
    cursor: pointer;
  }
  .brand:hover { background: var(--surface-1); }
  .mark {
    display: grid;
    place-items: center;
    width: 24px;
    height: 24px;
    border-radius: 6px;
    background: var(--accent);
    color: var(--text-on-accent);
    font-size: var(--fs-12);
  }
  /* 规格 §7A.3 区域 1：17px / 700 / 字距 1px / 白 + accent */
  .wordmark {
    font-size: var(--fs-17);
    font-weight: 700;
    letter-spacing: 1px;
  }

  /* 规格区域 2：34h · max380w · r8 · 12px · placeholder 用 --text-3。
     描边/底/焦点环走 shell 的 .v-field（与所有输入框同一套），这里只留顶栏布局。 */
  .search {
    position: relative;
    display: flex;
    align-items: center;
    gap: 8px;
    height: 34px;
    max-width: 520px;
    flex: 1 1 300px;
    padding: 0 10px;
    color: var(--text-3);
  }
  .search input {
    flex: 1;
    min-width: 0;
  }
  .search input::placeholder { color: var(--text-3); }
  .search .hit {
    font-size: var(--fs-11);
    color: var(--text-2);
  }
  .search .search-key { flex: none; color: var(--text-2); letter-spacing: 0; }
  .search:focus-within .search-key { display: none; }

  /* ── 全局搜索下拉（跨视图/播放列表/节目单/点播/插件/设置/源/阅读）── */
  .gsearch-panel {
    position: absolute;
    top: calc(100% + 8px);
    left: 0;
    width: min(680px, calc(100vw - 32px));
    max-height: min(72vh, 600px);
    display: flex;
    flex-direction: column;
    background: var(--surface-2);
    border: 1px solid var(--card-border-strong);
    border-radius: 12px;
    box-shadow: 0 18px 48px rgba(0, 0, 0, .45);
    color: var(--text-1);
    z-index: 70;
    overflow: hidden;
    text-align: left;
    cursor: default;
  }
  .gs-head { display: flex; flex-direction: column; gap: 4px; padding: 12px 14px 8px; }
  .gs-head strong { font-size: var(--fs-13); color: var(--text-1); }
  .gs-head span { font-size: var(--fs-11); color: var(--text-2); line-height: 1.5; }
  .gsearch-scopes { display: flex; flex-wrap: wrap; gap: 6px; padding: 4px 14px 8px; }
  .gs-scope {
    display: inline-flex; align-items: center; gap: 6px;
    padding: 3px 8px; border-radius: 7px;
    background: var(--surface-1); border: 1px solid var(--divider);
    font-size: var(--fs-11); color: var(--text-2);
  }
  .gs-scope em { font-style: normal; color: var(--text-1); font-weight: 600; }
  .search-clear {
    flex: none; display: inline-flex; align-items: center; justify-content: center;
    width: 18px; height: 18px; padding: 0; border: 0; border-radius: 50%;
    background: var(--surface-3); color: var(--text-2); cursor: pointer;
  }
  .search-clear:hover { background: var(--card-border); color: var(--text-1); }
  .gs-sec-head {
    display: flex; align-items: center; justify-content: space-between; gap: 8px;
    padding: 2px 14px 5px;
    font-size: var(--fs-11); color: var(--text-2);
  }
  .gs-link {
    border: 0; background: transparent; padding: 0;
    color: var(--accent); font: inherit; font-size: var(--fs-11); cursor: pointer;
  }
  .gsearch-recent { display: flex; flex-wrap: wrap; gap: 6px; padding: 0 14px 10px; }
  .gs-recent {
    max-width: 180px; padding: 3px 9px; border-radius: 999px;
    border: 1px solid var(--divider); background: var(--surface-1);
    color: var(--text-1); font: inherit; font-size: var(--fs-11);
    white-space: nowrap; overflow: hidden; text-overflow: ellipsis; cursor: pointer;
  }
  .gs-recent:hover { border-color: var(--accent); color: var(--accent); }
  .gs-more-row { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 2px 8px 6px; }
  .gs-more {
    border: 0; background: transparent; padding: 2px 4px;
    color: var(--accent); font: inherit; font-size: var(--fs-11); cursor: pointer;
  }
  .gs-more:hover { text-decoration: underline; }
  .gs-more-note { font-size: var(--fs-11); color: var(--text-2); }
  .gs-summary {
    display: flex; align-items: center; gap: 10px;
    padding: 9px 14px; border-bottom: 1px solid var(--divider);
    font-size: var(--fs-11); color: var(--text-2);
  }
  .gs-summary b { color: var(--text-1); font-weight: 600; }
  .gs-scroll { overflow-y: auto; overscroll-behavior: contain; padding: 4px 6px 6px; }
  .gs-group { padding-top: 2px; }
  .gs-group-head { display: flex; align-items: center; gap: 6px; padding: 7px 8px 4px; }
  .gs-kind { font-size: var(--fs-11); font-weight: 600; color: var(--text-2); letter-spacing: .3px; }
  .gs-count { font-size: var(--fs-11); color: var(--text-3); }
  .gs-row {
    display: flex; align-items: center; gap: 10px; width: 100%;
    padding: 7px 8px; border: 0; border-radius: 8px;
    background: transparent; color: inherit; font: inherit; text-align: left; cursor: pointer;
  }
  .gs-row.active, .gs-row:hover { background: var(--surface-3); }
  .gs-row-main { display: flex; flex-direction: column; gap: 2px; min-width: 0; flex: 1; }
  .gs-title { font-size: var(--fs-13); color: var(--text-1); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .gs-sub { font-size: var(--fs-11); color: var(--text-2); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .gs-title .mark, .gs-sub .mark {
    background: var(--accent-weak); color: var(--accent); border-radius: 3px; font-weight: 700;
  }
  .gs-arrow { flex: none; color: var(--text-3); font-size: var(--fs-11); opacity: 0; }
  .gs-row.active .gs-arrow { opacity: 1; color: var(--accent); }
  .gs-hint {
    margin: 0; padding: 7px 14px 9px;
    border-top: 1px solid var(--divider);
    background: var(--surface-1);
    font-size: var(--fs-11); color: var(--text-2);
  }
  .gs-empty { display: flex; flex-direction: column; gap: 4px; padding: 18px 14px; }
  .gs-empty strong { font-size: var(--fs-13); color: var(--text-1); word-break: break-word; }
  .gs-empty span { font-size: var(--fs-11); color: var(--text-2); line-height: 1.55; }
  .phone-search-layer {
    position: fixed; inset: 0; z-index: 80;
    padding: 44px 10px 12px;
    background: rgba(0, 0, 0, .55);
  }
  .phone-search-box { position: relative; max-width: 680px; margin: 0 auto; }
  .phone-search {
    max-width: none; width: 100%;
    height: var(--ctl-h, 40px);
    background: var(--surface-2);
  }
  .phone-search .gs-cancel {
    flex: none; border: 0; background: transparent;
    color: var(--accent); font: inherit; font-size: var(--fs-12);
    padding: 4px 2px; cursor: pointer;
  }
  .phone-search-box .gsearch-panel { width: 100%; max-height: 74vh; top: calc(100% + 6px); left: 0; }

  .top-actions { margin-left: auto; display: flex; align-items: center; gap: 12px; }
  /* 规格区域 3：34×34 · r8 · hover 提亮 surface-3 */
  .icon-btn {
    width: 34px;
    height: 34px;
    display: grid;
    place-items: center;
    border: 1px solid var(--card-border);
    border-radius: 8px;
    background: transparent;
    color: var(--text-2);
    font-family: inherit;
    font-size: var(--fs-15);
    cursor: pointer;
  }
  .icon-btn:hover { background: var(--surface-3); color: var(--text-1); }
  .badge {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 28px;
    padding: 0 10px;
    border: 1px solid var(--card-border);
    border-radius: 999px;
    color: var(--text-3);
    font-size: var(--fs-11);
  }
  .badge.ok { color: var(--ok-fg); border-color: var(--edge-strong); }
  .dot { width: 6px; height: 6px; border-radius: 50%; background: var(--text-3); }
  .badge.ok .dot { background: var(--ok-fg); }
  .v-pill .dot { width: 6px; height: 6px; border-radius: 50%; background: var(--text-3); }
  .v-pill .dot.ok { background: var(--ok-fg); }

  /* ── 主体 ── */
  .body { display: flex; min-height: 0; min-width: 0; }

  /* 规格区域 4：150w · 项高 38 · r8 · 13/500 · 选中 surface-3 + 左 2px accent */
  .rail {
    width: var(--nav-w);
    flex: 0 0 var(--nav-w);
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 10px 8px;
    background: var(--bg-base);
    border-right: 1px solid var(--divider);
    overflow-y: auto;
  }
  .rail-item {
    display: flex;
    align-items: center;
    gap: 10px;
    height: var(--nav-h);
    padding: 0 10px;
    border: 0;
    border-left: 2px solid transparent;
    border-radius: 8px;
    background: transparent;
    color: var(--text-2);
    font-family: inherit;
    font-size: var(--fs-13);
    font-weight: 500;
    text-align: left;
    cursor: pointer;
    transition: background 120ms var(--ease), color 120ms var(--ease);
  }
  .rail-item:hover { background: var(--surface-1); color: var(--text-1); }
  .rail-item.active {
    background: var(--surface-2);
    border-left-color: var(--accent);
    color: var(--text-1);
  }
  /* 线性图标：既分组提示，也是「不只靠颜色」的第二通道；选中时点亮为 accent */
  .nav-ico { flex: 0 0 16px; color: var(--text-3); transition: color 120ms var(--ease); }
  .rail-item:hover .nav-ico { color: var(--text-2); }
  .rail-item.active .nav-ico { color: var(--accent); }
  .label { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  /* 源管理的失效徽标（数字 + title 双通道，不只靠颜色）：数据来自 health[].notified。 */
  .nav-badge {
    margin-left: auto;
    flex: none;
    min-width: 16px;
    height: 16px;
    padding: 0 4px;
    border-radius: 999px;
    background: var(--danger);
    color: var(--text-on-accent);
    font-size: var(--fs-11);
    font-weight: 600;
    line-height: 16px;
    text-align: center;
  }
  /* 11px 小字一律用 --text-2：--text-3 最差 4.55:1 刚过线，11px 极小字号需要更高余量（--text-2 实测 5.9–8.4），这一级继续用 text-2。 */
  .rail-empty { margin: 8px 10px; color: var(--text-2); font-size: var(--fs-11); }
  .rail-group {
    display: flex;
    align-items: center;
    gap: 6px;
    width: 100%;
    margin: 8px 0 2px;
    padding: 0 10px;
    color: var(--text-2);
    font-size: var(--fs-11);
    font-weight: 600;
    letter-spacing: .8px;
    text-align: left;
  }
  .rail-group:first-child { margin-top: 0; }
  .drawer-list .rail-group { margin-top: 10px; padding: 0 10px; }
  .drawer-list .rail-group:first-child { margin-top: 0; }
  /* 可折叠分组标题：按钮铺满左栏行宽，文本 + 折叠箭头（箭头不只靠颜色表达状态）。 */
  .rail-group-btn {
    min-height: 24px;
    margin: 10px 0 2px;
    padding: 2px 10px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    font-family: inherit;
    cursor: pointer;
    transition: background-color 120ms var(--ease), color 120ms var(--ease);
  }
  .rail-group-btn:first-child { margin-top: 0; }
  .rail-group-btn:hover { background: var(--surface-1); color: var(--text-1); }
  .rg-label { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .rg-caret { flex: none; color: var(--text-3); font-size: 9px; line-height: 1; letter-spacing: 0; }
  .rg-active-dot { flex: none; width: 6px; height: 6px; border-radius: 50%; background: var(--accent); }
  .rg-count {
    flex: none;
    min-width: 16px;
    padding: 0 4px;
    border-radius: 999px;
    background: var(--chip-bg);
    color: var(--text-2);
    font-size: var(--fs-11);
    font-weight: 500;
    letter-spacing: 0;
    line-height: 1.5;
    text-align: center;
    font-variant-numeric: tabular-nums;
  }
  .rail-foot {
    margin-top: auto;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 10px 8px 2px;
    color: var(--text-2);
    font-size: var(--fs-11);
    white-space: nowrap;
    border-top: 1px solid var(--divider);
  }
  .rail-foot .plat { overflow: hidden; text-overflow: ellipsis; color: var(--text-3); }
  /* 工作区：桌面/手机单栏；平板 60/40（比例由 --split 驱动，可拖拽） */
  .work { flex: 1; min-width: 0; display: flex; }
  .work.split main { flex: 0 0 calc(var(--split) * (100% - 6px)); }
  /* 分栏主区只有约 60% 宽（1024–1279 视口下内容区约 440–580px）：视口媒体查询不会触发，
     调试壳双列、主题「样本 + 令牌」、字幕「画面 + 字幕轨」在这里收成单列，避免被压扁。 */
  .work.split .dbg-grid { grid-template-columns: minmax(0, 1fr); }
  .work.split :global(.theme-layout) { grid-template-columns: minmax(0, 1fr); }
  .work.split :global(.stage) { grid-template-columns: minmax(0, 1fr); }

  /* 中缝 6px 抓手（§898）：不挡内容，只在悬停/聚焦时显形 */
  .gutter { flex: 0 0 6px; cursor: col-resize; background: var(--divider); position: relative; }
  .gutter::after {
    content: '';
    position: absolute;
    inset: 45% 1px;
    border-radius: 3px;
    background: var(--surface-3);
    opacity: 0;
    transition: opacity 120ms var(--ease);
  }
  .gutter:hover::after, .gutter:focus-visible::after { opacity: 1; }

  /* 平板右栏：解释 / 配置 / 详情（模块范式第 22 章） */
  .inspector {
    flex: 1 1 auto;
    min-width: 0;
    overflow-y: auto;
    padding: 18px 16px 24px;
    background: var(--bg-base);
  }
  .ins-eyebrow { margin: 0 0 6px; color: var(--accent); font-size: var(--fs-11); font-weight: 700; letter-spacing: 1.4px; }
  .ins-about { margin: 0 0 18px; color: var(--text-2); font-size: var(--fs-12); line-height: 1.75; }
  .ins-h { margin: 0 0 8px; color: var(--text-2); font-size: var(--fs-12); font-weight: 600; letter-spacing: .4px; }
  .ins-ops { list-style: none; margin: 0 0 18px; padding: 0; display: grid; gap: 2px; }
  .ins-ops li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    min-height: 36px;
    padding: 0 8px;
    border-radius: 8px;
    color: var(--text-1);
    font-size: var(--fs-12);
  }
  .ins-ops li:hover { background: var(--row-hover); }
  .ins-env { margin: 0 0 18px; display: grid; gap: 6px; }
  .ins-env > div { display: flex; align-items: baseline; justify-content: space-between; gap: 10px; padding: 0 8px; }
  .ins-env dt { color: var(--text-2); font-size: var(--fs-12); }
  .ins-env dd { margin: 0; color: var(--text-1); font-size: var(--fs-12); }
  .ins-note { margin: 0; padding-top: 14px; border-top: 1px solid var(--divider); color: var(--text-2); font-size: var(--fs-11); line-height: 1.7; }

  main {
    flex: 1;
    min-width: 0;
    /* 横向也 self-contained：只写 overflow-y 时，超宽内容会横向溢出把壳体撑开，
       手机底部四页签就只剩三个（420 宽实测）。 */
    overflow: auto;
    padding: var(--density-space-4) var(--density-space-5) var(--density-space-5);
  }
  /* 阅读器三栏（250 + 正文 + 330）与时间轴四轨需要更宽画布；底部少留 8px，
     让时间轴四轨 + 图例、内容场画布 + 图例在 1120×700 窗口里一屏放下。 */
  main.wide { padding-right: 16px; padding-bottom: 16px; }
  /* 时间轴主页整页满幅（重新设计 v0.3）：让 ChronoRail 自己用 flex 排单屏工作区，
     外边距/内边距由视图内 .chrono 控制，四轨 + 焦点栏 + 图例不再掉到折叠线以下。 */
  main.flush { padding: 0; }

  /* ── 调试壳（原 S0 首屏）── */
  .debug { max-width: 1120px; }
  .debug h4 { margin: 0; font-size: var(--fs-14); }
  .debug .v-toolbar .muted { margin: 0 0 0 4px; }
  .dbg-grid { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 440px); gap: 14px; align-items: start; }
  .dbg-col { min-width: 0; }
  .dbg-col .block:first-child { margin-top: 16px; }
  .debug .card-body h4 { display: flex; align-items: center; gap: 6px; }
  .debug .card-body .drv {
    flex: none; padding: 1px 6px; border-radius: 999px; border: 1px solid var(--accent);
    color: var(--accent); font-style: normal; font-size: var(--fs-11); font-weight: 400;
  }
  .console {
    display: grid; gap: 8px; padding: 12px; border-radius: 12px;
    background: var(--card-bg); border: 1px solid var(--card-border);
  }
  .c-cmd, .c-args {
    width: 100%; box-sizing: border-box; border: 1px solid var(--btn-border); border-radius: 8px;
    background: var(--btn-bg); color: var(--text-1); padding: 7px 10px;
    font: var(--fs-12) ui-monospace, SFMono-Regular, Menlo, monospace;
  }
  .c-args { resize: vertical; min-height: 52px; line-height: 1.5; }
  .c-cmd:focus, .c-args:focus { outline: none; border-color: var(--accent); }
  .c-row { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .c-err { margin: 0; color: var(--err-fg); font-size: var(--fs-11); font-family: ui-monospace, SFMono-Regular, Menlo, monospace; overflow-wrap: anywhere; }
  .log-meta { margin-left: auto; }
  .log-acts { display: inline-flex; align-items: center; gap: 6px; }
  .log code.err { color: var(--err-fg); }
  .log .lt { flex: none; display: inline-block; min-width: 68px; margin-right: 0; color: var(--text-3); }
  .log .lx { flex: 1; min-width: 0; overflow-wrap: anywhere; }
  .log .ms { flex: none; color: var(--text-3); font-variant-numeric: tabular-nums; }
  .log-empty { margin: 0; color: var(--text-2); font-size: var(--fs-11); }
  .muted { margin: 0; color: var(--text-2); font-size: var(--fs-12); line-height: 1.7; }
  .block { margin-top: 20px; }
  .block-title { display: flex; align-items: baseline; justify-content: space-between; gap: 12px; margin-bottom: 10px; }
  .block-title h4 { font-size: var(--fs-14); font-weight: 600; color: var(--text-1); }
  .block-title span { color: var(--text-2); font-size: var(--fs-11); font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }
  .cards { display: grid; grid-template-columns: repeat(auto-fill, minmax(300px, 1fr)); gap: 10px; }
  .card {
    display: flex;
    align-items: center;
    gap: 12px;
    min-width: 0;
    padding: 11px 12px;
    border: 1px solid var(--card-border);
    border-radius: 12px;
    background: var(--card-bg);
    transition: border-color 120ms var(--ease);
  }
  .card:hover { border-color: var(--card-border-strong); }
  .card-icon {
    display: grid;
    place-items: center;
    flex: 0 0 36px;
    height: 36px;
    border-radius: 9px;
    background: var(--chip-bg);
    color: var(--accent);
    font-size: var(--fs-14);
    font-weight: 700;
  }
  .card-body { min-width: 0; flex: 1; }
  .card-body h4 { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .mono { margin: 2px 0 0; color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .pill {
    flex: none;
    margin-left: auto;
    padding: 2px 9px;
    border-radius: 999px;
    background: var(--chip-bg);
    color: var(--text-2);
    font-size: var(--fs-11);
    line-height: 1.5;
  }
  .pill.on { background: var(--ok-soft); color: var(--ok-fg); }
  .log {
    display: grid;
    gap: 4px;
    min-height: 96px;
    max-height: 260px;
    overflow: auto;
    padding: 12px 14px;
    border-radius: 12px;
    background: var(--code-bg);
    border: 1px solid var(--card-border);
  }
  .log code { display: flex; align-items: baseline; gap: 8px; color: var(--code-fg); font: var(--fs-11)/1.6 ui-monospace, SFMono-Regular, Menlo, monospace; overflow-wrap: anywhere; }
  .log code:first-child { color: var(--text-1); }

  /* ── 底栏 76 ── */
  .statusbar {
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 0 16px;
    background: var(--bg-base);
    border-top: 1px solid var(--divider);
    color: var(--text-3);
    font-size: var(--fs-11);
  }
  .sb-left { display: flex; align-items: center; gap: 10px; min-width: 0; }
  .sb-theme { color: var(--text-2); }
  .sb-sep { width: 1px; height: 12px; background: var(--card-border-strong); }
  .sb-view { color: var(--text-2); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .sb-keys { margin-left: auto; display: flex; align-items: center; gap: 6px; }
  .sb-keys span { color: var(--text-3); }
  kbd {
    min-width: 20px;
    padding: 1px 5px;
    border: 1px solid var(--card-border);
    border-radius: 4px;
    background: var(--surface-1);
    color: var(--text-2);
    font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace;
    text-align: center;
  }

  /* ── 手机：底部四页签 + 抽屉（<768，§7.2 / §898）── */
  .tabbar {
    display: grid;
    grid-template-columns: repeat(4, 1fr);
    background: var(--bg-base);
    border-top: 1px solid var(--divider);
    padding-bottom: env(safe-area-inset-bottom, 0px);
  }
  .tab {
    position: relative;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 3px;
    min-height: 48px;   /* 触控目标 ≥48 */
    border: 0;
    border-radius: 0;
    background: transparent;
    color: var(--text-2);
    font-family: inherit;
    cursor: pointer;
  }
  .tab.active { color: var(--accent); }
  .tab.active::before {
    content: '';
    position: absolute;
    top: 0;
    left: 50%;
    width: 22px;
    height: 2px;
    margin-left: -11px;
    background: var(--accent);
  }
  .tab-label { font-size: var(--fs-11); }

  .sheet-scrim { position: fixed; inset: 0; z-index: 40; background: rgba(0, 0, 0, .5); }
  .sheet {
    position: fixed;
    left: 0;
    right: 0;
    bottom: 0;
    z-index: 41;
    display: flex;
    flex-direction: column;
    height: 92%;
    padding: 8px 12px calc(12px + env(safe-area-inset-bottom, 0px));
    border-radius: 18px 18px 0 0;   /* 抽屉顶 r18 */
    border-top: 1px solid var(--divider);
    background: var(--surface-1);
    /* 深色主题下 scrim 与页面底色接近，靠一层投影把抽屉「抬」起来 */
    box-shadow: 0 -12px 32px rgba(0, 0, 0, .38);
  }
  .sheet-grab { width: 36px; height: 4px; margin: 2px auto 10px; border-radius: 2px; background: var(--surface-3); }
  .sheet-title { margin: 0 0 8px; padding: 0 4px; color: var(--text-1); font-size: var(--fs-14); font-weight: 600; }
  .sheet-list { flex: 1; min-height: 0; overflow-y: auto; display: flex; flex-direction: column; }
  .sheet-group {
    margin: 10px 0 2px;
    padding: 0 12px;
    color: var(--text-2);
    font-size: var(--fs-11);
    font-weight: 600;
    letter-spacing: .8px;
  }
  .sheet-group:first-child { margin-top: 0; }
  /* 抽屉行 56（§898） */
  .sheet-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    min-height: 56px;
    padding: 0 12px;
    border: 0;
    border-radius: 10px;
    background: transparent;
    color: var(--text-1);
    font: inherit;
    font-size: var(--fs-14);
    text-align: left;
    cursor: pointer;
  }
  .sheet-row:hover { background: var(--row-hover); }
  .sheet-row.active { background: var(--surface-2); }
  .sheet-hint { color: var(--text-2); font-size: var(--fs-11); }

  /* ── 平板竖屏抽屉（768–1023，§680 / §898）──
     单栏放不下第二根竖栏，所以导航 280、说明 320 都改成侧边抽屉；
     一次只开一层（drawer 是单值，不是两个布尔），Esc 与点遮罩统一收口。 */
  .drawer-scrim { position: fixed; inset: 0; z-index: 40; background: rgba(0, 0, 0, .44); }
  .drawer {
    position: fixed;
    top: 0;
    bottom: 0;
    z-index: 41;
    display: flex;
    flex-direction: column;
    background: var(--surface-1);
    box-shadow: 0 18px 48px rgba(0, 0, 0, .34);
  }
  .nav-drawer { left: 0; width: 280px; border-radius: 0 18px 18px 0; border-right: 1px solid var(--divider); }
  .info-drawer { right: 0; width: 320px; border-radius: 18px 0 0 18px; border-left: 1px solid var(--divider); }
  .drawer-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    height: 56px;
    flex: 0 0 56px;
    padding: 0 10px 0 16px;
    border-bottom: 1px solid var(--divider);
  }
  .drawer-title { color: var(--text-1); font-size: var(--fs-13); font-weight: 600; }
  .drawer-list { flex: 1; min-height: 0; overflow-y: auto; padding: 8px; }
  /* 抽屉行 48：高于平板触控下限 ≥44，又不至于像手机 56 那样松散 */
  .drawer-row {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    min-height: 48px;
    padding: 0 10px;
    border: 0;
    border-radius: 10px;
    background: transparent;
    color: var(--text-1);
    font: inherit;
    font-size: var(--fs-14);
    text-align: left;
    cursor: pointer;
  }
  .drawer-row:hover { background: var(--row-hover); }
  .drawer-row.active { background: var(--surface-2); }
  .d-hint { margin-left: auto; color: var(--text-2); font-size: var(--fs-11); }
  .drawer-body { flex: 1; min-height: 0; overflow-y: auto; padding: 14px 16px 20px; }

  /* 平板 768–1279：左导航宽度由 data-form 驱动；搜索收窄、主区留白收紧 */
  @media (min-width: 768px) and (max-width: 1279px) {
    .search { max-width: 240px; }
    main { padding: 16px 18px 20px; }
    .sb-keys { display: none; }
  }

  /* 平板竖屏：搜索再收一档，把位置让给导航/说明入口 */
  @media (min-width: 768px) and (max-width: 1023px) {
    .search { max-width: 180px; }
    .topbar { gap: 10px; }
    .topbar .gsearch-panel { position: fixed; left: 12px; right: 12px; top: 58px; width: auto; }
  }

  /* 手机 <768：顶栏 44，隐藏顶栏搜索/状态栏，主区全宽；全局搜索走顶栏放大镜 + 浮层 */
  @media (max-width: 767px) {
    .topbar { gap: 8px; padding: 0 10px; }
    .wordmark { font-size: var(--fs-15); letter-spacing: .6px; }
    .topbar .search { display: none; }
    .badge { display: none; }
    main { padding: 12px 12px 16px; }
    .statusbar { display: none; }
  }

  /* ── 视觉打磨层：只改层次、反馈与动效，不动既有尺寸与主题令牌 ── */
  .topbar {
    background: linear-gradient(180deg, var(--bg-base) 0%, var(--bg-app) 100%);
  }
  .brand { transition: background-color 140ms var(--ease); }
  .mark {
    box-shadow: 0 1px 3px rgba(0, 0, 0, .22);
    transition: box-shadow 140ms var(--ease);
  }
  .brand:hover .mark { box-shadow: 0 2px 8px rgba(0, 0, 0, .28); }
  .search {
    transition: border-color 140ms var(--ease), background-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .search:hover { border-color: var(--card-border-strong); }
  .search:focus-within {
    border-color: var(--accent);
    background: var(--surface-2);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .icon-btn {
    transition: background-color 140ms var(--ease), border-color 140ms var(--ease), color 140ms var(--ease);
  }
  .icon-btn:hover { border-color: var(--card-border-strong); }
  .icon-btn:active { background: var(--surface-2); }
  .badge { transition: border-color 140ms var(--ease); }
  .badge.ok .dot { box-shadow: 0 0 0 2px var(--ok-soft); }

  .rail {
    background: linear-gradient(180deg, var(--bg-base) 0%, var(--bg-app) 100%);
  }
  .rail-group:not(.rail-group-btn) {
    margin: 12px 0 4px;
    padding-top: 10px;
    border-top: 1px solid var(--divider);
    letter-spacing: 1px;
  }
  .rail-group:not(.rail-group-btn):first-child { margin-top: 0; padding-top: 0; border-top: 0; }
  .rail-group-btn { letter-spacing: 1px; }
  .rail-group-btn:first-child { margin-top: 0; }
  .rail-item {
    transition: background-color 140ms var(--ease), color 140ms var(--ease), border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .rail-item:hover { box-shadow: inset 0 0 0 1px var(--card-border); }
  .rail-item.active {
    background: linear-gradient(90deg, var(--accent-soft) 0%, var(--surface-2) 72%);
    box-shadow: inset 0 0 0 1px var(--card-border);
  }
  .rail-item.active:hover {
    background: linear-gradient(90deg, var(--accent-soft) 0%, var(--surface-2) 72%);
  }
  .rail-foot { padding-top: 11px; font-variant-numeric: tabular-nums; }

  .drawer-row, .sheet-row, .tab {
    transition: background-color 140ms var(--ease), color 140ms var(--ease);
  }
  .tab.active { background: linear-gradient(180deg, transparent 0%, var(--accent-soft) 100%); }

  .statusbar { font-variant-numeric: tabular-nums; }
  .sb-theme {
    padding: 2px 8px;
    border: 1px solid var(--card-border);
    border-radius: 999px;
    background: var(--surface-1);
  }
  kbd {
    background: var(--surface-1);
    box-shadow: 0 1px 0 var(--card-border-strong);
  }

  /* ── 视觉打磨层（二）：视图入场、抽屉动效与调试台反馈 ── */
  @keyframes fh-view-in {
    from { opacity: 0; transform: translateY(4px); }
    to { opacity: 1; transform: none; }
  }
  @keyframes fh-fade-in {
    from { opacity: 0; }
    to { opacity: 1; }
  }
  @keyframes fh-sheet-up {
    from { opacity: 0; transform: translateY(18px); }
    to { opacity: 1; transform: none; }
  }
  @keyframes fh-drawer-left {
    from { opacity: 0; transform: translateX(-18px); }
    to { opacity: 1; transform: none; }
  }
  @keyframes fh-drawer-right {
    from { opacity: 0; transform: translateX(18px); }
    to { opacity: 1; transform: none; }
  }
  .work main > :global(*) { animation: fh-view-in 160ms var(--ease); }
  .sheet-scrim, .drawer-scrim { animation: fh-fade-in 140ms var(--ease); }
  .sheet { animation: fh-sheet-up 200ms var(--ease); }
  .nav-drawer { animation: fh-drawer-left 180ms var(--ease); }
  .info-drawer { animation: fh-drawer-right 180ms var(--ease); }
  .sheet-grab { box-shadow: inset 0 0 0 1px var(--card-border); }
  .sheet-row.active, .drawer-row.active {
    background: linear-gradient(90deg, var(--accent-soft) 0%, var(--surface-2) 72%);
    box-shadow: inset 0 0 0 1px var(--card-border);
  }
  .sheet-row.active:hover, .drawer-row.active:hover {
    background: linear-gradient(90deg, var(--accent-soft) 0%, var(--surface-2) 72%);
  }

  .debug .card {
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  :global([data-theme="C"]) .debug .card { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .debug .card:hover { box-shadow: 0 4px 12px rgba(0, 0, 0, .18); }
  :global([data-theme="C"]) .debug .card:hover { box-shadow: 0 4px 12px rgba(11, 18, 32, .08); }
  .card-icon {
    box-shadow: inset 0 0 0 1px var(--card-border);
    transition: background-color 140ms var(--ease), color 140ms var(--ease);
  }
  .pill { transition: background-color 140ms var(--ease), color 140ms var(--ease); }
  .console {
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  :global([data-theme="C"]) .console { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .console:focus-within {
    border-color: var(--accent-edge);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .c-cmd, .c-args { transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease); }
  .c-cmd:hover, .c-args:hover { border-color: var(--card-border-strong); }
  .c-cmd:focus, .c-args:focus { box-shadow: 0 0 0 3px var(--accent-soft); }
  .log {
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  :global([data-theme="C"]) .log { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .log code {
    border-radius: 6px;
    transition: background-color 140ms var(--ease);
  }
  .log code:hover { background: var(--surface-1); }

  /* ── 视觉打磨层（三）：导航微动效与按压反馈 ── */
  .rail-item .nav-ico { transition: color 120ms var(--ease), transform 140ms var(--ease); }
  .rail-item:hover .nav-ico { transform: translateX(2px); }
  .rail-item.active .nav-ico { transform: none; }
  @keyframes fh-tab-in {
    from { transform: scaleX(.35); opacity: .4; }
    to { transform: scaleX(1); opacity: 1; }
  }
  .tab.active::before { animation: fh-tab-in 160ms var(--ease); }
  .rail-item:active, .tab:active { background: var(--surface-2); }
  .sheet-row:active, .drawer-row:active { background: var(--surface-2); }
  @media (prefers-reduced-motion: reduce) {
    .rail-item .nav-ico { transition: none; }
    .rail-item:hover .nav-ico { transform: none; }
    .tab.active::before { animation: none; }
  }

  /* ── 视觉打磨层（四）：竖屏左侧导航抽屉 ── */
  .drawer {
    background: linear-gradient(180deg, var(--surface-1) 0%, var(--card-bg-soft) 100%);
    transition: box-shadow 140ms var(--ease);
  }
  :global([data-theme="C"]) .drawer { box-shadow: 0 14px 36px rgba(11, 18, 32, .16); }
  .drawer-head {
    background: var(--surface-1);
    box-shadow: 0 1px 0 var(--divider);
  }
  .nav-drawer .drawer-title { display: inline-flex; align-items: center; gap: 8px; }
  .drawer-title::before {
    content: '';
    width: 3px;
    height: 14px;
    border-radius: 2px;
    background: var(--accent);
    flex: none;
  }
  .drawer-list .rail-group { letter-spacing: .04em; }
  .drawer-row {
    position: relative;
    transition: background-color 140ms var(--ease), color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .drawer-row:not(.active):hover { box-shadow: inset 0 0 0 1px var(--card-border); }
  /* 极窄屏（<360）：抽屉不再固定 280/320，给右侧留出一条可点遮罩的边 */
  @media (max-width: 359px) {
    .nav-drawer, .info-drawer { width: calc(100% - 40px); }
  }
  .drawer-row svg {
    color: var(--text-2);
    transition: color 140ms var(--ease), transform 140ms var(--ease);
  }
  .drawer-row:hover svg { color: var(--accent); transform: translateX(2px); }
  .drawer-row.active svg { color: var(--accent); transform: none; }
  .drawer-row.active::before {
    content: '';
    position: absolute;
    left: 0;
    top: 10px;
    bottom: 10px;
    width: 3px;
    border-radius: 0 2px 2px 0;
    background: var(--accent);
  }
  .d-label { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  @media (prefers-reduced-motion: reduce) {
    .drawer-row svg { transition: none; }
    .drawer-row:hover svg { transform: none; }
  }
</style>
