<script lang="ts">
  /**
   * Chrono Rail 时间轴主界面（规格 v0.6 §7B.1）。
   * 四轨：直播 / 点播 / 阅读 / 音频；278px 意图队列常驻；
   * 焦点 15min 格对齐（§7B.1 裁定 900000ms）；蓝线按 now 重算、视口平移不改锚点。
   * 几何全部来自 chronoModel（与 Rust 内核同构），视图只渲染，不算几何。
   *
   * 时钟不是 1Hz 轮询：视口 4 小时宽，1120 视口下蓝线约 19 秒才走 1 像素，
   * 按秒刷新会有 18/19 次写的是同一个视觉位置，白让整棵响应式图失效。
   * 改由 `nextWakeMs` 算出「下一个真实变化点」（1 像素 / 整分 / 卡片相位边界）再唤醒。
   */
  import {
    LABEL_W, QUEUE_W, TICK_H, TICK_INSET, TRACK_H, AUDIO_TRACK_H, TRACK_GAP,
    NOW_LINE_W, INTENT_ROW_H, FOCUS_STEP_MS, DAY_MS,
    TRACK_ORDER, TRACK_LABEL, TRACK_HUE, BADGE,
    type Track, type RailCard, type Focus, type Phase,
    pxPerMin, viewMinutes, cardGeometry, nowLineX, phaseOf, contains, timeAtX,
    focusHorizontal, focusVertical, intentMarkerX,
    virtualWindow, nextWakeMs,
  } from '../stores/chronoModel';
  import { intents, pushIntent, removeIntent, type IntentRow } from '../stores/intentQueue';
  import { homeFeed, demoTrackNames, fmtWatchDuration, type HomeSource, type HomeNav } from '../stores/homeFeed';
  import { watchHistory, loadWatchHistory, removeWatchItem, clearWatchHistory } from '../stores/watchStore';
  // 直播轨单频道选择（重新设计 v0.3）：写入 homeFeed 的 homeLiveChannel，记住在本机。
  import { setHomeLiveChannel } from '../stores/homeFeed';
  import { bookProgressRecent, loadBookProgressRecent } from '../stores/readingStore';
  import { loadAudioSessions } from '../stores/audioSessionStore';
  import { setPlayerContext } from '../stores/playerContext';
  import { requestReader } from '../stores/readerTarget';
  import { chronoSearchRequest } from '../stores/chronoSearch';
  import { showOsdLevel } from '../stores/remote';
  import { bridge } from '../bridge';
  import { fmtClock as fmt } from '../format';
  import { onMount } from 'svelte';
  import { tick } from 'svelte';
  import { epgChannels, epgProgrammes, loadEpgDay } from '../stores/epgStore';
  import { playlistSession, lastPlayed } from '../stores/playlistSession';
  import { sourceConfig } from '../stores/sourceStore';
  import { settings } from '../stores/settingsStore';
  import { badgeFromConfig, alertText } from '../stores/sourceModel';

  /** 主页壳层（v0.2 §5.1）：App 传入 go 的适配；不传时快捷入口为无副作用按钮。 */
  let { onNavigate }: { onNavigate?: (view: string) => void } = $props();

  type HomeEntry = { id: string; label: string; sub: string; warn: boolean };
  /** 副文案全部由现有 store 派生，不做宿主轮询、不自己造计数。 */
  let homeEntries: HomeEntry[] = $derived.by(() => {
    const badge = badgeFromConfig($sourceConfig);
    return [
      { id: 'playlist', label: '播放列表',
        sub: $playlistSession ? `${$playlistSession.data.count} 个频道` : ($lastPlayed ? '最近播放 · 可继续' : '未导入 · 导入 m3u / m3u8'),
        warn: !$playlistSession && !$lastPlayed },
      { id: 'epg', label: '节目单',
        sub: $epgChannels.length ? `${$epgChannels.length} 频道 · ${$epgProgrammes.length} 节目` : '未导入 XMLTV',
        warn: $epgChannels.length === 0 },
      { id: 'source', label: '源管理',
        sub: badge.level > 0 ? `${badge.count} 处异常 · ${alertText(badge.level)}` : (badge.count > 0 ? `${badge.count} 处提醒` : '源健康正常'),
        warn: badge.level > 0 },
      { id: 'reader', label: '阅读器', sub: $bookProgressRecent.length ? `最近阅读 ${$bookProgressRecent.length} 条` : '暂无阅读记录', warn: false },
      { id: 'settings', label: '设置',
        sub: $settings.voice.announcements.enabled ? '语音播报：已开启' : '语音播报：未开启',
        warn: false },
    ];
  });

  function openEntry(id: string): void { onNavigate?.(id); }

  let now = $state(Date.now());

  // 视口：本地零点供跨零点判定；viewStart 默认锚到「现在」前 2h，让当前时刻和卡片可见。
  let dayStart = $state((() => { const d = new Date(); d.setHours(0, 0, 0, 0); return d.getTime(); })());
  let viewStart = $state(Date.now() - 2 * 3_600_000);
  // trackW = 轨内容区宽（不含 278 队列栏，由 bind:clientWidth 覆盖）；
  // rowW = 整行宽 = 规格里的「轨宽」。pxPerMin 的公式是 (轨宽 − 标签列 − 队列栏)/240，
  // 传 trackW 会把队列栏减两次（ppm 偏小 → 卡片被压窄、文字互相糊）。
  let trackW = $state(1120);
  let rowW = $derived(trackW + QUEUE_W);
  // 容器窄于 820 时（960 最小窗口的平板形态）四轨 + 278 队列并排放不下：改成上下叠，
  // 轨道吃满宽度、队列接在下方，避免 rail-wrap 横向滚动把右栏切掉。
  let viewW = $state(0);
  let stacked = $derived(viewW > 0 && viewW < 820);
  // 焦点初始锚定到启动时刻所在的 15min 格（向下取整 = 含「此刻」的那一格，
  // 而不是下一格）：向上取整在每 15 分钟里只有最后几秒能落在卡上，刚打开就按
  // Enter 多半得到「焦点不在任何卡片上」。
  let focus = $state<Focus>({ track: 'live', t: Math.floor(Date.now() / FOCUS_STEP_MS) * FOCUS_STEP_MS });
  /**
   * 点击卡片时锁定具体卡 id（P2 真机修复）：EPG 多频道节目常在同一 start_ts 重叠，
   * 若点击只写 focus.t，focusTarget() 按 cardList 顺序取第一条包含该时刻的卡，
   * 会选中另一频道、详情条来源与 activate() 起播都落到错节目上。
   * Focus 结构与 chronoModel 几何契约零改动；任何键盘移动 / 定位 / 筛选变化都清锁。
   */
  let pinnedCardId = $state<string | null>(null);
  /** 最近一次加入意图的目标时刻（画 1px 虚线框）；null = 不显示。 */
  let markerT = $state<number | null>(null);
  let notice = $state('');
  let showHelp = $state(false);

  // ---- P1b 筛选（v0.2 §5.3）与详情条（§5.4 / D2 方案 A） ----
  let query = $state('');
  /** 快捷入口弹层（重新设计 v0.3）：入口收进页头一个按钮，避免一排卡片占掉时间轴高度。 */
  let quickOpen = $state(false);
  function toggleQuick(): void { quickOpen = !quickOpen; if (quickOpen) showHelp = false; }
  function toggleHelp(): void { showHelp = !showHelp; if (showHelp) quickOpen = false; }
  /** 切换直播轨频道：只改 homeFeed 的选中频道，不新增命令、不重置视口。 */
  function onLiveChannel(event: Event): void {
    const id = (event.currentTarget as HTMLSelectElement).value;
    setHomeLiveChannel(id);
    pinnedCardId = null;
    notice = `直播频道 → ${$epgChannels.find((c) => c.id === id)?.name ?? (id || '自动')}`;
  }
  let trackOn = $state<Record<Track, boolean>>({ live: true, vod: true, reading: true, audio: true });
  let phaseFilter = $state<'' | Phase>('');
  /**
   * 折叠态只留一行开关、不占内容高度；矮窗口默认折叠（创建时读一次高度，不加 resize 监听 / 时钟）。
   * 阈值按 CSS 视口高，不是物理窗口高：系统 125% 缩放（dpr 1.25）下真机 900 物理 ≈ 683 CSS 展开、
   * 700 物理 ≈ 523 CSS 折叠，与 §4.2 高度预算表的「桌面 900 / 桌面 700」两档对应。
   * 用 760 会在高 DPI 下把 900 物理窗口也误判成矮窗口，导致详情条始终折叠（P1b 真机实测发现）。
   */
  let detailOpen = $state(typeof window === 'undefined' || window.innerHeight >= 600);
  let searchEl = $state<HTMLInputElement | null>(null);
  /** / 键聚焦并全选搜索框。输入框已聚焦时由 onKey 放行、不抢字符。 */
  function focusSearch(): void { searchEl?.focus(); searchEl?.select(); }
  const PHASE_FILTERS: { value: '' | Phase; label: string }[] = [
    { value: '', label: '全部' },
    { value: 'playing', label: '正在播' },
    { value: 'future', label: '可预约' },
    { value: 'past', label: '已播' },
  ];

  // 本地演示数据：四轨各若干卡，围绕「现在」分布过去/正在播/未来三态。
  // 不伪造播放成功：OK 只把选中卡回报给宿主/bytecode，不宣称已开播。
  const demoTitles: Record<Track, string[]> = {
    live: ['早间新闻', '体育现场', '午间剧场', '晚间新闻', '夜场直播'],
    vod: ['纪录片·地球', '电影·星际', '剧集·第一集', '动画精选'],
    reading: ['晨读·专栏', '小说·连载', '漫画·更新', '周刊速览'],
    audio: ['交通广播', '音乐频率', '有声书', '深夜电台'],
  };

  function buildDemoTrack(track: Track): RailCard[] {
    const cards: RailCard[] = [];
    const H = 3_600_000;
    const ti = TRACK_ORDER.indexOf(track);
    const titles = demoTitles[track];
    // 排程按本地零点对齐、每 3h 一场、时长 2h54m（留 6min 间隙演示「落间隙取下一卡」），
    // 并向前后各铺一天：任何时刻打开，视口里都有「已播 / 正在播 / 可预约」三态。
    for (let i = -8; i <= 15; i++) {
      const start = dayStart + i * 3 * H;
      cards.push({
        id: `demo-${track}-${i}`,
        title: titles[((i + ti) % titles.length + titles.length) % titles.length],
        track,
        start_ts: start,
        end_ts: start + 2.9 * H,
        progress: 0,
      });
    }
    return cards;
  }

  /**
   * 主页卡片（P2 / §5.2）：真实源优先，逐轨回落演示兜底。
   * demoFallback 与 sources 都来自 homeFeed 适配层；RailCard 结构一个字段都没改。
   */
  let cards = $derived.by(() => {
    const feed = $homeFeed;
    return TRACK_ORDER.flatMap((track) => {
      if (feed.byTrack[track].length) return feed.byTrack[track];
      // 直播轨：已有频道表时只画所选频道；该频道本时段无节目就留空并提示，
      // 不拿演示卡顶替（否则选到无节目频道会误标「演示」、频道下拉消失，无法切回）。
      if (track === 'live' && $epgChannels.length > 0) return [];
      return buildDemoTrack(track);
    });
  });
  let demoTracks = $derived(demoTrackNames($homeFeed));
  let anyDemo = $derived(demoTracks.length > 0);
  // §5.2「沿用 store 自身加载」：冷启动直接落主页时 EPG 尚未加载，
  // 只有访问节目单才会触发 loadEpgDay，导致 live 轨误回落演示、入口误报「未导入 XMLTV」。
  // 挂载时调用既有只读加载，不新增命令、不新增定时器，失败由 epgError 承载并逐轨回落。
  onMount(() => {
    void loadEpgDay();
    void loadBookProgressRecent();
    void loadAudioSessions();
    // §3.6：观看记录挂载即读一次（与 EPG/阅读/音频会话并列，不新增定时器）。
    void loadWatchHistory();
  });
  /** 卡 → 可起播来源；演示兜底卡永远取不到，activate() 因此不会发命令。 */
  function cardSource(c: RailCard): HomeSource | null {
    return $homeFeed.sources[c.id] ?? null;
  }
  /** 卡 → navigate 目标（阅读卡，D7）；无则 null。 */
  function cardNav(c: RailCard): HomeNav | null {
    return $homeFeed.nav[c.id] ?? null;
  }
  /** 详情条与搜索用的来源/演示标签。 */
  function cardLabel(c: RailCard): string {
    return cardSource(c)?.label ?? cardNav(c)?.label ?? ($homeFeed.demoFallback[c.track] ? '演示数据' : '暂无播放源');
  }
  /** 详情续播位文案（D3′）：有续播位「续播 12:34」，否则「已看完 · 再点从头播」；非观看记录卡为空串。 */
  function watchResumeText(c: RailCard): string {
    const src = cardSource(c);
    if (!src?.watchId) return '';
    const ms = src.startMs ?? 0;
    return ms > 0 ? `续播 ${fmtWatchDuration(ms)}` : '已看完 · 再点从头播';
  }
  /** 焦点卡是观看记录卡时返回其 watchId（详情「移除记录」用），否则 null。 */
  function focusWatchId(): string | null {
    return focusCard ? (cardSource(focusCard)?.watchId ?? null) : null;
  }

  /**
   * 唯一筛选后集合（§3-2 / §5.3）：焦点移动、焦点卡、可见卡、图例计数、详情条、
   * 唤醒 edges 全部基于它。视图不算几何——chronoModel 的常量与纯函数一个都不改。
   * 搜索匹配标题 + homeFeed 的来源标签（§5.3「标题/频道/来源」）；RailCard 结构不变。
   */
  let cardList = $derived.by(() => {
    const q = query.trim().toLowerCase();
    return cards.filter((c) =>
      trackOn[c.track] &&
      (phaseFilter === '' || phaseOf(c, now) === phaseFilter) &&
      (q === '' || c.title.toLowerCase().includes(q) || cardLabel(c).toLowerCase().includes(q) ||
        // 直播卡标题只留节目名（频道名在轨标签/下拉），按频道名搜索仍要命中该轨。
        (c.track === 'live' && $homeFeed.liveChannelName.toLowerCase().includes(q))));
  });
  let filterActive = $derived(query.trim() !== '' || phaseFilter !== '' || TRACK_ORDER.some((t) => !trackOn[t]));

  /** 轨道开关至少保留一轨开启；全关时恢复当前焦点所在轨并说明原因。 */
  function toggleTrack(t: Track): void {
    const next = { ...trackOn, [t]: !trackOn[t] };
    if (!TRACK_ORDER.some((x) => next[x])) {
      next[focus.track] = true;
      notice = `至少保留一条轨道，已恢复「${TRACK_LABEL[focus.track]}」`;
    } else {
      notice = `${TRACK_LABEL[t]}：${next[t] ? '已显示' : '已隐藏'}`;
    }
    trackOn = next;
  }

  /** 清除筛选：四轨全开、阶段全部、空搜索，焦点回当前 15min 格（不动视口锚点）。 */
  function clearFilters(): void {
    query = '';
    phaseFilter = '';
    trackOn = { live: true, vod: true, reading: true, audio: true };
    pinnedCardId = null;
    focus = { track: focus.track, t: Math.floor(Date.now() / FOCUS_STEP_MS) * FOCUS_STEP_MS };
    notice = '已清除筛选，焦点回到当前时刻';
  }

  /** 页头统计基于未筛选 cards（v0.2 §5.6），随 nextWakeMs 唤醒更新，不新增时钟。 */
  let playingCount = $derived(cards.filter((c) => phaseOf(c, now) === 'playing').length);
  let futureCount = $derived(cards.filter((c) => phaseOf(c, now) === 'future').length);
  let pastCount = $derived(cards.filter((c) => phaseOf(c, now) === 'past').length);
  let trackOnCount = $derived(TRACK_ORDER.filter((t) => trackOn[t]).length);
  let todayLabel = $derived((() => { const d = new Date(now); return `今天 · ${d.getMonth() + 1}月${d.getDate()}日`; })());

  let ppm = $derived(pxPerMin(rowW));
  let contentW = $derived(trackW - LABEL_W); // 平移用内容区宽（不含标签列）
  // 刻度按真实时刻渲染：从 viewStart 之后的第一个整点起，每小时一格（左内缩 6）。
  // 视口平移只改 viewStart，刻度随之滚动，蓝线另按 now 重算——两者锚点不同。
  let ticks = $derived.by(() => {
    const first = Math.ceil(viewStart / 3_600_000) * 3_600_000;
    const count = Math.ceil(trackW / (60 * ppm)) + 2;
    return Array.from({ length: Math.max(1, count) }, (_, i) => {
      const t = first + i * 3_600_000;
      const day = ((Math.round((t - dayStart) / 3_600_000) % 24) + 24) % 24 === 0;
      return { t, x: LABEL_W + ((t - viewStart) / 60_000) * ppm, day };
    }).filter((tick) => tick.x >= LABEL_W - 4 && tick.x + TICK_INSET + 38 <= trackW);
  });
  let gridTop = $derived(TICK_H + TRACK_GAP);
  let blueX = $derived(nowLineX(now, viewStart, ppm));
  let blueTop = $derived(gridTop);
  let blueHeight = $derived(TRACK_ORDER.reduce((s, t) => s + (t === 'audio' ? AUDIO_TRACK_H : TRACK_H) + TRACK_GAP, 0));
  let win = $derived(virtualWindow(viewStart, rowW));
  let visibleCards = $derived(cardList.filter((c) => c.end_ts > win[0] && c.start_ts < win[1]));
  /** 视口覆盖的时长（= 内容区宽 / ppm），跳段与定位都按它算。 */
  let viewSpan = $derived(Math.max(60_000, Math.round(viewMinutes(rowW) * 60_000)));
  /** 纯函数取当前焦点卡：点击锁定优先，否则按时间焦点；供详情条与动作链共用。 */
  function pinnedOrTimeCard(): RailCard | null {
    if (pinnedCardId) {
      const pinned = cardList.find((c) => c.id === pinnedCardId);
      if (pinned) return pinned;
    }
    return cardList.find((c) => c.track === focus.track && contains(c, focus.t)) ?? null;
  }
  /** 当前焦点落在哪张卡（焦点格可能落间隙 → 无卡）。 */
  let focusCard = $derived(pinnedOrTimeCard());
  /** 详情条（方案 A）：基于 cardList 的焦点卡；演示态不发起命令、不伪造播放成功。 */
  let detailPhase = $derived(focusCard ? phaseOf(focusCard, now) as Phase : null);
  /** 焦点落空（间隙）时的 15min 焦点格：让方向键/点击的落点始终看得见。 */
  let focusCell = $derived.by(() => {
    if (focusCard) return null;
    const cellStart = Math.floor(focus.t / FOCUS_STEP_MS) * FOCUS_STEP_MS;
    return {
      x: intentMarkerX(cellStart, viewStart, ppm),
      w: (FOCUS_STEP_MS / 60_000) * ppm,
      y: trackY(focus.track) + 14,
      h: (focus.track === 'audio' ? AUDIO_TRACK_H : TRACK_H) - 28,
    };
  });
  /** 「现在」pill 贴近轨区左右边缘时反向平移，避免被 overflow 裁掉半个字。 */
  let nowPillShift = $derived.by(() => {
    const half = 24;
    if (blueX < LABEL_W || blueX > trackW) return 0;
    if (blueX < LABEL_W + half) return LABEL_W + half - blueX;
    if (blueX > trackW - half) return trackW - half - blueX;
    return 0;
  });

  // 时钟：按边界唤醒，不 1Hz 空转（§3-4 / P0-3）。全组件仅这一个 timer。
  // $effect 显式依赖 cardList / $intents / ppm：筛选或意图变化会重启并重建同一个 timer
  // （cleanup 先 clearTimeout 旧 id），不是新增第二个时钟；整分边界由 nextWakeMs 内部处理。
  $effect(() => {
    let alive = true;
    let id: ReturnType<typeof setTimeout> | undefined;
    const edges = cardList.flatMap((c) => [c.start_ts, c.end_ts])
      // continues_next=true 的跨日节目 end_ts 不制造虚假刷新（§5.2），精确到时间戳。
      .filter((t) => !$homeFeed.wakeExcludes.includes(t))
      .concat($intents.filter((i) => i.time_ms > 0)
        .flatMap((i) => [i.time_ms - 15 * 60_000, i.time_ms]));
    const step = ppm;
    const schedule = () => {
      id = setTimeout(() => {
        if (!alive) return;
        now = Date.now();
        schedule();
      }, nextWakeMs(Date.now(), edges, step));
    };
    schedule();
    return () => { alive = false; if (id) clearTimeout(id); };
  });

  function trackY(track: Track): number {
    let y = gridTop;
    for (const t of TRACK_ORDER) {
      if (t === track) return y;
      y += (t === 'audio' ? AUDIO_TRACK_H : TRACK_H) + TRACK_GAP;
    }
    return y;
  }

  function isFocused(c: RailCard): boolean {
    return pinnedCardId ? c.id === pinnedCardId : focus.track === c.track && contains(c, focus.t);
  }

  /** 正在播的卡片按 now 真实推进（旧版写死 40%，进度条与蓝线各说各话）。 */
  /** P3 轨道可见进度列（vod D3′）：RailCard.progress（0–100）> 0 才画；vod 已看完 = 100。 */
  function watchProgressPct(c: RailCard): number {
    const p = Number(c.progress);
    if (!Number.isFinite(p) || p <= 0) return 0;
    return Math.min(100, p);
  }

  function progressPct(c: RailCard): number {
    if (now >= c.end_ts) return 100;
    if (now <= c.start_ts) return 0;
    return Math.min(100, Math.max(0, ((now - c.start_ts) / (c.end_ts - c.start_ts)) * 100));
  }

  /** 焦点卡几何 + 进视口边缘时平移。 */
  function focusTarget(): RailCard | null {
    const target = pinnedOrTimeCard();
    if (!target && pinnedCardId) pinnedCardId = null; // 被筛选/数据刷新移出候选集：退回时间焦点
    return target;
  }

  function moveFocus(dir: 'up' | 'down' | 'left' | 'right'): void {
    // 候选集合必须传筛选结果：focusVertical 的 nextNonemptyTrack 依赖它跳过关闭的轨。
    let next: Focus | null = null;
    if (dir === 'left' || dir === 'right') {
      next = focusHorizontal(focus, dir === 'right', cardList, now);
    } else {
      next = focusVertical(focus, dir === 'down', cardList, now);
    }
    if (!next) { notice = cardList.length === 0 ? '没有匹配的卡片，试试清除筛选' : '该方向无可用轨道'; return; }
    pinnedCardId = null;
    focus = next;
    // 焦点位置由焦点框/详情栏直接可见，不再写「焦点 → …」提示（重新设计 v0.3：减少常驻提示噪声）。
    // 只在焦点移出视口中段时平移（落空格的焦点同样处理）。
    // 不再「焦点跨零点就把视口整屏跳回 00:00」：23:45 按一下 → 会让视口从
    // 21:49–01:49 瞬移两个多小时，脚下的排程全部消失。蓝线仍按 now 重算。
    const target = focusTarget();
    if (target) {
      const g = cardGeometry(target.start_ts, target.end_ts, viewStart, ppm);
      const nv = panView(g.x + g.w / 2);
      if (nv !== viewStart) viewStart = nv;
    } else {
      const fx = intentMarkerX(focus.t, viewStart, ppm) - LABEL_W;
      if (fx < contentW * 0.15 || fx > contentW * 0.85) viewStart = focus.t - viewSpan / 2;
    }
    // 视口起点夹在当日 00:00–24:00（视口本身允许延伸进次日凌晨，与蓝线锚点一致）。
    viewStart = Math.min(Math.max(viewStart, dayStart), dayStart + DAY_MS);
  }

  function panView(centerX: number): number {
    if (ppm <= 0 || contentW <= 0) return viewStart;
    if (centerX < contentW / 3 || centerX > (contentW * 2) / 3) {
      return viewStart + Math.round(((centerX - contentW / 2) / ppm) * 60_000);
    }
    return viewStart;
  }

  // ---- P2 动作链三态（§5.4 / D3）：演示不发命令，成功只认 player:opened ----
  type ActivateState = 'idle' | 'pending' | 'ok' | 'fail';
  let activateState = $state<ActivateState>('idle');
  let activateMsg = $state('');
  /** 一次性动作超时（建议 5s）不是第二个时钟：唤醒仍只有 §3-4 那一个 setTimeout。 */
  const ACTIVATE_TIMEOUT_MS = 5_000;
  let activateSeq = 0;
  let activateTimer: ReturnType<typeof setTimeout> | undefined;
  /** 普通局部变量：事件订阅回调不读取响应式状态，$effect 不会因状态变化反复重订阅。 */
  let pending: { seq: number; title: string; kind: 'play' | 'navigate' } | null = null;

  function finishActivate(state: 'ok' | 'fail', msg: string, seq: number): void {
    if (!pending || seq !== pending.seq) return; // 被顶替 / 晚到的回执不改界面
    const title = pending.title;
    pending = null;
    if (activateTimer) { clearTimeout(activateTimer); activateTimer = undefined; }
    activateState = state;
    activateMsg = msg;
    notice = `${state === 'ok' ? '✓' : '✕'} 「${title}」· ${msg}`;
  }

  /** 复用既有 player:opened / player:error 订阅链，不新增事件 topic。 */
  $effect(() => {
    const off = bridge.onNativeEvent((event) => {
      // P3b R2 / D8：播放结束边沿（eof / closed / error）→ 重读最近播放会话，音频轨随落盘更新。
      if (event.topic === 'player:opened' || event.topic === 'player:eof' || event.topic === 'player:closed' || event.topic === 'player:error') {
        void loadAudioSessions();
        // §3.6：播放边沿同步重读观看记录（vod 轨与详情随写入更新；不新增定时器）。
        void loadWatchHistory();
      }
      if (!pending || pending.kind !== 'play') return;
      if (event.topic === 'player:opened') {
        finishActivate('ok', '已打开', pending.seq);
      } else if (event.topic === 'player:error') {
        const p = event.payload as { message?: unknown } | undefined;
        finishActivate('fail', `播放失败：${String(p?.message ?? '未知原因')}`, pending.seq);
      }
    });
    return () => { off(); if (activateTimer) clearTimeout(activateTimer); };
  });

  /** navigate 类（阅读卡，D7）：写阅读器定位请求并跳转视图；不发 play_open、不报「已打开播放」。 */
  function navigateTo(target: RailCard, nav: HomeNav): void {
    const seq = ++activateSeq;
    pending = { seq, title: target.title, kind: 'navigate' };
    activateState = 'pending';
    activateMsg = '正在定位…';
    notice = `正在打开「${target.title}」· ${nav.label}`;
    try {
      if (!onNavigate) throw new Error('导航未接入');
      requestReader({ bookId: nav.bookId, chapterId: nav.chapterId, offset: nav.offset });
      onNavigate(nav.view);
      finishActivate('ok', '已定位到阅读器', seq);
    } catch (e) {
      finishActivate('fail', `跳转失败：${String((e as Error)?.message ?? e)}`, seq);
    }
  }

  /** OK / 详情条「打开」：三态动作链，演示数据永不发起命令、不伪造播放成功；D7 先分 navigate / play。 */
  async function activate(): Promise<void> {
    const target = focusTarget();
    if (!target) { notice = '焦点不在任何卡片上'; return; }
    const nav = cardNav(target);
    if (nav) { navigateTo(target, nav); return; }
    const src = cardSource(target);
    if (!src) {
      // 演示兜底卡，或真实 EPG 节目但没关联到播放列表 URL：一条命令都不发。
      activateState = 'idle';
      activateMsg = '';
      notice = `OK → 「${target.title}」（${TRACK_LABEL[target.track]}）· ${cardLabel(target)}，未关联播放源`;
      return;
    }
    confirmClear = false;
    const seq = ++activateSeq;
    pending = { seq, title: target.title, kind: 'play' };
    activateState = 'pending';
    activateMsg = '正在打开…';
    notice = `正在打开「${target.title}」· ${src.label}`;
    activateTimer = setTimeout(
      () => finishActivate('fail', '打开超时（5 秒未收到 player:opened）', seq),
      ACTIVATE_TIMEOUT_MS,
    );
    try {
      // X1′：起播前在上下文里显式声明是否进观看记录——仅 vod 卡（含续播位）为 'vod'，
      // 直播 EPG / 音频会话卡为 'none'（audio_session 照旧记录，watch_history 不写）。
      const watch = target.track === 'vod' ? 'vod' : 'none';
      const startMs = watch === 'vod' ? (src.startMs ?? 0) : 0;
      setPlayerContext({ title: src.title, url: src.url, startMs, watch });
      // 既有播放命令（与播放列表点播同一条路径）；不新增命令、不新增 topic。
      // D9 续播：仅当有续播位时带 start_ms（缺省 / 0 = 从头播）。
      await bridge.sendCommand('play_open', {
        path: src.url, title: src.title, embedded: true, relay: false,
        ...(startMs > 0 ? { start_ms: startMs } : {}),
      });
      // 命令回包不等于起播成功：只等 player:opened / player:error / 超时三态收口。
    } catch (e) {
      finishActivate('fail', `起播命令失败：${String((e as Error)?.message ?? e)}`, seq);
    }
  }

  // ---- 观看记录移除 / 清空（vod 设计 §4.3 / D2′ K3） ----
  /** 「清空全部」二次确认（K3）：首次只提示，再点一次才清；任何其它动作复位。 */
  let confirmClear = $state(false);
  /** 详情「移除记录」：移除当前焦点观看记录 → 重读 → 提示；最后一条移除后 vod 轨回落演示，不弹错误。 */
  async function removeFocusWatch(): Promise<void> {
    confirmClear = false;
    const c = focusCard;
    const id = focusWatchId();
    if (!c || !id) return;
    const ok = await removeWatchItem(id);
    notice = ok ? `已移除观看记录：${c.title.replace(/^最近播放 · /, '')}` : '移除观看记录失败，已保留原记录';
  }
  /** 详情「清空全部」（K3）：二次确认后清空 → 重读 → 提示；空记录不发命令。 */
  async function clearAllWatch(): Promise<void> {
    if (!$watchHistory.length) return;
    if (!confirmClear) {
      confirmClear = true;
      notice = '再点一次「确认清空」将删除全部观看记录';
      return;
    }
    confirmClear = false;
    const ok = await clearWatchHistory();
    notice = ok ? '已清空观看记录' : '清空观看记录失败，已保留原记录';
  }

  // ---- P2 意图队列增强（§5.5）：只做派生态与会话内标记，不改 store / key / 上限 20 ----
  type IntentPhase = 'none' | 'todo' | 'soon' | 'due';
  /** time_ms=0 不参与判定，也不入 edges；到期只标记、不自动播、不自动删（D4）。 */
  function intentPhase(it: IntentRow): IntentPhase {
    if (it.time_ms <= 0) return 'none';
    const d = it.time_ms - now;
    if (d <= 0) return 'due';
    return d <= 15 * 60_000 ? 'soon' : 'todo';
  }
  let handled = $state<Record<string, 'done' | 'ignored'>>({});
  /** 已处理行排到队尾：只改视图顺序，intentQueue 的插队首与落盘顺序一个字节都不动。 */
  let intentView = $derived([...$intents].sort((a, b) => (handled[a.id] ? 1 : 0) - (handled[b.id] ? 1 : 0)));
  let dueCount = $derived($intents.filter((i) => intentPhase(i) === 'due' && !handled[i.id]).length);
  /** 去重确认：首次只提示，再按一次才覆盖，不静默插队首。 */
  let pendingOverwrite: string | null = null;

  // ---- P3a R4 / D10：意图到期独立轻量视觉提醒（不接 P0 announcement:visual） ----
  /**
   * 每行上一拍相位（非响应式）：只在「非 due → due」边沿提醒一次；挂载前已到期的旧行不刷屏。
   * 由单时钟 `now` 唤醒驱动重算，不新增定时器、不写回 intents、不自动播/删（D4）。
   */
  const duePhase = new Map<string, IntentPhase>();
  function notifyDue(it: IntentRow): void {
    const hm = fmt(it.time_ms);
    // 主窗口：transient OSD，同一 id+time_ms 的语义 key 让重复提醒被既有 OSD 合并。
    showOsdLevel(`安排已到期：${it.action}`, `${hm} · 仅标记，不自动播`, 'transient', `intent:${it.id}:${it.time_ms}`);
    notice = `安排已到期：${it.action}（${hm}，只标记不自动播）`;
    // 桌宠第二落点：共享命令 → 桌宠管道 `intent.due`（transient + happy）；桌宠不在线不影响主窗口。
    void bridge
      .sendCommand('chrono_intent_due', {
        id: it.id,
        time_ms: it.time_ms,
        action: it.action,
        count: $intents.length,
        at: Date.now(),
      })
      .catch(() => {});
  }
  $effect(() => {
    const rows = $intents;
    for (const it of rows) {
      const ph = intentPhase(it); // 读 now：单时钟每次唤醒重算一次
      const prev = duePhase.get(it.id);
      duePhase.set(it.id, ph);
      if (ph === 'due' && prev && prev !== 'due' && !handled[it.id]) notifyDue(it);
    }
    for (const id of [...duePhase.keys()]) {
      if (!rows.some((r) => r.id === id)) duePhase.delete(id);
    }
  });

  // ---- P3c R5 / D11：语音检索落地（本地规则；不改 DOM 焦点归属，只写主页 query） ----
  let lastSearchSeq = 0;
  $effect(() => {
    const req = $chronoSearchRequest;
    if (!req || req.seq === lastSearchSeq) return;
    lastSearchSeq = req.seq;
    query = req.kw;
    pinnedCardId = null;
    notice = `时间轴检索：${req.kw}`;
    void tick().then(() => {
      // 命中数复用同一 cardList（§5.3 标题/频道/来源 + 当前轨道/阶段筛选），不另写匹配。
      const hits = cardList.length;
      if (hits > 0) {
        showOsdLevel(`时间轴命中 ${hits} 条：${req.kw}`, '语音检索', 'transient', `chrono-search:${req.seq}`);
        notice = `时间轴命中 ${hits} 条：${req.kw}`;
      } else {
        showOsdLevel('没有匹配', req.kw, 'transient', `chrono-search:${req.seq}`);
        notice = `没有匹配：${req.kw}`;
      }
    });
  });

  /** 「现在执行」复用 activate() 同一条动作链路；演示卡同样不会伪造成功。 */
  async function runIntent(it: IntentRow): Promise<void> {
    handled = { ...handled, [it.id]: 'done' };
    jumpToIntent(it);
    await activate();
  }

  /** 「忽略」只改会话内标记，不动 intents / localStorage。 */
  function ignoreIntent(it: IntentRow): void {
    handled = { ...handled, [it.id]: 'ignored' };
    notice = `已忽略「${it.action}」（仅本次会话标记，队列未删除）`;
  }

  /** 长按 OK / 语音命中 / 按钮：把焦点时刻插进共享意图队列（队首，原行 0 位移）。 */
  function addIntent(): void {
    confirmClear = false;
    const target = focusTarget();
    const label = target ? target.title : `${TRACK_LABEL[focus.track]} ${fmt(focus.t)}`;
    const phase = target ? phaseOf(target, now) : null;
    const row = {
      time_ms: focus.t,
      action: `观看：${label}`,
      condition: `${TRACK_LABEL[focus.track]} · ${phase ? (BADGE[phase] || '已播') : '无卡'}`,
    };
    const dup = $intents.find((i) => i.time_ms === row.time_ms && i.action === row.action);
    if (dup && pendingOverwrite !== dup.id) {
      pendingOverwrite = dup.id;
      notice = `已有相同安排「${dup.action}」，再按一次 I / 再点一次「加入意图队列」可覆盖`;
      return;
    }
    if (dup) { removeIntent(dup.id); pendingOverwrite = null; }
    pushIntent(row);
    markerT = focus.t;
    notice = target
      ? `已加入意图队列：${fmt(focus.t)} ${target.title}（${TRACK_LABEL[focus.track]}）`
      : `已加入意图队列：${TRACK_LABEL[focus.track]} ${fmt(focus.t)}`;
  }

  /** 点意图队列任意一行：焦点跳到该时刻，必要时平移视口让它落在中间。 */
  function jumpToIntent(it: IntentRow): void {
    const t = Math.floor(it.time_ms / FOCUS_STEP_MS) * FOCUS_STEP_MS;
    pinnedCardId = null;
    focus = { track: focus.track, t };
    let vs = viewStart;
    const laneX = intentMarkerX(t, vs, ppm) - LABEL_W;
    if (laneX < contentW * 0.2 || laneX > contentW * 0.8) vs = t - viewSpan / 2;
    // 与 goNow / shiftView 同一口径：视口起点在当日 00:00–24:00，
    // 不再按「意图所在那一天」把视口硬拉到次日零点（跨零点意图会整屏跳走）。
    viewStart = Math.min(Math.max(vs, dayStart), dayStart + DAY_MS);
    notice = `已定位到意图：${fmt(t)} ${it.action}`;
  }

  /** 回到现在：视口锚回「现在前 2h」，焦点回当前 15min 格。 */
  function goNow(): void {
    confirmClear = false;
    const t = Date.now();
    now = t;
    const d0 = new Date(t);
    d0.setHours(0, 0, 0, 0);
    dayStart = d0.getTime();
    // 「现在」始终落在视口正中：深夜（如 23:49）不再被夹到 20:00–00:00 让蓝线贴右边。
    viewStart = t - 2 * 3_600_000;
    pinnedCardId = null;
    focus = { track: focus.track, t: Math.floor(t / FOCUS_STEP_MS) * FOCUS_STEP_MS };
    notice = `已回到现在 ${fmt(t)}（视口 ${fmt(viewStart)}–${fmt(viewStart + viewSpan)}）`;
  }

  /** 视口整段前后翻（一屏 = 4h），夹在当日 00:00–24:00 内。 */
  function shiftView(dir: -1 | 1): void {
    const span = viewSpan;
    // 上界是「当日 24:00」而不是「当日 24:00 − 一屏」：旧夹法在 21:49 这样的
    // 跨零点视口下算出的上界（20:00）比当前视口还早，「后 4h」反而往回跳。
    const dayEnd = dayStart + DAY_MS;
    const next = Math.min(Math.max(viewStart + dir * span, dayStart), dayEnd);
    if (next === viewStart) {
      notice = dir > 0 ? '已到当日视口末段' : '已到当日视口首段';
      return;
    }
    const delta = next - viewStart;
    viewStart = next;
    pinnedCardId = null;
    focus = { track: focus.track, t: focus.t + delta };
    notice = `视口 → ${fmt(viewStart)}–${fmt(viewStart + span)}`;
  }

  /**
   * Home / End：视口跳到当日首段 / 末段，夹取口径与 shiftView 完全一致
   * （上界是当日 24:00，允许跨零点视口延伸进次日凌晨，蓝线仍按 now 重算）。
   * 与 shiftView 一样把焦点平移同样的 delta，保持焦点相对视口的位置。
   */
  function jumpViewEdge(edge: 'first' | 'last'): void {
    const next = edge === 'first' ? dayStart : dayStart + DAY_MS;
    if (next === viewStart) {
      notice = edge === 'first' ? '已到当日视口首段' : '已到当日视口末段';
      return;
    }
    const delta = next - viewStart;
    viewStart = next;
    pinnedCardId = null;
    focus = { track: focus.track, t: focus.t + delta };
    notice = `视口 → ${fmt(viewStart)}–${fmt(viewStart + viewSpan)}`;
  }

  /** 点击轨道空白处：把焦点落到点击时刻（按 15min 格向下对齐）。 */
  function onLaneClick(event: MouseEvent, track: Track): void {
    const el = event.currentTarget as HTMLElement | null;
    if (!el || (event.target as HTMLElement | null)?.closest('.card')) return;
    if (!trackOn[track]) return; // 隐藏轨道的空白不接管焦点（重新设计 v0.3）
    const rect = el.getBoundingClientRect();
    const x = event.clientX - rect.left;
    const raw = timeAtX(x + LABEL_W, viewStart, ppm);
    const t = Math.floor(raw / FOCUS_STEP_MS) * FOCUS_STEP_MS;
    pinnedCardId = null;
    focus = { track, t };
  }

  /**
   * 只在「焦点不在别的交互件上」时接管方向键/确认键。
   *
   * 为什么需要这道闸：本组件是 `<svelte:window onkeydown>`——全局监听。
   * 壳体加了左导航/搜索框后，用户按 ↓ 想切视图、在输入框里按 Enter 想提交，
   * 都会被时间轴吃掉（表现为「点了导航没反应，反而开始播放节目」）。
   * 规则：先排除交互控件，再判视图容器；没有交互元素获得焦点（body）时才处理。
   * 主页壳层在 .chrono 内新增了快捷入口按钮（后续还有搜索框与 chip），
   * 若沿用「先判 .chrono」的顺序，这些控件的 Enter / 空格 / 方向键会被整条吞掉（设计 v0.2 §5.7 / 复评 R2）。
   */
  function ownsKey(event: KeyboardEvent): boolean {
    const el = event.target as HTMLElement | null;
    if (el && el.closest('button, a, input, select, textarea, nav, [tabindex], [role="textbox"]')) return false;
    if (!el || el === document.body) return true;
    return !!el.closest('.chrono');
  }

  function onKey(event: KeyboardEvent): void {
    // / 与 Esc 必须先于 ownsKey（§5.7 / P0-2）：否则搜索框聚焦时 / 打不进字符、Esc 无法退出筛选。
    // 其余键位（Home/End/PgUp/PgDn 与完整冲突矩阵）留 P1b 后半，不在本轮。
    const target = event.target as HTMLElement | null;
    const typing = !!target?.closest('input, textarea, [role="textbox"]');
    if (event.key === '/' && !showHelp) {
      if (typing) return; // 输入态正常输入 /
      event.preventDefault();
      focusSearch();
      return;
    }
    if (event.key === 'Escape') {
      if (showHelp) { showHelp = false; return; }
      if (quickOpen) { quickOpen = false; return; }
      if (typing) {
        if (query) { query = ''; notice = '已清除搜索'; }
        else searchEl?.blur();
        return;
      }
      if (filterActive) { clearFilters(); return; }
      return; // 无筛选时放行给壳体
    }
    if (!ownsKey(event)) return;
    // 冲突矩阵：交互控件（含搜索框）聚焦时 ownsKey 返回 false，按键归目标控件；
    // / 与 Esc 已在上面先于闸门处理；输入态下 Home/End/PgUp/PgDn 也不被时间轴拦截。
    const map: Record<string, 'up' | 'down' | 'left' | 'right' | 'ok' | 'intent' | 'now' | 'first' | 'last' | 'prev' | 'next'> = {
      ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right',
      Enter: 'ok', ' ': 'ok', i: 'intent', I: 'intent', t: 'now', T: 'now',
      Home: 'first', End: 'last', PageUp: 'prev', PageDown: 'next',
    };
    const action = map[event.key];
    if (!action) return;
    event.preventDefault();
    if (action === 'ok') activate();
    else if (action === 'intent') addIntent();
    else if (action === 'now') goNow();
    else if (action === 'prev') shiftView(-1);
    else if (action === 'next') shiftView(1);
    else if (action === 'first') jumpViewEdge('first');
    else if (action === 'last') jumpViewEdge('last');
    else moveFocus(action);
  }
</script>

<svelte:window onkeydown={onKey} />

<section class="chrono" class:stacked bind:clientWidth={viewW}>
  <!-- 页头（重新设计 v0.3）：一行放下标题、统计、即时提示与入口按钮，不再占三行。 -->
  <header class="chrono-head">
    <div class="ch-id">
      <p class="v-eyebrow">主页 · HOME</p>
      <h3>时间轴</h3>
      <span class="ch-stats">{todayLabel} · 正在播 <b>{playingCount}</b> · 可预约 <b>{futureCount}</b></span>
      {#if anyDemo}<span class="demo-hint">部分内容为演示数据</span>{/if}
    </div>
    {#if notice}<span class="ch-notice" aria-live="polite" title={notice}>{notice}</span>{/if}
    <div class="ch-actions">
      <button class="v-btn sm ghost chrono-quick" aria-expanded={quickOpen} aria-controls="chrono-quick" onclick={toggleQuick}>快捷入口<span class="caret" aria-hidden="true">{quickOpen ? '▴' : '▾'}</span></button>
      <button class="v-btn sm ghost chrono-help" aria-expanded={showHelp} aria-controls="chrono-help" onclick={toggleHelp}>说明</button>
    </div>
    {#if quickOpen}
      <div class="pop-backdrop" onclick={() => (quickOpen = false)} role="presentation"></div>
      <div class="quick-panel" id="chrono-quick" role="dialog" aria-label="快捷入口">
        <!-- 主页快捷入口（v0.2 §5.1）：只做导航，不重复实现模块功能；不传 onNavigate 时无副作用。 -->
        <div class="home-entries" role="group" aria-label="主页快捷入口">
          {#each homeEntries as entry (entry.id)}
            <button class="home-entry" class:warn={entry.warn} onclick={() => { quickOpen = false; openEntry(entry.id); }}
                    title="前往{entry.label}">
              <span class="he-label">{entry.label} <span class="he-arrow" aria-hidden="true">›</span></span>
              <span class="he-sub">{entry.sub}</span>
            </button>
          {/each}
        </div>
      </div>
    {/if}
    {#if showHelp}
      <div class="help-backdrop" onclick={() => (showHelp = false)} role="presentation"></div>
      <div class="chrono-help-panel" id="chrono-help" role="dialog" aria-label="时间轴使用说明">
        <header>
          <div><strong>使用时间轴</strong><span>查看安排与快捷操作</span></div>
          <button class="help-x" onclick={() => (showHelp = false)} aria-label="关闭说明">×</button>
        </header>
        <p>主页按时间并列直播、点播、阅读与音频四轨，用来查看安排、直达各模块并把待处理内容加入意图队列。直播轨一次只显示一个频道（下拉切换），点播轨取观看记录（点开可续播，详情可移除记录或清空全部）、阅读轨取最近阅读进度、音频轨取最近播放会话；无真实数据的轨道标「演示」，演示卡不会发起播放命令。</p>
        <dl>
          <dt>快捷入口</dt><dd>页头右上「快捷入口」展开，直达播放列表、节目单、源管理、阅读器与设置，副文案来自各模块真实状态。</dd>
          <dt>时间范围</dt><dd>每次显示约 4 小时，控制条左侧 ‹ 现在 › 可前后翻屏或回到现在。</dd>
          <dt>直播频道</dt><dd>直播轨只画一个频道，避免多频道节目叠在一起；用控制条的「直播频道」切换，完整频道表在「节目单」视图。</dd>
          <dt>筛选卡片</dt><dd>按 / 聚焦搜索框；阶段分段切换正在播 / 可预约 / 已播；点左侧轨道名可隐藏或显示该轨，至少保留一条轨道；清除筛选可用 Esc 或「清除」。</dd>
          <dt>焦点详情</dt><dd>右侧「焦点」栏显示时段、状态与进度，可折叠；动作组统一走同一条链路。</dd>
          <dt>选择内容</dt><dd>方向键移动焦点，Enter / Space 打开，T 回到现在。</dd>
          <dt>翻页键位</dt><dd>Home/End 首末段 · PgUp/PgDn 翻屏（Home / End 跳到当日首段 / 末段，PgUp / PgDn 前后翻一屏；输入框或按钮聚焦时这些键归控件本身）。</dd>
          <dt>键位优先级</dt><dd>说明面板 → 搜索框 / 清除筛选（Esc）、聚焦搜索（/）；其余键先排除交互控件，再交给时间轴。</dd>
          <dt>意图队列</dt><dd>按 I 或点击「＋ 加入意图」保存当前选择；临期会高亮，已到期可「现在执行」或「忽略」，不会自动播放或删除。到期时仅以屏幕提示与桌宠提示一次（应用打开且主页挂载期间）。</dd>
          <dt>真实与演示</dt><dd>直播轨取节目单、点播轨取观看记录、阅读轨取最近阅读进度（打开即跳阅读器定位）、音频轨取最近播放会话；标「演示」的轨道不会发起播放命令，只有关联到播放源的卡片才等 player:opened 回报成功。</dd>
          <dt>卡片颜色</dt><dd>仅用于区分轨道，具体状态以文字和角标为准。</dd>
        </dl>
        <button class="v-btn sm help-done" onclick={() => (showHelp = false)}>知道了</button>
      </div>
    {/if}
  </header>

  <!-- 控制条（重新设计 v0.3）：视口导航 + 直播频道 + 搜索 + 阶段分段 + 加入意图；原筛选条 / 工具栏 / 状态条三行并作一行。 -->
  <div class="chrono-filters" role="group" aria-label="时间轴筛选">
    <div class="nav-group" role="group" aria-label="视口跳转">
      <button class="nav-btn" onclick={() => shiftView(-1)} title="视口前移一屏（4 小时）" aria-label="前 4 小时">‹</button>
      <button class="nav-btn nav-now" onclick={goNow} title="回到现在（T）"><i class="now-dot" aria-hidden="true"></i>现在</button>
      <button class="nav-btn" onclick={() => shiftView(1)} title="视口后移一屏（4 小时）" aria-label="后 4 小时">›</button>
    </div>
    {#if $epgChannels.length > 0}
      <label class="ch-field" title="直播轨当前显示的频道（点开切换）">
        <span class="ch-field-lbl">直播频道</span>
        <select class="ch-select" aria-label="直播频道" value={$homeFeed.liveChannelId} onchange={onLiveChannel}>
          {#each $epgChannels as ch (ch.id)}
            <option value={ch.id}>{ch.name}</option>
          {/each}
        </select>
      </label>
    {/if}
    <input class="filter-search" type="search" placeholder="搜索标题、频道或来源（/）" aria-label="搜索卡片标题"
           bind:value={query} bind:this={searchEl} />
    <div class="filter-phases" role="group" aria-label="阶段筛选">
      {#each PHASE_FILTERS as p (p.label)}
        <button class="seg" class:on={phaseFilter === p.value} aria-pressed={phaseFilter === p.value}
                onclick={() => (phaseFilter = p.value)}>{p.label}</button>
      {/each}
    </div>
    {#if filterActive}<button class="clear-f" onclick={clearFilters} title="清除筛选（Esc）">清除</button>{/if}
    <button class="v-btn sm primary add-intent" onclick={addIntent} title="把焦点时刻加入意图队列（I）">＋ 加入意图</button>
  </div>

  <div class="rail-wrap">
    <!-- 筛选空态：叠在轨区上，不卸载 .rail —— .tracks 的 bind:clientWidth 是几何来源，卸载会让 trackW 归零。 -->
    {#if cardList.length === 0}
      <div class="rail-empty">
        <strong>没有匹配的卡片</strong>
        <span>换个关键词、打开轨道或切换阶段试试。</span>
        <button class="v-btn sm" onclick={clearFilters}>清除筛选</button>
      </div>
    {/if}
    <div class="rail" style="--label-w:{LABEL_W}px; --queue-w:{QUEUE_W}px">
      <div class="tracks" bind:clientWidth={trackW}>
        <!-- 刻度带（减线 v0.4）：只留整点时刻文字，不再画半小时短刻度与贯穿四轨的整点竖线。
             轨道里的长竖线只保留「现在」蓝线与意图虚线——时间对位看刻度文字与卡内时段。 -->
        <div class="axis" style="height:{TICK_H}px">
          {#each ticks as tick (tick.t)}
            <div class="tick" class:day={tick.day} style="left:{tick.x + TICK_INSET}px">{fmt(tick.t)}</div>
          {/each}
        </div>

        <!-- 四轨 -->
        {#each TRACK_ORDER as track}
          {@const y = trackY(track)}
          {@const h = track === 'audio' ? AUDIO_TRACK_H : TRACK_H}
          <div class="track-row" style="top:{y}px; height:{h}px">
            <div class="track-label" style="width:{LABEL_W}px">
              <!-- 轨名即显隐开关（重新设计 v0.3）：点击隐藏 / 显示该轨，替代原筛选条里的四枚轨道 chip。 -->
              <button class="lbl" class:off={!trackOn[track]} aria-pressed={trackOn[track]} onclick={() => toggleTrack(track)}
                      title={trackOn[track] ? `点击隐藏${TRACK_LABEL[track]}轨` : `点击显示${TRACK_LABEL[track]}轨`}>
                <i class="hue" style="background:{TRACK_HUE[track]}"></i>{TRACK_LABEL[track]}
              </button>
              <span class="sub">{$homeFeed.labels[track] || (track === 'audio' ? 'AUDIO' : track.toUpperCase())}{#if $homeFeed.demoFallback[track]}<em class="demo-tag">演示</em>{/if}</span>
            </div>
            <!-- svelte-ignore a11y_click_events_have_key_events -->
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <div class="track-lane" style="left:{LABEL_W}px; height:{h}px" onclick={(e) => onLaneClick(e, track)}>
              {#if !trackOn[track]}<span class="lane-off">轨道已隐藏</span>{:else if track === 'live' && $homeFeed.byTrack.live.length === 0 && $epgChannels.length > 0}<span class="lane-off">该频道本时段暂无节目</span>{/if}
              {#each visibleCards.filter((c) => c.track === track) as c (c.id)}
                {@const g = cardGeometry(c.start_ts, c.end_ts, viewStart, ppm)}
                {@const ph = phaseOf(c, now) as Phase}
                <!-- 卡片起点在视口外时，标题/时间仍贴住「可见左缘」，不能整块被裁成空白条 -->
                {@const cardLeft = g.x - LABEL_W}
                {@const visL = Math.max(0, cardLeft)}
                {@const visR = Math.min(contentW, cardLeft + g.w)}
                {@const bodyLeft = visL - cardLeft + 12}
                {@const bodyW = Math.max(0, visR - visL - 22)}
                <button
                  class="card"
                  class:audio={track === 'audio'}
                  class:past={ph === 'past'}
                  class:playing={ph === 'playing'}
                  class:future={ph === 'future'}
                  class:focused={isFocused(c)}
                  style="left:{cardLeft}px; width:{g.w}px; --hue:{TRACK_HUE[track]}"
                  onclick={() => { pinnedCardId = c.id; focus = { track, t: c.start_ts }; }}
                  title="{c.title} {fmt(c.start_ts)}–{fmt(c.end_ts)} · {BADGE[ph] || '已播'}{watchProgressPct(c) > 0 ? ` · 已看 ${Math.round(watchProgressPct(c))}%` : ''}"
                >
                  {#if bodyW > 16}
                    <span class="c-body" style="left:{bodyLeft}px; width:{bodyW}px">
                      <span class="c-title">{c.title}</span>
                      <span class="c-time">{fmt(c.start_ts)}–{fmt(c.end_ts)}</span>
                      {#if BADGE[ph]}<span class="c-badge">{BADGE[ph]}</span>{/if}
                    </span>
                  {/if}
                  {#if ph === 'playing'}
                    <span class="c-progress"><i style="width:{progressPct(c).toFixed(1)}%"></i></span>
                  {/if}
                  {#if watchProgressPct(c) > 0}
                    <!-- P3 轨道可见进度列：卡片顶边 2px 细线 = 观看进度（与底部时段进度分开展示） -->
                    <span class="c-watch" aria-hidden="true"><i style="width:{watchProgressPct(c).toFixed(1)}%"></i></span>
                  {/if}
                </button>
              {/each}
            </div>
          </div>
        {/each}

        <!-- 焦点落空（间隙）时的 15min 焦点格；焦点在卡上时由卡片描边表示 -->
        {#if focusCell}
          <div class="focus-cell" style="left:{focusCell.x}px; top:{focusCell.y}px; width:{focusCell.w}px; height:{focusCell.h}px" aria-hidden="true"></div>
        {/if}

        <!-- 蓝线：2px accent 贯穿四轨，顶「现在」pill（贴边时反向平移防裁切） -->
        <div class="now-line" style="left:{blueX}px; top:{blueTop}px; height:{blueHeight}px; width:{NOW_LINE_W}px">
          <span class="now-pill" style="transform:translateX(calc(-50% + {nowPillShift}px))">现在</span>
        </div>

        <!-- 意图插入虚线框 -->
        {#if markerT !== null}
          <div class="intent-marker" style="left:{intentMarkerX(markerT, viewStart, ppm)}px; top:{gridTop}px; height:{blueHeight}px"></div>
        {/if}
      </div>

      <!-- 右侧栏（重新设计 v0.3）：上半「焦点」详情（原底部详情条），下半意图队列；栏宽仍走 --queue-w 契约。 -->
      <aside class="side">
        <div class="detail-bar" class:collapsed={!detailOpen}>
          <button class="detail-toggle" aria-expanded={detailOpen} aria-controls="chrono-detail"
                  onclick={() => (detailOpen = !detailOpen)}>
            <span class="dt-label">焦点</span>
            {#if !detailOpen}
              <span class="d-mini">{focusCard ? focusCard.title : '未选中卡片'}</span>
            {/if}
            <span class="dt-caret" aria-hidden="true">{detailOpen ? '▴' : '▾'}</span>
          </button>
          {#if detailOpen}
            <div class="detail-body" id="chrono-detail">
              <div class="d-main">
                <strong class="d-title" title={focusCard ? focusCard.title : ''}>{focusCard ? focusCard.title : '未选中卡片'}</strong>
                {#if focusCard}
                  <span class="d-meta">{TRACK_LABEL[focusCard.track]} · {fmt(focusCard.start_ts)}–{fmt(focusCard.end_ts)}</span>
                  {#if watchResumeText(focusCard)}
                    <span class="d-meta">{watchResumeText(focusCard)}</span>
                  {/if}
                  <span class="d-tags">
                    {#if detailPhase && BADGE[detailPhase]}<span class="d-badge">{BADGE[detailPhase]}</span>{/if}
                    <span class="d-src" class:real={!!cardSource(focusCard) || !!cardNav(focusCard)}>{cardLabel(focusCard)}</span>
                  </span>
                  {#if detailPhase === 'playing'}
                    <span class="d-progress" role="progressbar" aria-label="时段进度" aria-valuenow={Math.round(progressPct(focusCard))}>
                      <i style="width:{progressPct(focusCard).toFixed(1)}%"></i>
                    </span>
                  {/if}
                {:else}
                  <span class="d-meta">按 ← → 移动焦点，或点击卡片选择</span>
                {/if}
                {#if activateState !== 'idle'}<span class="d-state" class:fail={activateState === 'fail'} aria-live="polite">{activateMsg}</span>{/if}
              </div>
              <div class="d-actions">
                <button class="v-btn sm primary" onclick={activate} disabled={!focusCard}>打开</button>
                <button class="v-btn sm" onclick={addIntent}>加入意图</button>
                {#if focusWatchId()}
                  <button class="v-btn sm ghost" onclick={removeFocusWatch}>移除记录</button>
                {/if}
                {#if $watchHistory.length > 0}
                  <button class="v-btn sm ghost" onclick={clearAllWatch}>{confirmClear ? '确认清空' : '清空全部'}</button>
                {/if}
                <button class="v-btn sm ghost" onclick={goNow}>回到现在</button>
              </div>
            </div>
          {/if}
        </div>
        <div class="intent-head">
          <span class="i-title">意图队列</span>
          <span class="i-count">{$intents.length} 条</span>
        </div>
        <div class="intent-list">
          {#each intentView as it, i (it.id)}
            {@const ph = intentPhase(it)}
            {@const mark = handled[it.id]}
            <div class="intent-row" class:first={i === 0 && !mark} class:soon={ph === 'soon' && !mark}
                 class:due={ph === 'due' && !mark} class:handled={!!mark} style="min-height:{INTENT_ROW_H}px">
              <button class="i-main" onclick={() => jumpToIntent(it)} title="点击定位到该时刻">
                <span class="i-top">
                  <span class="i-time">{it.time_ms > 0 ? fmt(it.time_ms) : '--:--'}</span>
                  {#if ph === 'soon' && !mark}<span class="i-flag soon">临期</span>{/if}
                  {#if ph === 'due' && !mark}<span class="i-flag due">已到期</span>{/if}
                  {#if mark}<span class="i-flag">{mark === 'done' ? '已执行' : '已忽略'}</span>{/if}
                </span>
                <span class="i-act">{it.action}</span>
                <span class="i-cond">{it.condition}</span>
              </button>
              {#if ph === 'due' && !mark}
                <div class="i-acts">
                  <button class="i-act-btn" onclick={() => runIntent(it)} aria-label="现在执行这条意图">现在执行</button>
                  <button class="i-act-btn" onclick={() => ignoreIntent(it)} aria-label="忽略这条意图">忽略</button>
                </div>
              {/if}
              <button class="i-del focus-corner" aria-label="移除这条意图"
                      onclick={() => { removeIntent(it.id); notice = `已移除意图：${it.action}`; }}>×</button>
            </div>
          {:else}
            <div class="intent-empty">
              <strong>队列为空</strong>
              <span>选中卡片或时刻后按 I 或点「＋ 加入意图」。</span>
            </div>
          {/each}
        </div>
        {#if $intents.length > 0}
          <div class="intent-foot">点击定位 · × 移除</div>
        {/if}
      </aside>
    </div>
  </div>

  <div class="legend">
    <span class="legend-note">每格 15 分钟 · 一屏 4 小时</span>
    <span class="legend-count" aria-live="polite">显示 {cardList.length} / {cards.length} 张</span>
    {#if dueCount > 0}<span class="legend-due" aria-live="polite">{dueCount} 条意图已到期 · 只标记，不自动播</span>{/if}
    <span class="keys">←→↑↓ 移动 · Enter 打开 · I 意图 · T 现在 · / 搜索 · Esc 清除</span>
  </div>
</section>

<style>
  /* 时间轴（重新设计 v0.3）：整页单屏——页头一行、控制条一行、轨区吃满剩余高度、底部一行图例。
     几何常量（LABEL_W / QUEUE_W / TRACK_H / FOCUS_STEP_MS …）与 chronoModel 契约不动，
     这里只重排外观与留白；禁用 clamp()（probe:win 第 155 条），高度只用 flex / min-height。
     颜色一律走 shell.css 语义令牌（--card-* / --surface-* / --text-* / --accent-soft），不写裸 hex。 */
  .chrono {
    display: flex; flex-direction: column; box-sizing: border-box; gap: 4px;
    height: 100%; min-height: 552px; padding: 6px var(--density-space-3) 6px;
    color: var(--text-1); --rail-min: 468px;
  }

  /* ── 页头：一行 ─────────────────────────────────────────── */
  .chrono-head { position: relative; flex: none; display: flex; align-items: center; gap: 10px; min-height: 26px; }
  .ch-id { display: flex; align-items: baseline; gap: 10px; min-width: 0; }
  .chrono-head h3 { margin: 0; color: var(--text-1); font-size: var(--fs-17); font-weight: 600; line-height: 1.25; white-space: nowrap; }
  .chrono-head .v-eyebrow { flex: none; }
  .ch-stats { color: var(--text-2); font-size: var(--fs-12); line-height: 1.25; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .ch-stats b { color: var(--text-1); font-weight: 500; font-variant-numeric: tabular-nums; }
  .chrono .demo-hint { flex: none; display: inline-block; padding: 1px 6px; border: 1px dashed var(--card-border-strong); border-radius: 4px; color: var(--text-2); font-size: var(--fs-11); line-height: 1.4; white-space: nowrap; }
  .ch-notice { min-width: 0; flex: 0 1 auto; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-2); font-size: var(--fs-11); line-height: 1.3; }
  .ch-notice::before { content: '·'; margin-right: 6px; color: var(--text-3); }
  .ch-actions { margin-left: auto; flex: none; display: inline-flex; align-items: center; gap: 2px; }
  .ch-actions .v-btn.ghost { border-color: transparent; background: transparent; color: var(--text-2); min-height: 26px; padding: 0 8px; }
  .ch-actions .v-btn.ghost:hover:not(:disabled) { color: var(--text-1); background: var(--chip-bg); border-color: transparent; }
  .caret { margin-left: 3px; font-size: var(--fs-10); }

  /* 弹层：快捷入口 / 说明共用定位与遮罩 */
  .pop-backdrop, .help-backdrop { position: fixed; inset: 0; z-index: 20; background: transparent; }
  .quick-panel {
    position: absolute; right: 0; top: calc(100% + 6px); z-index: 21; box-sizing: border-box;
    width: min(430px, calc(100vw - 32px)); max-height: calc(100vh - 104px); overflow-y: auto; padding: 10px;
    border: 1px solid var(--card-border-strong); border-radius: 12px; background: var(--card-bg);
  }
  .home-entries { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 6px; }
  .home-entry {
    display: grid; gap: 2px; padding: 8px 10px; border: 1px solid var(--card-border); border-radius: 8px;
    background: var(--surface-1); color: var(--text-1); text-align: left; cursor: pointer;
    transition: border-color .15s ease, background-color .15s ease;
  }
  .home-entry:hover { border-color: var(--accent); background: var(--row-hover); }
  .home-entry.warn { border-color: var(--accent); }
  .home-entry:last-child:nth-child(odd) { grid-column: 1 / -1; }
  .he-label { display: flex; align-items: center; gap: 4px; font-size: var(--fs-12); font-weight: 600; }
  .he-arrow { color: var(--text-3); font-weight: 400; }
  .he-sub { font-size: var(--fs-11); color: var(--text-2); line-height: 1.4; }

  .chrono-help-panel {
    position: absolute; right: 0; top: calc(100% + 6px); z-index: 21; box-sizing: border-box;
    width: min(400px, calc(100vw - 32px)); max-height: calc(100vh - 104px); overflow-y: auto; display: grid; gap: 14px; padding: 20px;
    border: 1px solid var(--card-border-strong); border-radius: 14px; background: var(--card-bg); color: var(--text-1);
  }
  .chrono-help-panel > header { display: flex; align-items: flex-start; justify-content: space-between; gap: 12px; }
  .chrono-help-panel > header > div { display: grid; gap: 3px; }
  .chrono-help-panel strong { font-size: var(--fs-14); font-weight: 600; }
  .chrono-help-panel header span { font-size: var(--fs-11); color: var(--text-2); }
  .chrono-help-panel > p { margin: 0; color: var(--text-2); font-size: var(--fs-12); line-height: 1.65; }
  .chrono-help-panel dl { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 7px 12px; margin: 0; font-size: var(--fs-11); line-height: 1.55; }
  .chrono-help-panel dt { color: var(--text-2); }
  .chrono-help-panel dd { margin: 0; color: var(--text-1); }
  .help-x { flex: none; width: 26px; height: 26px; padding: 0; border: 1px solid var(--btn-border); border-radius: 8px; background: var(--btn-bg); color: var(--text-2); cursor: pointer; }
  .help-done { justify-self: end; }

  /* ── 控制条：一行（原筛选条 / 工具栏 / 状态条三行合并） ────── */
  .chrono-filters { flex: none; display: flex; align-items: center; gap: 6px; min-height: 30px; }
  .nav-group { flex: none; display: inline-flex; align-items: center; box-sizing: border-box; height: 30px; padding: 0 2px; border: 1px solid var(--card-border); border-radius: 8px; background: var(--card-bg); }
  .nav-btn { display: inline-flex; align-items: center; justify-content: center; gap: 5px; min-width: 26px; height: 26px; padding: 0 7px; border: 0; border-radius: 6px; background: transparent; color: var(--text-2); font: inherit; font-size: var(--fs-12); line-height: 1; cursor: pointer; }
  .nav-btn:hover { background: var(--chip-bg); color: var(--text-1); }
  .nav-now { color: var(--text-1); }
  .now-dot { width: 6px; height: 6px; border-radius: 50%; background: var(--accent); }
  .ch-field { flex: 0 1 auto; min-width: 0; display: inline-flex; align-items: center; gap: 6px; box-sizing: border-box; height: 30px; padding: 0 6px 0 9px; border: 1px solid var(--card-border); border-radius: 8px; background: var(--card-bg); }
  .ch-field-lbl { flex: none; color: var(--text-2); font-size: var(--fs-11); white-space: nowrap; }
  .ch-select { min-width: 0; max-width: 136px; height: 26px; padding: 0 2px; border: 0; background-color: transparent; color: var(--text-1); font: inherit; font-size: var(--fs-12); text-overflow: ellipsis; cursor: pointer; }
  .filter-search { flex: 1 1 120px; min-width: 92px; max-width: 260px; box-sizing: border-box; height: 30px; padding: 0 10px; border: 1px solid var(--card-border); border-radius: 8px; background: var(--card-bg); color: var(--text-1); font-family: inherit; font-size: var(--fs-12); }
  .filter-search::placeholder { color: var(--text-3); }
  .filter-search:focus { outline: 2px solid var(--accent); outline-offset: 1px; }
  .filter-phases { flex: none; display: inline-flex; align-items: center; gap: 2px; box-sizing: border-box; height: 30px; padding: 2px; border: 1px solid var(--card-border); border-radius: 8px; background: var(--card-bg); }
  .seg { height: 24px; padding: 0 9px; border: 0; border-radius: 6px; background: transparent; color: var(--text-2); font: inherit; font-size: var(--fs-11); line-height: 1; white-space: nowrap; cursor: pointer; }
  .seg:hover { color: var(--text-1); }
  /* 选中段：软底 + text-1 字 + 1px 内环（.seg 是 border:0 的件，只能用 inset；不得写 border: 1px solid var(--accent)）。 */
  .seg.on { background: var(--accent-soft); color: var(--text-1); font-weight: 600; box-shadow: inset 0 0 0 1px var(--accent-edge); }
  /* 触控形态（≤1279 平板 / ≤767 手机）：阶段分段与说明关闭键撑到 44/48 触控目标；桌面保持 24/26 紧凑尺寸。 */
  @media (max-width: 1279px) {
    .filter-phases { height: auto; min-height: var(--ctl-h); }
    .seg { height: calc(var(--ctl-h) - 6px); padding: 0 12px; }
    .help-x { width: var(--ctl-h); height: var(--ctl-h); }
  }
  .clear-f { flex: none; height: 26px; padding: 0 8px; border: 0; border-radius: 6px; background: transparent; color: var(--accent); font: inherit; font-size: var(--fs-11); cursor: pointer; }
  .clear-f:hover { background: var(--accent-soft); color: var(--text-1); }
  .add-intent { flex: none; margin-left: auto; }

  /* ── 轨区 + 右栏：吃满剩余高度 ───────────────────────────── */
  .rail-wrap { position: relative; flex: 1 1 auto; min-height: var(--rail-min); max-height: 480px; display: flex; flex-direction: column; overflow: hidden; border: 1px solid var(--card-border); border-radius: 12px; background: var(--bg-base); }
  .rail-empty { position: absolute; inset: 0; z-index: 2; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 8px; background: var(--bg-base); color: var(--text-2); font-size: var(--fs-12); text-align: center; }
  .rail-empty strong { color: var(--text-1); font-size: var(--fs-14); }
  .rail { flex: 1 1 auto; min-height: 0; display: grid; grid-template-columns: minmax(420px, 1fr) var(--queue-w); grid-template-rows: minmax(0, 1fr); width: 100%; min-width: 0; }
  .tracks { position: relative; height: 100%; min-height: var(--rail-min); overflow: hidden; }

  .axis { position: relative; }
  .tick { position: absolute; top: 6px; color: var(--text-2); font: var(--fs-11) ui-monospace, monospace; white-space: nowrap; }
  .tick.day { color: var(--text-1); }
  .focus-cell { position: absolute; box-sizing: border-box; pointer-events: none; border-radius: 10px; background: var(--accent-soft); }

  .track-row { position: absolute; left: 0; right: 0; display: flex; }
  /* box-sizing: border-box：标签列总宽必须正好 LABEL_W，否则 padding-left 会把列宽撑成 102。 */
  .track-label { box-sizing: border-box; flex: 0 0 auto; display: flex; flex-direction: column; justify-content: center; gap: 3px; padding-left: 12px; }
  /* 轨名就是显隐开关（重新设计 v0.3：取消单独一排轨道 chip）：点击隐藏 / 显示该轨。 */
  .track-label .lbl { display: inline-flex; align-items: center; gap: 6px; padding: 0; border: 0; background: transparent; color: var(--text-1); font: inherit; font-size: var(--fs-12); font-weight: 600; line-height: 1.3; text-align: left; cursor: pointer; }
  .track-label .lbl:hover { color: var(--accent); }
  .track-label .lbl.off { color: var(--text-3); text-decoration: line-through; }
  .track-label .lbl.off .hue { opacity: .35; }
  .track-label .hue { flex: none; width: 6px; height: 6px; border-radius: 50%; }
  .track-label .sub { display: block; max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-2); font-size: var(--fs-11); line-height: 1.35; }
  .track-label .demo-tag { font-style: normal; margin-left: 4px; padding: 1px 4px; border: 1px dashed var(--card-border-strong); border-radius: 4px; color: var(--text-2); font-size: var(--fs-10); font-weight: 400; }
  /* 必须绝对定位 + 裁切：卡片 left 含负偏移（早于视口起点的卡），不裁会压到左侧标签列上。 */
  .track-lane { position: absolute; top: 0; right: 0; overflow: hidden; }
  .lane-off { position: absolute; left: 14px; top: 50%; transform: translateY(-50%); color: var(--text-3); font-size: var(--fs-11); pointer-events: none; }

  /* 卡片高度锁在轨道高（100% - 28 = 76），字号却可放大（§626 150%）。
     文字放在绝对定位的 .c-body 里，left/width 由组件按「可见区」算：
     卡片起点早于视口时，标题/时间贴住可见左缘，不再跟着卡片左端一起被裁掉。 */
  .card {
    position: absolute; top: 14px; height: calc(100% - 28px); border-radius: 10px; box-sizing: border-box;
    padding: 0; text-align: left; overflow: hidden; min-width: 3px;
    border: 0; background: transparent;
  }
  .c-body {
    position: absolute; top: 8px; display: flex; flex-direction: column; gap: 3px;
    overflow: hidden; line-height: 1.45;
  }
  .c-body > span { flex: 0 0 auto; }
  /* 放大到 120% / 150% 时三行放不下，让位的是状态徽标（标题与时间才是选哪一个）。 */
  :global(:root[data-text-scale="120"]) .card .c-badge,
  :global(:root[data-text-scale="150"]) .card .c-badge { display: none; }
  :global(:root[data-text-scale="120"]) .card.audio .c-time,
  :global(:root[data-text-scale="150"]) .card.audio .c-time { display: none; }
  /* 音频卡内高 54 只够两行（标题 + 时间），状态徽标在这里一直让位。 */
  .card.audio .c-badge { display: none; }
  .card .c-title { font-size: var(--fs-13); font-weight: 600; color: var(--text-1); white-space: nowrap; text-overflow: ellipsis; overflow: hidden; max-width: 100%; }
  .card .c-time { font: var(--fs-11) ui-monospace, monospace; color: var(--text-2); white-space: nowrap; }
  .card .c-badge { font-size: var(--fs-11); color: var(--text-2); white-space: nowrap; }
  .card .c-progress { position: absolute; left: 0; right: 0; bottom: 0; height: 3px; background: transparent; }
  .card .c-progress i { display: block; height: 100%; background: var(--hue); }
  /* P3 轨道可见进度列（vod D3′）：顶边 2px 暖黄细线 = 观看进度（RailCard.progress），不与底部时段进度混用。 */
  .card .c-watch { position: absolute; left: 0; right: 0; top: 0; height: 2px; background: transparent; pointer-events: none; }
  .card .c-watch i { display: block; height: 100%; background: var(--warning); border-radius: 0 2px 2px 0; }

  /* 减线 v0.4：卡片不画边框——已播 / 可预约 / 正在播只用三档底色 + 字色角标区分，
     焦点只在最外圈画一条 2px accent 描边（描边不叠加边框，避免双线）。
     三主题下字色都保持 ≥4.5:1。 */
  .card.past { background: var(--surface-1); }
  .card.past .c-title { color: var(--text-2); font-weight: 500; }
  .card.past .c-time { color: var(--text-3); }
  .card.future { background: var(--surface-1); }
  .card.future .c-badge { color: var(--text-2); }
  .card.playing { background: var(--surface-2); }
  .card.playing .c-badge { color: var(--accent); }
  .card.focused { outline: 2px solid var(--accent); outline-offset: 1px; }
  .card:hover:not(.focused) { background: var(--surface-2); }

  .now-line { position: absolute; background: var(--accent); pointer-events: none; }
  .now-pill { position: absolute; top: -18px; left: 50%; transform: translateX(-50%); background: var(--accent); color: var(--text-on-accent); font: 500 var(--fs-12)/1.4 system-ui, sans-serif; padding: 2px 7px; border-radius: 6px; white-space: nowrap; }
  .intent-marker { position: absolute; border-left: 1px dashed var(--accent); pointer-events: none; }

  /* ── 右侧栏：焦点详情 + 意图队列（原独立详情条 + 队列栏合并） ── */
  .side { box-sizing: border-box; min-width: 0; min-height: 0; height: 100%; display: flex; flex-direction: column; overflow: hidden; background: var(--surface-1); }
  .detail-bar { flex: none; border-bottom: 1px solid var(--divider); overflow: hidden; }
  .detail-toggle {
    display: flex; align-items: center; gap: 8px; box-sizing: border-box; width: 100%;
    padding: 9px 12px 8px; border: 0; background: transparent; color: var(--text-2); font: inherit; font-size: var(--fs-11); text-align: left; cursor: pointer;
  }
  .detail-toggle:hover { background: var(--row-hover); }
  .dt-label { flex: none; color: var(--text-2); font-weight: 600; letter-spacing: .4px; }
  .dt-caret { margin-left: auto; flex: none; color: var(--text-3); font-size: var(--fs-10); }
  .d-mini { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-1); font-size: var(--fs-12); }
  .detail-body { display: flex; flex-direction: column; gap: 9px; padding: 0 12px 12px; }
  .d-main { display: flex; flex-direction: column; gap: 5px; min-width: 0; }
  .d-title { display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; color: var(--text-1); font-size: var(--fs-14); font-weight: 600; line-height: 1.35; }
  .d-meta { color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; }
  .d-tags { display: flex; flex-wrap: wrap; gap: 4px; }
  .d-badge, .d-src { display: inline-flex; align-items: center; min-height: 18px; padding: 0 6px; border-radius: 4px; background: var(--chip-bg); color: var(--text-2); font-size: var(--fs-11); line-height: 1.4; }
  .d-src { border: 1px dashed var(--card-border-strong); }
  .d-src.real { border-style: solid; color: var(--text-1); }
  .d-state { color: var(--accent); font-size: var(--fs-11); }
  .d-state.fail { color: var(--err-fg); }
  .d-progress { display: block; height: 4px; border-radius: 3px; background: var(--surface-3); overflow: hidden; }
  .d-progress i { display: block; height: 100%; background: var(--accent); }
  .d-actions { display: flex; flex-wrap: wrap; gap: 6px; }
  .d-actions .v-btn { flex: 1 1 auto; min-width: 0; padding: 0 6px; white-space: nowrap; }
  .d-actions .v-btn:disabled { opacity: .5; cursor: not-allowed; }

  .intent-head { flex: none; display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 10px 14px 8px; color: var(--text-1); font-size: var(--fs-13); font-weight: 600; }
  .intent-head .i-count { display: inline-flex; align-items: center; height: 20px; padding: 0 8px; border-radius: 999px; background: var(--chip-bg); color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; }
  .intent-list { flex: 1; display: flex; flex-direction: column; overflow-y: auto; min-height: 0; }
  /* 行高 56 是「三行字 + 2 个 2px 缝」按 100% 字号算出来的；改成 min-height，放大档位行自己长。 */
  .intent-row { position: relative; flex: none; display: flex; flex-direction: column; border-bottom: 1px solid var(--divider); }
  .intent-row:hover { background: var(--row-hover); }
  .intent-row.first { border-left: 2px solid var(--accent); }
  /* 意图临期 / 已到期：只用细边 + 文字角标，不整块铺红（重新设计 v0.3：降噪）。 */
  .intent-row.soon { background: var(--accent-soft); border-left: 2px solid var(--accent); }
  .intent-row.due { border-left: 2px solid var(--err-fg); }
  .intent-row.handled { opacity: .62; }
  .i-flag { align-self: flex-start; padding: 1px 6px; border-radius: 4px; background: var(--chip-bg); color: var(--text-2); font-size: var(--fs-11); line-height: 1.4; }
  /* chip-bg 上 accent 小字仅 4.22:1：临期走 warn 软色（与 .due 的 err 软色对称），语义比换 text-1 更清楚。 */
  .i-flag.soon { background: var(--warn-soft); color: var(--warn-fg); }
  .i-flag.due { background: var(--err-soft); color: var(--err-fg); }
  .i-main {
    flex: 1 1 auto; min-width: 0; display: flex; flex-direction: column; justify-content: center;
    align-items: flex-start; gap: 3px; padding: 7px 32px 7px 12px;
    border: 0; background: transparent; color: inherit; font: inherit; text-align: left; cursor: pointer;
  }
  .i-top { display: inline-flex; align-items: center; gap: 6px; }
  .intent-row .i-del {
    position: absolute; top: 6px; right: 6px; width: 22px; height: 22px; display: grid; place-items: center;
    border: 1px solid transparent; border-radius: 6px; background: transparent;
    color: var(--text-2); font: inherit; font-size: var(--fs-14); line-height: 1; cursor: pointer;
  }
  .intent-row .i-del:hover { color: var(--err-fg); background: var(--err-soft); border-color: transparent; }
  .i-acts { display: flex; gap: 6px; padding: 0 12px 8px; }
  .i-act-btn { padding: 3px 8px; border: 1px solid var(--btn-border); border-radius: 6px; background: var(--btn-bg); color: var(--text-1); font-size: var(--fs-11); font-family: inherit; line-height: 1.3; cursor: pointer; }
  .i-act-btn:hover { border-color: var(--accent); }
  .intent-row .i-cond { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .i-time { color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; font-variant-numeric: tabular-nums; }
  .i-act { color: var(--text-1); font-size: var(--fs-13); font-weight: 500; }
  .i-cond { align-self: flex-start; color: var(--text-2); background: var(--chip-bg); border-radius: 4px; padding: 1px 6px; font-size: var(--fs-11); line-height: 1.4; }
  .intent-empty { flex: 1; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 6px; padding: 20px 18px; text-align: center; color: var(--text-2); font-size: var(--fs-11); line-height: 1.65; }
  .intent-empty strong { color: var(--text-1); font-size: var(--fs-12); font-weight: 600; }
  .intent-foot { flex: none; padding: 7px 14px; border-top: 1px solid var(--divider); color: var(--text-2); font-size: var(--fs-11); line-height: 1.5; }

  /* ── 图例：一行 ─────────────────────────────────────────── */
  .legend { flex: none; display: flex; align-items: center; gap: 2px 14px; flex-wrap: nowrap; min-height: 15px; overflow: hidden; white-space: nowrap; color: var(--text-2); font-size: var(--fs-11); line-height: 1.3; }
  .legend .legend-count { color: var(--text-1); font-variant-numeric: tabular-nums; }
  .legend .legend-due { color: var(--err-fg); }
  .legend .keys { margin-left: auto; color: var(--text-2); font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }

  /* ── 堆叠态（JS < 820，平板 / 手机）：轨区 + 右栏上下叠，页面自然滚动 ── */
  .chrono.stacked { height: auto; min-height: 0; }
  .chrono.stacked .rail-wrap { flex: none; }
  .chrono.stacked .rail { flex: none; grid-template-columns: minmax(0, 1fr); grid-template-rows: none; }
  .chrono.stacked .tracks { height: 490px; min-height: 490px; }
  .chrono.stacked .side { width: auto; height: auto; border-left: 0; border-top: 1px solid var(--divider); }

  @media (max-width: 760px) {
    .chrono { padding: 6px 10px; }
    .chrono-head { flex-wrap: wrap; }
    .ch-id { flex-wrap: wrap; }
    .chrono-filters { flex-wrap: wrap; }
    .filter-search { flex: 1 1 100%; max-width: none; }
    .add-intent { margin-left: 0; }
    /* 手机 390 放不下「轨道 + 278 队列」两栏：轨道保 420 下限横向滚动，队列放到下面整条。 */
    .rail-wrap { overflow-x: auto; overflow-y: hidden; }
    .rail, .chrono.stacked .rail { grid-template-columns: minmax(420px, 1fr); }
    .chrono.stacked .side { border-top: 1px solid var(--divider); }
    .legend { flex-wrap: wrap; white-space: normal; }
    .legend .keys { margin-left: 0; flex-basis: 100%; }
  }
  @media (prefers-reduced-motion: reduce) {
    .home-entry { transition: none; }
  }

  /* ── 视觉打磨层：时间轴面板深度、卡片反馈与空态层次 ── */
  .quick-panel, .chrono-help-panel { box-shadow: 0 14px 36px rgba(0, 0, 0, .42); }
  :global([data-theme="C"]) .quick-panel,
  :global([data-theme="C"]) .chrono-help-panel { box-shadow: 0 14px 36px rgba(11, 18, 32, .16); }
  .rail-wrap {
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  :global([data-theme="C"]) .rail-wrap { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .rail-wrap:hover { border-color: var(--card-border-strong); }

  .nav-btn, .seg, .detail-toggle, .i-main, .i-del, .i-act-btn {
    transition: background-color 140ms var(--ease), color 140ms var(--ease), border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .ch-field, .filter-search {
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .ch-field:hover, .filter-search:hover { border-color: var(--card-border-strong); }
  .filter-search:focus {
    outline: none;
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .card {
    transition: background-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .card:hover:not(.focused) { box-shadow: inset 0 0 0 1px var(--card-border); }
  .card.focused { box-shadow: 0 0 0 4px var(--accent-soft); }
  .now-pill { box-shadow: 0 2px 6px rgba(0, 0, 0, .28); }
  :global([data-theme="C"]) .now-pill { box-shadow: 0 2px 6px rgba(11, 18, 32, .16); }
  .d-actions .v-btn { transition: background-color 140ms var(--ease), border-color 140ms var(--ease), color 140ms var(--ease), box-shadow 140ms var(--ease); }

  .intent-row { transition: background-color 140ms var(--ease); }
  .intent-empty {
    margin: 12px;
    border: 1px dashed var(--card-border);
    border-radius: 10px;
    background: var(--card-bg-soft);
  }
</style>
