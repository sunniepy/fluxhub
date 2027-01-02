import { get, writable } from 'svelte/store';
import { bridge } from '../bridge';
import { bridgeStore } from './bridgeStore';
import { switchToChannel, stepChannel, type TuneOutcome } from './channelSwitch';
import { settings } from './settingsStore';
import { requestChronoSearch } from './chronoSearch';
import { requestGlobalSearch } from './globalSearchRequest';
import { requestRemoteBack, requestRemoteHome } from './remoteNav';
import { isTyping } from '../dom';

/**
 * 遥控器接入（前端侧）：只做两件事——把按键报给宿主、把宿主给的动作落地。
 *
 * 为什么翻译放在宿主：键表是插件数据（`device_profiles`），停用遥控插件就该立刻失效。
 * 前端如果自己写一张 `AudioVolumeUp → volume_up` 的表，就把那份真值复制了一份，
 * 停用插件对它毫无影响——这正是"启停贯穿"要避免的退化。
 *
 * 边界：方向键/Enter/空格/Escape **不在这里处理**。页面自身（焦点、PlayerView 的
 * onKey）已经在处理它们，遥控层再插手会让一次按键触发两次动作。
 */

/**
 * OSD 分级（设计 `docs/design-osd-2026-12-20.md` D9）：
 * critical 抢占一切且 ≥4s；sticky 显式 clearOsd 前不过期；transient 2.2s、同 key 合并。
 * 只展示一条（播放页可见区只有 64px，不堆叠），被高优先级占用的低优先级进有界队列。
 * D21：被抢占的 transient 冻结剩余时长保留（陈旧上限 6s），抢占结束后恢复继续显示。
 * D22：sticky 是常驻底图（注册表），不再抢占/阻塞 transient——transient 直接盖在 sticky 上显示，
 * 到期后 sticky 自动回显；drain 顺序改 critical → transient → sticky，长时 sticky 不再吞掉瞬时反馈。
 */
export type OsdLevel = 'critical' | 'sticky' | 'transient';

/** 屏幕提示（OSD）：遥控是"按了看不见反馈"的设备，必须给回显。 */
export type Osd = {
  /** 主文案，如「音量 45」「静音」「频道 12」。 */
  text: string;
  /** 次要说明（失败原因、边界说明）；展示层单行截断，完整文案进 title。 */
  detail?: string;
  /** 递增序号：同样的文案连续按也要能重新计时。 */
  seq: number;
  level: OsdLevel;
  /** 同 key 合并 / 显式 clear 的依据；按语义取（volume、voice、asr.state…），不用文案。 */
  key: string;
  /** sticky 不走自动过期定时器，由 clearOsd 关闭。 */
  sticky: boolean;
  /** 本次展示时长 ms（transient 被抢占恢复时=冻结的剩余时长；critical=4000；sticky=0）。 */
  ttlMs: number;
};

type OsdDraft = { text: string; detail?: string; level: OsdLevel; key: string };
/**
 * 队列项（D21/D22）：`remaining` 是冻结的待展示时长，不随墙钟流逝；`holdUntil` 是 transient
 * 等待恢复的陈旧上限（超时丢弃，避免很久以后弹出过时回显）。只在 critical / 模态后排队，
 * sticky 不再挡 transient（D22），critical/sticky 项无上限。
 */
type Queued = OsdDraft & { remaining: number; holdUntil: number | null; frozen: boolean };

export const osd = writable<Osd | null>(null);

/**
 * 语音胶囊镜像：焦点在 FluxHub（主窗前台）时，语音键的聆听/识别/结果由 Windows 宿主顶层透明浮窗
 * `voice-osd` 画成屏幕顶部居中的胶囊（主窗内嵌 OSD 不再重复画 `key==='voice'` 的条目）。
 * 焦点在其他软件时宿主不拦截 Win+H（交给微软语音输入），也不显示胶囊。
 * 非 Windows 壳 / 浏览器预览没有这条命令：失败静默忽略，主窗内嵌 OSD 照旧显示。
 */
export const osdCapsuleHost = writable(false);
let lastOverlayMirror = '';
osd.subscribe((cur) => {
  const payload = cur
    ? { visible: true, key: cur.key, text: cur.text, detail: cur.detail ?? '', level: cur.level, seq: cur.seq }
    : { visible: false, key: '', text: '', detail: '', level: '', seq: 0 };
  const sig = JSON.stringify(payload);
  if (sig === lastOverlayMirror) return;
  lastOverlayMirror = sig;
  bridge
    .sendCommand<{ ok?: boolean }>('osd_overlay', payload)
    .then((r) => {
      if (r?.ok) osdCapsuleHost.set(true);
    })
    .catch(() => {});
});

const QUEUE_CAP = 8;
const T_TRANSIENT_MS = 2200;
const T_CRITICAL_MS = 4000;
/** D21：被抢占的 transient 最多等这么久（墙钟），超过即按过期丢弃。 */
const RESUME_MAX_MS = 6000;
/** D21：冻结的剩余不足这个数就不再恢复（避免恢复后一闪而过）。 */
const MIN_RESUME_MS = 400;

let seq = 0;
let current: Osd | null = null;
let queue: Queued[] = [];
/**
 * 当前展示条目的时间预算（D21）：只对 transient 有意义。
 * `shownAt` 是展示起点，`heldAt` 是悬停暂停起点（D20 暂停期间冻结剩余）；恢复/替换时重置。
 */
let shownAt = 0;
let heldAt: number | null = null;
let curTtl = 0;
/**
 * sticky 状态注册表（D17）：持久状态按 key 登记，不占单槽队列。
 * critical 抢占期间它留在表里，critical 过期后自动回到屏幕；同 key 更新排到最后（最新优先）；
 * 另一条 sticky 被 `clearOsd(key)` 清掉后，旧的那条仍能重新浮出来。
 */
const stickies = new Map<string, OsdDraft>();
/** D12 模态静默：由 installRemote 的 MutationObserver 写入，模态期间入队不显示。 */
let modalOpen = false;
let counters = { shown: 0, merged: 0, queued: 0, dropped: 0, expired: 0, parked: 0, resumed: 0, overlaid: 0 };

function lifetime(level: OsdLevel): number {
  if (level === 'critical') return T_CRITICAL_MS;
  if (level === 'sticky') return Number.POSITIVE_INFINITY;
  return T_TRANSIENT_MS;
}

/** 当前 transient 还剩多少展示时长（悬停暂停期间按 heldAt 定格）。 */
function remainingCurrent(now = Date.now()): number {
  if (!current || current.level !== 'transient') return 0;
  return Math.max(0, curTtl - ((heldAt ?? now) - shownAt));
}

function setCurrent(e: OsdDraft, ttlMs?: number): void {
  seq += 1;
  const ttl = e.level === 'transient' ? (ttlMs ?? T_TRANSIENT_MS) : e.level === 'critical' ? T_CRITICAL_MS : 0;
  current = {
    text: e.text,
    detail: e.detail,
    level: e.level,
    key: e.key || e.text,
    seq,
    sticky: e.level === 'sticky',
    ttlMs: ttl,
  };
  shownAt = Date.now();
  heldAt = null;
  curTtl = ttl;
  counters.shown += 1;
  osd.set(current);
}

function clearCurrent(): void {
  if (!current) return;
  current = null;
  shownAt = 0;
  heldAt = null;
  curTtl = 0;
  osd.set(null);
}

/** 清掉队列里超过陈旧上限的 transient（D21）。 */
function pruneQueue(now: number): void {
  for (let i = queue.length - 1; i >= 0; i--) {
    const q = queue[i];
    if (q.level === 'transient' && q.holdUntil != null && now >= q.holdUntil) {
      queue.splice(i, 1);
      counters.expired += 1;
    }
  }
}

/**
 * 入队（D21）：transient 冻结剩余时长 `remaining`（默认整段 TTL），`frozen` 标记它来自
 * 被抢占的在屏项；同 key 的旧 transient 项被最新文案替换，避免恢复出过时回显。
 */
function enqueue(
  e: OsdDraft,
  opts: { remaining?: number; frozen?: boolean; now?: number } = {},
): void {
  const now = opts.now ?? Date.now();
  pruneQueue(now);
  const remaining = opts.remaining ?? (e.level === 'transient' ? T_TRANSIENT_MS : lifetime(e.level));
  if (e.level === 'transient') {
    queue = queue.filter((q) => !(q.level === 'transient' && q.key === e.key));
    if (remaining < MIN_RESUME_MS) {
      counters.expired += 1;
      return;
    }
  }
  counters.queued += 1;
  if (queue.length >= QUEUE_CAP) {
    queue.shift(); // 满则丢最旧
    counters.dropped += 1;
  }
  queue.push({
    text: e.text,
    detail: e.detail,
    level: e.level,
    key: e.key || e.text,
    remaining,
    holdUntil: e.level === 'transient' ? now + RESUME_MAX_MS : null,
    frozen: !!opts.frozen,
  });
}

/**
 * D21：把正在显示的 transient 冻结进队列（剩余时长 + 保持悬停暂停时的定格语义），
 * 供 critical / sticky / 模态抢占后恢复。只登记，不触碰 current（调用方随后覆盖或清空）。
 */
function parkCurrent(now = Date.now()): void {
  if (!current || current.level !== 'transient') return;
  const rem = remainingCurrent(now);
  const c = current;
  counters.parked += 1;
  enqueue({ text: c.text, detail: c.detail, level: 'transient', key: c.key }, { remaining: rem, frozen: true, now });
}

/** sticky 注册表里最新登记的一条（Map 插入序末尾 = 最近更新）。 */
function latestSticky(): OsdDraft | null {
  let last: OsdDraft | null = null;
  for (const e of stickies.values()) last = e;
  return last;
}

/**
 * 出队（D12/D17/D21/D22）：空槽时按 critical → transient（冻结项）→ sticky（注册表最新）出队；
 * sticky 是常驻底图放最后，排队中的 transient 不会因 sticky 常驻被饿死/过期丢弃；
 * 出队前丢弃超过保留上限的 transient 项；恢复项按冻结的剩余时长展示，并计 resumed。
 */
function drain(now = Date.now()): void {
  if (modalOpen || current) return;
  pruneQueue(now);
  const ci = queue.findIndex((q) => q.level === 'critical');
  if (ci >= 0) {
    const [q] = queue.splice(ci, 1);
    setCurrent({ text: q.text, detail: q.detail, level: q.level, key: q.key });
    return;
  }
  const ti = queue.findIndex((q) => q.level === 'transient');
  if (ti >= 0) {
    const [q] = queue.splice(ti, 1);
    if (q.frozen) counters.resumed += 1;
    setCurrent({ text: q.text, detail: q.detail, level: q.level, key: q.key }, q.remaining);
    return;
  }
  const st = latestSticky();
  if (st) setCurrent(st);
}

/**
 * 分级入口。抢占规则与第十轮原型 `round10_osd.py` 的 optimized 分支一致，D17 补 sticky 注册表，
 * D21 补 transient 抢占保留，D22 补 sticky 底图语义：
 * critical 抢占所有（sticky 留在注册表、transient 冻结剩余时长进队列，过期后按序恢复）；
 * sticky 按 key 登记，空槽/当前是 sticky 时展示最新一条；当前是 transient 时不打断（登记即可，
 * transient 到期后 drain 回显 sticky）；当前是 critical 时等它过期；
 * transient 遇 critical 入队（冻结待展示时长，同 key 最新优先），遇 sticky 直接盖上去显示（计 overlaid）。
 */
export function showOsdLevel(text: string, detail: string | undefined, level: OsdLevel, key: string): void {
  const e: OsdDraft = { text, detail, level, key: key || text };
  if (level === 'sticky') {
    // 同 key 覆盖并移到末尾（最新优先）；不同 key 并存，清掉最新的后旧的要能浮回来
    stickies.delete(e.key);
    stickies.set(e.key, e);
    if (modalOpen) return; // 关闭模态后 drain 自然取最新 sticky
    if (current?.level === 'critical') return; // critical 期间不抢屏，过期后 drain 恢复
    if (current?.level === 'transient') return; // D22：常驻底图不打断瞬时反馈，到期后自动回显
    setCurrent(e);
    return;
  }
  if (modalOpen) {
    enqueue(e); // D12：模态打开期间入队，DOM 中不出现 .osd
    return;
  }
  if (level === 'critical') {
    parkCurrent(); // D21：transient 冻结，critical 过期后恢复
    setCurrent(e);
    return;
  }
  if (current && current.level === 'critical') {
    enqueue(e); // D21/D22：仅 critical 挡 transient；sticky 只是底图（见下）
    return;
  }
  if (current && current.level === 'transient' && current.key === e.key) {
    counters.merged += 1; // 连按音量：不新开条目，只更新文案并重新计时
    setCurrent(e);
    return;
  }
  if (current && current.level === 'sticky') counters.overlaid += 1; // D22：瞬时盖在常驻底图上
  setCurrent(e);
}

/** 兼容签名：默认 transient；可选第三个语义 key 供同 key 合并使用。 */
export function showOsd(text: string, detail?: string, key = 'osd'): void {
  showOsdLevel(text, detail, 'transient', key);
}

/**
 * 业务事件播报种类（与宿主 `announce_producer::EventKind` 对齐）。
 * 下载/播放/直播错误由宿主在事发处直接提交；前端只补语音指令结果等前端事实。
 */
export type AnnouncementKind =
  | 'voice_result'
  | 'task_done'
  | 'playback_failed'
  | 'channel_switch'
  | 'live_error'
  | 'disk_low'
  | 'component_fault';

/**
 * 业务事件生产者出口：把业务事实交给宿主 `announcement_produce`，统一走调度器的策略门禁 /
 * 去重 / 限流 / 队列（默认关闭时宿主按 `announcements_disabled` 丢弃）。不等待回包、浏览器预览
 * 或旧壳无此命令时静默忽略，绝不阻塞业务主链，也不复述识别原文。
 */
export function produceAnnouncement(kind: AnnouncementKind, text?: string): void {
  void bridge
    .sendCommand('announcement_produce', text ? { kind, text } : { kind })
    .catch(() => {});
}

/** sticky 的显式结束，也支持按 level 清（D16 的 `clearOsd('transient')`）。 */
export function clearOsd(keyOrLevel: string): void {
  if (keyOrLevel === 'transient' || keyOrLevel === 'sticky' || keyOrLevel === 'critical') {
    queue = queue.filter((q) => q.level !== keyOrLevel);
    if (keyOrLevel === 'sticky') stickies.clear();
    if (current && current.level === keyOrLevel) clearCurrent();
    drain();
    return;
  }
  stickies.delete(keyOrLevel);
  queue = queue.filter((q) => q.key !== keyOrLevel);
  if (current && current.key === keyOrLevel) {
    clearCurrent();
    drain();
  }
}

/** 展示层定时器到点回调：只认当前 seq，避免旧定时器关掉新提示。 */
export function osdExpired(seqNo: number): void {
  if (!current || current.seq !== seqNo) return;
  clearCurrent();
  drain();
}

/**
 * D12：模态开关。打开时把在显示的条目送回队列（sticky 留在注册表，不重复入队；
 * D21 起 transient 按冻结剩余时长保留），关闭后 drain 按 critical → transient → sticky 出队。
 */
export function setOsdModalOpen(open: boolean): void {
  if (modalOpen === open) return;
  modalOpen = open;
  if (open) {
    if (current) {
      if (current.level === 'sticky') {
        stickies.set(current.key, { text: current.text, detail: current.detail, level: 'sticky', key: current.key });
      } else if (current.level === 'transient') {
        parkCurrent();
      } else {
        enqueue({ text: current.text, detail: current.detail, level: current.level, key: current.key });
      }
      clearCurrent();
    }
  } else {
    drain();
  }
}

/**
 * D20/D21：悬停暂停与抢占冻结共用同一份时间预算。组件在 hover 进入/离开时调用，
 * 暂停期间（heldAt）remainingCurrent 定格，被抢占时冻结的剩余时长才不会多算。
 */
export function osdHold(held: boolean): void {
  if (!current || current.level !== 'transient') return;
  const now = Date.now();
  if (held) {
    if (heldAt == null) heldAt = now;
  } else if (heldAt != null) {
    shownAt += now - heldAt;
    heldAt = null;
  }
}

/** 诊断用：与 D2 `SegmentBus::status()` 同风格，计数可观测。 */
export type OsdStatus = {
  level: OsdLevel | null;
  key: string | null;
  queue: number;
  /** 注册表中的活跃 sticky 条数（D17；不计入 queue/cap）。 */
  stickies: number;
  cap: number;
  modalOpen: boolean;
  shown: number;
  merged: number;
  queued: number;
  dropped: number;
  expired: number;
  /** D21：被抢占冻结进队列的 transient 次数。 */
  parked: number;
  /** D21：冻结项恢复上屏的次数。 */
  resumed: number;
  /** D22：transient 盖在常驻 sticky 底图上显示（到期后 sticky 自动回显）的次数。 */
  overlaid: number;
};

export function osdStatus(): OsdStatus {
  return {
    level: current?.level ?? null,
    key: current?.key ?? null,
    queue: queue.length,
    stickies: stickies.size,
    cap: QUEUE_CAP,
    modalOpen,
    ...counters,
  };
}

/** D13：遥控与控制条共用的单一反馈映射；一律 transient、key=action，同 key 合并由 D9 负责。 */
const FEEDBACK_TEXT: Record<string, string> = {
  volume: '音量',
  mute: '静音',
  track: '轨道',
  bilingual: '双语字幕',
  live_dual: '直播双轨',
  live_asr: '语音识别流',
  live_voice: '声音翻译',
  toggle: '播放',
  seek: '进度',
  speed: '倍速',
  fullscreen: '全屏',
  pip: '画中画',
  favorite: '收藏',
  ai: 'AI 字幕',
};

/**
 * 失败沿用既有出口（`bilingualErr` / `playerBanner` / `actionError`），不重复弹两条。
 * `text` 可按状态覆盖主文案：静音开/关是两条不同事实，固定映射表说不出「取消静音」。
 */
export function feedback(action: string, ok: boolean, detail?: string, text?: string): void {
  if (!ok) return;
  const label = text ?? FEEDBACK_TEXT[action];
  if (!label) return;
  showOsdLevel(label, detail, 'transient', action);
}

/** 内部瞬时回显：显式给语义 key，避免不同文案互相合并/覆盖。 */
function show(text: string, detail?: string, key = 'osd'): void {
  showOsdLevel(text, detail, 'transient', key);
}

let state = { volume: 100, muted: false, open: false, paused: true };
let commitTimer: ReturnType<typeof setTimeout> | null = null;
let installed = false;
let offEvent: (() => void) | null = null;
let offModal: (() => void) | null = null;

type KeyReply = {
  actions?: Array<{ id: string; count?: number }>;
  pending?: string;
  channel?: number | null;
  reason?: string | null;
};

function isMediaKey(key: string): boolean {
  return key.startsWith('Audio') || key.startsWith('Media') || key === 'VolumeUp' || key === 'VolumeDown';
}

const DIGIT_ACTION = 'x.fluxhub.player.channel_digit';

async function sendKey(key: string, phase: 'down' | 'up'): Promise<void> {
  const reply = await bridge.sendCommand<KeyReply>('input_key', { key, state: phase });
  const actions = reply?.actions ?? [];
  if (actions.length === 0) {
    if (reply?.reason) show('该键暂未映射', reply.reason, 'remote:key');
    return;
  }
  const isDigit = actions.some((a) => a.id === DIGIT_ACTION);
  for (const action of actions) {
    // 数字键不是「动作」而是「输入」：宿主只累计位、不猜频道。若也走 apply，
    // 会落到 default 分支把「频道 12」覆盖成「该动作尚未落地」。
    if (action.id === DIGIT_ACTION) continue;
    await apply(action.id, action.count ?? 1);
  }
  // 数字键落点：1.5s 无输入后提交，交 channelSwitch 按播放列表原始序号切台（见 commitChannel）。
  if (isDigit) {
    if (reply.pending) show(`频道 ${reply.pending}`, '输入完成后自动提交', 'channel');
    if (commitTimer) clearTimeout(commitTimer);
    commitTimer = setTimeout(() => void commitChannel(), 1500);
  }
}

async function commitChannel(): Promise<void> {
  commitTimer = null;
  try {
    const r = await bridge.sendCommand<{ channel: number | null }>('input_commit', {});
    if (r?.channel != null) await tuneChannel(r.channel);
  } catch (e) {
    show('频道号提交失败', String((e as Error)?.message ?? e), 'channel');
  }
}

/** 切台结果回显：成功不再走右下角交互 OSD——改由 PlayerView 的调台横幅（底部居中）统一呈现；
 *  失败仍走交互 OSD，因为横幅只描述「正在播什么」、不承载错误态。 */
function showTuneOutcome(out: TuneOutcome, channel?: number): void {
  if (out.ok) return; // 成功：player:track 事件触发调台横幅，这里不再重复回显
  const head = channel != null ? `频道 ${channel}` : undefined;
  // 备线全试过仍失败（R83）：把「试了几条」说出来，别让用户以为只试了一条就放弃。
  // 只改文案，不改判定——原因仍然照抄宿主，不猜、不改写。
  const reason = out.tried !== undefined && out.tried > 1 ? `${out.message}（已试 ${out.tried} 条线路）` : out.message;
  if (out.code === 'no-playlist') {
    show(head ?? '未导入播放列表', reason, 'channel');
    return;
  }
  show(head ?? reason, head ? reason : undefined, 'channel');
}

/** 数字键提交后的落点：播放列表会话由 channelSwitch 统一解析（频道号=原始序号，1 起）。 */
async function tuneChannel(channel: number): Promise<void> {
  // P0-A：换台（切到别的频道）前先取消在听的语音，旧轮延迟结果/语义兜底随之失效。
  await cancelVoiceForPlayback();
  showTuneOutcome(await switchToChannel(channel), channel);
}

/** 上一个 / 下一个频道：在播沿队列，未在播沿整张播放列表（首尾循环）。返回是否切换成功。 */
async function stepByChannel(dir: -1 | 1): Promise<boolean> {
  await cancelVoiceForPlayback();
  const out = await stepChannel(dir);
  if (out.ok) showTuneOutcome(out);
  else show(dir < 0 ? '上一个频道' : '下一个频道', out.message, 'channel');
  return out.ok;
}

/* P3c R5 / D11：语音检索时间轴的关键词抽取（与 s7_ai_chain::normalize_voice 的触发词同口径）。
 * 去掉检索触发词与虚词、标点，剩下的连续串就是关键词（保留标题 / 频道 / 来源词原样，大小写不敏感
 * 的匹配口径由时间轴主页 §5.3 负责）。原文除触发词外没有关键词时返回空串（调用方不检索）。 */
export const CHRONO_SEARCH_TRIGGERS = [
  '时间轴里找', '时间轴检索', '时间轴搜索', '检索时间轴', '搜索时间轴',
  '搜索一下', '查找一下', '帮我找', '帮我搜', '检索', '查找', '搜一下', '搜一搜',
  '找一下', '找找', '查一下', '搜索', '搜',
] as const;
export const CHRONO_STOP_WORDS = [
  '能不能', '可以', '想要', '帮我', '请', '一下', '时间轴', '里面', '有没有', '关于', '语音',
  '看看', '的', '里', '中', '吧', '呢', '啊', '找', '搜', '查',
] as const;
export function chronoSearchKeyword(text: string): string {
  let rest = String(text ?? '');
  for (const t of CHRONO_SEARCH_TRIGGERS) rest = rest.split(t).join(' ');
  for (const w of CHRONO_STOP_WORDS) rest = rest.split(w).join(' ');
  rest = rest
    .replace(/[，。！？、；：,.!?;:"'`()（）【】\[\]]/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
  return rest;
}

/**
 * R47：语音全局搜索的关键词抽取。与时间轴检索的区别是**只去触发词与句首客套**，
 * 标题里的「的 / 里 / 中 / 吧」等一律保留——「搜索 我和我的祖国」不能被改字成
 * 「我和我祖国」，否则全局索引一条都命不中。
 */
export function globalSearchKeyword(text: string): string {
  let rest = String(text ?? '');
  // 长触发词先删，避免「搜索一下」先被「搜索」切碎后留下孤零零的「一下」。
  for (const t of [...CHRONO_SEARCH_TRIGGERS].sort((a, b) => b.length - a.length)) {
    rest = rest.split(t).join(' ');
  }
  rest = rest
    .replace(/[，。！？、；：,.!?;:"'`()（）【】\[\]]/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
  const LEAD = ['能不能', '可以', '想要', '帮我', '请', '一下', '有没有', '关于', '看看', '吧', '呢', '啊'];
  for (let changed = true; changed; ) {
    changed = false;
    for (const w of LEAD) {
      if (rest.startsWith(w)) {
        rest = rest.slice(w.length).trim();
        changed = true;
      }
    }
  }
  return rest.trim();
}

/**
 * 落地一个语音/遥控动作；返回 `true` = 已由界面层实际执行成功，`false` = 动作未落地或执行失败
 * （只出 OSD 说明）。返回值供语音指令结果播报判断：只播确已执行的结果，不把失败/未落地动作说成
 * 「已执行」。AI 语义动作 `x.fluxhub.player.play_pause` / `fullscreen` 与遥控动作名不同，这里做别名。
 */
async function apply(id: string, count: number, voiceText = ''): Promise<boolean> {
  const step = 5 * count;
  switch (id) {
    case 'volume_up':
      return bumpVolume(step);
    case 'volume_down':
      return bumpVolume(-step);
    case 'x.fluxhub.player.volume_mute':
      duckYieldToUser();
      return setMute(!state.muted);
    case 'x.fluxhub.player.media_play_pause':
    case 'x.fluxhub.player.play_pause':
      return playerCmd({ action: 'toggle' }, '播放/暂停');
    case 'x.fluxhub.player.fullscreen': {
      // 全屏真值在宿主与播放页本地，遥控层不缓存：先向宿主读当前态再取反。
      const info = await bridge
        .sendCommand<{ fullscreen?: boolean }>('player_state')
        .catch(() => null);
      const next = !Boolean(info?.fullscreen);
      return playerCmd({ action: 'fullscreen', value: next }, next ? '全屏' : '退出全屏');
    }
    case 'x.fluxhub.player.media_prev':
      return stepByChannel(-1);
    case 'x.fluxhub.player.media_next':
      return stepByChannel(1);
    case 'menu':
      show('菜单', '长按为背光（设备级，不进业务层）', 'menu');
      return true;
    // R36：遥控「主页 / 返回」不再只弹一条 OSD——真值在页面层（视图栈 / 浮层层级），
    // 这里只写请求，由 App.svelte 消费后导航并把结果回显成 OSD。
    case 'home':
      requestRemoteHome();
      return true;
    case 'back':
      requestRemoteBack();
      return true;
    // R47：语音全局搜索——关键词填进顶栏搜索框，结果覆盖频道 / 收藏 / 播放列表 / 节目单 /
    // 点播 / 插件 / 设置项；不自动起播、不改视图（结果面板是浮层）。
    case 'x.fluxhub.search': {
      const kw = globalSearchKeyword(voiceText);
      if (!kw) {
        show('语音搜索', '没有可用的搜索关键词', 'global-search');
        return false;
      }
      requestGlobalSearch(kw);
      return true;
    }
    // P3c R5 / D11：语音检索时间轴（纯本地白名单动作，零出网、不自动起播、不改意图）。
    case 'x.fluxhub.chrono.search': {
      const kw = chronoSearchKeyword(voiceText);
      if (!kw) {
        show('时间轴检索', '没有可用的检索关键词', 'chrono-search');
        return false;
      }
      requestChronoSearch(kw);
      return true;
    }
    default:
      // 未知动作不猜：宁可不动，也不乱发命令。
      show(id, '该动作尚未在宿主界面层落地', 'action');
      return false;
  }
}

async function setVolume(value: number): Promise<boolean> {
  const v = Math.round(value);
  const ok = await playerCmd({ action: 'volume', value: v });
  if (ok) {
    state.volume = v;
    // 与控制条滑杆同一口径：主文案「音量」，副行带百分号。
    feedback('volume', true, `${v}%`);
  }
  return ok;
}

async function setMute(value: boolean): Promise<boolean> {
  const ok = await playerCmd({ action: 'mute', value });
  if (ok) {
    state.muted = value;
    // 静音只报状态（副行留空，不再重复「静音」两遍）；取消静音时回显当前音量。
    feedback('mute', true, value ? '' : `音量 ${state.volume}%`, value ? '静音' : '取消静音');
  }
  return ok;
}

/**
 * P0-5 / P0-B：聆听期 ducking——播放中按下语音键把音量临时压到 25%，本轮任何终态
 * （结果 / 取消 / 超时 / 启动失败）都向宿主释放租约。音量真值、saved 与 volumeVersion
 * 全在宿主 `volume_controller`，前端只持有本轮租约令牌，不再缓存 original/ducked。
 */
export const VOICE_DUCK_FACTOR = 0.25;
let duckLease: { round: number; owner: string; volumeVersion: number | null } | null = null;

function voiceDuckOwner(round: number): string {
  return `voice-round-${round}`;
}

/** 安静发宿主命令：失败不弹「播放器未开启」（duck 是后台辅助，失败就静默放弃）。 */
async function quietHostCmd(command: string, args: Record<string, unknown>): Promise<Record<string, unknown> | null> {
  try {
    return (await bridge.sendCommand(command, args)) as Record<string, unknown>;
  } catch {
    return null;
  }
}

/**
 * 按下语音键时起 duck：仅内嵌播放页开着、未暂停、音量大于 0 时向唯一控制器申请租约。
 * 已存在旧轮租约时不接管（旧轮由自己的 finalizeVoice 释放），避免两份归属互相抢还原。
 */
async function duckStart(round: number): Promise<void> {
  if (duckLease) return;
  if (!state.open || state.paused || state.volume <= 0) return;
  const owner = voiceDuckOwner(round);
  const res = await quietHostCmd('volume_acquire', {
    owner,
    pct: Math.round(VOICE_DUCK_FACTOR * 100),
    round,
  });
  if (!res || res.acquired !== true) return;
  duckLease = {
    round,
    owner,
    volumeVersion: typeof res.volumeVersion === 'number' ? res.volumeVersion : null,
  };
  if (typeof res.volume === 'number') state.volume = res.volume;
}

/** 释放本轮租约；`round` 非空时只还属于自己的租约（重叠的新一轮不抢，避免抢跑）。 */
async function duckRestore(round: number | null = null): Promise<void> {
  const lease = duckLease;
  if (!lease || (round != null && lease.round !== round)) return;
  duckLease = null;
  const res = await quietHostCmd('volume_release', {
    owner: lease.owner,
    volumeVersion: lease.volumeVersion ?? undefined,
    round: lease.round,
  });
  if (res && typeof res.volume === 'number') state.volume = res.volume;
}

/** 用户手动调音量/静音：退出 duck，以用户操作值为准，旧恢复由版本令牌自动作废。 */
function duckYieldToUser(): void {
  if (duckLease) void duckRestore();
}

/** 供播放页滑块等其它入口在用户手动调音时退出 duck（P0-5）。 */
export function yieldVoiceDuck(): void {
  duckYieldToUser();
}

/** 遥控音量键：先释放本轮租约并取宿主真实音量，再以原音量为基准叠加。返回是否已写入。 */
async function bumpVolume(delta: number): Promise<boolean> {
  await duckRestore();
  const base = state.volume;
  return setVolume(Math.min(130, Math.max(0, base + delta)));
}

/** 播放器未开启时命令会失败：OSD 如实说明，不假装按到了。 */
async function playerCmd(args: Record<string, unknown>, successText?: string): Promise<boolean> {
  try {
    await bridge.sendCommand('player_cmd', args);
    if (successText) show(successText, undefined, 'player');
    return true;
  } catch (e) {
    show('播放器未开启', String((e as Error)?.message ?? e), 'player');
    return false;
  }
}

function onKeyDown(e: KeyboardEvent): void {
  // 聆听中（含起录/识别/等语义结果）：菜单 / Esc / 返回先当「取消」拦下，不能让页面或宿主把台切了（P0-2）。
  if (voicePhase !== 'idle' && isVoiceCancelKey(e.key)) {
    e.preventDefault();
    e.stopPropagation();
    if (e.key === 'ContextMenu' || e.key === 'Apps') voiceSwallowUp = e.key;
    void cancelVoice();
    return;
  }
  if (!isMediaKey(e.key) && isTyping(e.target)) return;
  if (!get(bridgeStore).ready) return;
  void sendKey(e.key, 'down');
}

function onKeyUp(e: KeyboardEvent): void {
  // 取消时被吞掉的那次菜单抬起不再结算（否则取消后宿主还会把短按菜单弹出来）。
  if (voiceSwallowUp === e.key) {
    voiceSwallowUp = null;
    return;
  }
  if (!isMediaKey(e.key) && isTyping(e.target)) return;
  if (!get(bridgeStore).ready) return;
  // 只有菜单键需要抬起（短按=菜单、长按=背光），其余键抬起不必往返一次。
  if (e.key === 'ContextMenu' || e.key === 'Apps') void sendKey(e.key, 'up');
}

/** 语音键（Win+H）按住说话的返回体（见壳 `asr_voice_stop`）。 */
type VoiceReply = {
  text?: string;
  recognized?: boolean;
  reason?: string | null;
  actionId?: string | null;
  /** 候选 C：规则未命中，宿主已起后台语义兜底，结果稍后经 `voice.intent` 下发。 */
  semanticPending?: boolean;
  /** 候选 D：仲裁胜出引擎 / 换台导致全部候选丢弃。 */
  winnerEngine?: string | null;
  stale?: boolean;
  engine?: string | null;
  durationMs?: number;
  /** `no-session`：会话已被取消或看门狗回收；`cancelled`：令牌失效（取消/新轮/换台），都属正常收尾。 */
  code?: string | null;
  id?: number | null;
  /** P0-A：回包会话令牌（旧壳缺这两个字段 → 按旧协议只靠轮次守卫降级）。 */
  voiceId?: number | null;
  voiceEpoch?: number | null;
  /** P0-3：`mode:"tap"` 的 stop 回包——会话已交壳侧 VAD 自动收尾，等 `voice.ended` 再取结果。 */
  pending?: boolean;
  autoEnd?: boolean;
  maxMs?: number;
  silenceMs?: number;
};

/** `asr_voice_start` 的回包：会话 token + 独立语音纪元 + 按住上限（看门狗到点自动收尾）。 */
type VoiceStartReply = { id?: number; voiceEpoch?: number; maxMs?: number };

/** 聆听中按这些键 = 取消本次语音（菜单两种模式都能上报；返回仅 2.4G；Esc 键盘）。 */
const VOICE_CANCEL_KEYS = ['Escape', 'ContextMenu', 'Apps', 'BrowserBack'];

function isVoiceCancelKey(key: string): boolean {
  return VOICE_CANCEL_KEYS.includes(key);
}

/**
 * P0-A：语音轮状态机。除 `idle` 的四态覆盖「起录中 → 聆听中（含 tap 自动收尾）→ 识别中 → 等语义结果」；
 * 任何终止路径都只经 [`finalizeVoice`] 退场（递增轮次、清状态、按原因 cancel、清 OSD、还 duck）。
 */
type VoicePhase = 'idle' | 'starting' | 'listening' | 'recognizing' | 'awaiting-intent';

/** `finalizeVoice` 退场原因：决定是否向壳侧发 `asr_voice_cancel`。 */
type VoiceFinalizeReason =
  | 'start-fail' // 起录失败：壳侧没有会话，只清本地
  | 'stop' // hold/tap 已发 stop：会话已被壳侧取走，再 cancel 会多 bump 纪元、误杀语义兜底
  | 'ended' // 看门狗收尾后已发 stop
  | 'cancel' // 取消键 / 新一轮顶掉旧轮
  | 'playback' // 换台 / 换片 / 停播
  | 'unmount' // 卸载遥控
  | 'player-closed'; // 播放器关闭

/** 需要壳侧取消的原因（已发 stop 的两条不能再 cancel：会递增纪元、作废刚起的语义兜底）。 */
function reasonNeedsCancel(reason: VoiceFinalizeReason): boolean {
  return reason === 'cancel' || reason === 'playback' || reason === 'unmount' || reason === 'player-closed';
}

let voicePhase: VoicePhase = 'idle';
/** 轮次号：每次开始 / `finalizeVoice` 退场 +1；旧轮回包与旧事件一律被轮次守卫丢弃。 */
let voiceRound = 0;
/** 当前轮的会话令牌（壳侧 start/stop 回包的 `voiceId`/`voiceEpoch`）：旧回包与旧事件按它对齐。 */
let voiceId: number | null = null;
let voiceEpoch: number | null = null;
/** `semanticPending` 后保留的本轮令牌：`voice.intent` 必须与之相符（保留到 intent 消费或下一轮开始）。 */
let voiceIntentId: number | null = null;
let voiceIntentEpoch: number | null = null;
/** P0-3：已松手进入 tap 自动收尾（壳侧 VAD 监听中），等 `voice.ended` 再取结果；phase 仍是 listening。 */
let voiceAutoEnd = false;
/** 起录在途的 Promise：结果带着壳侧返回的 id/epoch，取消要等它落地才能按 id 精准取消。 */
type VoiceStartOutcome =
  | { ok: true; id: number | null; epoch: number | null }
  | { ok: false; error: unknown };
let voiceStarting: Promise<VoiceStartOutcome> | null = null;
/** 取消时被吞掉的菜单抬起键（抬起不再结算）。 */
let voiceSwallowUp: string | null = null;

/**
 * P0-B：向宿主上报语音会话阶段，宿主据此驱动 captureDrain(默认 300ms)/cooldown(150ms) 门禁，
 * 门禁关闭期间禁止任何通知 TTS 启动（防止麦克风/系统声音串入与回声）。
 * 旧壳无此命令：静默忽略，不影响语音主链。
 */
function reportVoiceSession(state: 'recording' | 'processing' | 'idle'): void {
  let drainMs = 300;
  try {
    const a = get(settings)?.voice?.announcements;
    if (a && typeof a.captureDrainMs === 'number') drainMs = a.captureDrainMs;
  } catch {
    /* 设置不可读时用宿主默认 300ms */
  }
  void bridge
    .sendCommand('voice_session_update', {
      state,
      round: voiceRound,
      epoch: voiceEpoch ?? 0,
      captureDrainMs: drainMs,
    })
    .catch(() => {});
}

function errText(e: unknown): string {
  return String((e as Error)?.message ?? e);
}

function asNum(v: unknown): number | null {
  return typeof v === 'number' && Number.isFinite(v) ? v : null;
}

/** 发给壳侧的会话令牌参数：`id` 是壳读的字段，`voiceId` 同值（统一字段名），`voiceEpoch` 独立纪元。 */
function voiceTokenPayload(id: number | null, epoch: number | null): Record<string, unknown> {
  return { id: id ?? undefined, voiceId: id ?? undefined, voiceEpoch: epoch ?? undefined };
}

/**
 * P0-6：壳侧错误码 → 人话（主文案 + 去处）。`message` 只进日志 / 旧壳兜底，不直接丢给 OSD。
 * 与 `windows-shell/src/asr.rs` 的 `start_fail_code` / `voice_result_code` 逐字对齐。
 */
const VOICE_ERR_TEXT: Record<string, { text: string; detail?: string }> = {
  'plugin-disabled': { text: '语音识别未启用', detail: '设置 → 插件 → 本地 ASR 开启' },
  'no-engine': { text: '没有可用的识别引擎', detail: '设置 → 识别引擎 检查' },
  'no-ffmpeg': { text: '缺少 FFmpeg 录音组件', detail: '安装或修复 FFmpeg' },
  'mic-unavailable': { text: '麦克风不可用', detail: '检查系统麦克风权限或是否被占用' },
  'device-fallback': { text: '已切回默认麦克风', detail: '原设备不可用' },
  'too-short': { text: '说话时间太短', detail: '按住说完再松开' },
  'unrecognized': { text: '未识别到语音', detail: '请靠近麦克风再说一次' },
  'stale': { text: '换台，语音结果已丢弃' },
  'cancelled': { text: '已取消' },
  'busy': { text: '正在处理上一个语音', detail: '稍候再按' },
};

/** 壳侧错误串可能是 `{"code","message"}` JSON，也可能是旧壳纯文本；解析失败按原文兜底。 */
function parseVoiceError(e: unknown): { code?: string; message?: string } {
  const raw = errText(e);
  try {
    const o = JSON.parse(raw) as { code?: unknown; message?: unknown } | null;
    if (o && typeof o.code === 'string') {
      return { code: o.code, message: typeof o.message === 'string' ? o.message : '' };
    }
  } catch {
    /* 旧壳纯文本 */
  }
  return { message: raw };
}

/** 壳侧错误 → OSD：已知 code 用人话 + 去处；未知/旧壳退回「语音识别不可用 + 原始 message」。 */
function voiceErrOsd(e: unknown): { text: string; detail?: string } {
  const err = parseVoiceError(e);
  const mapped = err.code ? VOICE_ERR_TEXT[err.code] : undefined;
  if (mapped) {
    if (err.message) console.warn('[voice]', err.code, err.message);
    return mapped;
  }
  return { text: '语音识别不可用', detail: err.message || undefined };
}

/**
 * P0-A：语音轮的唯一退场出口。所有终止路径（启动失败 / hold·tap stop / 看门狗 ended / 取消 /
 * 换台换片停播 / 卸载 / 播放器关闭）只调它，不各自清状态。
 *
 * - 轮次不符立即返回（旧轮迟到的收尾不得动新轮），返回 `false`；
 * - 递增 `voiceRound` 本地作废（在途回包 / 旧事件 / 迟到语义结果随后全被守卫丢弃）；
 * - 清 phase、当前与保留令牌、OSD；
 * - 按原因发 `asr_voice_cancel`：启动在途时**先本地作废再等 start 落地**，拿到壳侧真实 id/epoch
 *   再取消（await 期间旧轮不得清掉或覆盖新轮 OSD）；拿不到 id 时退化成无参 cancel 兜底；
 * - `finally` 只做 `duckRestore(round)`（round 守卫 + 幂等，只还本轮的 duck）；
 * - 返回 `true` 表示「本次收尾后仍没有新轮」——调用方据此决定能否回显成功/失败文案。
 */
async function finalizeVoice(round: number, reason: VoiceFinalizeReason): Promise<boolean> {
  if (round !== voiceRound) return false;
  // 本地作废先于任何 await：取消/换台瞬间到达的旧回包、旧事件、旧 intent 全部进不来。
  const token = ++voiceRound;
  const pendingStart = voiceStarting;
  const sideId = voiceId ?? voiceIntentId;
  const sideEpoch = voiceEpoch ?? voiceIntentEpoch;
  voicePhase = 'idle';
  voiceAutoEnd = false;
  voiceId = null;
  voiceEpoch = null;
  voiceIntentId = null;
  voiceIntentEpoch = null;
  clearOsd('voice');
  // P0-B：语音会话结束 → 宿主进入 captureDrain → cooldown 门禁。
  reportVoiceSession('idle');
  try {
    if (reasonNeedsCancel(reason)) {
      try {
        if (pendingStart) {
          // 启动在途：等它落地（落地时轮次已变，start 的 then 不会写状态），拿返回的 id/epoch 精准取消；
          // 启动失败则壳侧没有会话，不必 cancel。
          const out = await pendingStart;
          if (out.ok) {
            await bridge.sendCommand('asr_voice_cancel', voiceTokenPayload(out.id, out.epoch));
          }
        } else if (sideId != null) {
          await bridge.sendCommand('asr_voice_cancel', voiceTokenPayload(sideId, sideEpoch));
        } else {
          // 还没拿到 id（旧壳 / 极端竞态）：无参 cancel 兜底（新壳照样递增纪元，旧壳兼容）。
          await bridge.sendCommand('asr_voice_cancel', {});
        }
      } catch {
        /* 取消失败不阻塞收尾：本地已作废，壳侧看门狗与下次起录会兜底 */
      }
    }
  } finally {
    // 只还本轮的 duck（round 守卫；幂等：已被用户接管 / 已还过时是空操作）。
    void duckRestore(round);
  }
  return token === voiceRound;
}

/**
 * P0-A：语音一轮的结果出口 —— **先校验再 OSD / apply**：轮次与回包令牌（voiceId/voiceEpoch）
 * 任一不符即丢弃（迟到回包不得覆盖新轮）；随后只经 [`finalizeVoice`] 退场，再落结果。
 * `semanticPending` 时保留本轮令牌到 `voiceIntentId/voiceIntentEpoch`，供 `voice.intent` 对齐。
 */
async function finishVoice(round: number, r: VoiceReply): Promise<void> {
  if (round !== voiceRound) return;
  // `no-session` / `cancelled` 是「这轮在壳侧已死」的终态回包：无论令牌如何都按本轮收尾（不弹误导）。
  const terminal = r?.code === 'no-session' || r?.code === 'cancelled';
  const rid = asNum(r?.voiceId) ?? asNum(r?.id);
  const epoch = asNum(r?.voiceEpoch);
  // 非终态回包带令牌就必须与当前轮一致；旧壳缺这两个字段 → 按旧协议降级（只靠轮次守卫）。
  if (!terminal) {
    if (rid != null && voiceId != null && rid !== voiceId) return;
    if (epoch != null && voiceEpoch != null && epoch !== voiceEpoch) return;
  }
  const keepId = voiceId;
  const keepEpoch = voiceEpoch;
  const stopped = await finalizeVoice(round, 'stop');
  if (!stopped) return;
  if (terminal) return;
  const text = (r?.text ?? '').trim();
  if (r?.recognized && text) {
    const detail = r.actionId ? `指令：${r.actionId}` : r.semanticPending ? '语义解析中…' : '已识别';
    show(text, detail, 'voice');
    if (r.actionId && r.actionId !== 'voice_trigger') {
      // 语音指令结果播报（P1/system）：只播执行结果，不复述识别原文；未落地动作不播「已执行」。
      void apply(r.actionId, 1, text).then((handled) => {
        if (handled) produceAnnouncement('voice_result');
      });
    }
    if (r.semanticPending) {
      // 语义兜底结果稍后从 `voice.intent` 来：保留本轮令牌，等 intent 消费或下一轮开始才清。
      voicePhase = 'awaiting-intent';
      voiceIntentId = keepId;
      voiceIntentEpoch = keepEpoch;
      // P0-B：语义解析仍属 processing 阶段，保持语音门禁关闭。
      reportVoiceSession('processing');
    }
    return;
  }
  // P0-6：结果码优先于文案猜测（too-short / stale / unrecognized 等统一走映射表）。
  const mapped = r?.code ? VOICE_ERR_TEXT[r.code] : undefined;
  if (mapped) {
    show(mapped.text, mapped.detail, 'voice');
    return;
  }
  show(r?.stale ? '换台，语音结果已丢弃' : '未识别到语音', r?.reason ?? '请靠近麦克风再说一次', 'voice');
}

/**
 * 遥控语音键：按下开始录、松开结束并识别。录音在壳侧（FFmpeg dshow → FunASR），
 * 这里只负责 OSD 回显与把识别出的口令落到已有动作上。
 *
 * P0-3：`mode` 由钩子按按住时长判定（`remote:key` 的 Voice up 附带）：
 * - `hold`（或旧钩子缺省）：松手即停录识别，行为与之前一致；
 * - `tap`：短按不立刻停录，交壳侧 VAD 说完自动收尾（`asr_voice_stop {mode:'tap'}` → `voice.ended`）。
 */
async function handleVoice(state: 'down' | 'up', mode?: 'hold' | 'tap'): Promise<void> {
  if (state === 'down') {
    if (voicePhase !== 'idle') {
      // 上一轮还没收尾（tap 自动收尾聆听中 / 识别中 / 等语义结果）：先按取消退场（递增轮次 + 发 cancel），
      // 等它落定再起新轮，否则壳侧会话还在会回 busy。
      await finalizeVoice(voiceRound, 'cancel');
    }
    voiceSwallowUp = null;
    const round = ++voiceRound;
    voicePhase = 'starting';
    voiceId = null;
    voiceEpoch = null;
    voiceIntentId = null;
    voiceIntentEpoch = null;
    voiceAutoEnd = false;
    // P0-B：按下语音键（录音阶段）立即关语音门禁。
    reportVoiceSession('recording');
    // 先清同 key 的旧 voice 提示（上一轮残留的「正在识别…」是 transient，D22 下 sticky 底图
    // 不会打断它）：否则识别中再按新的一轮，屏上还挂着「正在识别…」而不是「正在聆听…」。
    clearOsd('voice');
    // 进行中状态用 sticky：不会被 2.2s 定时器提前收走，松开时显式 clearOsd。
    showOsdLevel('正在聆听…', '松开结束', 'sticky', 'voice');
    void duckStart(round);
    const startPromise: Promise<VoiceStartOutcome> = bridge
      .sendCommand<VoiceStartReply>('asr_voice_start', {})
      .then((r): VoiceStartOutcome => {
        const id = asNum(r?.id);
        const epoch = asNum(r?.voiceEpoch);
        if (round === voiceRound) {
          voiceId = id;
          voiceEpoch = epoch;
          if (voicePhase === 'starting') voicePhase = 'listening';
        }
        return { ok: true, id, epoch };
      })
      .catch((error: unknown): VoiceStartOutcome => ({ ok: false, error }));
    voiceStarting = startPromise;
    void startPromise.then((out) => {
      if (voiceStarting === startPromise) voiceStarting = null;
      if (out.ok || round !== voiceRound) return;
      // 起录失败：只走 finalizeVoice('start-fail') 清场（清 OSD / 还 duck），仍是当前轮才回显原因。
      void finalizeVoice(round, 'start-fail').then((still) => {
        if (!still) return;
        const osd = voiceErrOsd(out.error);
        show(osd.text, osd.detail, 'voice');
      });
    });
    return;
  }
  // ---- up：松手 ----
  if (voicePhase !== 'starting' && voicePhase !== 'listening') return; // 已在识别/等语义：重复 up 忽略
  if (voiceAutoEnd) return; // 自动收尾中重复的 up：忽略，等 voice.ended
  const round = voiceRound;
  if (mode === 'tap') {
    await handleVoiceTapUp(round);
    return;
  }
  voicePhase = 'recognizing';
  // P0-B：进入识别（processing）阶段，保持语音门禁关闭。
  reportVoiceSession('processing');
  clearOsd('voice');
  try {
    if (voiceStarting) {
      const out = await voiceStarting;
      if (!out.ok || round !== voiceRound) return;
    }
    if (round !== voiceRound) return;
    show('正在识别…', undefined, 'voice');
    const r = await bridge.sendCommand<VoiceReply>('asr_voice_stop', voiceTokenPayload(voiceId, voiceEpoch));
    if (round !== voiceRound) return; // 已被取消或新一轮作废：旧回包不得覆盖当前 OSD
    await finishVoice(round, r);
  } catch (e) {
    if (round !== voiceRound) return;
    const osd = voiceErrOsd(e);
    // stop 本身失败：本地作废并按「取消」清理（若壳侧还留着会话，一并停掉，别让它继续录）。
    const still = await finalizeVoice(round, 'cancel');
    if (still) show(osd.text === '语音识别不可用' ? '识别失败' : osd.text, osd.detail, 'voice');
  }
}

/**
 * P0-3：tap 短按松手——不立刻停录，转壳侧能量 VAD 自动收尾（尾静音 1.2s / 上限 10s / 一直无声 3s）。
 * 等待期间保持聆听 OSD 与 duck，壳推 `voice.ended` 后由 [`onVoiceEnded`] 取结果。
 * P0-A：stop 带本轮令牌；回包 pending/autoEnd 才置自动收尾态，否则按普通结果经 finishVoice 收尾。
 */
async function handleVoiceTapUp(round: number): Promise<void> {
  try {
    if (voiceStarting) {
      const out = await voiceStarting;
      if (!out.ok || round !== voiceRound) return;
    }
    if (voicePhase !== 'listening' || round !== voiceRound) return;
    showOsdLevel('正在聆听…', '说完自动结束', 'sticky', 'voice');
    const r = await bridge.sendCommand<VoiceReply>('asr_voice_stop', {
      ...voiceTokenPayload(voiceId, voiceEpoch),
      mode: 'tap',
    });
    // 回包到前已被 voice.ended / 取消收走：不得再置自动收尾态（否则永远等不到下一次事件）。
    if (round !== voiceRound || voicePhase !== 'listening') return;
    if (r?.autoEnd || r?.pending) {
      voiceAutoEnd = true;
      return;
    }
    // 旧壳不认识 `mode`：stop 已直接停录并返回识别结果，按普通结果收尾。
    voicePhase = 'recognizing';
    reportVoiceSession('processing');
    clearOsd('voice');
    show('正在识别…', undefined, 'voice');
    await finishVoice(round, r);
  } catch (e) {
    if (round !== voiceRound) return;
    const osd = voiceErrOsd(e);
    const still = await finalizeVoice(round, 'cancel');
    if (still) show(osd.text === '语音识别不可用' ? '识别失败' : osd.text, osd.detail, 'voice');
  }
}

/**
 * 聆听中取消（P0-2 + P0-A）：取消键覆盖 starting / listening / recognizing / awaiting-intent。
 * 唯一出口 finalizeVoice('cancel')：本地先作废在途回包，再递增独立纪元发 cancel
 * （壳侧据此丢弃延迟识别与语义兜底），本轮 duck 只还一次。
 */
async function cancelVoice(): Promise<void> {
  if (voicePhase === 'idle') return;
  const still = await finalizeVoice(voiceRound, 'cancel');
  if (still) show('已取消', undefined, 'voice');
}

/**
 * P0-A：播放入口（play_open / load / stop）先取消在听的语音——本地作废 + 壳侧 cancel；
 * 壳侧在 play_open / player_cmd 也有同样兜底。非语音态直接返回（不发任何命令）。
 */
export async function cancelVoiceForPlayback(): Promise<void> {
  if (voicePhase === 'idle') return;
  await finalizeVoice(voiceRound, 'playback');
}

/**
 * 壳侧看门狗把聆听会话自动结束了（`voice.ended`，P0-1）：前端替用户「松手」，
 * 取走已录到的结果识别。P0-A：只在 listening 轮接受、且事件令牌与当前轮一致（旧事件不得清掉新轮 OSD）。
 */
async function onVoiceEnded(payload: Record<string, unknown>): Promise<void> {
  if (voicePhase !== 'listening') return; // 已松手/已取消/已识别：以那次收尾为准
  const id = asNum(payload.voiceId) ?? asNum(payload.id);
  const epoch = asNum(payload.voiceEpoch);
  if (id != null && voiceId != null && id !== voiceId) return; // 旧轮事件：不得收掉新一轮
  if (epoch != null && voiceEpoch != null && epoch !== voiceEpoch) return;
  const round = voiceRound;
  voiceAutoEnd = false;
  voicePhase = 'recognizing';
  reportVoiceSession('processing');
  clearOsd('voice');
  try {
    show('正在识别…', undefined, 'voice');
    const r = await bridge.sendCommand<VoiceReply>('asr_voice_stop', voiceTokenPayload(voiceId, voiceEpoch));
    if (round !== voiceRound) return; // 迟到的回包：旧轮不得覆盖新轮 OSD
    await finishVoice(round, r);
  } catch (e) {
    if (round !== voiceRound) return;
    const osd = voiceErrOsd(e);
    const still = await finalizeVoice(round, 'cancel');
    if (still) show(osd.text === '语音识别不可用' ? '识别失败' : osd.text, osd.detail, 'voice');
  }
}

/** D2 白名单状态 → OSD 文案；文案只映射已知态，未知态如实回显，不猜原因。 */
function str(v: unknown): string {
  return typeof v === 'string' ? v : '';
}

/**
 * 候选 C：规则未命中的语音由本机模型语义兜底，只有白名单枚举动作才下发（旧代次已在
 * tauri.ts 丢弃）。空 actionId / 非白名单一律不执行——不猜。
 *
 * P0-A：只承认当前处于 `awaiting-intent` 的一轮，且载荷里的 `voiceId`/`voiceEpoch` 必须与
 * `semanticPending` 时保留的令牌一致；取消 / 换台 / 新一轮之后迟到的语义结果一律丢弃
 * （无当前会话不执行）。旧壳的 `voice.intent` 不带令牌 → 只要求「此刻正处于 awaiting-intent」。
 */
function consumeVoiceIntent(payload: Record<string, unknown>): void {
  if (voicePhase !== 'awaiting-intent') return; // 无当前等待中的会话：不执行、不回显
  const id = asNum(payload.voiceId);
  const epoch = asNum(payload.voiceEpoch);
  if (id != null && voiceIntentId != null && id !== voiceIntentId) return;
  if (epoch != null && voiceIntentEpoch != null && epoch !== voiceIntentEpoch) return;
  const actionId = str(payload.actionId);
  if (!actionId) {
    // 语义兜底没有可执行动作：本轮等待就此结束，走唯一出口收尾（清 phase/保留令牌/OSD，duck 还一次且幂等），
    // 不能留在 awaiting-intent 悬挂。
    void finalizeVoice(voiceRound, 'stop');
    return;
  }
  // 消费即结束本轮等待：递增轮次并清保留令牌，此后任何迟到回包/事件都进不来。
  ++voiceRound;
  voicePhase = 'idle';
  voiceIntentId = null;
  voiceIntentEpoch = null;
  reportVoiceSession('idle');
  const text = str(payload.text) || '语音指令';
  show(text, `语义指令：${actionId}`, 'voice');
  if (actionId !== 'voice_trigger') {
    // 语音指令结果播报（P1/system）：语义兜底同样只播执行结果，不复述识别原文。
    void apply(actionId, 1, text).then((handled) => {
      if (handled) produceAnnouncement('voice_result');
    });
  }
}

/**
 * 消费宿主 P0 `visualRequired` 视觉提示（§5.2.3 / §5.3）：严重故障（磁盘严重不足 / 关键组件损坏）
 * 无论白天还是免打扰时段、即便声音已发声或 TTS 不可用被丢弃，都必须保留 OSD 完整文案。
 * critical 级（抢占并冻结低优先级提示，≥4s）。
 */
function consumeAnnouncementVisual(payload: Record<string, unknown>): void {
  const text = str(payload.text) || str(payload.eventKey) || '重要提醒';
  const sceneLabel: Record<string, string> = {
    task: '任务',
    playback: '播放',
    live: '直播',
    system: '系统',
  };
  // 宿主回包带 quietHours（旧壳无此字段时按免打扰口径兜底，保持旧文案）。
  const tail = payload.quietHours === false ? '严重故障提醒' : '免打扰时段 · 仅视觉提示';
  const detail = [sceneLabel[str(payload.scene)], tail]
    .filter(Boolean)
    .join(' · ');
  const eventKey = str(payload.eventKey) || 'visual';
  showOsdLevel(text, detail || undefined, 'critical', `announce:${eventKey}`);
}

function consumeLiveTopic(topic: string, payload: Record<string, unknown>): void {
  if (topic === 'live.error') {
    // 宿主给的 message 原样；task/backend 只作 detail 展示，不参与排队。
    // 播报侧由事发处（asr_stream 的 live.error）提交 live 场景 P1 请求，这里只负责视觉。
    const message = str(payload.message) || '直播错误';
    const parts = [str(payload.task), str(payload.backend)].filter(Boolean);
    showOsdLevel(message, parts.length ? parts.join(' · ') : undefined, 'critical', 'live.error');
    return;
  }
  if (topic === 'asr.state') {
    const s = str(payload.state);
    if (s === 'stopped' || s === 'off') {
      clearOsd('asr.state');
      return;
    }
    const label: Record<string, string> = {
      connected: '语音识别 已连接',
      degraded: '语音识别 已降级',
      recognizing: '语音识别 识别中',
    };
    const engine = str(payload.engine) || str(payload.name);
    showOsdLevel(label[s] || `语音识别 ${s || '状态变化'}`, engine || undefined, 'sticky', 'asr.state');
    return;
  }
  if (topic === 'mt.state') {
    const s = str(payload.state);
    if (s === 'active' || s === 'off' || s === 'stopped') {
      clearOsd('mt.state');
      return;
    }
    const label: Record<string, string> = {
      degraded: '翻译 已降级',
      recovered: '翻译 已恢复',
      fallback: '翻译 已回落本地',
    };
    const backend = str(payload.backend) || str(payload.name);
    showOsdLevel(label[s] || `翻译 ${s || '状态变化'}`, backend || undefined, 'sticky', 'mt.state');
  }
}

/** D12：模态存在期间 C 族入队不显示；关闭后由 setOsdModalOpen(false) 出队。 */
function installModalObserver(): () => void {
  const check = () => setOsdModalOpen(!!document.querySelector('[aria-modal="true"]'));
  check();
  if (typeof MutationObserver === 'undefined') return () => setOsdModalOpen(false);
  const mo = new MutationObserver(check);
  mo.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ['aria-modal'] });
  return () => {
    mo.disconnect();
    setOsdModalOpen(false);
  };
}

/**
 * 装好遥控监听。返回卸载函数（App 的 onMount 用它清理）。
 * 幂等：重复调用不会叠加监听。
 */
export function installRemote(): () => void {
  if (installed) return () => {};
  installed = true;
  window.addEventListener('keydown', onKeyDown);
  window.addEventListener('keyup', onKeyUp);
  offModal = installModalObserver();
  offEvent = bridge.onNativeEvent((event) => {
    // Windows 壳钩子转发的键：系统把音量/媒体/浏览器键吃掉、页面收不到 keydown；
    // G23 语音键（Win+H）也被壳拦成 Voice down/up。统一从这里进。
    if (event.topic === 'remote:key') {
      const p = event.payload as { key?: unknown; state?: unknown; mode?: unknown; heldMs?: unknown };
      const key = p.key;
      if (typeof key !== 'string' || !key) return;
      if (key === 'Voice') {
        // P0-3：手势由钩子按按住时长判（mode），前端不建第二份阈值表；缺省按 hold 兼容旧钩子。
        const mode = p.mode === 'tap' ? 'tap' : p.mode === 'hold' ? 'hold' : undefined;
        void handleVoice(p.state === 'up' ? 'up' : 'down', mode);
        return;
      }
      // 聆听中（2.4G 的返回键只会从这里来）：先当「取消」拦下，不进页面/宿主。
      if (voicePhase !== 'idle' && isVoiceCancelKey(key)) {
        if (p.state === 'up') return;
        void cancelVoice();
        return;
      }
      if (p.state === 'up') {
        // 只有菜单类键需要抬起结算（短按=菜单、长按=背光）；其余抬起不往返。
        if (key === 'ContextMenu' || key === 'Apps') void sendKey(key, 'up');
        return;
      }
      void sendKey(key, 'down');
      return;
    }
    // 候选 C：后台语义兜底采纳结果（白名单动作）；代次判定义务仍只在 tauri.ts 一处。
    if (event.topic === 'voice.intent') {
      consumeVoiceIntent(event.payload);
      return;
    }
    // P0-1：壳侧看门狗（超时）把聆听会话自动收尾 → 前端替用户松手取结果，清聆听 OSD。
    if (event.topic === 'voice.ended') {
      void onVoiceEnded(event.payload as Record<string, unknown>);
      return;
    }
    // 消费宿主 P0 `visualRequired` 播报：免打扰放行的严重提醒在 OSD 上保留完整文案。
    if (event.topic === 'announcement:visual') {
      consumeAnnouncementVisual(event.payload as Record<string, unknown>);
      return;
    }
    // D2 白名单出口：只消费白名单状态 topic（含候选 C `voice.intent`），段事件 / 草稿一律不进 OSD。
    // 旧代次事件已由 tauri.ts 的 lastGen 丢弃，这里不重复做 gen 判定（呼应 D1 单源）。
    if (event.topic === 'live.error' || event.topic === 'asr.state' || event.topic === 'mt.state') {
      consumeLiveTopic(event.topic, event.payload);
      return;
    }
    if (event.topic === 'player:opened') {
      // 只认内嵌播放页（外置窗不参与 ducking，也不收 player:state 快照）。
      const p = event.payload as { embedded?: boolean };
      if (p.embedded !== false) {
        state.open = true;
        state.paused = false;
      }
      // P0-A：播放器真的开了（换台/换片/起播）→ 还在听的语音轮已失效，走唯一退场出口并取消壳侧会话。
      if (voicePhase !== 'idle') void finalizeVoice(voiceRound, 'playback');
      return;
    }
    if (event.topic === 'player:closed') {
      const p = event.payload as { embedded?: boolean };
      if (p.embedded !== false) {
        state.open = false;
        state.paused = true;
        // P0-A：播放器关闭 → 聆听中的语音轮走 finalizeVoice（含 duck 还原）；不在语音态则兜底还原 duck。
        if (voicePhase !== 'idle') void finalizeVoice(voiceRound, 'player-closed');
        else void duckRestore();
      }
      return;
    }
    if (event.topic !== 'player:state') return;
    const p = event.payload as { volume?: number; muted?: boolean; open?: boolean; paused?: boolean };
    if (typeof p.volume === 'number') {
      // P0-B：播放器音量真值与外部改动保护均在宿主 volume_controller；
      // 用户在滑块/滚轮改音量会递增 volumeVersion，使在途恢复自动失效。
      state.volume = p.volume;
    }
    if (typeof p.muted === 'boolean') state.muted = p.muted;
    if (typeof p.open === 'boolean') state.open = p.open;
    if (typeof p.paused === 'boolean') state.paused = p.paused;
  });
  return () => {
    window.removeEventListener('keydown', onKeyDown);
    window.removeEventListener('keyup', onKeyUp);
    // P0-A：卸载也是语音轮的终止路径 —— 走唯一退场出口（本地作废 + 壳侧 cancel + 还 duck）；
    // 不在语音态时仍兜底还原 duck（幂等）。
    if (voicePhase !== 'idle') void finalizeVoice(voiceRound, 'unmount');
    else void duckRestore();
    offEvent?.();
    offEvent = null;
    offModal?.();
    offModal = null;
    installed = false;
  };
}

/** 诊断用：设置页显示当前遥控事实（模式/键表/核心键表）。 */
export type RemoteState = {
  mode: string;
  pending: string;
  profiles: Array<{ plugin: string; model: string; profile_id: string }>;
  keyboard: boolean;
};

export async function queryRemoteState(): Promise<RemoteState | null> {
  try {
    return await bridge.sendCommand<RemoteState>('input_state', {});
  } catch {
    return null;
  }
}
