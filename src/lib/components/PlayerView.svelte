<script lang="ts">
  /**
   * 内置播放页：视频区 + 控制条。
   *
   * 视频画面不是 `<video>` 标签，也不是 WebView 里的 canvas——它是宿主在**视频区
   * 那块矩形**上开的一个原生 mpv 子窗口（X11 子窗口永远叠在父窗口内容之上）。
   * 所以本组件的职责是：
   *   1. 把视频区的 CSS 矩形上报给宿主（`player_area`），窗口缩放/全屏时重报；
   *   2. 画控制条，把每个操作落到 `player_cmd`；
   *   3. 订阅宿主推来的 `player:state / player:first_frame / player:eof /
   *      player:error / player:closed`，如实显示状态。
   *
   * 这里**不猜**播放状态：进度、时长、暂停、音量、轨道全部来自引擎快照，
   * 页面只做显示与转发。快照没来时显示「载入中」，不假装在播。
   */
  import { onMount, onDestroy, untrack } from 'svelte';
  import { get } from 'svelte/store';
  import { bridge } from '../bridge';
  import { modalFocus } from '../a11y/modalFocus';
  import { formatDuration } from '../format';
  import { createAreaCoalescer, normalizeArea, type StageArea } from '../playerArea';
  import { readStorage, writeStorage } from '../storage';
  import type { NativeEvent } from '../bridge/types';
  import type { ResolvedSlot, SlotName } from '../types/slots';
  import { resolveSlot } from '../stores/slotStore';
  import {
    settings,
    setSettings,
    type LiveSourceLang,
    type LiveTargetLang,
  } from '../stores/settingsStore';
  import { playerContext } from '../stores/playerContext';
  import { lineBadge } from '../stores/lineBadge';
  import { playQueue, stepQueueIndex, setQueueIndex } from '../stores/playQueue';
  import { reportWatchProgress, watchKindForUrl, watchHistory, loadWatchHistory, resumeMs, removeWatchItem, clearWatchHistory, type WatchProgressInput } from '../stores/watchStore';
  import { favorites, toggleFavorite, removeFavorite, clearFavorites } from '../stores/favoritesStore';
  import FavoritesBackupTools from './FavoritesBackupTools.svelte';
  import { playlistSession, setLastPlayed } from '../stores/playlistSession';
  import { setPlayerContext } from '../stores/playerContext';
  import {
    isLiveStalled,
    kindDeclaresVod,
    playbackKind,
    LIVE_LOAD_TIMEOUT_MS,
    recoveryCandidates,
    shouldRecoverFromUnderruns,
    type RecoveryCandidate,
  } from '../stores/liveRecovery';
  import { lineHealth, recordLineHealthy, recordLineUnhealthy } from '../stores/lineHealth';
  import ActionIcon from './ActionIcon.svelte';
  import TrackSelect from './TrackSelect.svelte';
  import RemoteOsd from './RemoteOsd.svelte';
  import { feedback, clearOsd, yieldVoiceDuck, cancelVoiceForPlayback, produceAnnouncement } from '../stores/remote';
  import UiIcon from './UiIcon.svelte';
  import { tooltip as tip } from '../a11y/tooltip';

  type Track = { kind: string; id: number; lang: string; title: string; selected: boolean };
  type StreamInfo = {
    width: number;
    height: number;
    fps: number;
    video_codec: string;
    audio_codec: string;
    /** 音频输出后端（mpv `ao`）：`null` = 没有可用输出（画面照放但没声音）。 */
    ao?: string | null;
    cache_seconds: number;
  };
  type PlayerState = {
    position_ms: number;
    duration_ms: number;
    paused: boolean;
    volume: number;
    muted: boolean;
    eof: boolean;
    dropped: number;
    hwdec: string | null;
    vo: string | null;
    /** 当前倍速（mpv `speed` 属性；0/缺省=尚未上报，前端按 1× 显示）。 */
    speed?: number;
    /** 流信息实测（mpv 属性；旧壳可能没有该字段）。 */
    stream?: StreamInfo;
    tracks: Track[];
  };

  let {
    title: titleProp = undefined,
    url: urlProp = undefined,
    onClose: closeProp = undefined,
    slotItem = undefined,
  }: {
    title?: string;
    url?: string;
    onClose?: () => void;
    /** 由 `SlotHost` 注入的插槽贡献（含 payload）；直接实例化时为空。 */
    slotItem?: import('../types/slots').ResolvedSlot;
  } = $props();

  /* 上下文默认从 store 读：这样插槽可以直接挂起本组件，不需要宿主逐个传 props。
     props 仍然可用（直接实例化的路径），属于覆盖而不是唯一来源。 */
  const ctx = $derived($playerContext);
  const title = $derived(titleProp ?? ctx.title);
  const url = $derived(urlProp ?? ctx.url);
  const closeCb = $derived(closeProp ?? ctx.onClose ?? undefined);

  /** 这条视图贡献的归属插件，用于页头徽标与诊断（不猜，取插槽实际值）。 */
  const contributor = $derived(slotItem?.plugin_id ?? 'builtin');

  let snap = $state<PlayerState | null>(null);
  let ready = $state(false);
  /** 播到结尾（宿主发 `player:eof`）——占位层显示「播放结束」，不再转载入圈。 */
  let ended = $state(false);
  let error = $state('');
  // 直播恢复：当前线路重连一次，再按队列顺序切同名频道备用线路。
  let recovering = $state(false);
  let recoveryText = $state('');
  let activeUrl = $state('');
  let attemptedUrls = $state.raw<Set<string>>(new Set());
  let recoveryCandidatesNow = $state.raw<RecoveryCandidate[]>([]);
  let recentUnderruns: number[] = [];
  let recoveryIndex = 0;
  let recoveryAttempt = 0;
  let recoveryTimer: ReturnType<typeof setTimeout> | null = null;
  /** 稳定出画计时：首帧后连续 8 秒无故障才给线路记「靠谱」，避免首帧即欠载的线被高估。 */
  let stableTimer: ReturnType<typeof setTimeout> | null = null;
  const LINE_HEALTHY_AFTER_MS = 8_000;
  /* 中继事实全部来自宿主事件（`player:opened` / `player:track` 的 `relay_requested`、`relay`，
     以及起播时的 `relay_ffmpeg`，经 playerContext 传入）：不在前端猜「开了开关就一定在走中继」。
     口径是会话级——同一播放会话内切集沿用起播时的开关选择。 */
  const relayHint = $derived($playerContext.relay);
  const relayOn = $derived(relayHint?.requested === true && relayHint?.active === true);
  /* 请求了中继但宿主事实是「当前无中继会话」：本次已回退直连。
     恢复中/已结束/出错时不挂「直连」，避免与状态 pill 打架；`ffmpeg === false` 时补一句原因。 */
  const relayDirect = $derived(
    relayHint?.requested === true &&
      relayHint?.active !== true &&
      !recovering &&
      !ended &&
      !error,
  );
  /* 「为什么没生效」：优先宿主本次回传的失败类别（`relay_error`），老宿主只有
     `relay_ffmpeg === false` 时兜底「未检测到 FFmpeg」；未知类别不把原始日志丢上界面。 */
  const relayReason = $derived(
    relayHint?.error === 'no_ffmpeg'
      ? '本机未检测到 FFmpeg'
      : relayHint?.error === 'timeout'
        ? '中继首片超时'
        : relayHint?.error === 'spawn_failed'
          ? 'FFmpeg 启动失败'
          : relayHint?.error === 'dir_failed'
            ? '无法创建中继目录'
            : relayHint?.error
              ? '中继启动失败'
              : relayHint?.ffmpeg === false
                ? '本机未检测到 FFmpeg'
                : '',
  );
  /* 硬解只给「开/关」结论，具体后端（d3d11va 等）放 title，不进页头文案。 */
  const hwdecOn = $derived(!!snap?.hwdec && !/^(no|false)$/i.test(String(snap?.hwdec).trim()));
  /* 状态 pill：出错优先于「已结束」——线路全挂/解码失败时 ended 也会置真，
     直接显示「已结束」会像正常播完；error 在 first_frame/track 时已清零，不会卡住。
     已起播时以引擎快照的 paused 为准，暂停不再误报「播放中」（0.6.74）。 */
  const statusText = $derived(
    error ? '出错' : recovering ? '恢复中' : ended ? '已结束' : ready ? (snap?.paused ? '已暂停' : '播放中') : '载入中',
  );
  let watchdogTimer: ReturnType<typeof setInterval> | null = null;
  let lastPosition = 0;
  let lastProgressAt = Date.now();
  let disposed = false;
  /* ---- 观看记录写入（vod 设计 §3.4，P1b）：仅起播方声明 watch: 'vod' 才写 ----
     节流与去重全部用普通变量（非 $state）：10Hz 的 player:state 回调里不做响应式派发。 */
  const WATCH_SAVE_INTERVAL_MS = 5_000;
  const WATCH_SAVE_DELTA_MS = 5_000;
  const WATCH_CLOSE_TIMEOUT_MS = 500;
  /** 本次播放是否登记观看（X1′）：挂载时取上下文声明，切集/切源时按新条目重判。 */
  let watchVod = false;
  /** 当前条目是否已落过首写（#4：从未首写过的 error 不建记录）。 */
  let watchStarted = false;
  /** 当前条目标题（step() 切集后 ctx 标题略滞后，写入时显式带上）。 */
  let watchTitle = '';
  let watchLastPos = -1;
  let watchLastSaveAt = 0;
  let watchLastPaused: boolean | null = null;
  /** 已为哪个 activeUrl 发过 ended（eof / error / 切集 / close 共用，D12 防重复计数）。 */
  let endedSentFor = '';
  /* 会话 epoch：每次切台/恢复发起都自增，`await` 回来凭它判断「这还是我发的那次请求吗」。
     裸布尔不够——切台 RPC 往返期间 `activeUrl` 还是旧台，此时到达的旧线路故障事件会对
     旧台开一轮恢复，定时器随后又把画面和队列下标拉回旧台。 */
  let loadEpoch = 0;
  /** 切台 RPC 往返期：此时到达的 `player:eof/error/buffer` 属于旧会话，不得触发恢复。 */
  let switching = false;
  let dragging = $state(false);
  let seekValue = $state(0);
  let fullscreen = $state(false);
  /**
   * 直播判定：恢复/eof/error/欠载/进度行与通道徽标共用一个口径——起播方声明点播
   * （`playerContext.watch === 'vod'`）或上游条目类型明确是 vod 时按点播，
   * 其余按协议/扩展名（`playbackKind`）。直播没有时长/可定位进度，控制条进度行整行不渲染。
   */
  function isLivePlayback(url: string = activeUrl): boolean {
    return playbackKind(url, ctx.watch === 'vod', ctx.kind) === 'live';
  }
  /** 画中画置顶小窗（壳 `player_cmd { action:'pip' }`）：状态以壳 `player:pip` 事件 / 命令回包为准。 */
  let pipOn = $state(false);
  let pipBusy = $state(false);
  /** 倍速循环档（壳钳制 0.25×–4×）：常用 6 档。按钮显示引擎快照回读的实际倍速，不在前端猜。 */
  const SPEED_STEPS = [0.5, 0.75, 1, 1.25, 1.5, 2];
  let speedBusy = $state(false);
  /** 流信息浮条与 AI 工具条都挂在控制条上方 banner 槽（原生视频子窗盖不到）。 */
  let streamInfoOpen = $state(false);
  let aiBarOpen = $state(false);
  /** 控制条软错误（倍速/画中画等非致命命令失败）：只提示在 banner，不把整页置成播放出错。 */
  let ctrlErr = $state('');
  let ctrlErrTimer: ReturnType<typeof setTimeout> | null = null;
  function flashCtrlErr(msg: string) {
    ctrlErr = msg;
    if (ctrlErrTimer !== null) clearTimeout(ctrlErrTimer);
    ctrlErrTimer = setTimeout(() => {
      ctrlErr = '';
      ctrlErrTimer = null;
    }, 6000);
  }
  /** 控制条软命令：失败只走 flashCtrlErr，不走 send()（后者会把整页置成 error 态）。 */
  async function sendCtrl(action: string, extra: Record<string, unknown> = {}): Promise<unknown> {
    try {
      return await bridge.sendCommand('player_cmd', { action, ...extra });
    } catch (e) {
      flashCtrlErr(`命令失败：${String((e as Error)?.message ?? e)}`);
      return null;
    }
  }
  /** 实时双语字幕（宿主 `player:bilingual` 事件）：状态全部来自宿主，不在页面猜。 */
  type BilingualState = {
    on: boolean;
    phase?: string;
    total?: number;
    translated?: number;
    source?: string;
    message?: string | null;
  };
  let bilingual = $state<BilingualState>({ on: false });
  let bilingualErr = $state('');
  let bilingualErrTimer: ReturnType<typeof setTimeout> | null = null;
  /** 批 1 直播双轨（宿主 `live_bilingual_*`）：与文件/电影双语状态机互斥。 */
  let liveDual = $state<{ on: boolean; phase: string; translated: number; activeFrom?: string }>({
    on: false,
    phase: 'off',
    translated: 0,
    activeFrom: '',
  });
  let liveDualErr = $state('');
  const LIVE_FROM_OPTIONS: { v: LiveSourceLang; label: string }[] = [
    { v: 'auto', label: '自动' },
    { v: 'en', label: '英语' },
    { v: 'ja', label: '日语' },
    { v: 'ko', label: '韩语' },
    { v: 'zh', label: '中文' },
    { v: 'fr', label: '法语' },
    { v: 'de', label: '德语' },
    { v: 'es', label: '西班牙语' },
  ];
  const LIVE_TO_OPTIONS: { v: LiveTargetLang; label: string }[] = [
    { v: 'zh', label: '简体中文' },
    { v: 'en', label: '英语' },
    { v: 'ja', label: '日语' },
    { v: 'ko', label: '韩语' },
  ];
  let liveFromLabel = $derived(LIVE_FROM_OPTIONS.find((o) => o.v === $settings.translation.liveFrom)?.label ?? '自动');
  let liveToLabel = $derived(LIVE_TO_OPTIONS.find((o) => o.v === $settings.translation.liveTo)?.label ?? '简体中文');
  /** 运行中提示用：auto 模式显示本批实际识别出的源语种，其余显示设置值。 */
  let liveFromShown = $derived(
    $settings.translation.liveFrom === 'auto' && liveDual.activeFrom
      ? `自动识别为${LIVE_FROM_OPTIONS.find((o) => o.v === liveDual.activeFrom)?.label ?? liveDual.activeFrom}`
      : liveFromLabel,
  );
  /** 切换直播双轨语种：写设置；双轨运行中则按新方向自动重启（保持识别流原状态）。 */
  async function changeLiveLang(patch: { liveFrom?: LiveSourceLang; liveTo?: LiveTargetLang }): Promise<void> {
    setSettings({ translation: patch });
    if (liveDual.on) {
      await rearmLive();
      const tr = get(settings).translation;
      const a = LIVE_FROM_OPTIONS.find((o) => o.v === tr.liveFrom)?.label ?? '自动';
      const b = LIVE_TO_OPTIONS.find((o) => o.v === tr.liveTo)?.label ?? '简体中文';
      if (liveDual.on) feedback('live_dual', true, `直播双轨已切换：${a} → ${b}`);
    }
  }
  /** 批 4 / C4 路线 A（宿主 `asr_stream_*`）：无字幕语音 → 段事件 → 直播双轨。 */
  let liveAsr = $state<{ on: boolean; phase: string; finals: number }>({ on: false, phase: 'off', finals: 0 });
  let liveAsrErr = $state('');
  /** 换台/断线重连（宿主 load 会 bump 唯一代次）会把双轨与识别流一起打断：`player:track`
   *  记下要不要续，新线路首帧后由 `rearmLive()` 自动接回这两条链路，不用用户手点。 */
  let liveRearmPending = false;
  let liveRearmBusy = false;
  /** 批 5 / D5（宿主 `tts_queue_*`）：定稿译文才合成语音 + ducking 原声。 */
  let liveVoice = $state<{ on: boolean; phase: string; spoken: number }>({ on: false, phase: 'off', spoken: 0 });
  let liveVoiceErr = $state('');
  /** 四个开关各自防重入：状态等 status 回读才更新，连点第二次会拿旧状态再发一遍 start/stop。 */
  let bilingualBusy = $state(false);
  let liveDualBusy = $state(false);
  let liveAsrBusy = $state(false);
  let liveVoiceBusy = $state(false);
  /** AI 摘要（宿主 `ai_summary_status`）：直播双轨运行时每 3 秒拉一次只读摘要；没有内容就留空。 */
  let aiSummary = $state('');
  let aiSummaryBusy = false;
  let aiSummaryTick = 0;

  /** 音频转译（宿主命令 `asr_translate_file`）：本地 ASR → MT，未配置/失败如实标降级。 */
  type AsrSeg = {
    seq: number; startMs: number; endMs: number; text: string;
    language: string; translated: string; cached: boolean;
  };
  type AsrResult = {
    engine: string; language: string; to: string; degraded: boolean;
    degradedReason?: string | null; segments: AsrSeg[];
  };
  let asrOpen = $state(false);
  /* 视图说明：播放页技术口径收进底部抽屉，按需展开、不占页头与播放区。 */
  let helpOpen = $state(false);
  let asrPath = $state('');
  let asrTo = $state('');
  let asrBusy = $state(false);
  let asrErr = $state('');
  let asrResult = $state<AsrResult | null>(null);

  async function runAsrTranslate() {
    const path = asrPath.trim();
    if (!path || asrBusy) return;
    asrBusy = true;
    asrErr = '';
    asrResult = null;
    try {
      const args: Record<string, unknown> = { path };
      // 语种方向与直播双轨共用设置：固定源语种时顺带作为识别语言提示；留空目标仍走宿主按源语种自动反向。
      const tr = get(settings).translation;
      if (tr.liveFrom !== 'auto') args.language = tr.liveFrom;
      if (asrTo.trim()) args.to = asrTo.trim();
      asrResult = await bridge.sendCommand<AsrResult>('asr_translate_file', args);
    } catch (e) {
      asrErr = String((e as Error)?.message ?? e);
    } finally {
      asrBusy = false;
    }
  }
  function fmtMs(ms: number) { return `${(ms / 1000).toFixed(2)}s`; }
  const bilingualLabel = $derived(
    !bilingual.on
      ? '双语'
      : bilingual.phase === 'done'
        ? '双语 已译'
        : bilingual.phase === 'degraded'
          ? '双语 降级'
          : `双语 ${bilingual.translated ?? 0}/${bilingual.total ?? 0}`,
  );
  const bilingualTitle = $derived(
    bilingualErr ||
      (bilingual.on
        ? `实时双语字幕：${bilingual.source ?? '当前字幕轨'}（${bilingual.translated ?? 0}/${bilingual.total ?? 0} 句已译）${bilingual.message ? ` · ${bilingual.message}` : ''}`
        : '开启实时双语字幕：预翻译当前字幕轨（外挂/内嵌），原文 + 译文叠加显示'),
  );
  /* 手机浮钮弹出的语音说明层；桌面/平板没有这个入口，状态留着也无副作用。 */
  let voiceOpen = $state(false);
  let stageEl = $state<HTMLDivElement | null>(null);

  /* ════════ 媒体抽屉（频道 / 本地文件 / 收藏 / 最近观看）+ 收藏 + 沉浸自动隐藏 ════════
     播放画面最大化：抽屉是「停靠」在视频左侧的列表（不盖视频，stage 收缩并重报 player_area）；
     顶栏 / 横幅 / 控制条在播放中空闲 3 秒后整体自动隐藏，画面铺满整窗，任何指针 / 键盘活动唤回。 */
  type DrawerTab = 'channels' | 'local' | 'favorites' | 'recent';
  const DRAWER_TABS: Array<{ id: DrawerTab; label: string }> = [
    { id: 'channels', label: '频道' },
    { id: 'local', label: '本地文件' },
    { id: 'favorites', label: '收藏' },
    { id: 'recent', label: '最近观看' },
  ];
  /**
   * 抽屉条目。`kind` 是条目自己的类型（v2.19，来自播放列表 `PlaylistItem.kind`）；
   * 抽屉里能拿到类型的只有「频道」页签（最近/收藏/本地文件都没有），拿不到就不写。
   */
  type DrawerItem = { url: string; title: string; sub?: string; startMs?: number; watch?: 'vod' | 'none'; kind?: string };
  const LOCAL_DIR_KEY = 'fluxhub.player.localDir';
  const DRAWER_TAB_KEY = 'fluxhub.player.drawerTab';
  function readDrawerTabPref(): DrawerTab {
    const v = readStorage(DRAWER_TAB_KEY);
    return v === 'channels' || v === 'local' || v === 'favorites' || v === 'recent' ? v : 'channels';
  }
  let drawerOpen = $state(false);
  let drawerTab = $state<DrawerTab>(readDrawerTabPref());
  let drawerBusy = $state(false);
  /** 悬停左缘打开（鼠标离开面板即收起）；按钮 / F1 打开视为固定，直到再按/返回才收起。 */
  let drawerByHover = $state(false);
  /** 悬停打开要停留这么久：拖进度条回 0 时指针也会扫过左缘，路过不该弹出面板。 */
  const DRAWER_HOVER_DWELL_MS = 240;
  let drawerHoverTimer: ReturnType<typeof setTimeout> | null = null;
  /**
   * 按键归谁：键盘 / 遥控打开、或已经点过面板 → 方向键归面板；
   * 悬停预览态且焦点还在页面上 → 播放器快捷键照旧（鼠标只是路过左缘，不该冻结空格 / 方向键）。
   */
  let drawerKeyMode = $state(false);
  /** 频道页签的搜索词：命中标题 / 地址 / 分组（跨分组搜，和收藏页的搜索同一体验）。 */
  let channelQuery = $state('');
  let drawerEl = $state<HTMLElement | null>(null);
  let drawerBtnEl = $state<HTMLButtonElement | null>(null);
  let drawerReturnFocus: HTMLElement | null = null;
  /** 遥控器焦点区（电视盒子式三段）：顶部分类标签 / 频道分组列 / 条目列表。 */
  type PanelZone = 'tabs' | 'groups' | 'list';
  let panelZone = $state<PanelZone>('list');
  let drawerGroup = $state<string | null>(null);
  let listIdx = $state(0);
  let localDir = $state(readLocalDirPref());
  /** 清空最近观看二次确认（3 秒未确认自动复位，避免误触清空全部记录）。 */
  let clearRecentArmed = $state(false);
  let clearRecentTimer: ReturnType<typeof setTimeout> | null = null;
  async function onClearRecent(): Promise<void> {
    if (!clearRecentArmed) {
      clearRecentArmed = true;
      if (clearRecentTimer) clearTimeout(clearRecentTimer);
      clearRecentTimer = setTimeout(() => {
        clearRecentArmed = false;
        clearRecentTimer = null;
      }, 3000);
      return;
    }
    if (clearRecentTimer) {
      clearTimeout(clearRecentTimer);
      clearRecentTimer = null;
    }
    clearRecentArmed = false;
    await clearWatchHistory();
  }
  /** 收藏筛选词与清空收藏二次确认（3 秒未确认自动复位）。 */
  let favQuery = $state('');
  let clearFavArmed = $state(false);
  let clearFavTimer: ReturnType<typeof setTimeout> | null = null;
  async function onClearFavorites(): Promise<void> {
    if (favItems.length === 0) return;
    if (!clearFavArmed) {
      clearFavArmed = true;
      if (clearFavTimer) clearTimeout(clearFavTimer);
      clearFavTimer = setTimeout(() => {
        clearFavArmed = false;
        clearFavTimer = null;
      }, 3000);
      return;
    }
    if (clearFavTimer) {
      clearTimeout(clearFavTimer);
      clearFavTimer = null;
    }
    clearFavArmed = false;
    favQuery = '';
    listIdx = 0;
    clearFavorites();
  }
  /** 收藏/取消收藏当前播放（F2 与收藏面板顶部按钮共用，带 OSD 文案反馈）。 */
  function toggleCurrentFavorite(): void {
    if (!activeUrl) return;
    const wasFav = isFavNow;
    toggleFavorite(activeUrl, title);
    feedback('favorite', true, wasFav ? '已取消收藏' : '已收藏');
  }
  let localBusy = $state(false);
  let localErr = $state('');
  let localItems = $state<DrawerItem[]>([]);
  /** 本地文件筛选词：目录里视频多时按文件名/分组/路径过滤（大小写不敏感）。 */
  let localQuery = $state('');
  let localShown = $derived.by(() => {
    const q = localQuery.trim().toLowerCase();
    if (!q) return localItems;
    return localItems.filter((it) =>
      `${it.title} ${it.sub ?? ''} ${it.url}`.toLowerCase().includes(q),
    );
  });
  /** 点「最近观看」续播：load 成功后记下起点，首帧到达再绝对 seek（mpv loadfile 后再定位才可靠）。 */
  let pendingResumeMs = 0;
  let isNarrow = $state(false);
  let finePointer = $state(true);
  let mqNarrow: MediaQueryList | null = null;
  let mqFine: MediaQueryList | null = null;
  function readLocalDirPref(): string {
    return readStorage(LOCAL_DIR_KEY) ?? '';
  }
  const CHROME_IDLE_MS = 3_000;
  let chromeHidden = $state(false);
  let chromeTimer: ReturnType<typeof setTimeout> | null = null;
  /** 电视盒子式调台横幅（底部居中）：当前频道号/总数 + 频道名 + 墙钟时间，2.8s 自动收起。 */
  type ChannelBanner = {
    ch: number;
    total: number;
    title: string;
    /** 切换瞬间的墙钟 HH:MM，2.8s 内不必再走秒。 */
    time: string;
    /**
     * 用了备线（R83）：`tried > 1` 才有值，表示前几条起播失败、自动换到了第 `tried` 条，
     * 分母是该台的总线路数。没有它，用户只会看到「换了个台」，不知道发生过自动切换。
     */
    line?: { tried: number; total: number };
  };
  /** 横幅用的时间格式：HH:MM（24 小时制，不跳秒，避免横幅内数字抖）。 */
  function bannerClock(now = new Date()): string {
    return now.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false });
  }
  const CHANNEL_BANNER_MS = 2_800;
  let channelBanner = $state<ChannelBanner | null>(null);
  let channelBannerTimer: ReturnType<typeof setTimeout> | null = null;

  /* 模态抽屉（播放说明 / 语音指令 / 音频转译）与音轨/字幕下拉（TrackSelect）都浮在视频区上方，
     而视频是壳里的原生 Win32 子窗口（mpv --wid），永远压在 WebView2 之上，网页 z-index
     越不过去（0.6.71 真机复核）；这是「直播双语字幕/字幕菜单弹出被画面遮挡」的根因。
     所以它们开合时通知壳隐藏 / 恢复该子窗（windows-shell/src/player.rs::set_video_hidden）。 */
  const modalOpen = $derived(voiceOpen || asrOpen || helpOpen);
  /* 音轨 / 字幕下拉面板打开数（两实例各占一位）：打开期间同样隐藏原生视频子窗，
     但**不暂停**——挑字幕/音轨时声音继续走，选完、外部点击、失焦、Tab 离开立即恢复画面。
     与模态抽屉共用一个隐藏开关 `videoCovered`，两者交叠（抽屉开着时下拉关）也不会提前恢复。 */
  let trackPanelOpen = $state<{ audio: boolean; sub: boolean }>({ audio: false, sub: false });
  const trackMenuOpen = $derived(trackPanelOpen.audio || trackPanelOpen.sub);
  const videoCovered = $derived(modalOpen || trackMenuOpen || (drawerOpen && isNarrow));
  function setTrackPanel(kind: 'audio' | 'sub', open: boolean) {
    if (trackPanelOpen[kind] === open) return;
    trackPanelOpen = { ...trackPanelOpen, [kind]: open };
  }

  let lastModalOpen = false;
  let lastCovered = false;
  let resumeOnClose = false;
  // host_command 是异步命令，单独 invoke 不保证跨调用顺序；用一条 Promise 链严格串行化，
  // 既保证「先暂停再隐藏 / 先恢复画面再出声」，也避免快速开合时旧命令反序落到新状态上。
  let modalCommandChain: Promise<void> = Promise.resolve();
  $effect(() => {
    const modal = modalOpen;
    const covered = videoCovered;
    if (modal === lastModalOpen && covered === lastCovered) return;
    const modalEdge = modal !== lastModalOpen;
    const coveredEdge = covered !== lastCovered;
    lastModalOpen = modal;
    lastCovered = covered;
    const cmd = (action: string, value: boolean) => {
      modalCommandChain = modalCommandChain.then(async () => {
        try {
          await bridge.sendCommand('player_cmd', { action, value });
        } catch {
          /* 浏览器预览或壳未就绪：没有视频子窗/播放器可操作，忽略 */
        }
      });
    };
    if (modalEdge && modal) {
      // 打开前是否在播：已结束/出错/已暂停不记恢复；快照未到但已起播（ready）按在播处理。
      // 只有模态抽屉自动暂停；音轨/字幕下拉只隐藏画面，不改播放状态。
      resumeOnClose = untrack(
        () => !ended && !error && (snap ? !snap.paused : ready),
      );
      if (resumeOnClose) cmd('pause', true);
    }
    if (coveredEdge) {
      if (covered) cmd('video_hidden', true);
      else cmd('video_hidden', false);
    }
    if (modalEdge && !modal) {
      // 先恢复子窗再恢复播放，避免声音先起、画面后出。
      if (resumeOnClose && !untrack(() => ended || error)) cmd('pause', false);
      resumeOnClose = false;
    }
  });

  let duration = $derived(snap?.duration_ms ?? 0);
  let position = $derived(dragging ? seekValue : (snap?.position_ms ?? 0));
  let volume = $derived(snap?.volume ?? 100);
  let muted = $derived(snap?.muted ?? false);
  /* 音量滑杆两段式：拖动期间以本地草稿为准，等引擎快照回读到同一档位再交还。
     否则 10Hz 的 `player:state` 里尚未生效的旧音量会在拖动途中把滑块顶回去，
     表现就是「音量调不动/自己往回跳」。 */
  let volDraft = $state<number | null>(null);
  let volDraftTimer: ReturnType<typeof setTimeout> | null = null;
  const volumeShown = $derived(volDraft ?? volume);
  function dropVolDraft() {
    if (volDraftTimer !== null) {
      clearTimeout(volDraftTimer);
      volDraftTimer = null;
    }
    volDraft = null;
  }
  /** 调音量的唯一入口：滑杆、键盘 ↑/↓ 共用（滚轮/遥控在宿主侧同一步进）。
   *  一律先落本地草稿，等引擎回读同一档位再交还快照。 */
  function applyVolume(v: number) {
    const next = Math.max(0, Math.min(100, Math.round(v)));
    volDraft = next;
    if (volDraftTimer !== null) clearTimeout(volDraftTimer);
    // 兜底：命令失败或引擎始终不回读时 1.5s 后交还快照，滑块不会永久冻在草稿值。
    volDraftTimer = setTimeout(dropVolDraft, 1500);
    yieldVoiceDuck();
    void send('volume', { value: next }).then((ok) => {
      if (!ok) dropVolDraft();
    });
  }
  function onVolumeInput(e: Event) {
    applyVolume(Number((e.currentTarget as HTMLInputElement).value));
  }
  /* 快照追上草稿（正常路径几十毫秒）：交还后滑块继续跟引擎真值走。 */
  $effect(() => {
    if (volDraft !== null && volume === volDraft) dropVolDraft();
  });
  let audioTracks = $derived((snap?.tracks ?? []).filter((t) => t.kind === 'audio'));
  let subTracks = $derived((snap?.tracks ?? []).filter((t) => t.kind === 'sub'));
  const speedNow = $derived(snap?.speed && snap.speed > 0 ? snap.speed : 1);
  const speedLabel = $derived(`${Number(speedNow.toFixed(2))}×`);
  const streamNow = $derived(snap?.stream ?? null);
  const streamText = $derived(streamSummary(streamNow));
  /** 任一 AI 子功能在开（或报错）时，右翼单个 AI 键高亮 / 红边并带圆点，不必展开也知道状态。 */
  const aiAnyOn = $derived(bilingual.on || liveDual.on || liveAsr.on || liveVoice.on);
  const aiAnyErr = $derived(!!(bilingualErr || liveDualErr || liveAsrErr || liveVoiceErr));
  /** 直播判定（同上 `isLivePlayback`）；徽标红点只在真正播放时闪。 */
  const liveNow = $derived(isLivePlayback(activeUrl));
  const livePlaying = $derived(ready && !!snap && !snap.paused && !ended && !error && !recovering);
  const channelItems = $derived($playlistSession?.data?.items ?? []);
  type ChannelRow = (typeof channelItems)[number];
  const channelGroupName = (it: ChannelRow): string => (it.group ?? '').trim() || '未分组';
  /** 左栏频道分组（电视盒子式）：全部 + 播放列表分组（后端按数量降序），缺组补末尾。 */
  const groupList = $derived.by(() => {
    const items = channelItems;
    const out: Array<{ name: string | null; label: string; count: number }> = [{ name: null, label: '全部', count: items.length }];
    const seen = new Set<string>();
    for (const g of $playlistSession?.data?.groups ?? []) {
      const name = (g.name ?? '').trim();
      if (!name || seen.has(name)) continue;
      seen.add(name);
      out.push({ name, label: name, count: g.count });
    }
    const extra = new Map<string, number>();
    for (const it of items) {
      const name = channelGroupName(it);
      if (!seen.has(name)) extra.set(name, (extra.get(name) ?? 0) + 1);
    }
    for (const [name, count] of extra) out.push({ name, label: name, count });
    return out;
  });
  const groupIdx = $derived(Math.max(0, groupList.findIndex((g) => g.name === drawerGroup)));
  const channelQueryNorm = $derived(channelQuery.trim().toLowerCase());
  /** 频道列表：有搜索词时跨分组搜（分组列仍在，换个分组也不丢搜索词）；没搜索词才按选中的分组收窄。 */
  const drawerChannels = $derived.by(() => {
    const q = channelQueryNorm;
    const base = q || drawerGroup === null
      ? channelItems
      : channelItems.filter((it) => channelGroupName(it) === drawerGroup);
    if (!q) return base;
    return base.filter((it) => `${it.title} ${it.url} ${it.group ?? ''}`.toLowerCase().includes(q));
  });
  const favItems = $derived($favorites);
  /** 收藏面板的搜索过滤：标题或地址包含关键词（大小写不敏感）；列表与遥控器焦点都用这份。 */
  const favShown = $derived.by(() => {
    const q = favQuery.trim().toLowerCase();
    if (!q) return favItems;
    return favItems.filter((f) => `${f.title} ${f.url}`.toLowerCase().includes(q));
  });
  const watchItems = $derived($watchHistory);
  /** 收藏地址集合：频道页每行的五角星 / 「收藏当前」/ 收藏页都查这一份，O(1) 判重。 */
  const favUrlSet = $derived(new Set(favItems.map((f) => f.url)));
  const isFavNow = $derived(favUrlSet.has(activeUrl));
  /** 控制条容器与「遥控焦点是否在控制条里」：只有在遥控（OK / 方向键）进来时置真，
      鼠标点进来不算——否则点一次按钮后焦点一直留在按钮上，沉浸自动隐藏就再也触发不了。 */
  let controlsEl = $state<HTMLElement | null>(null);
  let controlsFocus = $state(false);
  /** 自动隐藏前提：在播、未暂停、无任何浮层占位、桌面精细指针（触屏不隐藏，避免点了视频唤不回）。 */
  const canAutoHide = $derived(
    ready && !!snap && !snap.paused && !ended && !error && !recovering &&
      !modalOpen && !aiBarOpen && !streamInfoOpen && !trackMenuOpen && !pipOn &&
      !channelBanner && !drawerOpen && !controlsFocus && !isNarrow && finePointer,
  );
  function armChromeTimer() {
    if (chromeTimer !== null) clearTimeout(chromeTimer);
    chromeTimer = setTimeout(() => {
      chromeTimer = null;
      if (disposed) return;
      const el = document.activeElement as HTMLElement | null;
      const typing = !!el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable);
      if (typing) {
        armChromeTimer();
        return;
      }
      if (canAutoHide) chromeHidden = true;
    }, CHROME_IDLE_MS);
  }
  /** 任何指针/键盘活动：立即唤回顶栏与控制条，并重置 3 秒空闲计时。 */
  function wakeChrome() {
    if (chromeHidden) chromeHidden = false;
    armChromeTimer();
  }
  $effect(() => {
    if (!canAutoHide) {
      if (chromeHidden) chromeHidden = false;
      if (chromeTimer !== null) {
        clearTimeout(chromeTimer);
        chromeTimer = null;
      }
      return;
    }
    armChromeTimer();
  });

  /** 流信息文案：全部取引擎快照实测值，未上报的项不写死也不编造。 */
  function streamSummary(s: StreamInfo | null): string {
    if (!s) return '流信息：等待引擎快照…';
    /* mpv 的 codec 描述很长（H.264 / AVC / MPEG-4 AVC / …、AAC (Advanced Audio Coding)），横幅只留首段短名。 */
    const shortCodec = (c: string): string => c.split(' / ')[0].split(' (')[0].trim();
    const parts: string[] = [];
    if (s.width > 0 && s.height > 0) parts.push(`${s.width}×${s.height}`);
    if (s.fps > 0) parts.push(`${Number(s.fps.toFixed(2))} fps`);
    if (s.video_codec) parts.push(shortCodec(s.video_codec));
    if (s.audio_codec) parts.push(shortCodec(s.audio_codec));
    /* 有音轨却没有输出后端 = 当前听不到声音的真因（mpv ao=null）。如实写出来，
       不让用户以为是自己音量的问题。 */
    const ao = String(s.ao ?? '').trim();
    if (ao === 'null') parts.push('无音频输出（设备不可用）');
    else if (ao) parts.push(`音频 ${ao}`);
    if (snap?.hwdec) parts.push(`硬解 ${snap.hwdec}`);
    if (snap?.dropped) parts.push(`丢帧 ${snap.dropped}`);
    parts.push(`缓存 ${Number((s.cache_seconds ?? 0).toFixed(1))}s`);
    return `流信息：${parts.join(' · ')}`;
  }

  /** 画中画：壳把主窗缩成 420×266 置顶小窗（顶条标题 + 还原 + 画面）；再点还原回原位置/尺寸。 */
  async function togglePip() {
    if (pipBusy) return;
    pipBusy = true;
    try {
      const r = await sendCtrl('pip', { value: !pipOn });
      if (r && typeof r === 'object' && 'pip' in r) pipOn = Boolean((r as { pip?: unknown }).pip);
      if (r !== null) feedback('pip', true, pipOn ? '已进入画中画' : '已退出画中画');
    } finally {
      pipBusy = false;
    }
  }

  /** 倍速循环：按引擎当前实际倍速找下一档（快照未上报按 1×），2× 之后回到 0.5×。 */
  async function cycleSpeed() {
    if (speedBusy) return;
    speedBusy = true;
    try {
      const cur = speedNow;
      const i = SPEED_STEPS.findIndex((step) => Math.abs(step - cur) < 0.015);
      const next = SPEED_STEPS[(i + 1) % SPEED_STEPS.length];
      const r = await sendCtrl('speed', { value: next });
      if (r !== null) feedback('speed', true, `${Number(next.toFixed(2))}×`);
    } finally {
      speedBusy = false;
    }
  }

  /** 倍速步进（[ / ]）：按 SPEED_STEPS 双向走一格，到头停住（不绕回 2× → 0.5×）。 */
  async function stepSpeed(delta: 1 | -1) {
    if (speedBusy) return;
    speedBusy = true;
    try {
      const cur = speedNow;
      const i = SPEED_STEPS.findIndex((step) => Math.abs(step - cur) < 0.015);
      const at = i < 0 ? SPEED_STEPS.indexOf(1) : Math.min(SPEED_STEPS.length - 1, Math.max(0, i + delta));
      const next = SPEED_STEPS[at];
      if (Math.abs(next - cur) < 0.015) return;
      const r = await sendCtrl('speed', { value: next });
      if (r !== null) feedback('speed', true, `${Number(next.toFixed(2))}×`);
    } finally {
      speedBusy = false;
    }
  }

  /** 静音切换（M）：与静音按钮同一条 mute 命令（真值在引擎，本地不自己记一个开关）。 */
  function toggleMute() {
    yieldVoiceDuck();
    void send('mute', { value: !muted }).then((ok) => {
      if (ok) feedback('mute', true, muted ? '取消静音' : '静音');
    });
  }

  /** 绝对定位（Home / End）：0 = 回到开头，duration-1s = 跳到结尾附近（留 1 秒余量，
      正好落在片尾会立刻触发"已播完"结算，跳过片尾字幕反而看不到）。 */
  function seekTo(ms: number, label: string) {
    const at = Math.max(0, Math.round(ms));
    void send('seek', { ms: at }).then((ok) => {
      if (ok) feedback('seek', true, label);
    });
  }


  /** 电视盒子式调台横幅：按播放队列算出当前频道号 / 总数与频道名，右上角带墙钟。
   *  url 不在队列里（最近观看/收藏/本地文件）时返回 false 不误报；调用时同步唤回 chrome 以便可见。
   *  直播换台同时在宿主侧排一句语音播报（台名），与横幅同一时刻；点播切集不念，避免每集都出声。 */
  function showChannelBannerFor(url: string, titleIn?: string): boolean {
    const q = get(playQueue);
    const list = q?.items ?? [];
    if (list.length === 0 || !url) return false;
    const idx = list.findIndex((it) => it.url === url);
    if (idx < 0) return false;
    const cur = list[idx];
    const ch = cur.ch ?? idx + 1;
    const title = cur.title || titleIn || cur.url;
    // 用了备线就把这件事说出来（R83）：`channelSwitch` 成功换到第 N 条时写进上下文，
    // 这里只读、不改。取不到（首发成功 / 外置播放 / 老会话）就照旧不显示。
    // 取值规则在 `lineBadge`（首发成功、只有一条线、脏数据都不显示）。
    const c = get(playerContext);
    channelBanner = {
      ch,
      total: list.length,
      title,
      time: bannerClock(),
      line: lineBadge(c.lineTried, c.lineTotal) ?? undefined,
    };
    // 换台语音播报（P1 · playback 场景）：只念台名，念不出名字时退成「第 N 台」。
    // 去重（同台 3s 内不重复）/ 每分钟 3 条保留最新 / 免打扰都由宿主调度器决定，这里不自己排队。
    if (isLivePlayback(url)) {
      produceAnnouncement('channel_switch', cur.title || titleIn || `第 ${ch} 台`);
    }
    wakeChrome();
    if (channelBannerTimer !== null) clearTimeout(channelBannerTimer);
    channelBannerTimer = setTimeout(() => {
      channelBanner = null;
      channelBannerTimer = null;
    }, CHANNEL_BANNER_MS);
    return true;
  }

  /** 播放/暂停（键盘空格与主键共用）：发完命令弹一次交互 OSD「播放 / 暂停」。 */
  async function togglePlay() {
    const willPause = !(snap?.paused ?? false);
    if (await send('toggle')) feedback('toggle', true, willPause ? '暂停' : '播放');
  }
  /** 相对定位（快进/快退，键盘 ±5s、两侧动作键 ±10s）：发完命令弹一次交互 OSD。 */
  function seekBy(ms: number) {
    void send('seek_rel', { ms }).then((ok) => {
      if (ok) feedback('seek', true, `${ms > 0 ? '快进' : '快退'} ${Math.abs(ms) / 1000} 秒`);
    });
  }
  function toggleFullscreen() {
    fullscreen = !fullscreen;
    void send('fullscreen', { value: fullscreen }).then((ok) => {
      if (ok) feedback('fullscreen', true, fullscreen ? '全屏' : '退出全屏');
      // 无论命令回包先后，过渡结束后统一下发最终矩形（最大化/还原同理）。
      beginAreaHold(700);
    });
  }
  /* ── 遥控焦点：画面 ↔ 控制条 ────────────────────────────────────────────────
     遥控器只有四方向 + OK + 返回，没有 Tab。播放页原来的方向键全给了「进度 / 音量」，
     控制条（播放、静音、音轨、字幕、倍速、全屏…）**没有任何 D-pad 入口**——只能摸鼠标。
     这里补一条最小通道：
       · 画面按 OK（Enter）→ 控制条，落点优先「播放 / 暂停」主键；
       · 控制条内 ←/→ 换焦点（到两端绕回，不会卡死）、↑ / 返回 回到画面；
       · 顶栏按 ↓ → 控制条（关面板后焦点回到「媒体库」按钮，这一步就是它的下一步）。
     进度条（role=slider）自己的 ←/→ 重定位于元素级 onSeekKey，早于这里 preventDefault；
     音量条是原生 range，←/→ 归控件，↑/↓ 才是「离开控制条」。 */
  /** 控制条内可聚焦项（进度条 / 音量 / 各按钮），按 DOM 顺序；隐藏的不算。 */
  function controlFocusables(): HTMLElement[] {
    const root = controlsEl;
    if (!root) return [];
    return Array.from(
      root.querySelectorAll<HTMLElement>('button:not([disabled]), input:not([disabled]), [tabindex="0"]'),
    ).filter((el) => el.getClientRects().length > 0);
  }
  /** 画面 → 控制条：先唤回沉浸条（chrome-hidden 时控制条是 display:none，取不到盒子），下一帧再落焦点。 */
  function enterControls(): void {
    if (drawerOpen) closeDrawer();
    wakeChrome();
    requestAnimationFrame(() => {
      const list = controlFocusables();
      if (list.length === 0) return;
      const play = list.find((el) => el.classList.contains('play')) ?? list[0];
      play.focus({ preventScroll: true });
      play.scrollIntoView({ block: 'nearest', inline: 'nearest' });
      controlsFocus = true;
    });
  }
  /** 控制条内 ←/→ 换焦点：首尾绕回，遥控连按也不会停在最后一个键上。 */
  function stepControlFocus(delta: 1 | -1): void {
    const list = controlFocusables();
    if (list.length === 0) return;
    const i = list.indexOf(document.activeElement as HTMLElement);
    const next = list[(i + delta + list.length) % list.length] ?? list[0];
    next.focus({ preventScroll: true });
    next.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    controlsFocus = true;
  }
  /** 控制条 → 画面：焦点交回页面根，方向键恢复「进度 / 音量」语义。 */
  function leaveControls(): void {
    const active = document.activeElement as HTMLElement | null;
    if (active && controlsEl?.contains(active)) active.blur();
    controlsFocus = false;
  }
  /** 焦点元素滚入可视区（抽屉两列各自滚动，不能把整页滚走）。 */
  function focusPanelEl() {
    requestAnimationFrame(() => {
      const el = drawerEl?.querySelector('.kb') as HTMLElement | null;
      el?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    });
  }
  /** 打开左栏面板：焦点进入「列表」，定位到当前播放频道（找不到落第一行）。 */
  function openDrawer(byHover = false) {
    if (drawerOpen) return;
    const active = document.activeElement;
    drawerReturnFocus = active instanceof HTMLElement && active !== document.body ? active : null;
    drawerByHover = byHover;
    drawerKeyMode = !byHover;
    drawerOpen = true;
    panelZone = 'list';
    listIdx = 0;
    if (drawerTab === 'channels') {
      const i = drawerChannels.findIndex((it) => it.url === activeUrl);
      if (i >= 0) listIdx = i;
    }
    if (drawerTab === 'recent') void loadWatchHistory(50);
    maybeAutoScanLocal();
    wakeChrome();
    focusPanelEl();
  }
  /** 打开本地文件面板时若记得上次目录且还没扫过，自动扫一次，省掉每次手动点「扫描」。 */
  function maybeAutoScanLocal() {
    if (drawerTab === 'local' && localItems.length === 0 && !localBusy && !localErr && localDir.trim()) {
      void scanLocalDir();
    }
  }
  function closeDrawer() {
    if (!drawerOpen) return;
    const active = document.activeElement;
    const wasInside = !!drawerEl?.contains(active);
    const wasHover = drawerByHover;
    cancelDrawerHover();
    drawerOpen = false;
    drawerByHover = false;
    drawerKeyMode = false;
    wakeChrome();
    // 键盘/遥控关闭后焦点回到打开前控件（或「媒体库」按钮），不落到 body。
    if (wasInside || (!wasHover && (!active || active === document.body))) {
      const back = drawerReturnFocus?.isConnected ? drawerReturnFocus : drawerBtnEl;
      drawerReturnFocus = null;
      requestAnimationFrame(() => back?.focus());
    } else {
      drawerReturnFocus = null;
    }
  }
  function toggleDrawer() {
    if (drawerOpen) closeDrawer();
    else openDrawer(false);
  }
  function selectDrawerTab(tab: DrawerTab) {
    drawerTab = tab;
    listIdx = 0;
    clearRecentArmed = false;
    clearFavArmed = false;
    if (tab !== 'favorites') favQuery = '';
    if (tab !== 'channels') channelQuery = '';
    writeStorage(DRAWER_TAB_KEY, tab);
    if (tab === 'recent') void loadWatchHistory(50);
    maybeAutoScanLocal();
  }
  function pickTab(tab: DrawerTab) {
    panelZone = 'tabs';
    drawerKeyMode = true;
    selectDrawerTab(tab);
    focusPanelEl();
  }
  function pickGroup(name: string | null) {
    panelZone = 'groups';
    drawerKeyMode = true;
    drawerGroup = name;
    listIdx = 0;
    focusPanelEl();
  }
  /** Alt+1…4：直达某个分类（面板没开就先打开），焦点落在列表上，↑↓ 立刻能选台。 */
  function jumpDrawerTab(tab: DrawerTab): void {
    if (!drawerOpen) openDrawer(false);
    drawerKeyMode = true;
    selectDrawerTab(tab);
    panelZone = 'list';
    listIdx = 0;
    focusPanelEl();
  }
  /** 焦点是否已经落在面板里（点过某一行算）：悬停预览态据此判断方向键归谁。 */
  function panelHasFocus(): boolean {
    const a = document.activeElement;
    return !!a && a !== document.body && !!drawerEl?.contains(a);
  }
  function panelListLength(): number {
    if (drawerTab === 'channels') return drawerChannels.length;
    if (drawerTab === 'local') return localShown.length;
    if (drawerTab === 'favorites') return favShown.length;
    return watchItems.length;
  }
  function activatePanelRow(): void {
    if (drawerTab === 'channels') {
      const it = drawerChannels[listIdx];
      if (it) void playFromDrawer({ url: it.url, title: it.title || it.url, watch: 'none', kind: it.kind });
    } else if (drawerTab === 'local') {
      const it = localShown[listIdx];
      if (it) void playFromDrawer(it);
    } else if (drawerTab === 'favorites') {
      const f = favShown[listIdx];
      if (f) void playFromDrawer({ url: f.url, title: f.title });
    } else {
      const w = watchItems[listIdx];
      if (w) void playFromDrawer({ url: w.url, title: w.title || w.url, startMs: resumeMs(w), watch: 'vod' });
    }
  }
  /**
   * 遥控器面板焦点模型（三段横向、各自纵向，电视盒子习惯）：
   * 标签栏 ←→ 切分类；分组列 ↑↓ 换分组、→ 进频道列表；列表 ↑↓ 选台、Enter/OK 起播。
   * 左退一层（列表→分组列→标签栏），F1/Esc（遥控器返回键）收起面板；不跨到已隐藏的控制条。
   */
  function panelNav(key: string): void {
    if (key === 'Escape' || key === 'F1') {
      closeDrawer();
      return;
    }
    if (panelZone === 'tabs') {
      if (key === 'ArrowLeft' || key === 'ArrowRight') {
        const i = Math.max(0, DRAWER_TABS.findIndex((t) => t.id === drawerTab));
        const n = (i + (key === 'ArrowRight' ? 1 : -1) + DRAWER_TABS.length) % DRAWER_TABS.length;
        selectDrawerTab(DRAWER_TABS[n].id);
        focusPanelEl();
      } else if (key === 'ArrowDown' || key === 'Enter' || key === ' ') {
        panelZone = drawerTab === 'channels' ? 'groups' : 'list';
        listIdx = 0;
        focusPanelEl();
      }
      return;
    }
    if (panelZone === 'groups') {
      if (key === 'ArrowUp' || key === 'ArrowDown') {
        const n = groupList.length;
        if (n > 0) {
          const next = (groupIdx + (key === 'ArrowDown' ? 1 : -1) + n) % n;
          drawerGroup = groupList[next]?.name ?? null;
          listIdx = 0;
          focusPanelEl();
        }
      } else if (key === 'ArrowLeft') {
        panelZone = 'tabs';
        focusPanelEl();
      } else if (key === 'ArrowRight' || key === 'Enter' || key === ' ') {
        panelZone = 'list';
        listIdx = 0;
        focusPanelEl();
      }
      return;
    }
    // list
    if (key === 'ArrowUp' || key === 'ArrowDown') {
      const n = panelListLength();
      if (n > 0) {
        listIdx = (listIdx + (key === 'ArrowDown' ? 1 : -1) + n) % n;
        focusPanelEl();
      }
    } else if (key === 'ArrowLeft') {
      panelZone = drawerTab === 'channels' ? 'groups' : 'tabs';
      focusPanelEl();
    } else if (key === 'Enter' || key === ' ') {
      activatePanelRow();
    }
  }
  /** 鼠标靠左缘呼出（悬停态）；离开面板右侧即收起。触摸 / 窄屏 / 拖动进度条时不启用。 */
  function onPointerMove(e: PointerEvent) {
    if (e.pointerType !== 'touch' && !isNarrow && !pipOn) {
      if (!drawerOpen) {
        const atEdge = !dragging && e.clientX <= 8 && e.clientY > 56;
        if (atEdge) {
          if (drawerHoverTimer === null) {
            drawerHoverTimer = setTimeout(() => {
              drawerHoverTimer = null;
              openDrawer(true);
            }, DRAWER_HOVER_DWELL_MS);
          }
        } else {
          cancelDrawerHover();
        }
      } else if (drawerByHover) {
        const right = drawerEl?.getBoundingClientRect().right ?? 300;
        if (e.clientX > right + 12) closeDrawer();
      }
    }
    wakeChrome();
  }
  function cancelDrawerHover(): void {
    if (drawerHoverTimer === null) return;
    clearTimeout(drawerHoverTimer);
    drawerHoverTimer = null;
  }
  /** 鼠标接管：遥控焦点标记作废——否则点过一次控制条按钮，焦点留在按钮上就再也不会自动隐藏。 */
  function onPointerDown(): void {
    controlsFocus = false;
    wakeChrome();
  }
  /** 本地文件：调宿主 `local_scan`（com.acme.local-file 目录/单文件扫描），记住上次目录。 */
  async function scanLocalDir() {
    const p = localDir.trim();
    if (!p || localBusy) return;
    localBusy = true;
    localErr = '';
    try {
      const r = await bridge.sendCommand<{ items?: Array<{ url?: string; title?: string; group?: string }> }>('local_scan', { path: p });
      localItems = (r?.items ?? [])
        .filter((it) => typeof it.url === 'string' && it.url)
        .map((it, i) => ({
          url: String(it.url),
          title: String(it.title ?? it.url ?? `条目 ${i + 1}`),
          sub: it.group ? String(it.group) : undefined,
        }));
      localQuery = '';
      listIdx = 0;
      writeStorage(LOCAL_DIR_KEY, p);
      if (localItems.length === 0) localErr = '目录里没有可播放的媒体文件';
    } catch (e) {
      localErr = String((e as Error)?.message ?? e);
    } finally {
      localBusy = false;
    }
  }
  /** 抽屉点条目：原地 load 替换当前播放（不重挂载播放页）；失败只改 banner，不退出页面。 */
  async function playFromDrawer(item: DrawerItem) {
    if (drawerBusy || !item.url) return;
    drawerBusy = true;
    loadEpoch++;
    switching = true;
    resetRecovery();
    const ep = loadEpoch;
    watchEnd(false);
    const startMs = Math.max(0, Math.floor(item.startMs ?? 0));
    // 条目自带类型（频道页签）时按它判型：HLS 点播的地址就是 .m3u8，扩展名判不出来。
    // `item.watch` 仍是最高的显式声明（直播频道 `'none'`），这里只补 URL 判不出的那部分。
    const watchKind = item.watch ?? (watchKindForUrl(item.url, item.kind) === 'vod' ? 'vod' : 'none');
    try {
      await cancelVoiceForPlayback();
      await bridge.sendCommand('player_cmd', { action: 'load', path: item.url, title: item.title });
      if (disposed || ep !== loadEpoch) return;
      activeUrl = item.url;
      setPlayerContext({ title: item.title, url: item.url, startMs, watch: watchKind, kind: item.kind });
      watchBegin(item.url, item.title, watchKind === 'vod', startMs);
      setLastPlayed(item.url, item.title);
      pendingResumeMs = startMs;
      lastPosition = 0;
      lastProgressAt = Date.now();
      ended = false;
      error = '';
      snap = snap ? { ...snap, position_ms: 0, duration_ms: 0, paused: false, eof: false } : snap;
      showChannelBannerFor(item.url, item.title);
    } catch (e) {
      if (ep === loadEpoch) error = `切换失败：${String((e as Error)?.message ?? e)}`;
    } finally {
      if (ep === loadEpoch) switching = false;
      drawerBusy = false;
    }
  }

  /* 自绘进度条：位置只由「时长 > 0」决定，时长未知时不画填充（不是画到 0% 假装正常）。 */
  let seekEl = $state<HTMLDivElement | null>(null);
  let seekPct = $derived(duration > 0 ? Math.min(100, Math.max(0, (position / duration) * 100)) : 0);
  /** 悬停/拖动进度条时的目标时间气泡（百分比位置，null = 不显示）。 */
  let seekHoverPct = $state<number | null>(null);
  let seekHoverText = $derived(
    seekHoverPct === null || duration <= 0 ? '' : formatDuration((seekHoverPct / 100) * duration),
  );

  function pctFromEvent(e: PointerEvent): number {
    const el = seekEl;
    if (!el) return 0;
    const r = el.getBoundingClientRect();
    if (r.width <= 0) return 0;
    return (Math.min(Math.max(e.clientX - r.left, 0), r.width) / r.width) * 100;
  }

  function onSeekDown(e: PointerEvent) {
    if (duration <= 0) return;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    dragging = true;
    const pct = pctFromEvent(e);
    seekHoverPct = pct;
    seekValue = (pct / 100) * duration;
  }

  function onSeekMove(e: PointerEvent) {
    // 悬停也跟踪位置，供时间气泡预览；未拖动时不真 seek。
    const pct = pctFromEvent(e);
    seekHoverPct = pct;
    if (!dragging) return;
    seekValue = (pct / 100) * duration;
  }

  function onSeekUp(e: PointerEvent) {
    if (!dragging) return;
    dragging = false;
    seekHoverPct = null;
    // 松手才真 seek：拖动过程中每像素发一条命令会把引擎命令队列打满。
    void send('seek', { ms: Math.round((pctFromEvent(e) / 100) * duration) });
  }

  function onSeekKey(e: KeyboardEvent) {
    if (duration <= 0) return;
    const step = e.shiftKey ? 30_000 : 5_000;
    if (e.key === 'ArrowLeft') {
      e.preventDefault();
      void send('seek', { ms: Math.max(0, Math.round(position) - step) });
    } else if (e.key === 'ArrowRight') {
      e.preventDefault();
      void send('seek', { ms: Math.min(duration, Math.round(position) + step) });
    }
  }

  /* 控制条的动作按钮由 `control_action` 插槽提供，不再硬编码。
     core.mpv 的 manifest 已经声明了 5 条（播放暂停/快进/快退/上一个/下一个），
     第三方插件也能往同一插槽里加自己的动作（第 6 条起会进「更多」浮层）。
     边界说清楚：进度条、时间、音量、音轨选择是本页的基础设施，**不是**可替换贡献——
     插件贡献"动作"，宿主提供"控件"，否则加一个「投屏」按钮就会把基础控件挤掉。 */
  let actions = $state<ResolvedSlot[]>([]);
  let actionError = $state('');
  /* 控制条三区布局的唯一分类：播放/暂停单列到正中主键，其余动作按左右对称分组
     （左：上一个 + 后退 10s；右：快进 10s + 下一个）；未知动作不进三区，避免插件动作挤乱主键位置。 */
  const MAIN_ACTION = 'x.fluxhub.player.media_play_pause';
  const LEFT_ACTIONS = ['x.fluxhub.player.media_prev', 'x.fluxhub.player.seek_backward'];
  const RIGHT_ACTIONS = ['x.fluxhub.player.seek_forward', 'x.fluxhub.player.media_next'];
  const actionId = (a: ResolvedSlot) => String((a.payload as { action?: unknown } | null)?.action ?? '');
  let mainAction = $derived(actions.find((a) => actionId(a) === MAIN_ACTION) ?? null);
  let leftActions = $derived(LEFT_ACTIONS.map((id) => actions.find((a) => actionId(a) === id)).filter((a): a is ResolvedSlot => !!a));
  let rightActions = $derived(RIGHT_ACTIONS.map((id) => actions.find((a) => actionId(a) === id)).filter((a): a is ResolvedSlot => !!a));
  /* 状态 banner 单槽收敛：三种提示不再同位置互叠，优先级 error > recovering > actionError。
     位置固定在视频区与控制条之间（见模板 .banner-slot）：原生 mpv 子窗只盖视频区，
     banner 放进 stage 里会被挡住和抢点击。 */
  const playerBanner = $derived(
    error
      ? { kind: 'err', text: error, live: 'alert' as const }
      : recovering
        ? { kind: 'warn', text: recoveryText, live: 'status' as const }
        : actionError
          ? { kind: 'warn', text: `控制条动作未加载：${actionError}（已回落到内置播放键）`, live: 'status' as const }
          : ctrlErr
            ? { kind: 'warn', text: ctrlErr, live: 'status' as const }
            : bilingualErr
            ? { kind: 'warn', text: `双语字幕：${bilingualErr}`, live: 'status' as const }
            : bilingual.on && bilingual.phase === 'degraded' && bilingual.message
              ? { kind: 'warn', text: `双语字幕已降级（保留原文）：${bilingual.message}`, live: 'status' as const }
              : null,
  );
  /** banner 槽内有内容才占高度（无提示时塌为 0，把高度让给画面）；OSD 出现时靠 :has(.osd) 自动让位。
      调台 OSD 不在这里：它压在控制条内部，不参与行高（否则换台会改变视频区几何）。
      放在 playerBanner 之后：$derived 惰性求值，但声明顺序避免「先用后声明」的 TDZ 静态告警。 */
  const slotActive = $derived(!!playerBanner || !!aiSummary || streamInfoOpen || aiBarOpen);

  async function loadActions() {
    try {
      const r = await resolveSlot('control_action' as SlotName, { platform: 'linux' });
      actions = r.items;
      actionError = '';
    } catch (e) {
      // 不静默留空：控制条少了按钮必须能看见原因。
      actionError = String(e);
    }
  }

  /** 插槽里声明的是命名空间动作名；这里把它翻成本页已有的 `player_cmd`。
      D13：反馈不再各写一份，统一由 send() 的白名单 + feedback() 处理，
      四动作（volume/mute/track/bilingual）从遥控与鼠标两条入口 key 相同、不重复弹。 */
  function runAction(item: ResolvedSlot) {
    const name = String((item.payload as { action?: unknown } | null)?.action ?? '');
    switch (name) {
      case 'x.fluxhub.player.media_play_pause':
        return void togglePlay();
      case 'x.fluxhub.player.seek_forward':
        return void seekBy(10_000);
      case 'x.fluxhub.player.seek_backward':
        return void seekBy(-10_000);
      case 'x.fluxhub.player.media_prev':
        return void step(-1);
      case 'x.fluxhub.player.media_next':
        return void step(1);
      default:
        return; // 未知动作不猜：宁可不动，也不乱发命令
    }
  }

  /** 播放队列（由播放列表起播时写入）：上一集/下一集只读这一份上下文。 */
  let queue = $derived($playQueue);
  let canPrev = $derived(!!queue && queue.index > 0);
  let canNext = $derived(!!queue && queue.index < queue.items.length - 1);

  /** 上一/下一个不可用时给出准确原因（原来是永远置灰说「拿不到上下文」）。 */
  function unavailableReason(item: ResolvedSlot): string {
    const name = String((item.payload as { action?: unknown } | null)?.action ?? '');
    if (name === 'x.fluxhub.player.media_prev') {
      if (!queue) return '暂无播放列表上下文';
      return canPrev ? '' : '已在队列首';
    }
    if (name === 'x.fluxhub.player.media_next') {
      if (!queue) return '暂无播放列表上下文';
      return canNext ? '' : '已在队列尾';
    }
    return '';
  }

  /** 切到队列里的前/后一条：命令成功后才推进下标，失败不假装切过。 */
  async function step(dir: -1 | 1) {
    const q = queue;
    if (!q) return;
    const next = q.items[q.index + dir];
    if (!next) return;
    loadEpoch++;
    switching = true;
    resetRecovery();
    const ep = loadEpoch;
    // #5 切集：旧条先按当前进度 ended；新条按**新条目自己的**类型重新判型（X1′），起播位复位 0。
    watchEnd(false);
    const nextWatch = watchKindForUrl(next.url, next.kind);
    pendingResumeMs = 0;
    try {
      await cancelVoiceForPlayback(); // P0-A：换片先取消在听的语音（壳侧同样兜底）
      await bridge.sendCommand('player_cmd', { action: 'load', path: next.url, title: next.title });
      if (disposed || ep !== loadEpoch) return;
      activeUrl = next.url;
      setPlayerContext({ url: next.url, startMs: 0, watch: nextWatch, kind: next.kind });
      watchBegin(next.url, next.title, nextWatch === 'vod', 0);
      stepQueueIndex(dir);
      setLastPlayed(next.url, next.title);
      lastPosition = 0;
      lastProgressAt = Date.now();
      ended = false;
      error = '';
      snap = snap ? { ...snap, position_ms: 0, duration_ms: 0, paused: false, eof: false } : snap;
      if (isLivePlayback(next.url)) showChannelBannerFor(next.url, next.title);
    } catch (e) {
      if (ep === loadEpoch) error = `切集失败：${String((e as Error)?.message ?? e)}`;
    } finally {
      if (ep === loadEpoch) switching = false;
    }
  }


  function clearRecoveryTimer(): void {
    if (recoveryTimer !== null) clearTimeout(recoveryTimer);
    recoveryTimer = null;
  }

  function clearStableTimer(): void {
    if (stableTimer !== null) clearTimeout(stableTimer);
    stableTimer = null;
  }

  /** 首帧只说明连上了；稳定播满 8 秒没有故障，才把这条线路记成靠谱。 */
  function scheduleStableMark(url: string): void {
    clearStableTimer();
    stableTimer = setTimeout(() => {
      stableTimer = null;
      if (disposed || recovering || activeUrl !== url) return;
      recordLineHealthy(url);
    }, LINE_HEALTHY_AFTER_MS);
  }

  function resetRecovery(): void {
    clearRecoveryTimer();
    clearStableTimer();
    recovering = false;
    recoveryText = '';
    recoveryAttempt = 0;
    recentUnderruns = [];
    attemptedUrls = new Set();
    recoveryCandidatesNow = [];
    recoveryIndex = 0;
  }

  /** 当前尝试失败：跳到下一候选；同名线路全部失败后停止自动恢复。 */
  function nextRecovery(): void {
    clearRecoveryTimer();
    // 新一次恢复尝试会作废上一轮的挂起 load / 超时回调：以 epoch 为准，不看裸布尔。
    const ep = ++loadEpoch;
    while (
      recoveryIndex < recoveryCandidatesNow.length &&
      attemptedUrls.has(recoveryCandidatesNow[recoveryIndex].url)
    ) {
      recoveryIndex++;
    }
    const candidate = recoveryCandidatesNow[recoveryIndex];
    if (!candidate) {
      recovering = false;
      recoveryText = '';
      ready = false;
      ended = true;
      error = '当前频道的线路均不可用（已重试并尝试同名备用线路）';
      // 直播错误播报（P1/live）：同名线路全部试完才提交一句终态提示；单条线路失败由宿主
      // player.rs 在 player:error 出口提交（同 dedupKey，调度器去重不会连播）。
      produceAnnouncement('live_error', '当前频道的线路均不可用，请检查直播源');
      return;
    }
    recoveryIndex++;
    recoveryAttempt++;
    attemptedUrls.add(candidate.url);
    const reconnect = candidate.url === activeUrl;
    recoveryText = reconnect
      ? `线路中断，正在重连（${recoveryAttempt}/${recoveryCandidatesNow.length}）…`
      : `正在切换同名备用线路（${recoveryAttempt}/${recoveryCandidatesNow.length}）…`;
    recoveryTimer = setTimeout(() => {
      if (disposed || ep !== loadEpoch || !recovering) return;
      void (async () => {
        try {
          await cancelVoiceForPlayback(); // P0-A：切备用线路前先取消在听的语音
          await bridge.sendCommand('player_cmd', {
            action: 'load',
            path: candidate.url,
            title: candidate.title,
          });
          if (disposed || ep !== loadEpoch || !recovering) return;
          activeUrl = candidate.url;
          setPlayerContext({ url: candidate.url, startMs: 0 });
          if (candidate.index >= 0) setQueueIndex(candidate.index);
          snap = snap ? { ...snap, position_ms: 0, duration_ms: 0, paused: false, eof: false } : snap;
          lastPosition = 0;
          lastProgressAt = Date.now();
          recoveryTimer = setTimeout(() => {
            if (disposed || ep !== loadEpoch || !recovering) return;
            liveFault('线路加载超时');
          }, LIVE_LOAD_TIMEOUT_MS);
        } catch (e) {
          if (disposed || ep !== loadEpoch) return;
          liveFault(`切换线路失败：${String((e as Error)?.message ?? e)}`, candidate.url);
        }
      })();
    }, 1_200);
  }

  let lastFaultAt = 0;
  function liveFault(reason: string, failedUrl: string = activeUrl): void {
    // 切台 RPC 往返期一律不判故障：此时 activeUrl 还是旧台，`nextRecovery()` 会自增 epoch
    // 顶掉 `step()` 的会话（其 finally 的 `ep === loadEpoch` 恒假 → `switching` 永久卡 true，
    // 之后 eof/error/buffer 全被早退）。故障收敛到这一个漏斗函数拦，watchdog 也走这里。
    if (disposed || switching || !isLivePlayback(activeUrl)) return;
    const now = Date.now();
    // mpv 可能为同一次中断连发 error + end-file，去重避免跳过一条备用线路。
    if (now - lastFaultAt < 750) return;
    lastFaultAt = now;
    clearStableTimer();
    // 故障线路记一笔：之后换线排序把它往后放（当前线路仍先重连一次再换）。
    if (isLivePlayback(failedUrl)) recordLineUnhealthy(failedUrl);
    if (recovering) {
      attemptedUrls.add(activeUrl);
      nextRecovery();
      return;
    }
    const items = queue?.items?.length ? queue.items : [{ title, url: activeUrl }];
    recoveryCandidatesNow = recoveryCandidates(items, activeUrl, title, get(lineHealth));
    if (recoveryCandidatesNow.length === 0) return;
    attemptedUrls = new Set();
    recoveryIndex = 0;
    // 新一次恢复是独立一轮：计数从 1 号重新起（上一轮以「线路均不可用」收尾后计数不会归零，
    // 不再重置就会出现「重连（2/1）」这种分子大于分母的文案）。
    recoveryAttempt = 0;
    recovering = true;
    ready = false;
    ended = false;
    error = '';
    recoveryText = reason;
    nextRecovery();
  }

  function notePlayerProgress(positionMs: number): void {
    if (positionMs !== lastPosition) {
      lastPosition = positionMs;
      lastProgressAt = Date.now();
    }
  }

  /* ════════ 观看记录（vod 设计 §3.4，P1b）════════
     唯一写入方是内嵌播放页；外置 mpv 不写（页面不挂载，拿不到进度，D7）。
     #0 前置守卫：起播方未显式声明 watch: 'vod' 时 #1–#7 全部跳过（不写、不发命令）。 */

  /** X1′：上下文此刻是否声明为点播观看——只认 `'vod'`；缺省 / `'none'` / `'unknown'` 一律不写（未知不猜）。 */
  /**
   * 本次播放是否进观看记录（X1′）。起播方的 `watch` 仍是最高声明：明确 `'none'` 一律不记，
   * 不会被上游条目类型覆盖；`'vod'` 照旧记；都没明确说时才看上游类型（v2.19 `kind`）。
   */
  function watchDeclared(): boolean {
    const c = get(playerContext);
    if (c.watch === 'none') return false;
    return c.watch === 'vod' || kindDeclaresVod(c.kind);
  }

  /** 上下文携带的归属字段（P2 vodhub 经上下文带入；P1 通常为空，由宿主落默认值）。 */
  function watchExtra(): Partial<WatchProgressInput> {
    const c = get(playerContext);
    const extra: Partial<WatchProgressInput> = {};
    if (c.source) extra.source = c.source;
    if (c.sourceId) extra.sourceId = c.sourceId;
    if (c.seriesId) extra.seriesId = c.seriesId;
    if (c.episodeId) extra.episodeId = c.episodeId;
    if (c.episodeLabel) extra.episodeLabel = c.episodeLabel;
    return extra;
  }

  /** 单次写入：未启用观看登记时一条命令都不发（写入失败只在 store 里告警，不影响播放）。 */
  function watchWrite(args: WatchProgressInput): void {
    if (!watchVod) return;
    void reportWatchProgress(args);
  }

  /** #1 / #5 新条：复位节流基线并写「进行中」（挂载首写与切集新条共用）。 */
  function watchBegin(url: string, label: string, vod: boolean, startMs: number): void {
    watchVod = vod;
    watchTitle = label;
    const start = Number.isFinite(startMs) && startMs > 0 ? Math.floor(startMs) : 0;
    watchLastPos = start;
    watchLastSaveAt = Date.now();
    watchLastPaused = null;
    endedSentFor = '';
    watchStarted = vod && !!url;
    if (!watchStarted) return;
    // 挂载首写（P0-1）：player:opened 在挂载前已发出，不能等事件；url 为空（预览/演示）不写。
    watchWrite({ url, title: label, ...watchExtra(), positionMs: start, durationMs: 0, ended: false });
  }

  /**
   * #3 / #4 / #5 / #6 / #7 共用：为当前（旧）条目生成 ended 写入参数；不可写 / 已发过返回 null。
   * 同步登记 `endedSentFor`：同一 activeUrl 的 ended 只发一次（D12：一次看完 plays 只 +1）。
   */
  function watchEndArgs(finished: boolean, positionOverride?: number): WatchProgressInput | null {
    if (!watchVod || !watchStarted || !activeUrl || endedSentFor === activeUrl) return null;
    const dur = Math.max(0, Math.floor(Number(snap?.duration_ms ?? 0) || 0));
    const raw = positionOverride ?? Number(snap?.position_ms ?? 0);
    let pos = Number.isFinite(raw) && raw > 0 ? Math.floor(raw) : 0;
    if (dur > 0) pos = Math.min(pos, dur);
    endedSentFor = activeUrl;
    watchLastPos = pos;
    return { url: activeUrl, title: watchTitle || title, ...watchExtra(), positionMs: pos, durationMs: dur, ended: true, finished };
  }

  function watchEnd(finished: boolean, positionOverride?: number): void {
    const a = watchEndArgs(finished, positionOverride);
    if (a) void reportWatchProgress(a);
  }

  /** #3 `player:eof`：正常看完；时长已知以片长收尾，未知保持当前进度（P1-3）。 */
  function watchOnEof(): void {
    const dur = Math.max(0, Math.floor(Number(snap?.duration_ms ?? 0) || 0));
    watchEnd(true, dur > 0 ? dur : Number(snap?.position_ms ?? 0));
  }

  /** #2 `player:state`（10Hz）节流：位置变化 ≥5s 且距上写 ≥5s，或暂停态翻转时写一次（ended:false）。 */
  function watchOnState(posIn: number, durIn: number, paused: boolean): void {
    if (!watchVod || !watchStarted || !activeUrl || endedSentFor === activeUrl) return;
    const pos = Math.max(0, Math.floor(Number.isFinite(posIn) ? posIn : 0));
    const dur = Math.max(0, Math.floor(Number.isFinite(durIn) ? durIn : 0));
    const now = Date.now();
    const flip = watchLastPaused !== null && watchLastPaused !== paused;
    const moved = Math.abs(pos - watchLastPos) >= WATCH_SAVE_DELTA_MS;
    const due = now - watchLastSaveAt >= WATCH_SAVE_INTERVAL_MS;
    watchLastPaused = paused;
    if (!flip && !(moved && due)) return;
    watchLastPos = pos;
    watchLastSaveAt = now;
    watchWrite({ url: activeUrl, title: watchTitle || title, ...watchExtra(), positionMs: pos, durationMs: dur, ended: false });
  }

  /** #6 `close()`：先落 ended，最多等 500ms（P1-2），超时只告警不阻塞关闭。 */
  function watchEndForClose(): Promise<unknown> {
    const a = watchEndArgs(false);
    return a ? reportWatchProgress(a) : Promise.resolve(null);
  }

  /** #7 `onDestroy` 兜底：正常路径 eof / close 已发过 ended 时不再补发（endedSentFor 去重）。 */
  function watchEndOnDestroy(): void {
    if (!watchVod || !watchStarted || !activeUrl || endedSentFor === activeUrl) return;
    const a = watchEndArgs(false, Number(snap?.position_ms ?? watchLastPos));
    if (a) void reportWatchProgress(a);
  }

  /** D13：与控制条/遥控共用的反馈白名单；其余 action 不弹 OSD，避免 seek/toggle 刷屏。 */
  const FEEDBACK_ACTIONS = new Set(['volume', 'mute']);

  async function send(action: string, extra: Record<string, unknown> = {}): Promise<boolean> {
    try {
      // P0-A：换片 / 停播经这里下发时同样先取消在听的语音。
      if (action === 'load' || action === 'stop') await cancelVoiceForPlayback();
      await bridge.sendCommand('player_cmd', { action, ...extra });
      if (FEEDBACK_ACTIONS.has(action)) {
        if (action === 'volume') {
          feedback(action, true, `${extra.value ?? ''}%`);
        } else {
          // 静音：主文案说状态（静音 / 取消静音），副行为空不再重复；取消时回显音量。
          const on = extra.value === true;
          feedback(action, true, on ? '' : `音量 ${volumeShown}%`, on ? '静音' : '取消静音');
        }
      }
      return true;
    } catch (e) {
      error = `命令失败：${String((e as Error)?.message ?? e)}`;
      return false;
    }
  }

  /**
   * 视频区上报（去抖的唯一入口）。
   *
   * 画面是宿主在视频区矩形上开的原生 mpv 子窗口：每一条 `player_area` 都会让宿主
   * `SetWindowPos` 一次。缩放/最大化/全屏过渡期间 ResizeObserver 与 window.resize
   * 会连续触发，若每条都发，子窗口就逐帧挪动/缩放——看起来就是抖动。这里统一经
   * 同帧合并器：一帧最多一条，且只发与上次不同（≥0.5px）的矩形。
   */
  const areaSync = createAreaCoalescer(
    (a: StageArea) => {
      void bridge.sendCommand('player_area', a).catch(() => {
        /* 播放器还没起或已关：忽略，下一次布局变化会再报 */
      });
    },
    // 200ms 静默后才报（最大化/全屏的系统过渡实测会持续 300ms 以上并带超调帧，
    // 只在完全稳定后发一条）；连续拖窗口时最多 700ms 跟一次。
    { quietMs: 200, maxWaitMs: 700 },
  );

  /** 把视频区矩形上报给宿主（CSS 像素；宿主按窗口缩放因子换算成设备像素）。
   *  `force=true`：绕过「与上次相同则不发」——宿主可能已自行挪过子窗口。 */
  function reportArea(force = false) {
    const el = stageEl;
    if (!el) return;
    const r = el.getBoundingClientRect();
    if (r.width < 1 || r.height < 1) return;
    const area = normalizeArea(r);
    // 过渡期内只记最新值，不逐条下发（否则原生子窗会在中间尺寸上来回跳）。
    if (!force && Date.now() < areaHoldUntil) {
      heldArea = area;
      return;
    }
    areaSync.submit(area, force);
  }

  /**
   * 窗口过渡期（全屏切换 / 最大化 / 拖动窗口）：期间只攒最终矩形，结束后一次到位。
   *
   * 实测：全屏开/关在 300~500ms 内会连续报 2~3 个不同尺寸（还带一帧比窗口更大的
   * 超调值），逐条下发就是「最大化切换抖动」。这里把整段过渡压成最后一条。
   */
  let areaHoldUntil = 0;
  let heldArea: StageArea | null = null;
  let areaHoldTimer: ReturnType<typeof setTimeout> | null = null;
  function beginAreaHold(ms: number) {
    const until = Date.now() + ms;
    if (until <= areaHoldUntil) return; // 已有更长的过渡期（全屏 700ms 不被 resize 的 260ms 缩短）
    areaHoldUntil = until;
    if (areaHoldTimer !== null) clearTimeout(areaHoldTimer);
    areaHoldTimer = setTimeout(() => {
      areaHoldTimer = null;
      areaHoldUntil = 0;
      const a = heldArea;
      heldArea = null;
      if (a) areaSync.submit(a, true);
    }, ms);
  }

  function installAreaSync() {
    reportArea(true);
    // 双 rAF：等本轮布局稳定后再报一次，避免上报到「控制条还没占位」的中间态。
    requestAnimationFrame(() => requestAnimationFrame(() => reportArea(true)));
    const ro = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(() => reportArea()) : null;
    if (ro && stageEl) ro.observe(stageEl);
    // ResizeObserver 已覆盖尺寸变化；window.resize 只在跨屏 DPI/缩放比例变化时兜底，
    // 同时它也是「窗口正在过渡」的信号：拖动/最大化期间视频区等稳定后再跟。
    const onWindowResize = () => {
      beginAreaHold(260);
      reportArea();
    };
    window.addEventListener('resize', onWindowResize);
    return () => {
      ro?.disconnect();
      window.removeEventListener('resize', onWindowResize);
      if (areaHoldTimer !== null) {
        clearTimeout(areaHoldTimer);
        areaHoldTimer = null;
      }
    };
  }

  /* 一过性布局变化（沉浸条显隐、抽屉开合、横幅出现/消失）都会让视频区换一次尺寸：
     整段过渡只发最终一条，避免原生 mpv 子窗在中间态来回跳（与全屏切换同一策略）。 */
  $effect(() => {
    void chromeHidden;
    void drawerOpen;
    void slotActive;
    beginAreaHold(280);
  });

  /** 轨道选择统一入口：自绘下拉只负责发命令，不乐观改标签，等 player:state 快照回传。 */
  async function onTrackSelect(kind: 'audio' | 'sub', id: number) {
    if (kind === 'sub') {
      const result = await bridge.setSubtitle(id);
      if (!result.ok) {
        error = `命令失败：${result.error ?? '字幕切换失败'}`;
        return;
      }
      feedback('track', true, `字幕 ${id}`);
      return;
    }
    if (await send('track', { kind, id })) feedback('track', true, `音轨 ${id}`);
  }

  /** 播放页右键：Windows 弹原生菜单（视频区由子窗口直接触发壳侧）；其它壳保留默认菜单。 */
  function onPlayerContextMenu(e: MouseEvent) {
    if (bridge.platform !== 'windows-tauri') return;
    e.preventDefault();
    void bridge.nativeMenu('player');
  }

  /** 直播双轨开关：宿主负责唯一代次与双轨编排，页面只回读 status，不猜状态。 */
  async function toggleLiveDual() {
    if (liveDualBusy) return;
    liveDualBusy = true;
    liveDualErr = '';
    try {
      // §9.4：把设置里的翻译后端与语种方向真正传给唯一编排者（force 模式也在此生效）。
      const tr = get(settings).translation;
      await bridge.sendCommand(
        liveDual.on ? 'live_bilingual_stop' : 'live_bilingual_start',
        liveDual.on ? {} : { backend: tr.backend, from: tr.liveFrom, to: tr.liveTo },
      );
      const s = await bridge.sendCommand<Record<string, unknown>>('live_bilingual_status');
      liveDual = {
        on: Boolean(s?.on),
        phase: String(s?.phase ?? 'off'),
        translated: Number(s?.translated ?? 0),
        activeFrom: String(s?.activeFrom ?? ''),
      };
      feedback('live_dual', true, liveDual.on ? `直播双轨已开启：${liveFromLabel} → ${liveToLabel}` : '已关闭');
      if (!liveDual.on) {
        aiSummary = '';
        // 关闭双轨 = bump 唯一代次：识别流随之结束，页面状态不能还挂着「识别 开」。
        liveAsr = { on: false, phase: 'off', finals: liveAsr.finals };
      }
    } catch (e) {
      liveDualErr = String((e as Error)?.message ?? e);
    } finally {
      liveDualBusy = false;
    }
  }

  /** 实时语音识别流开关：须先开直播双轨（唯一编排者），页面只回读 status。 */
  async function toggleLiveAsr() {
    if (liveAsrBusy) return;
    liveAsrBusy = true;
    liveAsrErr = '';
    try {
      await bridge.sendCommand(liveAsr.on ? 'asr_stream_stop' : 'asr_stream_start', {});
      const s = await bridge.sendCommand<Record<string, unknown>>('asr_stream_status');
      liveAsr = {
        on: Boolean(s?.on),
        phase: String(s?.phase ?? 'off'),
        finals: Number(s?.finals ?? 0),
      };
      feedback('live_asr', true, liveAsr.on ? '已开启' : '已关闭');
    } catch (e) {
      liveAsrErr = String((e as Error)?.message ?? e);
    } finally {
      liveAsrBusy = false;
    }
  }

  /** 线路恢复 / 切台后自动续上直播双语：旧代次作业已被打断，先 stop 清槽（幂等），
   *  再按原开关状态重开双轨（sub-add 新轨）与识别流；页面状态仍以 status 回读为准。 */
  async function rearmLive() {
    if (liveRearmBusy || !liveDual.on) return;
    liveRearmBusy = true;
    const wantAsr = liveAsr.on;
    try {
      await bridge.sendCommand('live_bilingual_stop', {}).catch(() => {});
      const tr = get(settings).translation;
      const s = await bridge.sendCommand<Record<string, unknown>>('live_bilingual_start', {
        backend: tr.backend,
        from: tr.liveFrom,
        to: tr.liveTo,
      });
      liveDual = {
        on: Boolean(s?.on),
        phase: String(s?.phase ?? 'off'),
        translated: Number(s?.translated ?? 0),
        activeFrom: String(s?.activeFrom ?? ''),
      };
      liveDualErr = '';
      if (wantAsr) {
        await bridge.sendCommand('asr_stream_stop', {}).catch(() => {});
        const a = await bridge.sendCommand<Record<string, unknown>>('asr_stream_start', {});
        liveAsr = {
          on: Boolean(a?.on),
          phase: String(a?.phase ?? 'off'),
          finals: Number(a?.finals ?? 0),
        };
        liveAsrErr = '';
      }
      feedback('live_dual', true, '线路恢复，直播双语已自动续上');
    } catch (e) {
      const msg = String((e as Error)?.message ?? e);
      liveDual = { on: false, phase: 'off', translated: 0 };
      liveAsr = { on: false, phase: 'off', finals: liveAsr.finals };
      liveDualErr = msg;
    } finally {
      liveRearmBusy = false;
    }
  }

  /** 声音翻译开关：须先开直播双轨与语音朗读插件；宿主负责定稿门禁与 ducking 恢复。 */
  async function toggleLiveVoice() {
    if (liveVoiceBusy) return;
    liveVoiceBusy = true;
    liveVoiceErr = '';
    try {
      await bridge.sendCommand(liveVoice.on ? 'tts_queue_stop' : 'tts_queue_start', {});
      const s = await bridge.sendCommand<Record<string, unknown>>('tts_queue_status');
      liveVoice = {
        on: Boolean(s?.on),
        phase: String(s?.phase ?? 'off'),
        spoken: Number(s?.spoken ?? 0),
      };
      feedback('live_voice', true, liveVoice.on ? '已开启' : '已关闭');
    } catch (e) {
      liveVoiceErr = String((e as Error)?.message ?? e);
    } finally {
      liveVoiceBusy = false;
    }
  }

  /** AI 摘要：只读拉取宿主派生域里的最近一条直播摘要；旧宿主/未配置/失败一律静默不显示。 */
  async function pollAiSummary() {
    if (aiSummaryBusy) return;
    aiSummaryBusy = true;
    try {
      const s = await bridge.sendCommand<{ last?: { text?: string } | null }>('ai_summary_status');
      const text = typeof s?.last?.text === 'string' ? s.last.text.trim() : '';
      aiSummary = text;
    } catch {
      /* 旧宿主没有该命令 / 浏览器预览：保持原样，不打断播放 */
    }
    // 顺带回读双轨状态：刷新已译句数与 auto 模式下实际识别出的源语种。
    if (liveDual.on) {
      try {
        const st = await bridge.sendCommand<Record<string, unknown>>('live_bilingual_status');
        if (Boolean(st?.on)) {
          liveDual = {
            on: true,
            phase: String(st?.phase ?? liveDual.phase),
            translated: Number(st?.translated ?? liveDual.translated),
            activeFrom: String(st?.activeFrom ?? liveDual.activeFrom ?? ''),
          };
        }
      } catch {
        /* 旧宿主/失败不影响摘要显示 */
      }
    }
    aiSummaryBusy = false;
  }

  /** 双语开关：不走 send()——开关失败只提示在按钮旁，不能把整页打成「出错」播放态。 */
  async function toggleBilingual() {
    if (bilingualBusy) return;
    bilingualBusy = true;
    bilingualErr = '';
    try {
      const r = await bridge.sendCommand('player_cmd', { action: 'bilingual', value: !bilingual.on });
      if (r && typeof r === 'object') {
        const p = r as Record<string, unknown>;
        bilingual = {
          on: Boolean(p.on),
          phase: p.phase ? String(p.phase) : undefined,
          total: Number(p.total ?? 0),
          translated: Number(p.translated ?? 0),
          source: p.source ? String(p.source) : undefined,
          message: p.message ? String(p.message) : null,
        };
        feedback('bilingual', true, bilingual.on ? '已开启' : '已关闭');
      }
    } catch (e) {
      bilingualErr = String((e as Error)?.message ?? e);
      if (bilingualErrTimer !== null) clearTimeout(bilingualErrTimer);
      bilingualErrTimer = setTimeout(() => {
        bilingualErr = '';
        bilingualErrTimer = null;
      }, 6000);
    } finally {
      bilingualBusy = false;
    }
  }

  function onKey(e: KeyboardEvent) {
    // 下拉组件已吞掉的键不再二次处理；面板打开时整页快捷键一律让位给列表导航。
    if (e.defaultPrevented) return;
    wakeChrome();
    // F4 = 全屏 / 退出全屏（遥控器自带返回键，F4 不再承担返回）：面板开着也生效，输入框内不劫持。
    if (e.key === 'F4') {
      const t4 = e.target as HTMLElement | null;
      const typing4 = !!t4 && (t4.tagName === 'INPUT' || t4.tagName === 'TEXTAREA' || t4.tagName === 'SELECT' || t4.isContentEditable);
      if (!typing4) {
        e.preventDefault();
        toggleFullscreen();
        return;
      }
    }
    // 媒体库分类直达（Alt+1…4，与左栏四个页签同序）：面板没开时一起打开；输入框内不劫持。
    if (e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey) {
      const tAlt = e.target as HTMLElement | null;
      const typingAlt = !!tAlt && (tAlt.tagName === 'INPUT' || tAlt.tagName === 'TEXTAREA' || tAlt.tagName === 'SELECT' || tAlt.isContentEditable);
      const mAlt = /^Digit([1-4])$/.exec(e.code || '');
      if (!typingAlt && mAlt) {
        e.preventDefault();
        jumpDrawerTab(DRAWER_TABS[Number(mAlt[1]) - 1].id);
        return;
      }
    }
    /* 左栏面板打开时分两种键权（R40）：
       - 键盘 / 遥控打开，或焦点已进面板 → 遥控焦点模式：方向 / OK / 返回全归面板；
       - 鼠标只是停在左缘（悬停预览）→ 只认 Esc / F1 收起，其余照旧是播放器快捷键。
       以前一律整页让位，鼠标路过左缘就会让空格、方向键失效，看起来像「播放器卡住了」。 */
    if (drawerOpen) {
      const t = e.target as HTMLElement | null;
      const typing = !!t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT' || t.isContentEditable);
      if (e.key === 'Escape' || e.key === 'F1') {
        e.preventDefault();
        closeDrawer();
        return;
      }
      if (typing) return;
      if (drawerKeyMode || panelHasFocus()) {
        // 焦点在抽屉里的按钮/链接上时，Enter/空格交给控件原生激活（如导出收藏、清空收藏），
        // 不再被面板导航截胡去播列表选中项；方向键/Esc/F1 仍走遥控焦点模型。
        const onControl = !!t && !!t.closest('button, a[href], [role="button"], [role="switch"], [role="slider"]');
        if ((e.key === 'Enter' || e.key === ' ') && onControl) return;
        if (['Escape', 'F1', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Enter', ' '].includes(e.key)) {
          e.preventDefault();
          panelNav(e.key);
        }
        return;
      }
      // 悬停预览：不拦，继续走下面的播放器快捷键。
    }
    /* 遥控焦点已经落在控制条里：←/→ 换焦点（进度条 / 音量条各自吃自己的方向键），↑/↓/Esc 回画面。
       必须排在下面的「↑/↓ 音量」与「←/→ 快进」之前——否则进得去出不来，方向键仍在改音量/进度。 */
    const keyTarget = e.target as HTMLElement | null;
    if (keyTarget && controlsEl?.contains(keyTarget) && !document.querySelector('[data-fluxhub-dropdown-open]')) {
      const isVolume = keyTarget instanceof HTMLInputElement && keyTarget.type === 'range';
      if (e.key === 'ArrowUp' || e.key === 'ArrowDown' || e.key === 'Escape') {
        e.preventDefault();
        leaveControls();
        return;
      }
      if ((e.key === 'ArrowLeft' || e.key === 'ArrowRight') && !isVolume) {
        e.preventDefault();
        stepControlFocus(e.key === 'ArrowRight' ? 1 : -1);
        return;
      }
    }
    // ↑/↓ = 音量 ±5（与滚轮/遥控同一步进）：走滑杆同一通道，避免快照回弹。
    if ((e.key === 'ArrowUp' || e.key === 'ArrowDown') && !e.ctrlKey && !e.metaKey && !e.altKey) {
      const tv = e.target as HTMLElement | null;
      const typingV = !!tv && (tv.tagName === 'INPUT' || tv.tagName === 'TEXTAREA' || tv.tagName === 'SELECT' || tv.isContentEditable);
      if (!typingV) {
        e.preventDefault();
        applyVolume(volumeShown + (e.key === 'ArrowUp' ? 5 : -5));
        return;
      }
    }
    if (e.key === 'Escape') {
      // 多个抽屉共存时按层逐个关闭；只有最后一个关闭才触发 modalOpen 下降沿恢复播放。
      if (helpOpen) {
        helpOpen = false;
        return;
      }
      if (asrOpen) {
        asrOpen = false;
        return;
      }
      if (voiceOpen) {
        voiceOpen = false;
        return;
      }
    }
    // 模态抽屉打开期间，除上面的 Esc 逐层关闭外，播放器快捷键一律让位给抽屉，
    // 避免空格/箭头/F 在画面隐藏时偷偷改变播放状态、破坏「打开自动暂停」语义。
    if (modalOpen) return;
    if (document.querySelector('[data-fluxhub-dropdown-open]')) return;
    const el = e.target as HTMLElement | null;
    const tag = el?.tagName ?? '';
    // D14：与 remote.ts::isTyping 对齐，contenteditable 内按空格不该触发 send('toggle')。
    if (tag === 'INPUT' || tag === 'SELECT' || tag === 'TEXTAREA' || el?.isContentEditable) return;
    // U4：焦点落在交互控件内（按钮 / 链接 / 滑杆 / 开关）时，空格是「激活该控件」而不是
    // 播放/暂停——两者同时响应会让一次按键连发两个动作（点过「暂停」再按空格会又开又关）；
    // 方向键同理（滑杆自己吃）。Esc / F 不拦：关抽屉、退全屏、关播放页仍归播放器。
    const inControl = el instanceof Element && !!el.closest('button, a[href], [role="slider"], [role="switch"], [role="button"], [contenteditable="true"]');
    // 遥控 OK（Enter）在画面上 = 进控制条（落点「播放/暂停」）；焦点已在控件上时仍归控件原生激活。
    if (e.key === 'Enter' && !inControl) {
      e.preventDefault();
      enterControls();
      return;
    }
    // 顶栏（媒体库 / 说明 / 全屏）↓ = 进控制条：关面板后焦点回到「媒体库」按钮，这一步正是它的下一步。
    if (e.key === 'ArrowDown' && el?.closest('.pbar')) {
      e.preventDefault();
      enterControls();
      return;
    }
    // 遥控器 F1–F4（电视盒子习惯）：F1 媒体库 / F2 收藏当前 / F3 AI 字幕工具条 / F4 全屏（返回交给遥控器返回键 / Esc）。
    if (e.key === 'F1') {
      e.preventDefault();
      toggleDrawer();
      return;
    }
    if (e.key === 'F2') {
      e.preventDefault();
      toggleCurrentFavorite();
      return;
    }
    if (e.key === 'F3') {
      e.preventDefault();
      aiBarOpen = !aiBarOpen;
      feedback('ai', true, aiBarOpen ? '已展开' : '已收起');
      return;
    }
    /* 播放器键盘（R39）：字母键补一套常见播放器操作。到这里说明焦点不在输入框 / 下拉里
       （上面已让路），字母键也不会像空格那样和按钮原生激活打架，所以不套 `inControl`。
       Esc / f / 空格 / ←→ 的既有语义一字未动，新键只是把它们之外的常用动作补齐。 */
    if (e.key === 'k' || e.key === 'K') {
      e.preventDefault();
      void togglePlay();
      return;
    }
    if (e.key === 'm' || e.key === 'M') {
      e.preventDefault();
      toggleMute();
      return;
    }
    if (e.key === 'j' || e.key === 'J') {
      e.preventDefault();
      seekBy(-10000);
      return;
    }
    if (e.key === 'l' || e.key === 'L') {
      e.preventDefault();
      seekBy(10000);
      return;
    }
    if (e.key === ',') {
      e.preventDefault();
      seekBy(-1000);
      return;
    }
    if (e.key === '.') {
      e.preventDefault();
      seekBy(1000);
      return;
    }
    if (e.key === '[' || e.key === ']') {
      e.preventDefault();
      void stepSpeed(e.key === ']' ? 1 : -1);
      return;
    }
    if (e.key === 'p' || e.key === 'P') {
      e.preventDefault();
      void togglePip();
      return;
    }
    if (e.key === 'a' || e.key === 'A') {
      e.preventDefault();
      setTrackPanel('audio', !trackPanelOpen.audio);
      return;
    }
    if (e.key === 'c' || e.key === 'C') {
      e.preventDefault();
      setTrackPanel('sub', !trackPanelOpen.sub);
      return;
    }
    if (e.key === 'i' || e.key === 'I') {
      e.preventDefault();
      streamInfoOpen = !streamInfoOpen;
      return;
    }
    if (e.key === 'PageUp' || e.key === 'PageDown') {
      e.preventDefault();
      seekBy(e.key === 'PageDown' ? 30000 : -30000);
      return;
    }
    if (e.key === 'Home' || e.key === 'End') {
      e.preventDefault();
      // 片尾留 1 秒：正好落在结尾会立刻结算"已播完"，连片尾字幕都来不及看。
      seekTo(e.key === 'Home' ? 0 : Math.max(0, duration - 1000), e.key === 'Home' ? '回到开头' : '跳到结尾');
      return;
    }
    if (e.key === ' ') {
      if (inControl) return;
      e.preventDefault();
      void togglePlay();
    } else if (e.key === 'ArrowLeft') {
      if (inControl) return;
      e.preventDefault();
      seekBy(-5000);
    } else if (e.key === 'ArrowRight') {
      if (inControl) return;
      e.preventDefault();
      seekBy(5000);
    } else if (e.key === 'f' || e.key === 'F') {
      toggleFullscreen();
    } else if (e.key === 'Escape') {
      if (fullscreen) {
        toggleFullscreen();
      } else {
        close();
      }
    }
  }

  /** D16：模态/溢出浮层打开时清掉瞬时 OSD，两类屏幕层不同时占同一块可读区。 */
  function openSheet(kind: 'voice' | 'asr' | 'help') {
    clearOsd('transient');
    if (kind === 'voice') voiceOpen = true;
    else if (kind === 'asr') asrOpen = true;
    else helpOpen = true;
  }

  function close() {
    disposed = true;
    loadEpoch++;
    switching = false;
    clearRecoveryTimer();
    clearStableTimer();
    // P1-2：先落 ended（写入最多等 500ms），再发 stop；超时只告警，不阻塞关闭。
    const saved = watchEndForClose();
    let timer: ReturnType<typeof setTimeout> | null = null;
    const timeout = new Promise<void>((resolve) => {
      timer = setTimeout(() => {
        console.warn('[watch] close 结束写入超过 500ms，继续关闭');
        resolve();
      }, WATCH_CLOSE_TIMEOUT_MS);
    });
    void Promise.race([saved, timeout])
      .catch(() => {})
      .then(() => {
        if (timer !== null) clearTimeout(timer);
        return send('stop');
      })
      .finally(() => closeCb?.());
  }

  let offEvent: (() => void) | null = null;
  let offArea: (() => void) | null = null;

  onMount(() => {
    activeUrl = urlProp ?? ctx.url;
    // #1 挂载首写（P0-1）：起播方声明 watch === 'vod'，或上游条目类型明确是 vod 才落库；
    // 起播方说 'none' 的最高优先（不会被类型覆盖）。startMs 是本次的续播起播位。
    watchBegin(activeUrl, title, watchDeclared(), Number(ctx.startMs ?? 0));
    offArea = installAreaSync();
    window.addEventListener('keydown', onKey);
    // 断点/指针能力：自动隐藏只对桌面精细指针生效；窄屏抽屉改浮层并临时隐藏视频子窗。
    mqNarrow = window.matchMedia('(max-width: 767px)');
    isNarrow = mqNarrow.matches;
    mqFine = window.matchMedia('(hover: hover) and (pointer: fine)');
    finePointer = mqFine.matches;
    const onMqChange = () => {
      if (mqNarrow) isNarrow = mqNarrow.matches;
      if (mqFine) finePointer = mqFine.matches;
    };
    mqNarrow.addEventListener('change', onMqChange);
    mqFine.addEventListener('change', onMqChange);
    window.addEventListener('pointermove', onPointerMove, { passive: true });
    window.addEventListener('pointerdown', onPointerDown, { passive: true });
    armChromeTimer();
    // 控制条动作按钮来自 `control_action` 插槽：在挂载后才问，避免页面未就绪时丢请求。
    void loadActions();
    offEvent = bridge.onNativeEvent((event: NativeEvent) => {
      const payload = event.payload as Record<string, unknown>;
      if (event.topic === 'player:opened') {
        // 宿主起播时先按默认矩形摆子窗口：页面必须重报一次（即便自身矩形没变）。
        reportArea(true);
      } else if (event.topic === 'player:state') {
        snap = payload as unknown as PlayerState;
        notePlayerProgress(snap?.position_ms ?? 0);
        watchOnState(snap?.position_ms ?? 0, snap?.duration_ms ?? 0, Boolean(snap?.paused));
      } else if (event.topic === 'player:fullscreen') {
        // 全屏可能由宿主的视频区双击触发：页面本地的 fullscreen 必须跟着真值走，
        // 否则下一次点按钮/按 F 会把 value 取反成旧值。
        fullscreen = Boolean(payload.value);
        // 窗口尺寸/DPR 在系统过渡结束后才落定：整段过渡只发最后一条矩形。
        beginAreaHold(700);
      } else if (event.topic === 'player:pip') {
        // 画中画进入/退出（含壳侧停播时自动还原退出）：页面只跟壳的真值走。
        pipOn = Boolean(payload.value);
      } else if (event.topic === 'player:pointer') {
        // R60：视频区是原生子窗，鼠标移动到不了 DOM；壳转发移动事件用来唤回沉浸条，
        // 并把 3 秒自动隐藏计时重新拨满（悬停视频区期间同样会淡出）。
        wakeChrome();
      } else if (event.topic === 'player:dpi') {
        // R61：宿主收到 WM_DPICHANGED 主动通知。页面 CSS 矩形可能没变，但宿主要按新 DPI
        // 重新换算物理坐标，所以这里不等 ResizeObserver，直接强制重报一次。
        requestAnimationFrame(() => reportArea(true));
      } else if (event.topic === 'player:bilingual') {
        bilingual = {
          on: Boolean(payload.on),
          phase: payload.phase ? String(payload.phase) : undefined,
          total: Number(payload.total ?? 0),
          translated: Number(payload.translated ?? 0),
          source: payload.source ? String(payload.source) : undefined,
          message: payload.message ? String(payload.message) : null,
        };
      } else if (event.topic === 'player:first_frame') {
        clearRecoveryTimer();
        recentUnderruns = [];
        recovering = false;
        recoveryText = '';
        ready = true;
        ended = false;
        error = '';
        lastPosition = snap?.position_ms ?? 0;
        lastProgressAt = Date.now();
        if (isLivePlayback(activeUrl)) scheduleStableMark(activeUrl);
        // 最近观看续播：首帧已出再绝对定位（loadfile 后立刻 seek 会被旧片吞掉）。
        if (pendingResumeMs > 0) {
          const seekTo = pendingResumeMs;
          pendingResumeMs = 0;
          void bridge.sendCommand('player_cmd', { action: 'seek', ms: seekTo }).catch(() => {});
        }
        // 切台/断线重连后的新首帧：把被代次打断的直播双语链路接回来。
        if (liveRearmPending) {
          liveRearmPending = false;
          void rearmLive();
        }
      } else if (event.topic === 'player:track') {
        // 切集（上一集/下一集，或遥控频道号/频道键）：新文件开始载入，清掉上一集的结束/错误态。
        // 中继事实随 `player:track` 由 App 写入 playerContext，这里不再额外拉取。
        ended = false;
        error = '';
        bilingual = { on: false };
        aiSummary = '';
        // 宿主 load 即 bump 代次：正在跑的双轨/识别流随旧会话失效，记下来等新首帧续上。
        liveRearmPending = liveDual.on || liveAsr.on;
        const nextUrl = typeof payload.url === 'string' ? payload.url : '';
        const nextTitle = typeof payload.title === 'string' && payload.title ? payload.title : title;
        // 不是本页 step() 发起的切台（遥控数字键/频道键等）：本地 activeUrl 与恢复状态同步到新台。
        // 否则直播故障判定/恢复候选仍按旧台算；递增 epoch 作废在途恢复回调。step() 在途时
        // switching=true，由它自己在 await 回来后写 activeUrl，这里不抢先改。
        // 观看记录（#5）：旧条先按切换前进度 ended；新条按上下文对新条目声明的 watch 重判（X1′）。
        if (!switching && nextUrl && nextUrl !== activeUrl) {
          watchEnd(false);
          loadEpoch++;
          resetRecovery();
          activeUrl = nextUrl;
          ready = false;
          lastPosition = 0;
          lastProgressAt = Date.now();
          watchBegin(nextUrl, nextTitle, watchDeclared(), 0);
        }
        snap = snap ? { ...snap, position_ms: 0, duration_ms: 0, eof: false } : snap;
        // 遥控/频道键调台（channelSwitch 先写队列再 load）：本页没走 step() 也能弹调台横幅。
        // 直播与点播队列项统一走这条横幅；url 不在队列里时 showChannelBannerFor 自行返回 false。
        if (typeof payload.url === 'string') {
          showChannelBannerFor(payload.url, nextTitle);
        }
      } else if (event.topic === 'player:eof') {
        // 切台 RPC 往返期：这时的 eof 属于旧会话，不能对旧台开一轮恢复。
        if (switching) return;
        if (isLivePlayback(activeUrl)) liveFault('直播线路已中断');
        else {
          ready = false;
          // 点播播完与「还没出画」是两回事：不能继续转「载入中…」的圈。
          ended = true;
          watchOnEof();
        }
      } else if (event.topic === 'player:error') {
        if (switching) return;
        const message = String(payload.message ?? '播放出错');
        if (isLivePlayback(activeUrl)) liveFault(message);
        // 非直播也必须落终态：否则占位层一直转「载入中…」，看不出播放已失败。
        else {
          ready = false;
          ended = true;
          error = message;
          // #4 播放出错：按当前进度 ended（从未首写过的起播不建记录，watchEndArgs 内守卫）。
          watchEnd(false);
        }
      } else if (event.topic === 'player:buffer') {
        if (switching) return;
        if (!payload.underrun || !isLivePlayback(activeUrl) || !ready || recovering) return;
        const now = Date.now();
        recentUnderruns = recentUnderruns.filter((time) => now - time <= 20_000);
        recentUnderruns.push(now);
        const items = queue?.items?.length ? queue.items : [{ title, url: activeUrl }];
        const hasAlternate = recoveryCandidates(items, activeUrl, title, get(lineHealth)).length > 1;
        if (shouldRecoverFromUnderruns({ times: recentUnderruns, now, hasAlternate })) {
          liveFault('线路连续缓冲不足');
        }
      } else if (event.topic === 'player:closed') {
        disposed = true;
        bilingual = { on: false };
        aiSummary = '';
        pipOn = false;
        pendingResumeMs = 0;
        // 播放会话结束：宿主已停双轨/识别流，页面开关不能留在「开」的假状态。
        liveDual = { on: false, phase: 'off', translated: 0 };
        liveAsr = { on: false, phase: 'off', finals: 0 };
        liveRearmPending = false;
        clearRecoveryTimer();
        clearStableTimer();
      }
    });
    watchdogTimer = setInterval(() => {
      if (disposed || switching || !snap || !ready) return;
      // AI 摘要：直播双轨运行时每 3 秒拉一次只读视图；关掉双轨即清空，不残留上一段摘要。
      if (liveDual.on && ++aiSummaryTick % 3 === 0) void pollAiSummary();
      if (isLiveStalled({
        now: Date.now(),
        lastProgressAt,
        position: snap.position_ms,
        lastPosition,
        paused: snap.paused,
        ready,
        recovering,
      })) {
        liveFault('直播画面长时间无进度');
      }
    }, 1_000);
    // 每 100ms 一次的快照由宿主推；这里再拉一次初始状态，避免首屏空着。
    void bridge.sendCommand('player_state').catch(() => {});
    return () => {
      disposed = true;
      if (bilingualErrTimer !== null) {
        clearTimeout(bilingualErrTimer);
        bilingualErrTimer = null;
      }
      if (ctrlErrTimer !== null) {
        clearTimeout(ctrlErrTimer);
        ctrlErrTimer = null;
      }
      if (volDraftTimer !== null) {
        clearTimeout(volDraftTimer);
        volDraftTimer = null;
      }
      if (chromeTimer !== null) {
        clearTimeout(chromeTimer);
        chromeTimer = null;
      }
      if (channelBannerTimer !== null) {
        clearTimeout(channelBannerTimer);
        channelBannerTimer = null;
      }
      if (drawerHoverTimer !== null) {
        clearTimeout(drawerHoverTimer);
        drawerHoverTimer = null;
      }
      window.removeEventListener('pointermove', onPointerMove);
      window.removeEventListener('pointerdown', onPointerDown);
      mqNarrow?.removeEventListener('change', onMqChange);
      mqFine?.removeEventListener('change', onMqChange);
      clearRecoveryTimer();
      clearStableTimer();
      if (watchdogTimer !== null) clearInterval(watchdogTimer);
      window.removeEventListener('keydown', onKey);
      offEvent?.();
      offArea?.();
    };
  });

  onDestroy(() => {
    // #7 兜底：组件销毁时若还没为当前条目发过 ended（正常路径 eof/close 已发），补发一次。
    watchEndOnDestroy();
    // 离开播放页必须停掉引擎：否则视频子窗口会一直挂在主窗口上，盖住别的视图。
    // P0-A：停播前先取消在听的语音（本地作废 + 壳侧 cancel），再发 stop；壳侧 play_open/stop 也兜底。
    void cancelVoiceForPlayback().finally(() => {
      void bridge.sendCommand('player_cmd', { action: 'stop' }).catch(() => {});
    });
  });
</script>

{#snippet aiIco(kind: 'bilingual' | 'asr' | 'dual' | 'stream' | 'voice')}
  <svg class="bi-ico" viewBox="0 0 16 16" aria-hidden="true">
    {#if kind === 'bilingual'}
      <path d="M2.5 4.4h6" /><path d="M5.5 3v1.4" /><path d="M3.1 7.6c1.2 1.9 2.9 3.2 4.8 3.7" /><path d="M7.3 5.6c-.8 2.2-2.6 4-4.8 4.9" /><path d="M9.4 12.2 11.4 7l2 5.2" /><path d="M10.2 10.5h2.4" />
    {:else if kind === 'asr'}
      <path d="M2.2 8h1.3" /><path d="M5.1 5.4v5.2" /><path d="M8 3.2v9.6" /><path d="M10.9 6.2v3.6" /><path d="M13.4 7.4v1.2" />
    {:else if kind === 'dual'}
      <path d="M2 5.4h12" /><path d="M2 10.6h12" /><circle cx="5" cy="5.4" r="1.25" fill="currentColor" stroke="none" /><circle cx="10.6" cy="10.6" r="1.25" fill="currentColor" stroke="none" />
    {:else if kind === 'stream'}
      <rect x="6" y="2.4" width="4" height="6.8" rx="2" /><path d="M4 8.2a4 4 0 0 0 8 0" /><path d="M8 12.2v1.4" />
    {:else}
      <path d="M2.6 6.4h2.2L7.6 4v8L4.8 9.6H2.6z" /><path d="M10 6a2.8 2.8 0 0 1 0 4" /><path d="M12 4.4a5 5 0 0 1 0 7.2" />
    {/if}
  </svg>
{/snippet}

{#snippet liveLangPicker()}
  <!-- 直播双轨语种方向：写设置并即时同步宿主；运行中切换会按新方向自动重启。 -->
  <span class="bi-lang" role="group" aria-label="直播双轨语种">
    <select
      class="bi-sel"
      aria-label="直播双轨源语种"
      value={$settings.translation.liveFrom}
      onchange={(e) => void changeLiveLang({ liveFrom: e.currentTarget.value as LiveSourceLang })}
    >
      {#each LIVE_FROM_OPTIONS as o (o.v)}<option value={o.v}>{o.label}</option>{/each}
    </select>
    <span class="bi-arrow" aria-hidden="true">→</span>
    <select
      class="bi-sel"
      aria-label="直播双轨目标语种"
      value={$settings.translation.liveTo}
      onchange={(e) => void changeLiveLang({ liveTo: e.currentTarget.value as LiveTargetLang })}
    >
      {#each LIVE_TO_OPTIONS as o (o.v)}<option value={o.v}>{o.label}</option>{/each}
    </select>
  </span>
{/snippet}

{#snippet actionBtn(a: ResolvedSlot)}
  {@const label = String((a.payload as { label?: unknown } | null)?.label ?? a.key)}
  {@const why = unavailableReason(a)}
  <button
    class="play focus-corner"
    class:main={actionId(a) === MAIN_ACTION}
    class:dim={!!why}
    disabled={!!why}
    onclick={() => runAction(a)}
    title={why ? `${label}（${why}）` : label}
    aria-label={label}
  >
    <ActionIcon action={actionId(a)} paused={snap?.paused ?? false} />
  </button>
{/snippet}

{#snippet relayPill()}
  <!-- 中继/直连的常驻 live 容器：桌面 .ppills 与手机 .pi-chips 共用这一段（两容器按断点互斥显示，
       任何宽度只有一枚进无障碍树）。空态只做视觉隐藏（.off），不能 display:none / aria-hidden——
       否则「没有 pill → 直连」这次变化不会被读屏播报。 -->
  <span class="p-relay" class:off={!relayOn && !relayDirect} role="status">
    {#if relayOn}
      <span class="v-pill relay on" title="FFmpeg 本地中继已生效"><i class="dot" aria-hidden="true"></i>中继</span>
      <span class="vh">中继已生效：直播先经本机 FFmpeg 转发。</span>
    {:else if relayDirect}
      <span class="v-pill relay" title={`本次中继未生效，已回退直连${relayReason ? `：${relayReason}` : ''}`}><i class="dot" aria-hidden="true"></i>直连</span>
      <span class="vh">中继未生效，本次已回退直连{relayReason ? `（${relayReason}）` : ''}。</span>
    {/if}
  </span>
{/snippet}

{#snippet livePill()}
  {#if liveNow}
    <span class="v-pill live" class:playing={livePlaying} title="直播：按文件类型/协议判定（m3u8 / flv / ts 或 rtsp / rtmp 流）">
      <i class="live-dot" aria-hidden="true"></i>直播
    </span>
  {/if}
{/snippet}

<div class="player" role="region" aria-label="播放页" class:pip={pipOn} class:chrome-hidden={chromeHidden} class:drawer-open={drawerOpen} oncontextmenu={onPlayerContextMenu}>
  <!-- 画中画置顶小窗专用顶条（仅 .player.pip 显示）：标题 + 还原；其余区块在画中画下隐藏。 -->
  <div class="pip-bar" role="group" aria-label="画中画">
    <span class="pip-title" title={title}>{title}</span>
    <button class="pip-restore focus-corner" onclick={() => void togglePip()} aria-label="退出画中画">还原</button>
  </div>
  <!-- 页头只留标题 + 关键状态 pill + ghost 按钮；贡献方、硬解、丢帧等诊断收进「说明」抽屉。
       全屏已移入控制条右翼（桌面），页头这一枚只在手机断点保留（控制行只留播放与进度）。
       关闭/全屏都是线性 SVG（不再用 ✕ ⤢ 这类依赖字体的字符）。 -->
  <header class="pbar">
    <button class="pback focus-corner" onclick={close} use:tip={{ text: '关闭播放', key: 'Esc', placement: 'bottom' }} aria-label="关闭播放">
      <UiIcon name="back" size={18} />
    </button>
    <div class="pmeta">
      <h3 class="ptitle" title={url || title}>{title}</h3>
    </div>
    <span class="ppills">
      {#if queue}<span class="v-pill" title="播放队列位置">队列 {queue.index + 1}/{queue.items.length}</span>{/if}
      {@render livePill()}
      {@render relayPill()}
      <span class="v-pill" class:ok={ready && !error} class:warn={!ready && !ended && !error} class:err={!!error}>{statusText}</span>
    </span>
    <button
      bind:this={drawerBtnEl}
      class="v-btn ghost sm pf focus-corner"
      class:on={drawerOpen}
      onclick={() => toggleDrawer()}
      aria-expanded={drawerOpen}
      use:tip={{ text: drawerOpen ? '收起媒体库（频道 / 本地文件 / 收藏 / 最近观看）' : '媒体库：频道 / 本地文件 / 收藏 / 最近观看', placement: 'bottom' }}
      aria-label="媒体库"
    >
      <svg class="pb-ico" viewBox="0 0 16 16" aria-hidden="true">
        <path d="M3 4.5h10" /><path d="M3 8h10" /><path d="M3 11.5h7" />
      </svg>
    </button>
    <button class="v-btn ghost sm pf pf-help focus-corner" onclick={() => openSheet('help')} aria-expanded={helpOpen} use:tip={{ text: '播放说明与诊断', placement: 'bottom' }}>说明</button>
    <button
      class="v-btn ghost sm pf pf-mobile focus-corner"
      onclick={() => toggleFullscreen()}
      use:tip={{ text: fullscreen ? '退出全屏' : '全屏', key: 'F', placement: 'bottom' }}
      aria-label="切换全屏"
    >
      <UiIcon name={fullscreen ? 'fullscreen-exit' : 'fullscreen'} />
      {fullscreen ? '退出全屏' : '全屏'}
    </button>
  </header>

  <div class="stage-wrap">
    <!-- 媒体抽屉：桌面停靠在视频左侧（stage 收缩并重报 player_area，画面不被遮挡）；
         窄屏改底部浮层，打开期间临时隐藏原生视频子窗（videoCovered 已并入手势/抽屉）。 -->
    {#if drawerOpen}
      <aside class="media-drawer" aria-label="媒体库" bind:this={drawerEl}>
        <div class="md-tabs" role="group" aria-label="媒体分类">
          {#each DRAWER_TABS as tab (tab.id)}
            <button
              class="md-tab focus-corner"
              class:on={drawerTab === tab.id}
              class:kb={panelZone === 'tabs' && drawerTab === tab.id}
              aria-pressed={drawerTab === tab.id}
              onclick={() => pickTab(tab.id)}
            >{tab.label}</button>
          {/each}
        </div>
        <div class="md-body" class:channels={drawerTab === 'channels'} role="region" aria-label={DRAWER_TABS.find((t) => t.id === drawerTab)?.label ?? '媒体'}>
          {#if drawerTab === 'channels'}
            {#if channelItems.length === 0}
              <p class="md-empty v-empty">还没有播放列表。到「播放列表」导入 m3u / 直播源后，频道会列在这里，点一条即可原地换台。</p>
            {:else}
              <input
                class="md-input md-filter md-ch-filter"
                bind:value={channelQuery}
                oninput={() => (listIdx = 0)}
                placeholder="搜索频道名称 / 分组…"
                aria-label="搜索频道"
              />
              <div class="md-ch">
                <div class="md-groups" role="listbox" aria-label="频道分组">
                  {#each groupList as g, gi (g.name ?? '__all__')}
                    <button
                      class="md-grp focus-corner"
                      class:on={drawerGroup === g.name}
                      class:kb={panelZone === 'groups' && groupIdx === gi}
                      role="option"
                      aria-selected={drawerGroup === g.name}
                      onclick={() => pickGroup(g.name)}
                      title={g.label}
                    >
                      <span class="md-grp-name">{g.label}</span>
                      <span class="md-grp-n num">{g.count}</span>
                    </button>
                  {/each}
                </div>
                <div class="md-ch-list">
                  {#if drawerChannels.length === 0}
                    <p class="md-empty v-empty">{channelQuery.trim() ? `没有匹配「${channelQuery.trim()}」的频道。` : '这个分组还没有频道。'}</p>
                  {:else}
                    <ul class="md-list">
                      {#each drawerChannels as it, i (it.url + '#' + i)}
                        <li class="md-fav">
                          <button
                            class="md-row focus-corner"
                            class:on={it.url === activeUrl}
                            class:kb={panelZone === 'list' && listIdx === i}
                            onclick={() => { panelZone = 'list'; drawerKeyMode = true; listIdx = i; void playFromDrawer({ url: it.url, title: it.title || it.url, watch: 'none', kind: it.kind }); }}
                            title={it.url}
                          >
                            <span class="md-num num">{it.index + 1}</span>
                            <span class="md-name">{it.title || it.url}</span>
                          </button>
                          <!-- 每行常显五角星：与「收藏」页签同源（favoritesStore），收藏/取消即时同步 -->
                          <button
                            class="md-star focus-corner"
                            class:on={favUrlSet.has(it.url)}
                            aria-pressed={favUrlSet.has(it.url)}
                            aria-label={`${favUrlSet.has(it.url) ? '取消收藏' : '收藏'} ${it.title || it.url}`}
                            title={favUrlSet.has(it.url) ? '取消收藏' : '收藏'}
                            onclick={() => { panelZone = 'list'; drawerKeyMode = true; listIdx = i; toggleFavorite(it.url, it.title || it.url); }}
                          >
                            <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M8 2.2 9.8 5.9 13.8 6.5 10.9 9.3 11.6 13.3 8 11.4 4.4 13.3 5.1 9.3 2.2 6.5 6.2 5.9z" /></svg>
                          </button>
                        </li>
                      {/each}
                    </ul>
                  {/if}
                </div>
              </div>
            {/if}
          {:else if drawerTab === 'local'}
            <form class="md-local" onsubmit={(e) => { e.preventDefault(); void scanLocalDir(); }}>
              <input
                class="md-input"
                bind:value={localDir}
                placeholder="本地文件或目录路径（如 D://Movies）"
                aria-label="本地文件或目录路径"
              />
              <button class="md-go focus-corner" type="submit" disabled={localBusy || !localDir.trim()}>{localBusy ? '扫描中…' : localItems.length > 0 ? '重新扫描' : '扫描'}</button>
            </form>
            {#if localItems.length > 1}
              <input
                class="md-input md-filter"
                bind:value={localQuery}
                oninput={() => (listIdx = 0)}
                placeholder="筛选文件名…"
                aria-label="筛选本地文件"
              />
            {/if}
            {#if localItems.length > 0}
              <p class="md-meta">共 {localItems.length} 个文件{#if localQuery.trim()} · 匹配 {localShown.length} 个{/if}</p>
            {/if}
            {#if localErr}<p class="md-err" role="alert">{localErr}</p>{/if}
            {#if localItems.length === 0}
              {#if !localBusy && !localErr}
                <p class="md-empty v-empty">填目录或单个文件后点「扫描」：支持视频 mp4/mkv/avi/ts 与音频 mp3/flac/wav 等，点条目直接替换当前播放。</p>
              {/if}
            {:else if localShown.length === 0}
              <p class="md-empty v-empty">没有匹配「{localQuery.trim()}」的本地文件。</p>
            {:else}
              <ul class="md-list md-local-list">
                {#each localShown as it, i (it.url + '#' + i)}
                  <li>
                    <button class="md-row focus-corner" class:on={it.url === activeUrl} class:kb={panelZone === 'list' && listIdx === i} onclick={() => { panelZone = 'list'; listIdx = i; void playFromDrawer(it); }} title={it.url}>
                      <span class="md-name">{it.title}</span>
                      {#if it.sub}<span class="md-sub">{it.sub}</span>{/if}
                    </button>
                  </li>
                {/each}
              </ul>
            {/if}
          {:else if drawerTab === 'favorites'}
            {#if activeUrl}
              <button
                class="md-fav-current focus-corner"
                class:on={isFavNow}
                aria-pressed={isFavNow}
                aria-label={isFavNow ? `已收藏当前播放，点击取消收藏：${title || activeUrl}` : `收藏当前播放：${title || activeUrl}`}
                type="button"
                onclick={() => toggleCurrentFavorite()}
                title={isFavNow ? '取消收藏当前播放（F2）' : `收藏当前播放：${title || activeUrl}（F2）`}
              >
                <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M8 2.2 9.8 5.9 13.8 6.5 10.9 9.3 11.6 13.3 8 11.4 4.4 13.3 5.1 9.3 2.2 6.5 6.2 5.9z" /></svg>
                <span class="md-fav-now">{isFavNow ? '已收藏当前' : '收藏当前播放'}</span>
                <span class="md-fav-title" aria-hidden="true">{title || activeUrl}</span>
              </button>
            {/if}
            <FavoritesBackupTools />
            {#if favItems.length === 0}
              <p class="md-empty v-empty">还没有收藏。播放时点上方「收藏当前播放」或按遥控器 F2；也可以在「播放列表」每条频道右侧点星标。</p>
            {:else}
              <div class="md-fav-bar">
                <input
                  class="md-input md-filter"
                  bind:value={favQuery}
                  oninput={() => (listIdx = 0)}
                  placeholder="搜索收藏标题或地址…"
                  aria-label="搜索收藏"
                />
                <button
                  class="md-clear focus-corner"
                  class:armed={clearFavArmed}
                  type="button"
                  aria-pressed={clearFavArmed}
                  aria-label={clearFavArmed ? '确认清空全部收藏' : '清空全部收藏（需再点一次确认）'}
                  onclick={() => void onClearFavorites()}
                  title={clearFavArmed ? '再点一次清空全部收藏' : '清空全部收藏'}
                >{clearFavArmed ? '确认清空？' : '清空收藏'}</button>
              </div>
              <p class="md-meta">已收藏 {favItems.length} 条{#if favQuery.trim()} · 匹配 {favShown.length} 条{/if}</p>
              {#if favShown.length === 0}
                <p class="md-empty v-empty">没有匹配「{favQuery.trim()}」的收藏，换个关键词或清空搜索。</p>
              {:else}
                <ul class="md-list">
                  {#each favShown as f, i (f.url)}
                    <li class="md-fav">
                      <button class="md-row focus-corner" class:on={f.url === activeUrl} class:kb={panelZone === 'list' && listIdx === i} onclick={() => { panelZone = 'list'; listIdx = i; void playFromDrawer({ url: f.url, title: f.title }); }} title={f.url}>
                        <span class="md-name">{f.title}</span>
                      </button>
                      <button class="md-x focus-corner" onclick={() => removeFavorite(f.url)} aria-label={`取消收藏 ${f.title}`} title="取消收藏">
                        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M4 4l8 8M12 4l-8 8" /></svg>
                      </button>
                    </li>
                  {/each}
                </ul>
              {/if}
            {/if}
          {:else}
            {#if watchItems.length === 0}
              <p class="md-empty v-empty">还没有观看记录。点播 / 本地视频播放后才会记入（直播频道不写观看记录）。</p>
            {:else}
              <div class="md-recent-head">
                <p class="md-meta">共 {watchItems.length} 条 · 点条目从上次位置续播</p>
                <button
                  class="md-clear focus-corner"
                  class:armed={clearRecentArmed}
                  type="button"
                  onclick={() => void onClearRecent()}
                  title={clearRecentArmed ? '再点一次清空全部观看记录' : '清空全部观看记录'}
                >{clearRecentArmed ? '确认清空？' : '清空记录'}</button>
              </div>
              <ul class="md-list">
                {#each watchItems as w, i (w.url + '#' + i)}
                  <li class="md-fav">
                    <button
                      class="md-row focus-corner"
                      class:on={w.url === activeUrl}
                      class:kb={panelZone === 'list' && listIdx === i}
                      onclick={() => { panelZone = 'list'; listIdx = i; void playFromDrawer({ url: w.url, title: w.title || w.url, startMs: resumeMs(w), watch: 'vod' }); }}
                      title={w.url}
                    >
                      <span class="md-name">{w.title || w.url}</span>
                      {#if w.durationMs > 0}<span class="md-sub num">{formatDuration(w.positionMs)} / {formatDuration(w.durationMs)}</span>{/if}
                      {#if w.durationMs > 0}
                        <span class="md-prog-track" aria-hidden="true">
                          <i style="width:{Math.min(100, Math.max(0, Math.round((w.positionMs / Math.max(1, w.durationMs)) * 100)))}%"></i>
                        </span>
                      {/if}
                    </button>
                    <button class="md-x focus-corner" onclick={() => void removeWatchItem(w.id)} aria-label={`删除观看记录 ${w.title || w.url}`} title="删除记录">
                      <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M4 4l8 8M12 4l-8 8" /></svg>
                    </button>
                  </li>
                {/each}
              </ul>
            {/if}
          {/if}
        </div>
      </aside>
    {/if}

    <!-- 这块矩形就是原生视频窗口的位置；它上面的「载入中」在 mpv 出帧后会被盖住，
         这正是我们想要的：画面到了就是画面，没到就是黑场 + 状态栏文字。 -->
    <div class="stage" bind:this={stageEl}>
      {#if !ready}
        <div class="placeholder">
          {#if recovering}
            <span class="spin" aria-hidden="true"></span>
            <span>{recoveryText}</span>
          {:else if ended}
            <span>{error ? '无法播放' : '播放结束'}</span>
          {:else}
            <span class="spin" aria-hidden="true"></span>
            <span>载入中…</span>
          {/if}
          <small>{activeUrl || url}</small>
        </div>
      {/if}
    </div>
  </div>

  <!-- 状态 banner 固定槽位（D11 三族分层）：插在视频区与控制条之间，原生视频子窗口
       盖不到、按钮可点。C 族瞬时 OSD 也放进这个槽（右侧），垂直上与控制条 64px 零重叠，
       水平上 banner 在左、OSD 在右；不再依赖视口 bottom，全屏/断点自动适配。
       D16：set_hit_regions 已由壳应用（Windows 窗口 region / Linux WebKit input shape），
       但视频区是原生子窗口、DOM 覆盖层不可见；交互元素仍只能落在 A 族可见区，不覆盖 .stage。 -->
  <div class="banner-slot" class:on={slotActive}>
    {#if playerBanner}
      <p class="banner v-banner {playerBanner.kind}" role={playerBanner.live}>{playerBanner.text}</p>
    {/if}
    {#if aiSummary}
      <p class="banner v-banner ai-sum" role="status" title="AI 摘要：由直播定稿译文自动生成（只读，不写回字幕）">AI 摘要 · {aiSummary}</p>
    {/if}
    {#if streamInfoOpen}
      <p class="banner v-banner stream-info" role="status">{streamText}</p>
    {/if}
    {#if aiBarOpen}
      <div class="banner v-banner ai-bar" role="group" aria-label="AI 字幕与翻译">
        <button
          class="bi-btn focus-corner"
          class:on={bilingual.on}
          class:err={!!bilingualErr}
          onclick={() => void toggleBilingual()}
          aria-pressed={bilingual.on}
          aria-label="实时双语字幕"
          disabled={bilingualBusy}
          aria-busy={bilingualBusy}
          title={bilingualTitle}
        >{@render aiIco('bilingual')}{bilingualLabel}</button>
        <button class="bi-btn focus-corner" aria-label="音频转译" onclick={() => openSheet('asr')} title="音频转译：本地 ASR 识别并翻译音频文件">{@render aiIco('asr')}转译</button>
        <button
          class="bi-btn focus-corner"
          class:on={liveDual.on}
          class:err={!!liveDualErr}
          onclick={() => void toggleLiveDual()}
          aria-pressed={liveDual.on}
          aria-label="直播双轨"
          disabled={liveDualBusy}
          aria-busy={liveDualBusy}
          title={liveDualErr || (liveDual.on ? `直播双轨运行中（${liveFromShown} → ${liveToLabel}，已译 ${liveDual.translated} 句）：原文即时上屏、译文攒批 4 句 / 800ms 回填` : `开启直播双轨：原文轨恒真 + 译文轨增量翻译（${liveFromLabel} → ${liveToLabel}）`)}
        >{@render aiIco('dual')}双轨</button>
        {@render liveLangPicker()}
        <button
          class="bi-btn focus-corner"
          class:on={liveAsr.on}
          class:err={!!liveAsrErr}
          onclick={() => void toggleLiveAsr()}
          aria-pressed={liveAsr.on}
          aria-label="语音识别流"
          disabled={liveAsrBusy}
          aria-busy={liveAsrBusy}
          title={liveAsrErr || (liveAsr.on ? `语音识别流运行中（已定稿 ${liveAsr.finals} 句）：批 SRT 粗筛 + mask-k 草稿 + 段尾确认窗` : '开启实时语音识别流：需先开启直播双轨，无字幕语音转文字')}
        >{@render aiIco('stream')}识别</button>
        <button
          class="bi-btn focus-corner"
          class:on={liveVoice.on}
          class:err={!!liveVoiceErr}
          onclick={() => void toggleLiveVoice()}
          aria-pressed={liveVoice.on}
          aria-label="声音翻译"
          disabled={liveVoiceBusy}
          aria-busy={liveVoiceBusy}
          title={liveVoiceErr || (liveVoice.on ? `声音翻译运行中（已念 ${liveVoice.spoken} 句）：只念定稿译文，原声 ducking 25%` : '开启声音翻译：定稿才 TTS + ducking 原声，需先开启直播双轨与语音朗读插件')}
        >{@render aiIco('voice')}配音</button>
      </div>
    {/if}
    <RemoteOsd overPlayer />
  </div>

  <div
    class="controls"
    class:no-seek={liveNow}
    bind:this={controlsEl}
    onfocusout={(e) => {
      const to = e.relatedTarget;
      if (!(to instanceof Node) || !controlsEl?.contains(to)) controlsFocus = false;
    }}
  >
    <!-- 调台 OSD：电视盒子式浮层，**压在控制条内部**（与控制条同高、不参与网格布局）。
         以前它占用 banner-slot 的行高：换台瞬间视频区被压小、2.8s 后又长回去，
         原生 mpv 子窗口跟着缩/放两次，看起来就是「换台抖动」。 -->
    <div class="ch-osd-layer">
      {#if channelBanner}
        <!-- 每次调台都是新对象：key 让文案与底部倒计时细条一起重建重跑（同一台连按也重新计时）。 -->
        {#key channelBanner}
          <div class="banner v-banner ch-osd" style="--ch-ms: {CHANNEL_BANNER_MS}ms" role="status" aria-live="polite" aria-label="调台信息">
            <span class="ch-clock num" aria-hidden="true">{channelBanner.time}</span>
            <div class="ch-now">
              <span class="ch-num num">{channelBanner.ch}/{channelBanner.total}</span>
              <span class="ch-title">{channelBanner.title}</span>
              {#if channelBanner.line}
                <span class="ch-line" title="同一频道有多条线路：前几条起播失败时自动换到了这一条">备线 {channelBanner.line.tried}/{channelBanner.line.total}</span>
              {/if}
            </div>
          </div>
        {/key}
      {/if}
    </div>
    <!-- 上排：当前时间 + 全宽进度条 + 总时长（进度条不再和按钮抢横向空间）。
         直播没有时长与可定位进度，整行不渲染（不再挂 00:00 — 00:00 的假进度），
         下排三区在 .no-seek 下单行垂直居中。 -->
    {#if !liveNow}
    <div class="seek-row">
      <span class="time num">{formatDuration(position)}</span>
      <!-- 进度条自己画，不用原生 range：WebKitGTK 上宽 range 的轨道不绘制（窄的音量条反而正常），
           实测过「占着位置但整条看不见」，还查不出原因。自绘轨道 + 已播放填充 + 滑块，
           三样都是普通 div，任何引擎、任何主题都一致。 -->
      <div
        class="seek"
        role="slider"
        tabindex="0"
        aria-label="播放进度"
        aria-valuemin={0}
        aria-valuemax={duration || 0}
        aria-valuenow={Math.round(position)}
        aria-valuetext={`${formatDuration(position)} / ${formatDuration(duration)}`}
        bind:this={seekEl}
        onpointerdown={onSeekDown}
        onpointermove={onSeekMove}
        onpointerup={onSeekUp}
        onpointercancel={onSeekUp}
        onpointerleave={() => { if (!dragging) seekHoverPct = null; }}
        onkeydown={onSeekKey}
      >
        <div class="seek-track"><div class="seek-fill" style="width:{seekPct}%"></div></div>
        <div class="seek-thumb" style="left:{seekPct}%"></div>
        {#if seekHoverPct !== null && seekHoverText}
          <span class="seek-tip num" style="left:{seekHoverPct}%" aria-hidden="true">{seekHoverText}</span>
        {/if}
      </div>
      <span class="time num dim">{formatDuration(duration)}</span>
    </div>
    {/if}

    <!-- 下排三区（左右等宽 1fr 保证主键严格居中），按钮按「离主键近 = 高频传输」由内向外排：
         左翼（由外到内）= 音轨 / 字幕（媒体选择）→ 静音 / 竖向音量（声音）→ 上一个 / 后退 10s（传输）；
         中间 = 播放 / 暂停（唯一强调色主键）；
         右翼（由内到外）= 快进 10s / 下一个（传输）→ 画中画 / 倍速 / 流信息（播放工具）→ AI 工具条开关 → 全屏。
         两侧传输键紧贴主键成连续一簇：上一个 / 后退 10s / 播放 / 快进 10s / 下一个；
         五个 AI 功能收进单个 AI 键：点开在 banner 槽展开工具条（原生视频子窗盖不到）。 -->
    <div class="side left" role="group" aria-label="播放基础控制">
      <!-- 音轨 / 字幕统一用自绘 listbox：原生 select 在深色主题下是白块，
           且无法做 roving tabindex、选中 ✓ 与「仅一条音轨」空态。后端命令契约不变。 -->
      <TrackSelect kind="audio" tracks={audioTracks} onSelect={onTrackSelect} onPanelToggle={(open) => setTrackPanel('audio', open)} />
      <TrackSelect kind="sub" tracks={subTracks} includeOff onSelect={onTrackSelect} onPanelToggle={(open) => setTrackPanel('sub', open)} />
      <button class="icon small mute focus-corner" onclick={() => { yieldVoiceDuck(); void send('mute', { value: !muted }); }} use:tip={{ text: muted ? '取消静音' : '静音', placement: 'top' }} aria-label="静音">
        <UiIcon name={muted ? 'volume-mute' : 'volume'} />
      </button>
      <input
        class="vol"
        type="range"
        min="0"
        max="100"
        step="1"
        value={volumeShown}
        style="--vol:{Math.max(0, Math.min(100, Number(volumeShown) || 0))}%"
        aria-label="音量"
        oninput={onVolumeInput}
      />
      {#each leftActions as a (a.key)}
        {@render actionBtn(a)}
      {/each}
    </div>

    <div class="center-act">
      {#if mainAction}
        {@render actionBtn(mainAction)}
      {:else}
        <!-- 插槽解析失败时回落到内置播放键：插件层出问题不该让人连播不了。 -->
        <button class="play focus-corner" onclick={() => void togglePlay()} aria-label={snap?.paused ? '播放' : '暂停'}>
          <ActionIcon action={MAIN_ACTION} paused={snap?.paused ?? false} />
        </button>
      {/if}
    </div>

    <div class="side right" role="group" aria-label="播放与翻译工具">
      {#each rightActions as a (a.key)}
        {@render actionBtn(a)}
      {/each}
      <button
        class="ct-btn focus-corner"
        class:on={pipOn}
        onclick={() => void togglePip()}
        disabled={pipBusy}
        aria-pressed={pipOn}
        aria-label="画中画"
        title={pipOn ? '退出画中画置顶小窗' : '画中画：缩成置顶小窗（标题条 + 画面）'}
      >
        <svg class="ct-ico" viewBox="0 0 16 16" aria-hidden="true">
          <rect x="2" y="3" width="12" height="10" rx="2" />
          <rect x="8.4" y="8" width="4.6" height="3.4" rx="0.8" fill="currentColor" stroke="none" />
        </svg>
      </button>
      <button
        class="ct-btn focus-corner"
        onclick={() => void cycleSpeed()}
        disabled={speedBusy}
        aria-label="倍速"
        title="倍速：0.5× / 0.75× / 1× / 1.25× / 1.5× / 2× 循环"
      >
        <svg class="ct-ico" viewBox="0 0 16 16" aria-hidden="true">
          <path d="M2.8 11.2a5.6 5.6 0 1 1 10.4 0" />
          <path d="M8 10.6 10.9 6.3" />
        </svg>
        <span class="num">{speedLabel}</span>
      </button>
      <button
        class="ct-btn focus-corner"
        class:on={streamInfoOpen}
        onclick={() => (streamInfoOpen = !streamInfoOpen)}
        aria-pressed={streamInfoOpen}
        aria-label="流信息"
        title="流信息：分辨率 / 帧率 / 编解码 / 硬解 / 丢帧 / 缓存"
      >
        <svg class="ct-ico" viewBox="0 0 16 16" aria-hidden="true">
          <circle cx="8" cy="8" r="5.8" />
          <path d="M8 7.3v3.7" />
          <circle cx="8" cy="5" r="0.7" fill="currentColor" stroke="none" />
        </svg>
      </button>
      <button
        class="ct-btn focus-corner"
        class:on={aiAnyOn || aiBarOpen}
        class:err={aiAnyErr}
        onclick={() => (aiBarOpen = !aiBarOpen)}
        aria-expanded={aiBarOpen}
        aria-label="AI 字幕与翻译"
        title="AI 字幕与翻译：双语字幕 / 音频转译 / 直播双轨 / 语音识别流 / 声音翻译"
      >
        <svg class="ct-ico" viewBox="0 0 16 16" aria-hidden="true">
          <path d="M8 2.2 9.3 6.1 13.2 7.4 9.3 8.7 8 12.6 6.7 8.7 2.8 7.4 6.7 6.1z" />
        </svg>{#if aiAnyOn}<i class="ai-dot" aria-hidden="true"></i>{/if}
      </button>
      <button
        class="icon small focus-corner"
        onclick={() => toggleFullscreen()}
        aria-label="切换全屏"
        title={fullscreen ? '退出全屏（F）' : '全屏（F）'}
      >
        <UiIcon name={fullscreen ? 'fullscreen-exit' : 'fullscreen'} />
      </button>
    </div>
  </div>

  <!-- 手机：16:9 播放区下方的「在播什么 / 轨道 / 手势」。
       桌面与平板 display:none——不占网格行，否则会把控制条挤到第 4 行去（上面踩过的坑）。 -->
  <section class="pinfo" aria-label="播放详情">
    <div class="pi-head">
      <div class="pi-text">
        <span class="pi-title">{title}</span>
        <span class="pi-chips">
          {@render livePill()}
          <span class="v-pill" class:ok={ready && !error} class:warn={!ready && !ended && !error} class:err={!!error}>{statusText}</span>
          {#if hwdecOn}<span class="v-pill" title={`硬件解码：${snap?.hwdec}`}>硬解 开启</span>{/if}
          {@render relayPill()}
        </span>
      </div>
      <!-- 浮钮 52 圆形·仅语音（§669）：不压在视频区上，原生视频子窗口永远盖在网页层之上 -->
      <button class="vfab focus-corner" onclick={() => openSheet('voice')} aria-label="语音指令" title="语音指令"><UiIcon name="mic" size={22} /></button>
    </div>

    <p class="pi-url">{url || '—'}</p>
    {#if relayDirect}
      <p class="pi-relay-fallback">本次未走中继，已直连{relayReason ? `（${relayReason}）` : ''}</p>
    {/if}

    <div class="pi-tracks">
      <TrackSelect kind="audio" tracks={audioTracks} onSelect={onTrackSelect} onPanelToggle={(open) => setTrackPanel('audio', open)} />
      <TrackSelect kind="sub" tracks={subTracks} includeOff onSelect={onTrackSelect} onPanelToggle={(open) => setTrackPanel('sub', open)} />
      <button
        class="bi-btn focus-corner"
        class:on={bilingual.on}
        class:err={!!bilingualErr}
        onclick={() => void toggleBilingual()}
        aria-pressed={bilingual.on}
        aria-label="实时双语字幕"
        title={bilingualTitle}
      >{@render aiIco('bilingual')}{bilingualLabel}</button>
      <button class="bi-btn focus-corner" aria-label="音频转译" onclick={() => openSheet('asr')} title="音频转译：本地 ASR 识别并翻译音频文件">{@render aiIco('asr')}转译</button>
      <button
        class="bi-btn focus-corner"
        class:on={liveDual.on}
        class:err={!!liveDualErr}
        onclick={() => void toggleLiveDual()}
        aria-pressed={liveDual.on}
        aria-label="直播双轨"
        disabled={liveDualBusy}
        aria-busy={liveDualBusy}
        title={liveDualErr || (liveDual.on ? `直播双轨运行中（${liveFromShown} → ${liveToLabel}，已译 ${liveDual.translated} 句）：原文即时上屏、译文攒批 4 句 / 800ms 回填` : `开启直播双轨：原文轨恒真 + 译文轨增量翻译（${liveFromLabel} → ${liveToLabel}）`)}
      >{@render aiIco('dual')}双轨</button>
      {@render liveLangPicker()}
      <button
        class="bi-btn focus-corner"
        class:on={liveAsr.on}
        class:err={!!liveAsrErr}
        onclick={() => void toggleLiveAsr()}
        aria-pressed={liveAsr.on}
        aria-label="语音识别流"
        disabled={liveAsrBusy}
        aria-busy={liveAsrBusy}
        title={liveAsrErr || (liveAsr.on ? `语音识别流运行中（已定稿 ${liveAsr.finals} 句）` : '开启实时语音识别流：需先开启直播双轨')}
      >{@render aiIco('stream')}识别</button>
      <button
        class="bi-btn focus-corner"
        class:on={liveVoice.on}
        class:err={!!liveVoiceErr}
        onclick={() => void toggleLiveVoice()}
        aria-pressed={liveVoice.on}
        aria-label="声音翻译"
        disabled={liveVoiceBusy}
        aria-busy={liveVoiceBusy}
        title={liveVoiceErr || (liveVoice.on ? `声音翻译运行中（已念 ${liveVoice.spoken} 句），原声 ducking 25%` : '开启声音翻译：定稿才 TTS + ducking 原声，需先开启直播双轨')}
      >{@render aiIco('voice')}配音</button>
    </div>

    <details class="pi-more">
      <summary>播放信息与手势</summary>
      <!-- 取引擎快照里的真值，不写死：没快照就显示「未上报」 -->
      <dl class="pi-stats">
        <div><dt>引擎</dt><dd>{snap?.vo ?? '未上报'}</dd></div>
        <div><dt>硬解</dt><dd>{snap?.hwdec ?? '软解'}</dd></div>
        <div><dt>丢帧</dt><dd>{snap?.dropped ?? 0}</dd></div>
        <div><dt>轨道</dt><dd>{audioTracks.length} 音 / {subTracks.length} 字</dd></div>
      </dl>

      <p class="pi-gesture">左右滑切台 · 上下滑音量/亮度 · 双击暂停 · 长按 2×</p>
      <p class="pi-note">控制行 64 只留播放与进度：倍速与音量交给手势。字幕距底 52px，原文 13 / 译文 11。</p>
    </details>
  </section>

  {#if voiceOpen}
    <!-- 语音插件不在内核里：这里如实报空，不给一个点了没反应的麦克风 -->
    <div class="vscrim" role="presentation" onclick={() => (voiceOpen = false)}></div>
    <div class="vsheet" role="dialog" aria-modal="true" aria-label="语音指令" use:modalFocus>
      <span class="vsheet-title">语音指令</span>
      <p class="vsheet-body">语音插件未装载。装上之后长按浮钮说话，指令按 §7A.8 的动作语义下发，不另立一套口令。</p>
      <button class="vsheet-btn focus-corner" onclick={() => (voiceOpen = false)}>知道了</button>
    </div>
  {/if}

  {#if asrOpen}
    <div class="vscrim" role="presentation" onclick={() => (asrOpen = false)}></div>
    <div class="vsheet asr-sheet" role="dialog" aria-modal="true" aria-label="音频转译" use:modalFocus>
      <span class="vsheet-title">音频转译（ASR → 翻译）</span>
      <p class="vsheet-body">填本机音频绝对路径，走本地 SenseVoice 识别 + 已配置的翻译后端；识别/翻译未配置或失败时如实标「降级」并保留原文，不伪造译文。</p>
      <input class="asr-input" bind:value={asrPath} placeholder="音频绝对路径，如 D:\FunASR\sample-zh.wav" aria-label="音频绝对路径" />
      <input class="asr-input" bind:value={asrTo} placeholder="目标语种（留空自动反向，如 en / zh）" aria-label="目标语种" />
      <div class="asr-actions">
        <button class="vsheet-btn focus-corner" onclick={() => void runAsrTranslate()} disabled={asrBusy || !asrPath.trim()}>{asrBusy ? '识别中…' : '识别并翻译'}</button>
        <button class="vsheet-btn focus-corner asr-close" onclick={() => (asrOpen = false)}>关闭</button>
      </div>
      {#if asrErr}<p class="asr-err">{asrErr}</p>{/if}
      {#if asrResult}
        <p class="asr-meta">引擎 {asrResult.engine} · {asrResult.language} → {asrResult.to} · {asrResult.segments.length} 段{#if asrResult.degraded} · <span class="asr-warn">降级（保留原文）{asrResult.degradedReason ? `：${asrResult.degradedReason}` : ''}</span>{/if}</p>
        <div class="asr-segs">
          {#each asrResult.segments as seg (seg.seq)}
            <div class="asr-seg">
              <span class="asr-time">{fmtMs(seg.startMs)}–{fmtMs(seg.endMs)}{#if seg.cached} · 缓存{/if}</span>
              <span class="asr-src">{seg.text}</span>
              <span class="asr-zh">{seg.translated}</span>
            </div>
          {/each}
        </div>
      {/if}
    </div>
  {/if}

  {#if helpOpen}
    <div class="vscrim" role="presentation" onclick={() => (helpOpen = false)}></div>
    <div class="vsheet help-sheet" role="dialog" aria-modal="true" aria-label="播放说明" use:modalFocus>
      <span class="vsheet-title">播放说明</span>
      <p class="vsheet-body">页头只留标题与关键状态；中继、硬解、丢帧等诊断按需在这里查看。</p>
      <dl class="help-kv">
        <dt>状态</dt><dd>「中继 / 直连」表示本次是否走本机 FFmpeg 转发；「播放中 / 已暂停 / 恢复中 / 载入中 / 出错 / 已结束」来自播放器实时事件。</dd>
        <dt>播放信息</dt><dd>引擎 {snap?.vo ?? '未上报'} · {hwdecOn ? '硬解 开启' : '软解'} · 丢帧 {snap?.dropped ?? 0} · {audioTracks.length} 音 / {subTracks.length} 字 · 视图贡献方 {contributor}</dd>
        <dt>快捷键</dt><dd>空格 / K 播放暂停 · ←/→ 快退快进 5 秒 · J/L 10 秒 · , / . 1 秒 · PgUp/PgDn 30 秒 · Home/End 回到开头 / 跳到结尾 · ↑/↓ 音量 ±5 · M 静音 · [ / ] 减速加速 · A 音轨 · C 字幕轨 · I 流信息 · P 画中画 · F 全屏 · F1 媒体库 · Alt+1…4 媒体库分类（频道 / 本地文件 / 收藏 / 最近观看） · F2 收藏 · F3 AI 工具条 · F4 全屏 · Esc 关抽屉 / 退全屏 / 关播放。</dd>
        <dt>遥控器</dt><dd>画面：←/→ 快退快进 · ↑/↓ 音量 · OK 进控制条。控制条：←/→ 逐个换按钮（首尾绕回；停在进度条上时 ←/→ 是快退快进）· OK 执行 · ↑/↓/返回 回到画面（焦点在控制条时不会自动隐藏）。顶栏按 ↓ 也能进控制条；F1 打开媒体库，返回/Esc 逐层退出。</dd>
        <dt>鼠标（桌面）</dt><dd>视频区单击播放 / 暂停（先等 300ms 判定，不算双击才生效）· 双击全屏切换 · 滚轮音量 ±5% · 右键播放器菜单。</dd>
        <dt>鼠标靠左缘</dt><dd>停在最左侧约 0.2 秒才滑出媒体库（画面右移缩小、控制条让位，不断播不改进度）；鼠标移开面板右侧即自动收起。按钮 / F1 打开的是固定面板，只有再按 F1、Esc 或点「媒体库」才收起；悬停预览时播放器快捷键照旧可用。</dd>
        <dt>手机手势</dt><dd>左右滑切台 · 上下滑音量/亮度 · 双击暂停 · 长按 2×。</dd>
        <dt>字幕与翻译</dt><dd>控制条可切音轨与字幕，并按需开启双语字幕、音频转译、直播双轨、语音识别流与声音翻译；云端 AI 关闭时仅使用本地模型与回环。</dd>
      </dl>
      <button class="vsheet-btn focus-corner" onclick={() => (helpOpen = false)}>知道了</button>
    </div>
  {/if}
</div>

<style>
  /* 颜色全部走 shell.css 语义令牌；字号只用 11/12/14/18；圆角只用 6/8/12。 */
  .player {
    position: relative;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    /* 固定 4 行：顶栏 / 视频区 / banner 槽（始终存在的元素，空时 0 高） / 控制条。
       以前 banner 是条件节点，子元素个数一变 grid 会把控制条挤进 `1fr` 行跑到画面中间；
       现在槽位元素常驻，条件只在其内部渲染，行数与列位不再随状态变化。 */
    grid-template-rows: 56px minmax(0, 1fr) auto 68px;
    height: 100vh;
    background: var(--bg-app);
    color: var(--text-1);
  }

  /* 页头：标题 + 关键状态 pill + ghost 按钮，纵向压在 56px 里，不加 vhead 的 margin-bottom。 */
  .pbar {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 0 14px;
    background: var(--bg-base);
    border-bottom: 1px solid var(--divider);
  }
  .pback {
    width: 34px;
    height: 34px;
    flex: 0 0 auto;
    display: grid;
    place-items: center;
    border: 1px solid var(--btn-border);
    border-radius: 8px;
    background: var(--btn-bg);
    color: var(--text-1);
    cursor: pointer;
  }
  .pback:hover { border-color: var(--accent); }
  .pmeta { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
  .ptitle {
    margin: 0;
    max-width: 44vw;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--fs-15);
    font-weight: 600;
    line-height: 1.2;
  }
  /* 状态 pill 靠右聚成一组，全屏按钮独占最右（不再在控制条里重复一份）。 */
  .ppills {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
    margin-left: auto;
    min-width: 0;
  }
  .pf { flex: 0 0 auto; min-height: 32px; }
  /* 全屏桌面已移到控制条右翼；页头这枚只在手机断点显示（见下 @media）。 */
  .pf-mobile { display: none; }

  /* 中继 / 直连：中性描边 pill + 6px 语义圆点（绿色只留给「播放中」这一处健康信号）。
     常驻 live 容器 .p-relay 空态绝对定位成 1×1 视隐，不占 .ppills 的 flex gap。 */
  .p-relay { display: inline-flex; align-items: center; }
  .p-relay.off {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    pointer-events: none;
  }
  .p-relay .v-pill { gap: 6px; }
  .p-relay .dot { width: 6px; height: 6px; border-radius: 50%; background: var(--text-3); flex: none; }
  .p-relay .v-pill.on .dot { background: var(--success); }

  .icon {
    width: 34px;
    height: 34px;
    display: grid;
    place-items: center;
    border: 1px solid var(--btn-border);
    border-radius: 8px;
    background: var(--btn-bg);
    color: var(--text-1);
    font-size: var(--fs-14);
    cursor: pointer;
  }
  .icon.small { width: 30px; height: 30px; font-size: var(--fs-12); }
  .icon:hover { border-color: var(--accent); }

  /* 实时双语字幕开关：与字幕下拉同排；开=强调色实底，降级/错误=危险色描边。 */
  /* 右侧紧凑功能键（画中画 / 倍速 / 流信息 / AI / 全屏）：与圆键同高 30px 的胶囊，
     短标签 + 完整 aria-label/title；开态只换实底不换文字（宽度稳定，不挤进度条）。 */
  .ct-btn {
    flex: 0 0 auto;
    height: 30px;
    min-width: 30px;
    padding: 0 8px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 4px;
    border: 1px solid var(--divider);
    border-radius: 999px;
    background: var(--btn-bg);
    color: var(--text-2);
    font: inherit;
    font-size: var(--fs-11);
    white-space: nowrap;
    cursor: pointer;
  }
  .ct-btn:hover { border-color: var(--accent); color: var(--text-1); }
  .ct-btn.on { border-color: var(--accent); background: var(--accent); color: var(--text-on-accent); }
  .ct-btn.on:hover { background: var(--accent-hover); color: var(--text-on-accent); }
  .ct-btn.err { border-color: var(--err-fg); color: var(--err-fg); }
  .ct-btn:disabled { opacity: 0.55; cursor: not-allowed; }
  .ai-dot { width: 6px; height: 6px; border-radius: 50%; background: currentColor; flex: none; }
  .ct-ico {
    width: 14px;
    height: 14px;
    display: block;
    flex: none;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.5;
    stroke-linecap: round;
    stroke-linejoin: round;
  }

  /* AI 工具条（5 键：双语字幕 / 转译 / 双轨 / 识别 / 配音）：挂在 banner 槽里，
     原生视频子窗盖不到；开态只换实底不换文字。 */
  .banner-slot .banner.ai-bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    padding: 6px 8px;
  }
  .bi-btn {
    flex: 0 0 auto;
    height: 30px;
    min-width: 36px;
    padding: 0 8px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 4px;
    border: 1px solid var(--divider);
    border-radius: 999px;
    background: var(--btn-bg);
    color: var(--text-2);
    font: inherit;
    font-size: var(--fs-11);
    white-space: nowrap;
    cursor: pointer;
  }
  .bi-btn:hover { border-color: var(--accent); color: var(--text-1); }
  .bi-btn.on { border-color: var(--accent); background: var(--accent); color: var(--text-on-accent); }
  .bi-btn.on:hover { background: var(--accent-hover); color: var(--text-on-accent); }
  .bi-btn.err { border-color: var(--err-fg); color: var(--err-fg); }
  .bi-btn:disabled { opacity: 0.55; cursor: not-allowed; }
  /* 双轨语种方向：与 .bi-btn 同高同圆角，原生下拉显式 appearance:none 才吃主题色。 */
  .bi-lang { display: inline-flex; align-items: center; gap: 4px; }
  .bi-sel {
    height: 30px;
    padding: 0 22px 0 8px;
    border: 1px solid var(--divider);
    border-radius: 999px;
    background-color: var(--btn-bg);
    color: var(--text-2);
    font: inherit;
    font-size: var(--fs-11);
    -webkit-appearance: none;
    appearance: none;
    background-image: linear-gradient(45deg, transparent 50%, currentColor 50%), linear-gradient(135deg, currentColor 50%, transparent 50%);
    background-position: calc(100% - 11px) 12px, calc(100% - 7px) 12px;
    background-size: 4px 4px, 4px 4px;
    background-repeat: no-repeat;
    cursor: pointer;
    transition: border-color 140ms var(--ease), background-color 140ms var(--ease), color 140ms var(--ease);
  }
  .bi-sel:hover { border-color: var(--accent); color: var(--text-1); }
  .bi-sel:focus-visible { border-color: var(--accent); box-shadow: 0 0 0 3px var(--accent-soft); outline: none; }
  .bi-arrow { color: var(--text-3); font-size: var(--fs-11); }
  .bi-ico {
    width: 13px;
    height: 13px;
    display: block;
    flex: none;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.4;
    stroke-linecap: round;
    stroke-linejoin: round;
  }

  /* 状态条在视频区与控制条之间（.banner-slot）：原生视频子窗口盖不到、按钮可点。
     D11：相对定位 + 最小高度，作为 C 族 OSD 的定位锚；右侧留出 OSD 宽度 + 16 间隙。
     D17：最小高度与右侧让位都随 `--fs-k` 伸缩（OSD 限高：内边距 12 + 描边 2 + 行距 2 +
     主行 1.5×fs-14 + 副行 1.5×fs-11，再加底部 6px 定位偏移 = 22 + 两行行高），
     120%/150% 字号放大时槽跟着长高，OSD 不会被挤出槽顶压到视频子窗。 */
  /* 无任何横幅/OSD 时高度塌为 0，把纵向空间全让给视频；有横幅或 OSD 出现才占行高。 */
  .banner-slot {
    position: relative;
    min-height: 0;
    background: var(--bg-base);
  }
  /* 媒体抽屉停靠左侧 300px 时，调台横幅 / AI 状态条仍以「视频区」居中，不偏向抽屉（窄屏抽屉是底部浮层，不偏移）。 */
  @media (min-width: 768px) {
    .player.drawer-open .banner-slot { padding-left: 300px; box-sizing: border-box; }
  }
  .banner-slot.on,
  .banner-slot:has(.osd) {
    min-height: calc(22px + 1.5 * var(--fs-14) + 1.5 * var(--fs-11));
  }
  .banner-slot .banner {
    margin: 0 calc(16px + 320px * var(--fs-k)) 8px 12px;
    padding: 7px 10px;
    border-radius: 8px;
    font-size: var(--fs-11);
    overflow-wrap: anywhere;
  }
  /* AI 摘要条：沿用 banner 槽位但弱化为中性卡片 + 左侧强调描边（只读派生，不是告警）。 */
  .banner-slot .banner.ai-sum {
    color: var(--text-1);
    border-left: 2px solid var(--accent);
  }
  /* 电视盒子式调台横幅：压在控制条内部的居中浮层（当前频道 / 下一个频道）。
     它与控制条同高、绝对定位，不参与 grid 行高——换台不再改变视频区矩形，
     原生 mpv 子窗口也就不再跟着缩/放（这是「换台抖动」的根因）。
     浮层本身 pointer-events:none，控制键仍可点。 */
  .ch-osd-layer {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    pointer-events: none;
    z-index: 4;
  }
  .ch-osd-layer .banner.ch-osd {
    position: relative;
    width: fit-content;
    max-width: min(520px, calc(100% - 24px));
    margin: 0 12px;
    padding: 8px 14px 10px;
    /* 与遥控 OSD 同一套表面规格：语义底/描边 + 左侧 3px 等级色条 + 主题分档阴影。
       以前这里写 --divider + --surface-1，浅色主题下描边几乎看不见，和右下角 OSD 像两套东西。 */
    border: 1px solid var(--osd-border);
    border-left: 3px solid var(--accent);
    border-radius: var(--osd-radius);
    background: var(--osd-bg);
    color: var(--text-1);
    font-size: var(--fs-11);
    overflow: hidden;
    overflow-wrap: anywhere;
    text-align: center;
    box-shadow: var(--osd-shadow);
    animation: fh-pv-rise 160ms var(--ease);
  }
  /* 与遥控 OSD 同一套倒计时细条：底部 2px 按 --ch-ms 线性走完，收起前给出剩余时间。
     时长由模板注入的 CHANNEL_BANNER_MS 决定，换台时节点按 key 重建、细条重新起跑。 */
  .ch-osd-layer .banner.ch-osd::after {
    content: '';
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    height: 2px;
    background: var(--accent-weak);
    transform-origin: left center;
    animation: fh-pv-countdown var(--ch-ms, 2800ms) linear forwards;
    pointer-events: none;
  }
  @keyframes fh-pv-countdown {
    from { transform: scaleX(1); }
    to { transform: scaleX(0); }
  }
  /* 墙钟：电视盒子式右上角小时间，HH:MM 不跳秒；给横幅加一个「换台此刻」的时间锚点。 */
  .ch-clock {
    position: absolute;
    top: 4px;
    right: 10px;
    color: var(--text-3);
    font-size: var(--fs-11);
    font-weight: 600;
    letter-spacing: .04em;
  }
  .ch-now { display: flex; align-items: center; justify-content: center; gap: 10px; min-width: 0; }
  /* 备线标记（R83）：不抢标题的空间（标题 ellipsis 优先），只用弱色小字跟在后面。 */
  .ch-line {
    flex: none;
    color: var(--text-2);
    font-size: var(--fs-11);
    font-weight: 600;
    padding: 1px 6px;
    border-radius: 6px;
    background: var(--chip-bg);
    font-variant-numeric: tabular-nums;
  }
  .ch-num { color: var(--accent); font-size: var(--fs-12); font-weight: 600; }
  .ch-now .ch-num { font-size: var(--fs-20); font-weight: 700; line-height: 1; }
  .ch-title {
    font-size: var(--fs-14);
    font-weight: 600;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  /* 直播徽标：实心红点只在真正播放时闪烁（暂停/缓冲/出错变静态）；尊重减少动态偏好。 */
  .v-pill.live { gap: 6px; }
  .live-dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--err-fg);
    flex: none;
    opacity: .5;
  }
  .v-pill.live.playing .live-dot { opacity: 1; animation: live-blink 1.2s ease-in-out infinite; }
  @keyframes live-blink {
    0%, 100% { opacity: 1; }
    50% { opacity: .2; }
  }
  @media (prefers-reduced-motion: reduce) {
    .v-pill.live.playing .live-dot { animation: none; opacity: 1; }
  }
  .pb-ico {
    width: 15px;
    height: 15px;
    display: block;
    flex: none;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.4;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .pbar .v-btn.on { border-color: var(--accent); color: var(--text-1); }
  .pbar .v-btn:disabled { opacity: .5; cursor: not-allowed; }

  /* 流信息浮条：只读实测值（分辨率/帧率/编解码/硬解/丢帧/缓存），同样在 banner 槽不被遮挡。 */
  .banner-slot .banner.stream-info {
    color: var(--text-1);
    border-left: 2px solid var(--accent);
    font-variant-numeric: tabular-nums;
  }

  .stage-wrap {
    display: flex;
    align-items: stretch;
    justify-content: center;
    min-height: 0;
    min-width: 0;
    padding: 0;
    background: var(--video-void);
  }
  /* 视频区：铺满舞台区全部可用空间（mpv 自己在窗口内按比例留黑边），不再按 100vh-200 限宽；
     宿主按这块的矩形开原生子窗口，所以舞台变多大画面就能多大。 */
  .stage {
    position: relative;
    flex: 1 1 auto;
    min-width: 0;
    min-height: 0;
    width: 100%;
    height: 100%;
    max-width: none;
    background: var(--video-void);
    border-radius: 0;
    overflow: hidden;
  }

  /* ── 媒体抽屉（频道 / 本地文件 / 收藏 / 最近观看）──
     桌面停靠在舞台左侧 300px：stage 收缩并重报 player_area，画面不被盖住。 */
  .media-drawer {
    flex: 0 0 300px;
    width: 300px;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg-base);
    border-right: 1px solid var(--divider);
  }
  .md-tabs {
    flex: 0 0 auto;
    display: flex;
    gap: 4px;
    padding: 8px 8px 6px;
    border-bottom: 1px solid var(--divider);
    overflow-x: auto;
  }
  .md-tab {
    flex: 0 0 auto;
    height: 30px;
    padding: 0 10px;
    border: 1px solid var(--divider);
    border-radius: 999px;
    background: var(--btn-bg);
    color: var(--text-2);
    font: inherit;
    font-size: var(--fs-11);
    white-space: nowrap;
    cursor: pointer;
  }
  .md-tab:hover { border-color: var(--accent); color: var(--text-1); }
  .md-tab.on { border-color: var(--accent); background: var(--accent); color: var(--text-on-accent); }
  .md-body { flex: 1 1 auto; min-height: 0; overflow-y: auto; padding: 8px; }
  /* 频道页：左分组列（电视盒子式）+ 右频道列表，两列各自滚动，body 本身不滚。 */
  .md-body.channels { overflow: hidden; display: flex; flex-direction: column; }
  .md-ch { flex: 1 1 auto; display: flex; gap: 6px; min-height: 0; min-width: 0; }
  /* 分组列与频道列表之间加一条淡分隔：两列各自滚动，没有分隔时分组名和频道名会黏在一起。 */
  .md-groups { flex: 0 0 80px; display: flex; flex-direction: column; gap: 2px; overflow-y: auto; min-height: 0; padding-right: 6px; border-right: 1px solid var(--divider); }
  .md-grp {
    flex: 0 0 auto;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 4px;
    height: 30px;
    padding: 0 6px;
    border: 1px solid transparent;
    border-radius: 6px;
    background: transparent;
    color: var(--text-2);
    font: inherit;
    font-size: var(--fs-11);
    white-space: nowrap;
    cursor: pointer;
  }
  .md-grp:hover { color: var(--text-1); background: var(--btn-bg); }
  .md-grp.on { border-color: var(--accent-edge); background: var(--accent-soft); color: var(--text-1); }
  .md-grp-name { overflow: hidden; text-overflow: ellipsis; }
  .md-grp-n { flex: 0 0 auto; opacity: .65; font-size: var(--fs-11); }
  .md-ch-list { flex: 1 1 auto; min-width: 0; min-height: 0; overflow-y: auto; }
  .md-ch-list .md-row { gap: 6px; padding: 4px 6px; }
  .md-ch-list .md-num { min-width: 18px; }
  /* 遥控器焦点环（.kb）：与「当前正在播」的 .on 底色区分，二者可同时出现。 */
  .md-tab.kb, .md-grp.kb, .md-row.kb { outline: 2px solid var(--accent); outline-offset: -2px; }
  .md-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 2px; }
  .md-row {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 34px;
    padding: 4px 8px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--text-1);
    font: inherit;
    font-size: var(--fs-12);
    text-align: left;
    cursor: pointer;
  }
  .md-row:hover { background: var(--row-hover); }
  /* 正在播：强调淡底 + 左侧 3px 色条，和分组选中态（.md-grp.on）同一套识别语言；
     悬停只抬一层表面色，不能盖掉「当前」的底色。 */
  .md-row.on { background: var(--accent-soft); box-shadow: inset 3px 0 0 var(--accent); }
  .md-row.on:hover { background: var(--accent-soft); }
  .md-row.on .md-name { font-weight: 600; }
  .md-row.on .md-num { color: var(--accent); }
  .md-num { flex: 0 0 auto; color: var(--text-3); font-size: var(--fs-11); min-width: 22px; }
  .md-name { flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .md-sub { flex: 0 0 auto; max-width: 92px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-3); font-size: var(--fs-11); }
  /* 空态卡面（虚线边 + 软底 + 居中说明）统一走 shell.css 的 .v-empty，这里只保留本抽屉的类名。 */
  .md-err { margin: 8px 4px; color: var(--err-fg); font-size: var(--fs-11); overflow-wrap: anywhere; }
  .md-fav { display: flex; align-items: center; gap: 2px; }
  .md-fav .md-row { flex: 1 1 auto; min-width: 0; }
  .md-x {
    flex: 0 0 auto;
    width: 28px;
    height: 28px;
    display: grid;
    place-items: center;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--text-2);
    cursor: pointer;
  }
  .md-x:hover { background: var(--row-hover); color: var(--err-fg); }
  .md-x svg { width: 12px; height: 12px; fill: none; stroke: currentColor; stroke-width: 1.6; stroke-linecap: round; }
  /* 频道行右侧常显五角星（不做 hover 才出现）：已收藏实心强调色，状态一眼可见。 */
  .md-star {
    flex: 0 0 auto;
    width: 26px;
    height: 26px;
    display: grid;
    place-items: center;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--text-3);
    cursor: pointer;
  }
  .md-star:hover { background: var(--row-hover); color: var(--text-1); }
  .md-star svg { width: 13px; height: 13px; fill: none; stroke: currentColor; stroke-width: 1.4; stroke-linejoin: round; }
  .md-star.on { color: var(--accent); }
  .md-star.on svg { fill: currentColor; }
  .md-star:focus-visible { outline: 2px solid var(--focus-ring); outline-offset: -2px; }
  /* 频道页搜索框：列向 flex 里固定高度，不跟着列表一起拉伸。 */
  .md-ch-filter { flex: 0 0 auto; }
  .md-local { display: flex; gap: 6px; margin-bottom: 8px; }
  .md-input {
    flex: 1 1 auto;
    min-width: 0;
    height: 32px;
    padding: 0 8px;
    border: 1px solid var(--divider);
    border-radius: 6px;
    background: var(--surface-1);
    color: var(--text-1);
    font: inherit;
    font-size: var(--fs-12);
  }
  .md-go {
    flex: 0 0 auto;
    height: 32px;
    padding: 0 10px;
    border: 1px solid var(--accent);
    border-radius: 6px;
    background: var(--accent);
    color: var(--text-on-accent);
    font: inherit;
    font-size: var(--fs-11);
    cursor: pointer;
  }
  .md-go:disabled { opacity: .55; cursor: not-allowed; }

  /* 左栏面板与控制条互斥（桌面电视盒子式）：面板展开 → 控制条收起，把高度让给画面；
     控制条显示 → 面板已收起。窄屏面板是底部浮层，不参与互斥。 */
  @media (min-width: 768px) {
    .player.drawer-open { grid-template-rows: 56px minmax(0, 1fr) auto; }
    .player.drawer-open .controls { display: none; }
  }
  /* ── 沉浸模式：播放中空闲 3s 隐藏顶栏/横幅/控制条，只留画面铺满整窗 ── */
  .player.chrome-hidden { grid-template-rows: minmax(0, 1fr); }
  .player.chrome-hidden .pbar,
  .player.chrome-hidden .banner-slot,
  .player.chrome-hidden .controls,
  .player.chrome-hidden .pinfo { display: none; }
  .placeholder {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 8px;
    color: var(--text-3);
    font-size: var(--fs-12);
  }
  .placeholder small {
    max-width: 80%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--fs-11);
    color: var(--text-3);
  }
  .spin {
    width: 22px;
    height: 22px;
    border-radius: 50%;
    border: 2px solid var(--surface-3);
    border-top-color: var(--accent);
    animation: turn 1s linear infinite;
  }
  @keyframes turn { to { transform: rotate(360deg); } }

  .controls {
    position: relative;   /* 调台 OSD 的定位锚：浮层贴在控制条内部，不吃网格行高 */
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr);
    grid-template-areas:
      "seek seek seek"
      "left center right";
    grid-template-rows: 24px 40px;
    align-content: center;
    align-items: center;
    column-gap: 8px;
    row-gap: 2px;
    padding: 0 10px;
    background: var(--bg-base);
    border-top: 1px solid var(--divider);
  }
  /* 直播：无进度行，只保留下排三区，单行垂直居中（不用另写高度，沿用 68px 行高）。 */
  .controls.no-seek {
    grid-template-areas: "left center right";
    grid-template-rows: 1fr;
  }
  .seek-row {
    grid-area: seek;
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }
  .side {
    display: flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
  }
  /* 两侧按键组向中间主键靠拢（电视盒子式居中按键簇）：左翼贴中右对齐，右翼贴中左对齐。 */
  .side.left { grid-area: left; justify-content: flex-end; }
  .side.right { grid-area: right; justify-content: flex-start; }
  .center-act { grid-area: center; display: flex; align-items: center; justify-content: center; padding: 0 12px; }
  .play {
    width: 40px;
    height: 40px;
    display: grid;
    place-items: center;
    border: 0;
    border-radius: 999px;
    background: var(--accent);
    color: var(--text-on-accent);
    font-size: var(--fs-15);
    cursor: pointer;
  }
  .play:hover { background: var(--accent-hover); }
  /* 中间主键只有播放/暂停；两侧动作键是中性 32px 圆键，主次不混。 */
  .side .play {
    width: 32px;
    height: 32px;
    background: var(--btn-bg);
    border: 1px solid var(--divider);
    color: var(--text-1);
    font-size: var(--fs-13);
  }
  .side .play:hover { background: var(--row-hover); }
  /* 本页没有播放列表上下文时置灰，并且真的点了也不发命令（不是只改颜色）。
     0.4 在深底上对比过低（实测约 3:1），提到 0.5 仍明确「不可用」但图标看得见。 */
  .side .play.dim { opacity: 0.5; cursor: not-allowed; }
  /* 固定宽度元素不许被 flex 压缩：`.time` 被压到 "00:0…" 是真的踩过的。 */
  .time {
    font-size: var(--fs-12);
    color: var(--text-1);
    min-width: 40px;
    flex: 0 0 auto;
    text-align: center;
    font-variant-numeric: tabular-nums;
  }
  .time.dim { color: var(--text-2); }

  /* 自绘进度条：轨道 / 已播放填充 / 滑块都是普通 div，不依赖原生 range 的绘制。
     原生 range 在 WebKitGTK 上对「宽条」不画轨道——实测时进度条整条消失、只留下空白。 */
  .seek {
    position: relative;
    flex: 1 1 auto;
    min-width: 80px;
    height: 24px;
    display: flex;
    align-items: center;
    cursor: pointer;
    touch-action: none;
  }
  .seek-track {
    width: 100%;
    height: 4px;
    border-radius: 999px;
    background: var(--track-bg);
    overflow: hidden;
  }
  .seek-fill { height: 100%; background: var(--accent); border-radius: 999px; }
  .seek-thumb {
    position: absolute;
    top: 50%;
    width: 12px;
    height: 12px;
    margin-left: -6px;
    border-radius: 999px;
    background: var(--accent);
    transform: translateY(-50%);
    transition: transform 120ms var(--ease);
    pointer-events: none;
  }
  .seek:hover .seek-thumb { transform: translateY(-50%) scale(1.2); }
  .seek:focus-visible { outline: none; }
  .seek:focus-visible .seek-thumb { box-shadow: 0 0 0 3px var(--accent-soft, transparent), 0 0 0 2px var(--accent); }

  /* 音量竖放（18×34）：Chromium/WebView2 用 writing-mode: vertical-lr + direction: rtl
     变成上大下小的竖向滑杆；轨道与滑块按竖向几何重排。 */
  .vol {
    -webkit-appearance: none;
    appearance: none;
    background: transparent;
    writing-mode: vertical-lr;
    direction: rtl;
    width: 18px;
    height: 34px;
    flex: 0 0 auto;
    cursor: pointer;
  }
  .vol::-webkit-slider-runnable-track {
    width: 4px;
    height: 100%;
    border-radius: 999px;
    background: var(--track-bg);
  }
  .vol::-webkit-slider-thumb {
    -webkit-appearance: none;
    appearance: none;
    width: 12px;
    height: 12px;
    margin-left: -4px;
    border: 0;
    border-radius: 999px;
    background: var(--accent);
  }

  /* ── 手机播放页（<768，§669）──
     网格改成 4 行：44 顶栏 / 16:9 播放区（高度由宽度算，不写死） / 64 控制行 / 余下信息区。
     桌面那套 `.pinfo{display:none}` 保证它不进网格，避免控制条被推到第 4 行。 */
  .pinfo { display: none; }

  .vscrim { position: fixed; inset: 0; z-index: 20; background: rgba(0, 0, 0, .5); }
  .vsheet {
    position: fixed;
    left: 12px;
    right: 12px;
    bottom: calc(12px + env(safe-area-inset-bottom, 0px));
    z-index: 21;
    display: grid;
    gap: 8px;
    padding: 14px 16px calc(12px + env(safe-area-inset-bottom, 0px));
    border: 1px solid var(--divider);
    border-radius: 18px;
    background: var(--surface-1);
    box-shadow: 0 18px 48px rgba(0, 0, 0, .4);
  }
  .vsheet-title { color: var(--text-1); font-size: var(--fs-14); font-weight: 600; }
  .vsheet-body { margin: 0; color: var(--text-2); font-size: var(--fs-12); line-height: 1.65; }
  .vsheet-btn {
    justify-self: end;
    min-height: 40px;
    padding: 0 16px;
    border: 0;
    border-radius: 8px;
    background: var(--accent);
    color: var(--text-on-accent);
    font: inherit;
    font-size: var(--fs-13);
    cursor: pointer;
  }
  .vsheet-btn:disabled { opacity: .55; cursor: not-allowed; }
  .asr-sheet { width: min(560px, calc(100vw - 24px)); margin: 0 auto; max-height: 78vh; overflow-y: auto; }
  .help-sheet { width: min(560px, calc(100vw - 24px)); margin: 0 auto; max-height: 78vh; overflow-y: auto; }
  .help-kv { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 8px 12px; margin: 0; font-size: var(--fs-11); line-height: 1.6; }
  .help-kv dt { color: var(--text-2); }
  .help-kv dd { margin: 0; color: var(--text-1); }
  .asr-input {
    box-sizing: border-box;
    width: 100%;
    min-height: 40px;
    padding: 8px 10px;
    border: 1px solid var(--divider);
    border-radius: 8px;
    background: var(--surface-2, var(--surface-1));
    color: var(--text-1);
    font: inherit;
    font-size: var(--fs-12);
  }
  .asr-actions { display: flex; justify-content: flex-end; gap: 8px; }
  .asr-close { background: var(--surface-2, var(--surface-1)); color: var(--text-1); border: 1px solid var(--divider); }
  .asr-err, .asr-warn { color: var(--err-fg); }
  .asr-meta { margin: 0; color: var(--text-2); font-size: var(--fs-11); }
  .asr-segs { display: grid; gap: 6px; max-height: 42vh; overflow-y: auto; }
  .asr-seg {
    display: grid;
    gap: 2px;
    padding: 8px 10px;
    border: 1px solid var(--divider);
    border-radius: 8px;
    font-size: var(--fs-12);
  }
  .asr-time { color: var(--text-2); font-size: var(--fs-11); }
  .asr-src { color: var(--text-2); overflow-wrap: anywhere; }
  .asr-zh { color: var(--text-1); overflow-wrap: anywhere; }

  /* ── 画中画置顶小窗（壳把主窗缩成 420×266 并置顶；只留 30px 顶条 + 画面） ──
     用 .player.pip 提权覆盖桌面/手机两套网格与媒体查询里的 .stage 比例规则。 */
  .pip-bar { display: none; }
  .player.pip {
    display: flex;
    flex-direction: column;
    height: 100vh;
    background: var(--video-void);
  }
  .player.pip .pip-bar {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: 0 0 30px;
    height: 30px;
    padding: 0 8px;
    background: var(--bg-base);
    border-bottom: 1px solid var(--divider);
  }
  .player.pip .pip-title {
    flex: 1 1 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--fs-11);
    color: var(--text-1);
  }
  .player.pip .pip-restore {
    flex: 0 0 auto;
    height: 22px;
    padding: 0 8px;
    border: 1px solid var(--btn-border);
    border-radius: 6px;
    background: var(--btn-bg);
    color: var(--text-1);
    font: inherit;
    font-size: var(--fs-11);
    cursor: pointer;
  }
  .player.pip .pip-restore:hover { border-color: var(--accent); }
  .player.pip .pbar,
  .player.pip .banner-slot,
  .player.pip .controls,
  .player.pip .pinfo { display: none; }
  .player.pip .stage-wrap {
    flex: 1 1 auto;
    min-height: 0;
    padding: 0;
    align-items: stretch;
    background: var(--video-void);
  }
  .player.pip .stage {
    width: 100%;
    height: 100%;
    max-width: none;
    max-height: none;
    aspect-ratio: auto;
    border-radius: 0;
  }

  @media (max-width: 767px) {
    .player { grid-template-rows: 44px auto auto 64px minmax(0, 1fr); }
    .banner-slot .banner { margin: 8px 10px; }
    .pbar { padding: 0 8px; gap: 8px; }
    .pbar .ppills { display: none; }   /* 44 高的条放不下状态 pill，留标题与关播 */
    .ptitle { max-width: none; font-size: var(--fs-14); }

    /* 播放区：满宽贴边，比例 16:9 由宽度决定；844 屏高下 57% 是上限而非定值 */
    .stage-wrap { align-items: flex-start; padding: 0; background: var(--video-void); position: relative; }
    .stage {
      width: 100%;
      height: auto;
      aspect-ratio: 16 / 9;
      max-width: none;
      max-height: 57vh;
      border-radius: 0;
    }
    /* 窄屏：媒体抽屉改底部浮层（打开时 videoCovered 已隐藏视频子窗，不会被子窗盖住）。 */
    .media-drawer {
      position: fixed;
      left: 0;
      right: 0;
      bottom: 0;
      top: auto;
      width: auto;
      height: min(64vh, 540px);
      z-index: 22;
      border-right: 0;
      border-top: 1px solid var(--divider);
      border-radius: 12px 12px 0 0;
      background: var(--surface-1);
      box-shadow: 0 -12px 32px rgba(0, 0, 0, .45);
    }
    .pbar .pf-help { display: none; }
    .player.chrome-hidden .stage { height: 100%; max-height: none; aspect-ratio: auto; }

    .controls {
      display: grid;
      grid-template-columns: auto auto minmax(0, 1fr) auto;
      grid-template-areas: "center t1 seek t2";
      grid-template-rows: auto;
      align-content: center;
      column-gap: 8px;
      row-gap: 0;
      padding: 0 10px;
    }
    /* 手机只留播放主键 + 时间 + 进度：两侧组整组收掉，seek-row 拆成独立网格项排在主键之后。 */
    .side { display: none; }
    .seek-row { display: contents; }
    .seek-row .time:first-child { grid-area: t1; }
    .seek-row .seek { grid-area: seek; }
    .seek-row .time:last-child { grid-area: t2; }
    .center-act { grid-area: center; }
    /* 触控目标 ≥48（§681）：主键 48 */
    .center-act .play { width: 48px; height: 48px; }
    .pbar .pback { width: 44px; height: 44px; }
    .pbar .pf { min-height: 40px; }
    .pbar .pf-mobile { display: inline-flex; align-items: center; gap: 6px; }
    /* 直播无进度行：手机上控制行只剩居中播放键。 */
    .controls.no-seek {
      grid-template-columns: minmax(0, 1fr);
      grid-template-areas: "center";
      grid-template-rows: 1fr;
    }
    /* 手机底部浮层面板打开时同样收起控制条，避免暂停键从面板上沿露出半截。 */
    .player.drawer-open .controls { display: none; }
    .time { min-width: 40px; }

    .pinfo {
      display: flex;
      flex-direction: column;
      gap: 10px;
      min-height: 0;
      overflow-y: auto;
      padding: 12px 14px calc(16px + env(safe-area-inset-bottom, 0px));
      background: var(--bg-app);
    }
    .pi-head { display: flex; align-items: center; gap: 12px; }
    .pi-text { display: flex; flex-direction: column; gap: 5px; min-width: 0; }
    .pi-title {
      font-size: var(--fs-14);
      font-weight: 600;
      color: var(--text-1);
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    .pi-chips { display: flex; gap: 6px; flex-wrap: wrap; }
    .vfab {
      margin-left: auto;
      flex: 0 0 52px;
      width: 52px;
      height: 52px;
      display: grid;
      place-items: center;
      border: 1px solid var(--btn-border);
      border-radius: 999px;
      background: var(--btn-bg);
      color: var(--text-1);
      font-size: var(--fs-20);
      cursor: pointer;
    }
    .pi-url {
      margin: 0;
      color: var(--text-3);
      font-size: var(--fs-11);
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    /* 手机静态事实行（不进 live region：同一事实已由 .pi-chips 的「直连」pill 播报） */
    .pi-relay-fallback {
      display: block;
      margin: -4px 0 0;
      color: var(--text-2);
      font-size: var(--fs-11);
    }
    .pi-tracks { display: flex; gap: 8px; flex-wrap: wrap; }
    .pi-more { border: 1px solid var(--divider); border-radius: 10px; padding: 0 8px 8px; }
    .pi-more summary { cursor: pointer; padding: 8px 0; color: var(--text-2); font-size: var(--fs-12); }
    .pi-more .pi-stats { margin-top: 2px; }
    .pi-more .pi-gesture, .pi-more .pi-note { margin-top: 8px; }
    .pi-stats {
      display: grid;
      grid-template-columns: repeat(2, minmax(0, 1fr));
      gap: 8px;
      margin: 0;
    }
    .pi-stats div {
      display: flex;
      align-items: baseline;
      justify-content: space-between;
      gap: 8px;
      padding: 8px 10px;
      border-radius: 10px;
      background: var(--surface-1);
    }
    .pi-stats dt { color: var(--text-3); font-size: var(--fs-11); }
    .pi-stats dd { margin: 0; color: var(--text-1); font-size: var(--fs-12); }
    .pi-gesture {
      margin: 0;
      padding: 10px 12px;
      border-radius: 10px;
      background: var(--surface-1);
      color: var(--text-2);
      font-size: var(--fs-12);
      line-height: 1.6;
    }
    .pi-note { margin: 0; color: var(--text-3); font-size: var(--fs-11); line-height: 1.6; }
  }

  /* ── 视觉打磨层：页头、控制条、进度条与按键反馈 ── */
  .pbar {
    background: linear-gradient(180deg, var(--bg-base) 0%, var(--bg-app) 100%);
  }
  .pback, .icon, .ct-btn, .bi-btn, .md-tab {
    transition: border-color 140ms var(--ease), background-color 140ms var(--ease), color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .pback:hover, .icon:hover {
    background: var(--surface-2);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .ct-btn:hover { background: var(--surface-2); }
  .ct-btn.on:hover { background: var(--accent-hover); }

  .controls {
    background: linear-gradient(180deg, var(--bg-app) 0%, var(--bg-base) 100%);
    box-shadow: 0 -8px 24px rgba(0, 0, 0, .16);
  }
  :global([data-theme="C"]) .controls { box-shadow: 0 -8px 20px rgba(11, 18, 32, .06); }
  .play {
    transition: background-color 140ms var(--ease), box-shadow 140ms var(--ease);
    box-shadow: 0 2px 8px rgba(0, 0, 0, .22);
  }
  .play:hover {
    box-shadow: 0 2px 12px rgba(0, 0, 0, .28), 0 0 0 3px var(--accent-soft);
  }
  .side .play:hover { box-shadow: 0 0 0 3px var(--accent-soft); }
  :global([data-theme="C"]) .play { box-shadow: 0 2px 8px rgba(11, 18, 32, .16); }

  .seek-track {
    transition: transform 140ms var(--ease), background-color 140ms var(--ease);
    transform-origin: center;
  }
  .seek:hover .seek-track, .seek:focus-visible .seek-track { transform: scaleY(1.5); }
  .seek:hover .seek-fill { background: var(--accent-hover); }
  .seek-thumb { box-shadow: 0 1px 4px rgba(0, 0, 0, .3); }
  .vol:hover::-webkit-slider-thumb { box-shadow: 0 0 0 3px var(--accent-soft); }

  /* ── 视觉打磨层（二）：媒体抽屉、底部弹层与空态反馈 ── */
  @media (min-width: 768px) {
    .media-drawer {
      background: linear-gradient(180deg, var(--bg-base) 0%, var(--bg-app) 100%);
    }
    .md-tabs { background: var(--bg-app); }
  }
  @media (max-width: 767px) {
    .media-drawer { animation: fh-pv-sheet 180ms var(--ease); }
    :global([data-theme="C"]) .media-drawer { box-shadow: 0 -10px 28px rgba(11, 18, 32, .16); }
  }
  .md-tab {
    transition: border-color 140ms var(--ease), background-color 140ms var(--ease), color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .md-tab:hover { background: var(--surface-2); }
  .md-tab.on { box-shadow: 0 1px 3px rgba(0, 0, 0, .22); }
  :global([data-theme="C"]) .md-tab.on { box-shadow: 0 1px 3px rgba(11, 18, 32, .12); }
  .md-grp, .md-row, .md-x {
    transition: background-color 140ms var(--ease), color 140ms var(--ease), border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .md-grp:hover { box-shadow: inset 0 0 0 1px var(--card-border); }
  .md-row:hover { box-shadow: inset 0 0 0 1px var(--card-border); }
  .md-row.on, .md-row.on:hover {
    background: var(--accent-soft);
    box-shadow: inset 3px 0 0 var(--accent), inset 0 0 0 1px var(--card-border);
  }
  .md-tab:focus-visible, .md-grp:focus-visible, .md-row:focus-visible, .md-x:focus-visible,
  .md-go:focus-visible, .vsheet-btn:focus-visible {
    outline: 2px solid var(--focus-ring);
    outline-offset: -2px;
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .md-input, .asr-input {
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease), background-color 140ms var(--ease);
  }
  .md-input:hover, .asr-input:hover { border-color: var(--card-border-strong); }
  .md-input:focus, .asr-input:focus {
    outline: none;
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .md-go, .vsheet-btn {
    transition: background-color 140ms var(--ease), border-color 140ms var(--ease), box-shadow 140ms var(--ease);
    box-shadow: 0 1px 3px rgba(0, 0, 0, .18);
  }
  .md-go:hover:not(:disabled), .vsheet-btn:hover:not(:disabled) {
    background: var(--accent-hover);
    box-shadow: 0 3px 8px rgba(0, 0, 0, .22);
  }
  :global([data-theme="C"]) .md-go, :global([data-theme="C"]) .vsheet-btn { box-shadow: 0 1px 3px rgba(11, 18, 32, .10); }
  .asr-close {
    transition: background-color 140ms var(--ease), border-color 140ms var(--ease);
  }
  .asr-close:hover { background: var(--surface-3); }
  .asr-seg {
    background: var(--card-bg-soft);
    transition: border-color 140ms var(--ease), background-color 140ms var(--ease);
  }
  .asr-seg:hover { border-color: var(--card-border-strong); }
  .vscrim { animation: fh-pv-fade 140ms var(--ease); }
  .vsheet {
    animation: fh-pv-sheet 180ms var(--ease);
    box-shadow: 0 18px 48px rgba(0, 0, 0, .42);
  }
  :global([data-theme="C"]) .vsheet { box-shadow: 0 14px 36px rgba(11, 18, 32, .16); }
  .spin { box-shadow: 0 0 0 3px var(--accent-soft); }
  @keyframes fh-pv-fade { from { opacity: 0; } to { opacity: 1; } }
  @keyframes fh-pv-sheet { from { opacity: 0; transform: translateY(12px); } to { opacity: 1; transform: none; } }
  @media (prefers-reduced-motion: reduce) {
    .vscrim, .vsheet, .media-drawer { animation: none; }
  }

  /* ── 视觉打磨层（三）：调台横幅、画中画顶条与移动信息面板 ── */
  /* 调台横幅的表面/阴影/入场动画已在上面与遥控 OSD 一起定义，这里只留数字字形。 */
  .ch-num { font-variant-numeric: tabular-nums; }
  .placeholder { animation: fh-pv-fade 180ms var(--ease); }
  .player.pip .pip-bar { box-shadow: 0 1px 0 rgba(0, 0, 0, .18); }
  .player.pip .pip-restore {
    transition: border-color 140ms var(--ease), background-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .player.pip .pip-restore:hover {
    background: var(--surface-2);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .player.pip .pip-restore:focus-visible {
    outline: 2px solid var(--focus-ring);
    outline-offset: 2px;
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  @media (max-width: 767px) {
    .pinfo { animation: fh-pv-up 180ms var(--ease); }
    .vfab {
      transition: background-color 140ms var(--ease), border-color 140ms var(--ease), box-shadow 140ms var(--ease);
      box-shadow: 0 2px 8px rgba(0, 0, 0, .22);
    }
    :global([data-theme="C"]) .vfab { box-shadow: 0 2px 8px rgba(11, 18, 32, .14); }
    .vfab:hover { border-color: var(--accent); }
    .vfab:active { background: var(--surface-2); }
    .pi-more summary { transition: color 140ms var(--ease); }
    .pi-more summary:hover { color: var(--text-1); }
    .pi-stats div {
      border: 1px solid var(--divider);
      box-shadow: 0 1px 2px rgba(0, 0, 0, .12);
    }
    :global([data-theme="C"]) .pi-stats div { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
    .pi-gesture { border: 1px solid var(--divider); }
  }
  @keyframes fh-pv-rise {
    from { opacity: 0; transform: translateY(6px); }
    to { opacity: 1; transform: none; }
  }
  @keyframes fh-pv-up {
    from { opacity: 0; transform: translateY(10px); }
    to { opacity: 1; transform: none; }
  }
  @media (prefers-reduced-motion: reduce) {
    .ch-osd-layer .banner.ch-osd, .placeholder, .pinfo { animation: none; }
    .ch-osd-layer .banner.ch-osd::after { display: none; }
  }

  /* ── 视觉打磨层（四）：播放控制条细部（按压反馈、开态高光、播放簇分隔、进度条握感） ── */
  .ct-btn, .side .icon, .play { -webkit-user-select: none; user-select: none; -webkit-tap-highlight-color: transparent; }
  .ct-btn:hover:not(:disabled) { box-shadow: 0 0 0 3px var(--accent-soft); }
  .ct-btn:active:not(:disabled), .side .icon:active:not(:disabled) {
    background: var(--surface-3);
    transition-duration: 60ms;
  }
  .ct-btn.on { box-shadow: inset 0 1px 0 rgba(255, 255, 255, .18), 0 1px 4px rgba(0, 0, 0, .22); }
  /* 强调实底上的按压不再切回 surface-3，而是压深一档主色；结构规则已给白色内高光，这里不再重复覆盖 */
  .ct-btn.on:active:not(:disabled) { background: var(--accent-hover); }
  :global([data-theme="C"]) .ct-btn.on { box-shadow: inset 0 1px 0 rgba(255, 255, 255, .24), 0 1px 3px rgba(11, 18, 32, .14); }
  .play:active:not(:disabled) { box-shadow: 0 1px 4px rgba(0, 0, 0, .2), 0 0 0 4px var(--accent-soft); }
  .center-act .play { transition: background-color 140ms var(--ease), box-shadow 140ms var(--ease), transform 100ms var(--ease); }
  /* 左右翼与中央主键之间各加一条淡分隔线，让「上一个/后退/播放/快进/下一个」成簇更清晰 */
  .side.left::after, .side.right::before {
    content: '';
    flex: none;
    width: 1px;
    height: 18px;
    margin: 0 4px;
    background: var(--divider);
  }
  /* 进度条：拖动时轨道加粗、滑块放大，填充色过渡与悬停一致 */
  .seek-fill { transition: background-color 140ms var(--ease); }
  .seek:active .seek-track { transform: scaleY(1.8); }
  .seek:active .seek-thumb { transform: translateY(-50%) scale(1.25); }
  .vol:active::-webkit-slider-thumb { box-shadow: 0 0 0 4px var(--accent-soft); }
  /* 手机端：主键按压轻微回弹（减少动效偏好下不缩放） */
  @media (max-width: 767px) {
    .center-act .play:active:not(:disabled) { transform: scale(.95); }
  }
  @media (prefers-reduced-motion: reduce) {
    .center-act .play:active:not(:disabled) { transform: none; }
  }

  /* ── 视觉打磨层（五）：AI 工具条与语种选择的一致反馈 ── */
  .bi-btn, .bi-sel { -webkit-user-select: none; user-select: none; -webkit-tap-highlight-color: transparent; }
  .bi-btn:hover:not(:disabled) { box-shadow: 0 0 0 3px var(--accent-soft); }
  .bi-btn:active:not(:disabled), .bi-sel:active {
    background: var(--surface-3);
    transition-duration: 60ms;
  }
  .bi-btn.on { box-shadow: inset 0 1px 0 rgba(255, 255, 255, .18), 0 1px 4px rgba(0, 0, 0, .22); }
  .bi-btn.on:active:not(:disabled) { background: var(--accent-hover); }
  :global([data-theme="C"]) .bi-btn.on { box-shadow: inset 0 1px 0 rgba(255, 255, 255, .24), 0 1px 3px rgba(11, 18, 32, .14); }
  /* 语种选择与前面的功能键之间加一条淡竖线，分组更清楚 */
  .bi-lang { margin-left: 2px; padding-left: 8px; border-left: 1px solid var(--divider); }
  .bi-arrow { opacity: .85; }
  /* 音量滑杆已滑过的部分用强调色填充（与进度条同语言）：竖向轨道自下而上，靠 --vol 百分比切分 */
  .vol::-webkit-slider-runnable-track {
    background: linear-gradient(to top, var(--accent) 0, var(--accent) var(--vol, 0%), var(--track-bg) var(--vol, 0%), var(--track-bg) 100%);
  }
  .vol:hover::-webkit-slider-thumb { background: var(--accent-hover); }
  .vol::-webkit-slider-thumb { transition: background-color 140ms var(--ease), box-shadow 140ms var(--ease); }

  /* ── 视觉打磨层（六）：控制条按键边界与时间可读性 ── */
  /* 胶囊键统一吃卡片描边层：原来的 --divider 在浅色主题下几乎看不见边界，按钮像浮在背景上 */
  .ct-btn { border-color: var(--card-border); font-weight: 500; }
  .bi-btn, .bi-sel { border-color: var(--card-border); }
  .time { transition: color 140ms var(--ease); }
  .seek-row:hover .time.dim { color: var(--text-1); }
  .seek-row:hover .time:first-child { color: var(--accent-hover); }

  /* ── 视觉打磨层（七）：竖向音量条热区与滑块手感（仅打磨层覆盖，基础规则保持 18×34） ── */
  .vol { width: 24px; height: 38px; }
  .vol::-webkit-slider-thumb {
    width: 14px;
    height: 14px;
    margin-left: -5px;
    box-shadow: 0 1px 3px rgba(0, 0, 0, .3);
  }
  :global([data-theme="C"]) .vol::-webkit-slider-thumb { box-shadow: 0 1px 3px rgba(11, 18, 32, .18); }
  .vol:focus-visible { outline: none; }
  .vol:focus-visible::-webkit-slider-thumb {
    box-shadow: 0 0 0 3px var(--accent-soft), 0 0 0 2px var(--accent);
  }

  /* ── 视觉打磨层（八）：流信息 / AI 摘要浮条层次 ── */
  .banner-slot .banner.ai-sum,
  .banner-slot .banner.stream-info {
    border-left-width: 3px;
    box-shadow: 0 4px 14px rgba(0, 0, 0, .18);
    animation: fh-pv-rise 160ms var(--ease);
  }
  :global([data-theme="C"]) .banner-slot .banner.ai-sum,
  :global([data-theme="C"]) .banner-slot .banner.stream-info {
    box-shadow: 0 4px 14px rgba(11, 18, 32, .07);
  }
  .banner-slot .banner.ai-sum { line-height: 1.55; }
  @media (prefers-reduced-motion: reduce) {
    .banner-slot .banner.ai-sum,
    .banner-slot .banner.stream-info { animation: none; }
  }

  /* ── 视觉打磨层（九）：媒体库空态（卡面规格已上收到 shell.css 的 .v-empty） ── */

  /* ── 视觉打磨层（十）：底部说明/诊断 Sheet 排版 ── */
  .vsheet-title { display: inline-flex; align-items: center; gap: 8px; }
  .vsheet-title::before {
    content: '';
    width: 3px;
    height: 14px;
    border-radius: 2px;
    background: var(--accent);
    flex: none;
  }
  .help-sheet .help-kv { gap: 10px 12px; }
  .help-kv dt {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: 56px;
    justify-self: start;
    align-self: start;
    padding: 2px 8px;
    border: 1px solid var(--divider);
    border-radius: 999px;
    background: var(--chip-bg);
    color: var(--text-1);
    line-height: 1.7;
  }
  .help-kv dd { line-height: 1.7; }

  /* ── 视觉打磨层（十一）：媒体库「本地文件」面板 ── */
  .md-input { height: 34px; border-color: var(--card-border); border-radius: 8px; }
  .md-filter { width: 100%; margin-bottom: 6px; box-sizing: border-box; }
  .md-filter::placeholder { color: var(--text-3); }
  .md-meta { margin: 0 4px 6px; color: var(--text-3); font-size: var(--fs-11); line-height: 1.4; }
  /* 记录数在左、清空在右：与「收藏 / 本地文件」面板的计数口径一致。 */
  .md-recent-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin: 0 4px 6px; }
  .md-recent-head .md-meta { flex: 1; min-width: 0; margin: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .md-recent-head .md-clear { flex: none; }
  .md-fav-current {
    display: flex;
    align-items: center;
    gap: 6px;
    width: calc(100% - 8px);
    margin: 0 4px 8px;
    padding: 7px 9px;
    border: 1px dashed var(--card-border);
    border-radius: 8px;
    background: transparent;
    color: var(--text-2);
    font: inherit;
    font-size: var(--fs-12);
    text-align: left;
    cursor: pointer;
    transition: background-color 140ms var(--ease), border-color 140ms var(--ease), color 140ms var(--ease);
  }
  .md-fav-current:hover { background: var(--row-hover); color: var(--text-1); }
  .md-fav-current svg { flex: none; width: 14px; height: 14px; fill: none; stroke: currentColor; stroke-width: 1.4; stroke-linejoin: round; }
  .md-fav-current.on { border-style: solid; border-color: var(--accent-edge); background: var(--accent-soft); color: var(--text-1); }
  .md-fav-current.on svg { fill: var(--accent); stroke: var(--accent); }
  .md-fav-current .md-fav-now { flex: none; font-weight: 600; }
  .md-fav-current .md-fav-title { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-3); font-size: var(--fs-11); }
  .md-fav-bar { display: flex; align-items: center; gap: 6px; margin: 0 4px 6px; }
  .md-fav-bar .md-filter { flex: 1; width: auto; min-width: 0; margin-bottom: 0; }
  .md-fav-bar .md-clear { flex: none; }
  .md-clear {
    padding: 4px 8px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--text-2);
    font: inherit;
    font-size: var(--fs-11);
    cursor: pointer;
    transition: background-color 140ms var(--ease), color 140ms var(--ease);
  }
  .md-clear:hover { background: var(--row-hover); color: var(--err-fg); }
  .md-clear.armed { background: var(--err-soft); color: var(--err-fg); font-weight: 600; }
  .md-clear:focus-visible { outline: 2px solid var(--focus-ring); outline-offset: 1px; }
  /* 最近观看：行底细进度条，一眼看出看到哪儿了（3px 在 34 行高里仍不压字，悬停再亮一档） */
  .md-fav .md-row { position: relative; overflow: hidden; }
  .md-prog-track {
    position: absolute;
    left: 8px;
    right: 8px;
    bottom: 3px;
    height: 3px;
    border-radius: 2px;
    background: var(--track-bg);
    overflow: hidden;
    pointer-events: none;
  }
  .md-prog-track i { display: block; height: 100%; background: var(--accent); border-radius: 2px; opacity: .85; }
  .md-fav .md-row:hover .md-prog-track i { opacity: 1; }
  /* 进度条悬停/拖动时间气泡 */
  .seek-tip {
    position: absolute;
    bottom: calc(100% + 2px);
    transform: translateX(-50%);
    padding: 1px 6px;
    border: 1px solid var(--divider);
    border-radius: 4px;
    background: var(--surface-1);
    color: var(--text-1);
    font-size: var(--fs-11);
    line-height: 1.5;
    white-space: nowrap;
    pointer-events: none;
    box-shadow: 0 2px 8px rgba(0, 0, 0, .32);
    z-index: 3;
  }
  :global([data-theme="C"]) .seek-tip { box-shadow: 0 2px 8px rgba(11, 18, 32, .14); }
  .md-go { height: 34px; border-radius: 8px; }
  .md-err { padding: 6px 8px; border-radius: 6px; background: var(--err-soft); }
  /* 本地条目前置小播放三角：悬停/当前播放时转强调色，与频道行做出区分 */
  .md-local-list .md-row::before {
    content: '';
    flex: none;
    width: 0;
    height: 0;
    border-style: solid;
    border-width: 4px 0 4px 6px;
    border-color: transparent transparent transparent var(--text-3);
    transition: border-color 140ms var(--ease);
  }
  .md-local-list .md-row:hover::before,
  .md-local-list .md-row.on::before { border-left-color: var(--accent); }
</style>
