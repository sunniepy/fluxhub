<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { findPetVoiceClip } from './voicePack';

  type PetState = 'idle' | 'listening' | 'thinking' | 'speaking' | 'happy' | 'error' | 'sleeping' | 'dragging' | 'busy';
  type Bubble = { text: string; detail: string; critical: boolean; eventKey?: string; force?: boolean; sticky?: boolean };
  type PetSize = 'small' | 'medium' | 'large';
  type PetSkin = 'classic' | 'peach' | 'grape' | 'ocean';
  type PetAccessory = 'none' | 'bow' | 'crown' | 'scarf' | 'cape';

  type PetEvent = { name: string; data: Record<string, unknown> };

  const w = window as any;
  const PET_EVENT = 'pet://event';

  function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
    return w.__TAURI_INTERNALS__.invoke(cmd, args ?? {});
  }

  let mood = $state<PetState>('idle');
  let bubble = $state<Bubble | null>(null);
  // P2：气泡排队位（同一时刻最多 1 个当前气泡 + 1 个排队位；critical 抢占时把被顶掉的 transient 压回这里）。
  // 不参与渲染，用普通变量（$state 代理对象在状态间搬运后身份/取值不可靠，转运一律浅拷贝）。
  let queuedBubble: Bubble | null = null;
  let menuOpen = $state(false);
  let passThrough = $state(false);
  let autoStart = $state(false);
  let dragging = $state(false);
  // P3a R4 / D10：主窗口是否前台可见（Windows 壳经 app.visibility 推送）。
  // 可见时 transient 气泡不出、只做表情（critical 不受此门限制），避免同一提醒两处重复。
  let mainVisible = $state(false);
  // 桌宠语音（v0.2）：用 WebView2 的 Web Speech 本地系统语音念自己的短提示，独立于主壳 SAPI。
  // 默认开，可在右键菜单关闭（pet.json 的 voice）。
  let voiceOn = $state(true);
  // 音色（v0.10）：soft 柔声（默认）/ child 儿童童声；设 pet.json `voiceTone`，设置页分段 + 壳广播热更新。
  let voiceTone = $state<VoiceTone>('soft');
  // 正在念提示（驱动嘴边的声波小弧线与“说话感”）。
  let talking = $state(false);
  // P2：气泡开关（pet.json bubble，默认 true）；关闭时只做表情不出气泡（critical 也不出）。
  let bubbleOn = $state(true);
  // P2：大小三档（pet.json size，默认 large = 160 逻辑宽）；窗口恒 300×340，只缩放形象。
  let size = $state<PetSize>('large');
  // P3：皮肤换色（pet.json skin，默认 classic）：只换配色不改形象，四套配色由 .stage[data-skin] 的 CSS 变量给。
  let skin = $state<PetSkin>('classic');
  // P3 第二批：配饰（pet.json accessory，默认 none）：固定配色 SVG 小件，只加装饰、不改配色与表情。
  let accessory = $state<PetAccessory>('none');
  // P3：桌面漫步（pet.json walk，默认关）：壳负责挪窗，页面只按 sys.walk 做转身镜像与摇摆步态。
  let walkOn = $state(false);
  let walking = $state(false);
  let walkDir = $state(-1);
  // P3 对话（v0.11）：按住果果说话 —— idle（没按）/ starting（起录请求在途）/ listening（在听）/ thinking（松手后识别 + 本机模型作答）。
  // 按住 ≥600ms 且没拖动才进入；松手结束。拖拽（>5px）与单击（<600ms 松手）保持原行为。
  type TalkPhase = 'idle' | 'starting' | 'listening' | 'thinking';
  let talkPhase = $state<TalkPhase>('idle');
  const TALK_HOLD_MS = 600;
  const TALK_MAX_MS = 15000;
  let holdTimer: ReturnType<typeof setTimeout> | undefined;
  let talkTimer: ReturnType<typeof setTimeout> | undefined;
  let talkSeq = 0;
  let talkPointerId = -1;
  let talkStartPromise: Promise<unknown> | null = null;
  // P2：下载任务在跑（busy 态）与平均进度（0–100，0 表示进度未知走转圈）。
  let taskRunning = $state(false);
  let taskPercent = $state(0);
  let petScale = $derived(size === 'small' ? 0.6 : size === 'medium' ? 0.8 : 1);
  let petH = $derived(Math.round(176 * petScale * 10) / 10);
  const SIZE_ORDER: PetSize[] = ['small', 'medium', 'large'];
  const SIZE_LABEL: Record<PetSize, string> = { small: '小', medium: '中', large: '大' };
  const SKIN_ORDER: PetSkin[] = ['classic', 'peach', 'grape', 'ocean'];
  const SKIN_LABEL: Record<PetSkin, string> = { classic: '经典', peach: '蜜桃', grape: '葡萄', ocean: '海蓝' };
  const ACCESSORY_ORDER: PetAccessory[] = ['none', 'bow', 'crown', 'scarf', 'cape'];
  const ACC_LABEL: Record<PetAccessory, string> = { none: '无', bow: '蝴蝶结', crown: '小皇冠', scarf: '围巾', cape: '小披风' };

  let bodyEl: HTMLDivElement | undefined = $state();
  let bubbleEl: HTMLDivElement | undefined = $state();
  let menuEl: HTMLDivElement | undefined = $state();

  const TONE_ORDER: VoiceTone[] = ['soft', 'broadcast', 'child'];
  const TONE_LABEL: Record<VoiceTone, string> = { soft: '柔声', child: '童声', broadcast: '播音' };
  // 播报用词：菜单/试听念出来时「播音」在神经 TTS 里易含糊，改念同义且更清晰的「广播」。
  const TONE_SPEAK: Record<VoiceTone, string> = { soft: '柔声', child: '童声', broadcast: '广播' };

  let stateTimer: ReturnType<typeof setTimeout> | undefined;
  let bubbleTimer: ReturnType<typeof setTimeout> | undefined;
  // 气泡自增令牌：Svelte 5 的 $state 会把对象包成代理，不能用 bubble === b 判断「还是同一个气泡」。
  let bubbleSeq = 0;
  let idleTimer: ReturnType<typeof setTimeout> | undefined;
  let greetTimer: ReturnType<typeof setTimeout> | undefined;
  const BUBBLE_TRANSIENT_MS = 2200;
  const BUBBLE_CRITICAL_MS = 4200;
  const BUBBLE_DEDUP_MS = 2000;
  const GREET_DELAY_MS = 650;
  // 启动 / 退出声音回应（v0.7）：软件启动问候一句、退出前告别一句（与 VOICE_STYLES 的 app.launch / app.exit 配套）。
  const APP_GREET_TEXT = '果果来啦，嘿嘿，FluxHub 启动好啦～';
  const APP_BYE_TEXT = '果果拜拜啦～';
  let lastKeys: Record<string, number> = {};
  let lastTextAt = { text: '', at: 0 };

  /** 表情回落：有任务在跑回 busy，否则 idle（busy 是持续态，不靠定时器退出）。 */
  function baseState(): PetState {
    return taskRunning ? 'busy' : 'idle';
  }

  function setState(next: PetState, revertMs = 0) {
    if (stateTimer) clearTimeout(stateTimer);
    mood = next;
    if (revertMs > 0) {
      stateTimer = setTimeout(() => {
        if (mood === next) mood = baseState();
      }, revertMs);
    }
  }

  function resetIdle() {
    if (idleTimer) clearTimeout(idleTimer);
    idleTimer = setTimeout(() => {
      if (mood === 'idle' && !taskRunning) mood = 'sleeping';
    }, 180_000);
  }

  function wake() {
    if (mood === 'sleeping') mood = baseState();
    resetIdle();
  }

  function clearBubbleTimer() {
    if (bubbleTimer) clearTimeout(bubbleTimer);
    bubbleTimer = undefined;
  }

  /** 气泡门（§5 气泡规则）：气泡关闭全不出；transient 在主窗口前台可见时不出（只做表情）；critical 不受前台抑制。 */
  function bubbleAllowed(critical: boolean): boolean {
    if (!bubbleOn) return false;
    if (!critical && mainVisible) return false;
    return true;
  }

  /** 气泡停留：短句用基准时长，长文案随字数延长，避免话还没念完气泡先消失。 */
  function bubbleHoldMs(b: Bubble): number {
    const base = b.critical ? BUBBLE_CRITICAL_MS : BUBBLE_TRANSIENT_MS;
    const cap = b.critical ? 7800 : 6000;
    return Math.min(cap, Math.max(base, 900 + b.text.length * 110));
  }

  function presentBubble(b: Bubble) {
    clearBubbleTimer();
    const seq = ++bubbleSeq;
    const cur: Bubble = { ...b };
    bubble = cur;
    petLog(`bubble show text=${cur.text.slice(0, 16)} critical=${cur.critical ? 1 : 0}`);
    void tick().then(reportHits);
    // R48 朗读气泡（sticky）：不按短句时长自动收，念完 / 点击 / 停念时由流程收尾。
    if (cur.sticky) return;
    bubbleTimer = setTimeout(() => {
      if (seq === bubbleSeq) finishBubble();
    }, bubbleHoldMs(cur));
  }

  /** 当前气泡收尾（到期 / 手动 × / 播报结束）：排队位仍允许显示就接上。 */
  function finishBubble() {
    clearBubbleTimer();
    bubbleSeq++;
    bubble = null;
    const pending = queuedBubble;
    queuedBubble = null;
    const next: Bubble | null = pending ? { ...pending } : null;
    petLog(`bubble hide next=${next ? 1 : 0}`);
    if (next && (next.force ? bubbleOn : bubbleAllowed(next.critical))) {
      presentBubble(next);
      return;
    }
    void tick().then(reportHits);
  }

  function clearBubble() {
    finishBubble();
  }

  /** 隐藏 / 关闭气泡开关：当前与排队位一起收掉，不留残余。 */
  function clearAllBubbles() {
    clearBubbleTimer();
    bubbleSeq++;
    queuedBubble = null;
    bubble = null;
    void tick().then(reportHits);
  }

  /**
   * 气泡统一入口（P2）：1 当前 + 1 排队位；critical 抢占并把被顶掉的 transient 压回排队位；
   * 同 eventKey（无 eventKey 用文案）2s 内合并：在显示的更新文案不重弹、排队的更新排队位、其余丢弃。
   */
  function showBubble(text: string, detail = '', critical = false, eventKey = '', force = false, sticky = false) {
    if (!text) return;
    if (!bubbleOn) {
      void tick().then(reportHits);
      return;
    }
    const now = Date.now();
    const key = eventKey || `text:${text}`;
    const seenAt = lastKeys[key] ?? 0;
    if (now - seenAt < BUBBLE_DEDUP_MS) {
      if (bubble && (bubble.eventKey || `text:${bubble.text}`) === key) {
        bubble = { ...bubble, text, detail: detail || bubble.detail };
      } else if (queuedBubble && (queuedBubble.eventKey || `text:${queuedBubble.text}`) === key) {
        queuedBubble = { ...queuedBubble, text, detail: detail || queuedBubble.detail };
      }
      return;
    }
    if (lastTextAt.text === text && now - lastTextAt.at < BUBBLE_DEDUP_MS) return;
    lastKeys[key] = now;
    if (Object.keys(lastKeys).length > 24) {
      const keep: Record<string, number> = {};
      for (const k of Object.keys(lastKeys)) if (now - lastKeys[k] < 60_000) keep[k] = lastKeys[k];
      lastKeys = keep;
    }
    lastTextAt = { text, at: now };
    const next: Bubble = { text, detail, critical, eventKey: eventKey || undefined, force: force || undefined, sticky: sticky || undefined };
    if (!critical && !force && mainVisible) return;
    if (!bubble) {
      presentBubble(next);
      return;
    }
    if (critical) {
      const displaced: Bubble | null = bubble.critical ? null : { ...bubble };
      presentBubble(next);
      // 被 critical 顶掉的 transient 压回唯一排队位（比旧排队项更近发生，优先保住它）。
      if (displaced) queuedBubble = displaced;
      return;
    }
    // transient 排队位只有一个：不顶掉已排队的 critical。
    if (!queuedBubble || !queuedBubble.critical) queuedBubble = { ...next };
  }

  /** transient 气泡出口：主窗口前台可见时抑制（只保留表情变化）。 */
  function showTransient(text: string, detail = '') {
    if (mainVisible) return;
    showBubble(text, detail, false);
  }

  /** P3 对话气泡（v0.11）：用户主动跟果果说话，回复不受主窗前台抑制（主窗开着也要答）；气泡总开关仍生效。 */
  function showTalkBubble(text: string, detail = '', sticky = false) {
    if (!text) return;
    showBubble(text, detail, false, '', true, sticky);
  }

  function reportHits() {
    const rects: number[][] = [];
    for (const el of [bodyEl, bubbleEl, menuEl]) {
      if (!el) continue;
      const r = el.getBoundingClientRect();
      if (r.width > 0 && r.height > 0) rects.push([r.left, r.top, r.right, r.bottom]);
    }
    void invoke('pet_set_hit', { rects }).catch(() => {});
  }

  // ---- 桌宠语音（Web Speech，本机系统音色；离线、不经网络、不依赖主壳 com.acme.tts） ----
  const synth: SpeechSynthesis | null =
    typeof w.speechSynthesis?.speak === 'function' ? (w.speechSynthesis as SpeechSynthesis) : null;
  const MAX_SPEAK_CHARS = 160;
  const VOICE_PREF = ['huihui', 'xiaoxiao', 'yaoyao', 'kangkang', 'yunxi', 'xiaoyi'];

  // 语气预设（v0.3 声情并茂）：按事件给基频/语速 + 一句短尾巴，让提示像一个有情绪的小伙伴在说话。
  type VoiceStyle = { rate: number; pitch: number; volume: number; tail?: string };
  // 音色（v0.10）：柔声（默认）/ 儿童；只改基频、语速、音量与短尾用词，音源仍是本机系统语音。
  // 柔和：基频 1.06–1.22（不尖不飘）、语速 0.94–1.16、音量 0.88–0.9，短尾去笑声更耐听；
  // 儿童（v0.7 童声）：基频 1.28–1.62 清亮高音、音量拉满 1，短尾带笑声（嘿嘿 / 嘻嘻 / 哈哈哈）。
  type VoiceTone = 'soft' | 'child' | 'broadcast';
  function normalizeVoiceTone(raw: string): VoiceTone {
    if (raw === 'child') return 'child';
    if (raw === 'broadcast') return 'broadcast';
    return 'soft';
  }
  const VOICE_TONES: Record<VoiceTone, Record<string, VoiceStyle>> = {
    soft: {
      'intent.due': { rate: 0.98, pitch: 1.16, volume: 0.9, tail: '到时间啦，一起去看看吧～' },
      'task.done': { rate: 1.04, pitch: 1.22, volume: 0.9, tail: '辛苦啦，真棒呀～' },
      'playback.failed': { rate: 0.94, pitch: 1.08, volume: 0.88, tail: '别着急，再试一次就好啦～' },
      'live.error': { rate: 0.94, pitch: 1.08, volume: 0.88, tail: '线路有点不稳，稍后再试试吧～' },
      'app.launch': { rate: 0.98, pitch: 1.18, volume: 0.9, tail: '今天也请多关照呀～' },
      // 告别短句稍快收尾：宿主只留 3.0s 告别窗口，柔声也要念得完。
      'app.exit': { rate: 1.16, pitch: 1.12, volume: 0.9 },
      // P3 对话（v0.11）：正常回答用说话本身的语气（不加短尾）；听不清 / 没接上模型时更轻更慢。
      'talk.reply': { rate: 1.0, pitch: 1.16, volume: 0.92 },
      'talk.error': { rate: 0.96, pitch: 1.1, volume: 0.88 },
      // R45 唤醒：应答要亮一点、快半拍，像被叫到名字抬头应一声。
      'talk.wake': { rate: 1.06, pitch: 1.24, volume: 0.94 },
      // R48 背诵 / 念儿歌 / 讲故事：放缓一点、稳稳念完。
      'talk.recite': { rate: 0.94, pitch: 1.12, volume: 0.92 },
    },
    child: {
      'intent.due': { rate: 1.06, pitch: 1.55, volume: 1, tail: '嘿嘿，到时间啦，快去看看吧～' },
      'task.done': { rate: 1.14, pitch: 1.62, volume: 1, tail: '哇，真棒呀，哈哈哈～' },
      'playback.failed': { rate: 0.98, pitch: 1.28, volume: 1, tail: '呜呜…别着急，再试一次吧，嘿嘿～' },
      'live.error': { rate: 0.98, pitch: 1.28, volume: 1, tail: '唔…线路好像有点不稳，稍后再试试吧，嘻嘻～' },
      // v0.7 启动 / 退出声音回应：问候轻快上扬带笑；告别短句稍快收尾（实测约 1.9s 念完）。
      'app.launch': { rate: 1.06, pitch: 1.58, volume: 1, tail: '嘻嘻，今天也请多关照呀～' },
      'app.exit': { rate: 1.2, pitch: 1.45, volume: 1 },
      'talk.reply': { rate: 1.08, pitch: 1.5, volume: 1 },
      'talk.error': { rate: 1.0, pitch: 1.28, volume: 1 },
      'talk.wake': { rate: 1.12, pitch: 1.56, volume: 1 },
      'talk.recite': { rate: 1.0, pitch: 1.46, volume: 1 },
    },
    // 播音（R68/R69/R69d）：电视女播音员式的纯正普通话——基频贴近自然（0.96–1.04）、吐字稍慢而清楚、
    // 音量拉满、短尾正式利落不带童趣；神经合成用 fanchen-C 女声 sid 80（16kHz）。
    broadcast: {
      'intent.due': { rate: 1.0, pitch: 1.02, volume: 1, tail: '时间到了，请注意安排。' },
      'task.done': { rate: 1.02, pitch: 1.04, volume: 1, tail: '任务已完成。' },
      'playback.failed': { rate: 0.96, pitch: 0.98, volume: 1, tail: '请稍后重试。' },
      'live.error': { rate: 0.96, pitch: 0.98, volume: 1, tail: '线路不稳定，请稍后再试。' },
      'app.launch': { rate: 1.0, pitch: 1.02, volume: 1, tail: 'FluxHub 已启动，祝您使用愉快。' },
      'app.exit': { rate: 1.06, pitch: 1.0, volume: 1 },
      'talk.reply': { rate: 1.0, pitch: 1.0, volume: 1 },
      'talk.error': { rate: 0.98, pitch: 0.98, volume: 1 },
      'talk.wake': { rate: 1.04, pitch: 1.04, volume: 1 },
      'talk.recite': { rate: 0.92, pitch: 0.98, volume: 1 },
    },
  };
  const VOICE_FALLBACK: Record<VoiceTone, VoiceStyle> = {
    soft: { rate: 0.98, pitch: 1.12, volume: 0.9 },
    child: { rate: 1.06, pitch: 1.2, volume: 1 },
    broadcast: { rate: 1.0, pitch: 1.0, volume: 1 },
  };

  let speakSeq = 0;

  function petLog(msg: string) {
    void invoke('pet_log', { msg }).catch(() => {});
  }

  function hasCjk(s: string): boolean {
    return /[\u3400-\u9fff]/.test(s);
  }

  function warmVoices() {
    try {
      synth?.getVoices();
    } catch {
      void 0;
    }
  }

  let packAudio: HTMLAudioElement | null = null;

  function stopPackAudio() {
    if (!packAudio) return;
    try {
      packAudio.pause();
    } catch {
      void 0;
    }
    packAudio = null;
  }

  /** 停掉正在念的短句（静音、或被主壳播报让位时调用）。 */
  function stopAloud() {
    speakSeq++;
    talking = false;
    stopPackAudio();
    try {
      synth?.cancel();
    } catch {
      void 0;
    }
    // R48 朗读气泡跟随停念一起收尾，避免停在「还在念」的样子。
    if (bubble?.sticky) finishBubble();
  }

  /** 选音色：按文案语种挑（中文优先 zh-CN 本地音色），取不到列表时返回 null 静默降级。 */
  function pickVoice(text: string): SpeechSynthesisVoice | null {
    if (!synth) return null;
    let list: SpeechSynthesisVoice[] = [];
    try {
      list = synth.getVoices() ?? [];
    } catch {
      return null;
    }
    if (!list.length) return null;
    const wantZh = hasCjk(text);
    const sameLang = list.filter((v) => (v.lang || '').toLowerCase().startsWith(wantZh ? 'zh' : 'en'));
    const pool = sameLang.length ? sameLang : list;
    let best: SpeechSynthesisVoice | null = null;
    let bestScore = -1;
    for (const v of pool) {
      const lang = (v.lang || '').toLowerCase();
      const name = (v.name || '').toLowerCase();
      let score = 0;
      if (v.localService) score += 4;
      if (VOICE_PREF.some((p) => name.includes(p))) score += 2;
      if (wantZh && lang === 'zh-cn') score += 1;
      if (score > bestScore) {
        bestScore = score;
        best = v;
      }
    }
    return best;
  }

  /** 播一段音频（语音包或宿主合成的 wav）：失败/被自动播放策略拦截时走 fallback；onDone 用于长文逐句续播。 */
  function playAudioClip(
    clip: string,
    clipped: string,
    tag: string,
    source: 'pack' | 'neural',
    seq: number,
    fallback: () => void,
    onDone?: () => void,
  ): boolean {
    try {
      synth?.cancel();
    } catch {
      void 0;
    }
    let audio: HTMLAudioElement;
    try {
      audio = new Audio(clip);
    } catch {
      return false;
    }
    packAudio = audio;
    let fellBack = false;
    const fail = () => {
      if (fellBack) return;
      fellBack = true;
      if (packAudio === audio) packAudio = null;
      if (seq === speakSeq) {
        if (!onDone) talking = false;
        fallback();
      }
    };
    audio.onplay = () => {
      if (seq !== speakSeq) return;
      talking = true;
      petLog(`voice ${source} tag=${tag} chars=${clipped.length} tone=${voiceTone}`);
    };
    audio.onended = () => {
      if (seq !== speakSeq) return;
      if (packAudio === audio) packAudio = null;
      petLog(`voice ${source} end tag=${tag}`);
      if (onDone) {
        onDone();
        return;
      }
      talking = false;
    };
    audio.onerror = fail;
    try {
      const p = audio.play();
      if (p && typeof p.catch === 'function') p.catch(fail);
    } catch {
      fail();
    }
    return true;
  }

  /** 播本地预合成短句（voicePack.ts）；播不了（自动播放被拦 / 解码失败）返回 false 交给后续回落。 */
  function speakPack(clip: string, clipped: string, tag: string): boolean {
    const seq = ++speakSeq;
    stopPackAudio();
    return playAudioClip(clip, clipped, tag, 'pack', seq, () => speakWithSynth(clipped, tag));
  }

  /** R69：同一文案+音色的合成复用同一个 Promise（朗读时预取下一段，避免重复调 CLI）。 */
  type SynthResult = { ok?: boolean; audio?: string; code?: string; cached?: boolean };
  const synthMemo = new Map<string, Promise<SynthResult>>();
  const SYNTH_MEMO_MAX = 16;

  function synthNeuralText(text: string): Promise<SynthResult> {
    const key = `${voiceTone}\0${text}`;
    const hit = synthMemo.get(key);
    if (hit) return hit;
    const p: Promise<SynthResult> = invoke<SynthResult>('pet_tts_synth', {
      text,
      tone: voiceTone,
    }).catch((): SynthResult => ({ ok: false, code: 'invoke' }));
    synthMemo.set(key, p);
    if (synthMemo.size > SYNTH_MEMO_MAX) {
      const oldest = synthMemo.keys().next().value;
      if (oldest !== undefined) synthMemo.delete(oldest);
    }
    return p;
  }

  /** 离线神经 TTS（VITS fanchen-C）：宿主同步合成 wav 回传；合成期间占住序号，过期结果直接丢弃。 */
  function speakNeural(text: string, clipped: string, tag: string, onDone?: () => void): boolean {
    if (!voiceOn) return false;
    const seq = ++speakSeq;
    stopPackAudio();
    try {
      synth?.cancel();
    } catch {
      void 0;
    }
    const fallback = () => {
      if (!speakWithSynth(clipped, tag, onDone) && onDone) onDone();
    };
    // 合成期间就亮起嘴边声波：动态文案首次合成约 2–4s，即时反馈不让桌宠像卡住。
    talking = true;
    void synthNeuralText(text)
      .then((r) => {
        if (seq !== speakSeq) return;
        if (r && r.ok && typeof r.audio === 'string' && r.audio.startsWith('data:audio/')) {
          petLog(`voice neural synth tag=${tag} chars=${clipped.length} cached=${r.cached ? 1 : 0}`);
          playAudioClip(r.audio, clipped, tag, 'neural', seq, fallback, onDone);
        } else {
          if (!onDone) talking = false;
          petLog(`voice neural miss tag=${tag} code=${r?.code || 'none'}`);
          fallback();
        }
      })
      .catch(() => {
        if (seq !== speakSeq) return;
        if (!onDone) talking = false;
        petLog(`voice neural error tag=${tag}`);
        fallback();
      });
    return true;
  }

  /** 念一段提示：优先短句语音包 → 离线神经 TTS（fanchen-C）→ 系统 Web Speech 兜底。 */
  function speakAloud(text: string, tag = ''): boolean {
    if (!voiceOn) return false;
    const body = text.replace(/\s+/g, ' ').trim();
    if (!body) return false;
    const clipped = body.length > MAX_SPEAK_CHARS ? body.slice(0, MAX_SPEAK_CHARS) : body;
    const clip = findPetVoiceClip(body, voiceTone);
    if (clip && speakPack(clip, clipped, tag)) return true;
    return speakNeural(clipped, clipped, tag);
  }

  /** R48/R69/R69c：把一篇离线语料合并成适合神经 TTS 的片段：
   *  短篇（≤ RECITE_SINGLE_MAX）整篇一次合成，避免逐行断句的「一个字一个字嘣」与吞字；
   *  长篇首段压到 RECITE_FIRST_CHARS 以内尽早开口（R69c：合成耗时随字数线性增长），
   *  后续段 ≤ RECITE_CHUNK_CHARS 并在播放当前段时预取下一段，衔接不断。 */
  const RECITE_CHUNK_CHARS = 64;
  const RECITE_FIRST_CHARS = 30;
  const RECITE_SINGLE_MAX = 44;
  function reciteChunks(lines: string[]): string[] {
    let full = '';
    for (const raw of lines) {
      const s = raw.replace(/\s+/g, ' ').trim();
      if (!s) continue;
      if (full && !/[。！？，；、：.!?;:]$/.test(full)) full += '。';
      full += s;
    }
    if (!full) return [];
    if (full.length <= RECITE_SINGLE_MAX) return [full];
    const out: string[] = [];
    let rest = full;
    while (rest.length > 0) {
      const first = out.length === 0;
      const limit = first ? RECITE_FIRST_CHARS : RECITE_CHUNK_CHARS;
      if (rest.length <= limit) {
        out.push(rest);
        break;
      }
      const head = rest.slice(0, limit);
      let cut = -1;
      for (const p of ['。', '！', '？', '；']) {
        const at = head.lastIndexOf(p);
        if (at >= (first ? 10 : 24)) cut = Math.max(cut, at + 1);
      }
      if (cut < 0) {
        for (const p of ['，', '、', '：']) {
          const at = head.lastIndexOf(p);
          if (at >= (first ? 8 : 20)) cut = Math.max(cut, at + 1);
        }
      }
      const take = cut > 0 ? cut : limit;
      const chunk = rest.slice(0, take).trim();
      if (chunk) out.push(chunk);
      rest = rest.slice(take).trim();
    }
    return out;
  }

  /** R48：长篇离线语料逐句念完（神经 TTS → 系统语音兜底），最后一句收尾气泡；R50 每句回调更新气泡。 */
  function speakRecite(lines: string[], tag = 'talk.recite', onChunk?: (index: number, total: number, chunk: string) => void): boolean {
    if (!voiceOn) return false;
    const chunks = reciteChunks(lines);
    if (!chunks.length) return false;
    stopPackAudio();
    try {
      synth?.cancel();
    } catch {
      void 0;
    }
    talking = true;
    const finish = () => {
      talking = false;
      petLog(`voice end tag=${tag}`);
      if (bubble?.sticky) finishBubble();
    };
    const step = (i: number) => {
      if (!voiceOn) {
        finish();
        return;
      }
      if (i >= chunks.length) {
        finish();
        return;
      }
      const lastChunk = i === chunks.length - 1;
      const chunk = chunks[i];
      onChunk?.(i, chunks.length, chunk);
      // R69：当前段播放时预取下一段（CLI 冷启动 ~1.5s + 合成，提前跑完则无缝续播）。
      if (!lastChunk) void synthNeuralText(chunks[i + 1]);
      const ok = speakNeural(chunk, chunk, tag, () => {
        if (lastChunk) finish();
        else step(i + 1);
      });
      if (!ok) {
        if (lastChunk) finish();
        else step(i + 1);
      }
    };
    step(0);
    return true;
  }

  /** 系统语音回落：按事件语气分句（正文 + 情绪短尾）排队交给 Web Speech；无语音能力时静默返回 false。 */
  function speakWithSynth(clipped: string, tag: string, onDone?: () => void): boolean {
    if (!voiceOn || !synth) return false;
    const style: VoiceStyle = VOICE_TONES[voiceTone][tag] ?? VOICE_FALLBACK[voiceTone];
    const parts: { text: string; rate: number; pitch: number; volume: number; final: boolean }[] = [
      { text: clipped, rate: style.rate, pitch: style.pitch, volume: style.volume, final: !style.tail },
    ];
    if (style.tail) {
      parts.push({
        text: style.tail,
        rate: Number((style.rate * 0.96).toFixed(2)),
        pitch: Number((style.pitch * 1.05).toFixed(2)),
        volume: style.volume,
        final: true,
      });
    }
    const seq = ++speakSeq;
    try {
      const utts = parts.map((p, idx) => {
        const u = new SpeechSynthesisUtterance(p.text);
        const v = pickVoice(p.text);
        u.lang = v?.lang || (hasCjk(p.text) ? 'zh-CN' : 'en-US');
        if (v) u.voice = v;
        u.rate = p.rate;
        u.pitch = p.pitch;
        u.volume = p.volume;
        u.onstart = () => {
          if (seq !== speakSeq) return;
          talking = true;
          if (idx === 0) {
            petLog(
              `voice start tag=${tag} chars=${clipped.length} rate=${p.rate.toFixed(2)} pitch=${p.pitch.toFixed(2)} tone=${voiceTone}`,
            );
          } else {
            petLog(
              `voice tail tag=${tag} chars=${p.text.length} rate=${p.rate.toFixed(2)} pitch=${p.pitch.toFixed(2)}`,
            );
          }
        };
        u.onend = () => {
          if (seq !== speakSeq) return;
          if (p.final) {
            if (!onDone) talking = false;
            petLog(`voice end tag=${tag}`);
            if (onDone) onDone();
          }
        };
        u.onerror = (ev: SpeechSynthesisErrorEvent) => {
          if (seq !== speakSeq) return;
          if (p.final) {
            if (!onDone) talking = false;
            if (onDone) onDone();
          }
          petLog(`voice error tag=${tag} reason=${ev?.error || 'unknown'}`);
        };
        return u;
      });
      const fire = () => {
        if (seq !== speakSeq) return;
        for (const u of utts) {
          try {
            synth.speak(u);
          } catch {
            void 0;
          }
        }
      };
      // Chromium：cancel() 后同步 speak() 偶发丢句，说话中先取消并让出一帧再播。
      if (synth.speaking || synth.pending) {
        synth.cancel();
        setTimeout(fire, 50);
      } else {
        fire();
      }
      return true;
    } catch {
      return false;
    }
  }

  function handleEvent(ev: PetEvent) {
    if (!ev || typeof ev.name !== 'string') return;
    const d = ev.data ?? {};
    const text = typeof d.text === 'string' ? d.text : '';
    wake();
    switch (ev.name) {
      case 'announce.visual':
        setState('error', 4200);
        showBubble(text || '重要提醒', '仅视觉提示', true, typeof d.eventKey === 'string' ? d.eventKey : '');
        break;
      case 'announce.speak.start':
        // 主壳 SAPI 正在朗读同一段文本：桌宠只做口型/气泡，不重复念（避免双声），先让出自己正在念的短提示。
        stopAloud();
        setState('speaking', 15_000);
        showBubble(text, '播报中', false);
        break;
      case 'announce.speak.end':
        if (mood === 'speaking') setState('idle');
        if (bubble && !bubble.critical) setTimeout(() => { if (bubble && !bubble.critical) finishBubble(); }, 500);
        break;
      case 'voice.state': {
        const s = String(d.state ?? 'idle');
        if (s === 'listening') setState('listening');
        else if (s === 'thinking') setState('thinking');
        else if (mood === 'listening' || mood === 'thinking') setState('idle');
        break;
      }
      case 'voice.result':
        setState(d.ok === false ? 'error' : 'happy', d.ok === false ? 1400 : 900);
        break;
      // P2 busy 态：宿主巡检三引擎下载任务（≥1s 节流）→ 头顶进度环；running=false 退出。
      case 'task.progress': {
        const running = d.running === true;
        const pct = typeof d.percent === 'number' && Number.isFinite(d.percent) ? Math.max(0, Math.min(100, d.percent)) : 0;
        taskRunning = running;
        taskPercent = pct;
        if (running) {
          if (mood === 'idle' || mood === 'sleeping' || mood === 'listening' || mood === 'thinking') setState('busy');
        } else if (mood === 'busy') {
          setState('idle');
        }
        break;
      }
      // 设置页音色试听：宿主把选中音色转成一句样例，桌宠按该音色念出来（短句包未收录 → 离线神经 TTS）。
      case 'pet.preview': {
        const tone = normalizeVoiceTone(typeof d.tone === 'string' ? d.tone : voiceTone);
        voiceTone = tone;
        const sample = text || `你好呀，我是果果，这是${TONE_SPEAK[tone]}音色～`;
        speakAloud(sample, 'pet.preview');
        break;
      }
      // v0.7 退出声音回应：宿主退出前留告别窗口（app.exit），念完短告别宿主再收桌宠。
      case 'app.exit':
        setState('happy', 1800);
        petLog('farewell requested');
        speakAloud(APP_BYE_TEXT, 'app.exit');
        break;
      case 'task.done':
        setState('happy', 1100);
        showTransient(text || '任务完成', '下载');
        speakAloud(text || '下载完成', 'task.done');
        break;
      case 'playback.failed':
      case 'live.error':
        setState('error', 2400);
        showTransient(text || '播放失败', '播放');
        speakAloud(text || '播放失败，请检查播放源', ev.name);
        break;
      // P3a R4 / D10：时间轴意图到期，独立轻量通道（非 error / 非 critical，不自动播）。
      case 'intent.due':
        setState('happy', 1100);
        showTransient(text || '安排已到期', '时间轴');
        speakAloud(text || '安排已到期', 'intent.due');
        break;
      case 'app.visibility':
        mainVisible = !!d.visible;
        break;
      case 'sys.passThrough':
        passThrough = !!d.state;
        break;
      // P2：大小三档 / 气泡 / 语音开关由壳广播（托盘、右键、设置页三入口同源）。
      case 'sys.size':
        size = normalizeSize(typeof d.size === 'string' ? d.size : '');
        void tick().then(reportHits);
        break;
      case 'sys.bubble':
        bubbleOn = d.enabled !== false;
        if (!bubbleOn) clearAllBubbles();
        break;
      case 'sys.voice':
        voiceOn = d.enabled !== false;
        if (!voiceOn) stopAloud();
        break;
      // P3 音色（v0.10）：柔声 / 儿童，壳广播（设置页 / 宿主同步同一实现）。
      case 'sys.voiceTone':
        voiceTone = normalizeVoiceTone(typeof d.tone === 'string' ? d.tone : '');
        petLog(`voice tone applied ${voiceTone}`);
        break;
      // P3 皮肤换色 / 桌面漫步：壳广播（右键菜单、托盘、设置页、快捷键四入口同源）。
      case 'sys.skin':
        skin = normalizeSkin(typeof d.skin === 'string' ? d.skin : '');
        petLog(`skin applied ${skin}`);
        break;
      case 'sys.accessory':
        accessory = normalizeAccessory(typeof d.accessory === 'string' ? d.accessory : '');
        petLog(`accessory applied ${accessory}`);
        break;
      case 'sys.walk': {
        const prevWalking = walking;
        const prevDir = walkDir;
        walkOn = d.enabled === true;
        walking = d.walking === true;
        if (d.dir === 1 || d.dir === -1) walkDir = d.dir;
        if (walking) wake();
        if (prevWalking !== walking || (walking && prevDir !== walkDir)) {
          petLog(`walk visual walking=${walking ? 1 : 0} dir=${walkDir}`);
        }
        break;
      }
      // P2：壳切显隐（托盘菜单/双击、右键隐藏、设置页开关同一实现）。隐藏时立即收声、收气泡。
      case 'sys.visibility':
        if (!d.visible) {
          if (talkPhase !== 'idle') {
            // 隐藏 / 全屏避让：放弃这轮对话（不弹泡），并让宿主把录音会话收尾。
            const seq = talkSeq;
            clearTalkTimers();
            talkPhase = 'idle';
            if (seq) void invoke('pet_talk_stop', { seq }).catch(() => {});
          }
          stopAloud();
          clearAllBubbles();
          if (mood !== 'dragging') setState('idle');
        } else {
          // 唤回后向宿主同步一次前台态与任务态（隐藏期间事件被丢弃，这里补齐不补播）。
          void invoke('pet_request', { cmd: 'sync_state' }).catch(() => {});
        }
        break;
      // P3 对话（v0.11）：宿主识别 + 本机模型作答的结果；旧轮（seq 不同）迟到回包直接丢弃。
      case 'talk.reply': {
        const seq = typeof d.seq === 'number' ? d.seq : 0;
        if (seq && seq !== talkSeq) break;
        // seq=0 是唤醒常听那一路的回包（没有按住会话）：用户正按住说话时别打断这一轮。
        if (!seq && talkPhase !== 'idle') break;
        stopAloud();
        clearTalkTimers();
        talkPointerId = -1;
        talkPhase = 'idle';
        const ok = d.ok !== false;
        const reply = text || '嗯…我在呢～';
        setState(ok ? 'happy' : 'error', ok ? 1400 : 1800);
        showTalkBubble(reply, '果果');
        speakAloud(reply, ok ? 'talk.reply' : 'talk.error');
        petLog(`talk reply seq=${seq} ok=${ok ? 1 : 0} chars=${reply.length}`);
        break;
      }
      // P3 对话（v0.11）：起录失败（语音识别未启用 / 被占用等）——宿主给一句口语兜底。
      case 'talk.error': {
        const seq = typeof d.seq === 'number' ? d.seq : 0;
        if (seq && seq !== talkSeq) break;
        stopAloud();
        clearTalkTimers();
        talkPointerId = -1;
        talkPhase = 'idle';
        const msg = text || TALK_FAIL_TEXT;
        setState('error', 1800);
        showTalkBubble(msg, '果果');
        speakAloud(msg, 'talk.error');
        petLog(`talk error seq=${seq} code=${typeof d.code === 'string' ? d.code : 'unknown'}`);
        break;
      }
      // R45 唤醒：宿主听见「果果」——先应一声（随后自动接一轮问答）。
      // 走普通对话气泡，不受主窗前台抑制；气泡总开关仍然生效。
      case 'talk.wake': {
        const msg = text || '诶，我在呀';
        stopAloud();
        setState('happy', 1600);
        showTalkBubble(msg, '果果');
        speakAloud(msg, 'talk.wake');
        petLog(`talk wake chars=${msg.length}`);
        break;
      }
      // R69c：预取首段（R69c 宿主在播「诶，我在呀」应答的同时发来）——只启动合成，不发声、不动气泡，
      // 随后 talk.recite 到达时直接命中同一 Promise/磁盘缓存，开口等待明显缩短。
      case 'talk.prefetch': {
        if (!voiceOn) break;
        const lines = Array.isArray(d.lines)
          ? (d.lines as unknown[]).filter((x): x is string => typeof x === 'string' && x.trim().length > 0)
          : [];
        const chunks = reciteChunks(lines);
        if (chunks.length) void synthNeuralText(chunks[0]);
        break;
      }
      // R48 离线语料：背唐诗 / 念宋词 / 唱儿歌 / 讲故事 —— 标题气泡（念完才收）+ 逐句念完整篇。
      case 'talk.recite': {
        const seq = typeof d.seq === 'number' ? d.seq : 0;
        if (seq && seq !== talkSeq) break;
        // seq=0 是唤醒常听那一路（没有按住会话）：用户正按住说话时别打断这一轮。
        if (!seq && talkPhase !== 'idle') break;
        clearTalkTimers();
        talkPointerId = -1;
        talkPhase = 'idle';
        // R51：新一篇朗读先停掉旧朗读（含 sticky 气泡）；当前普通气泡让位给朗读，不把朗读排到它后面。
        stopAloud();
        if (bubble && !bubble.critical) {
          clearBubbleTimer();
          bubbleSeq++;
          bubble = null;
        }
        const lines = Array.isArray(d.lines)
          ? (d.lines as unknown[]).filter((x): x is string => typeof x === 'string' && x.trim().length > 0)
          : [];
        const title = (typeof d.title === 'string' && d.title.trim()) || '小诗一首';
        const label = (typeof d.label === 'string' && d.label.trim()) || '背诵';
        const author = typeof d.author === 'string' ? d.author.trim() : '';
        const dynasty = typeof d.dynasty === 'string' ? d.dynasty.trim() : '';
        const kind = typeof d.kind === 'string' ? d.kind : 'unknown';
        const first = (lines[0] || '').replace(/\s+/g, ' ');
        const preview = first.length > 24 ? `${first.slice(0, 24)}…` : first;
        const who = author ? (dynasty ? `${author}（${dynasty}）` : author) : dynasty;
        const meta = [label, who].filter(Boolean).join(' · ');
        const chars = lines.reduce((n, l) => n + l.replace(/\s+/g, '').length, 0);
        setState('happy', 1600);
        showTalkBubble(`《${title}》${preview ? `\n${preview}` : ''}`, meta, voiceOn);
        // R50：念到哪句气泡就显示哪句（超 42 字截断），副行带进度「2/6」。
        const showChunk = (idx: number, total: number, chunk: string) => {
          if (!bubble?.sticky) return;
          const line = chunk.length > 42 ? `${chunk.slice(0, 42)}…` : chunk;
          bubble = {
            ...bubble,
            text: `《${title}》\n${line}`,
            detail: meta ? `${meta} · ${idx + 1}/${total}` : `${idx + 1}/${total}`,
          };
          void tick().then(reportHits);
        };
        speakRecite(lines.length ? lines : [title], 'talk.recite', showChunk);
        petLog(`talk recite seq=${seq} kind=${kind} chars=${chars} lines=${lines.length}`);
        break;
      }
      default:
        break;
    }
  }

  let downX = 0;
  let downY = 0;
  let downId = -1;
  let moved = false;

  // ---- P3 对话（v0.11）：按住果果说话 ≥600ms 起录，松手结束；拖拽与单击保持原行为 ----
  const TALK_FAIL_TEXT = '唔…我现在听不清，待会儿再跟我说好吗？';

  function clearHoldTimer() {
    if (holdTimer) {
      clearTimeout(holdTimer);
      holdTimer = undefined;
    }
  }

  function clearTalkTimers() {
    clearHoldTimer();
    if (talkTimer) {
      clearTimeout(talkTimer);
      talkTimer = undefined;
    }
  }

  /** 本地兜底：请求没送到宿主 / 送不到时也要给一句口语，不让果果卡在聆听或思考。 */
  function talkFail(msg: string, code: string) {
    clearTalkTimers();
    talkPointerId = -1;
    talkStartPromise = null;
    talkPhase = 'idle';
    setState('error', 1800);
    showTalkBubble(msg, '果果');
    speakAloud(msg, 'talk.error');
    petLog(`talk error code=${code}`);
  }

  /** 按住满 600ms 且未拖动：请宿主起录（与遥控器按住说话同一 ASR 链路），进入聆听。 */
  function beginTalk(pointerId: number) {
    if (talkPhase !== 'idle') return;
    clearTalkTimers();
    // R50：按住果果说话优先于正在朗读的语料 —— 立刻收声收气泡，别一边念一边听。
    stopAloud();
    const seq = ++talkSeq;
    talkPointerId = pointerId;
    talkPhase = 'starting';
    setState('listening');
    showTalkBubble('我在听，慢慢说～', '果果');
    petLog(`talk start seq=${seq}`);
    // 兜底：按住不放最多听 15s，到点自动结束（防 pointerup 丢失卡在聆听）。
    talkTimer = setTimeout(() => {
      talkTimer = undefined;
      if (talkPhase === 'starting' || talkPhase === 'listening') endTalk();
    }, TALK_MAX_MS);
    const p = invoke<{ ok?: boolean }>('pet_talk_start', { seq })
      .then((r) => {
        if (seq !== talkSeq) return;
        if (r && r.ok === false) talkFail(TALK_FAIL_TEXT, 'send');
        else if (talkPhase === 'starting') talkPhase = 'listening';
      })
      .catch(() => {
        if (seq === talkSeq) talkFail(TALK_FAIL_TEXT, 'send');
      });
    talkStartPromise = p;
  }

  /** 松手 / 超时 / 隐藏：等起录请求落地后请宿主停录识别，进入思考。 */
  function endTalk() {
    if (talkPhase !== 'starting' && talkPhase !== 'listening') return;
    clearTalkTimers();
    const seq = talkSeq;
    talkPhase = 'thinking';
    setState('thinking');
    showTalkBubble('让我想想…', '果果');
    petLog(`talk stop seq=${seq}`);
    const start = talkStartPromise ?? Promise.resolve();
    talkStartPromise = null;
    void start
      .catch(() => {})
      .then(() => invoke<{ ok?: boolean }>('pet_talk_stop', { seq }))
      .then((r) => {
        if (seq === talkSeq && r && r.ok === false) talkFail(TALK_FAIL_TEXT, 'send');
      })
      .catch(() => {
        if (seq === talkSeq) talkFail(TALK_FAIL_TEXT, 'send');
      });
  }

  function onPointerDown(e: PointerEvent) {
    if (e.button !== 0) return;
    if (menuOpen) {
      menuOpen = false;
      void tick().then(reportHits);
      return;
    }
    if (talkPhase !== 'idle') return; // 对话中不开始点击 / 拖拽
    downX = e.clientX;
    downY = e.clientY;
    downId = e.pointerId;
    moved = false;
    wake();
    clearHoldTimer();
    holdTimer = setTimeout(() => {
      holdTimer = undefined;
      if (downId === e.pointerId && !moved) {
        downId = -1; // 本轮按住已转为说话：松手不再触发 pet_click
        beginTalk(e.pointerId);
      }
    }, TALK_HOLD_MS);
  }

  function onPointerMove(e: PointerEvent) {
    if (talkPhase !== 'idle') return; // 对话中不拖拽（聆听时移动不打断）
    if (downId !== e.pointerId || moved) return;
    if (Math.hypot(e.clientX - downX, e.clientY - downY) <= 5) return;
    moved = true;
    clearHoldTimer(); // 移动了就是拖拽，不是按住说话
    downId = -1;
    dragging = true;
    void invoke('pet_begin_drag')
      .catch(() => {})
      .finally(() => {
        dragging = false;
        wake();
      });
  }

  function onPointerUp(e: PointerEvent) {
    if (downId !== e.pointerId) {
      // 按住说话中松手：结束这一句（不触发 pet_click）
      if (e.pointerId === talkPointerId && (talkPhase === 'listening' || talkPhase === 'starting')) {
        talkPointerId = -1;
        endTalk();
      }
      return;
    }
    downId = -1;
    clearHoldTimer();
    if (moved) return;
    void invoke('pet_click').catch(() => {});
  }

  function onPointerCancel(e: PointerEvent) {
    if (e.pointerId === downId) {
      downId = -1;
      clearHoldTimer();
      return;
    }
    if (e.pointerId === talkPointerId && (talkPhase === 'listening' || talkPhase === 'starting')) {
      talkPointerId = -1;
      endTalk();
    }
  }

  function openMenu(e: MouseEvent) {
    e.preventDefault();
    menuOpen = !menuOpen;
    void tick().then(reportHits);
  }

  function menuShowMain() {
    menuOpen = false;
    void invoke('pet_request', { cmd: 'show_main' }).catch(() => {});
    void tick().then(reportHits);
  }

  function menuLock() {
    menuOpen = false;
    passThrough = true;
    void invoke('pet_set_pass_through', { state: true }).catch(() => {});
    void tick().then(reportHits);
  }

  function menuAutoStart() {
    const next = !autoStart;
    autoStart = next;
    menuOpen = false;
    void invoke('pet_set_autostart', { enabled: next }).catch(() => {});
    void tick().then(reportHits);
  }

  /** P2：隐藏桌宠——隐藏后留托盘图标（托盘菜单「显示桌宠」/ 设置页开关 / 全局快捷键 Ctrl+Alt+H 可唤回），状态记入 pet.json。 */
  function menuHide() {
    menuOpen = false;
    stopAloud();
    clearAllBubbles();
    void invoke('pet_set_visible', { visible: false }).catch(() => {});
    void tick().then(reportHits);
  }

  function menuVoice() {
    const next = !voiceOn;
    voiceOn = next;
    menuOpen = false;
    if (next) speakAloud('嗯哼，果果又能说话啦～', 'menu.voice');
    else stopAloud();
    showBubble(next ? '语音提示已开启' : '语音提示已关闭', '', false, 'pet.voice', true);
    void invoke('pet_set_voice', { enabled: next }).catch(() => {});
    void tick().then(reportHits);
  }

  /** 音色（右键菜单）：柔声 ↔ 童声；与设置页共用 pet_set_voice_tone，写 pet.json 并广播 sys.voiceTone。 */
  function menuTone() {
    const next = TONE_ORDER[(TONE_ORDER.indexOf(voiceTone) + 1) % TONE_ORDER.length];
    voiceTone = next;
    menuOpen = false;
    void invoke('pet_set_voice_tone', { tone: next }).catch(() => {});
    // 即时反馈：用新音色念一句样例，并弹气泡提示（静音/关闭气泡时各自守住开关）。
    if (voiceOn) speakAloud(`音色换成${TONE_SPEAK[next]}啦～`, 'menu.tone');
    showBubble(`音色已切换为${TONE_LABEL[next]}`, '', false, 'pet.tone', true);
    petLog(`voice tone menu ${next}`);
    void tick().then(reportHits);
  }

  function normalizeSize(raw: string): PetSize {
    return raw === 'small' ? 'small' : raw === 'medium' || raw === 'mid' ? 'medium' : 'large';
  }

  function normalizeSkin(raw: string): PetSkin {
    return raw === 'peach' || raw === 'grape' || raw === 'ocean' ? raw : 'classic';
  }

  function normalizeAccessory(raw: string): PetAccessory {
    return raw === 'bow' || raw === 'crown' || raw === 'scarf' || raw === 'cape' ? raw : 'none';
  }

  /** P2 气泡开关（右键菜单）：关闭时立即收掉当前与排队气泡，只留表情。 */
  function menuBubble() {
    const next = !bubbleOn;
    bubbleOn = next;
    menuOpen = false;
    if (!next) clearAllBubbles();
    void invoke('pet_set_bubble', { enabled: next }).catch(() => {});
    void tick().then(reportHits);
  }

  /** P2 大小三档（右键菜单）：大 → 中 → 小 → 大 轮换；托盘与设置页走同一实现。 */
  function menuSize() {
    const next = SIZE_ORDER[(SIZE_ORDER.indexOf(size) + 1) % SIZE_ORDER.length];
    size = next;
    menuOpen = false;
    void invoke('pet_set_size', { size: next }).catch(() => {});
    void tick().then(reportHits);
  }

  /** P3 皮肤换色（右键菜单）：经典 → 蜜桃 → 葡萄 → 海蓝 轮换；设置页走同一实现。 */
  function menuSkin() {
    const next = SKIN_ORDER[(SKIN_ORDER.indexOf(skin) + 1) % SKIN_ORDER.length];
    skin = next;
    menuOpen = false;
    void invoke('pet_set_skin', { skin: next }).catch(() => {});
    void tick().then(reportHits);
  }

  /** P3 第二批配饰（右键菜单）：无 → 蝴蝶结 → 小皇冠 → 围巾 → 小披风 轮换；设置页走同一实现。 */
  function menuAccessory() {
    const next = ACCESSORY_ORDER[(ACCESSORY_ORDER.indexOf(accessory) + 1) % ACCESSORY_ORDER.length];
    accessory = next;
    menuOpen = false;
    void invoke('pet_set_accessory', { accessory: next }).catch(() => {});
    void tick().then(reportHits);
  }

  /** P3 桌面漫步（右键菜单）：默认关；开启后由壳沿工作区底边挪窗，菜单/托盘/设置页/快捷键同一实现。 */
  function menuWalk() {
    const next = !walkOn;
    walkOn = next;
    if (!next) walking = false;
    menuOpen = false;
    void invoke('pet_set_walk', { enabled: next }).catch(() => {});
    void tick().then(reportHits);
  }

  onMount(() => {
    void (async () => {
      let shownAtBoot = true;
      try {
        const r = await invoke<{
          passThrough: boolean;
          shown?: boolean;
          size?: { id?: string };
          config: { autoStart?: boolean; voice?: boolean; voiceTone?: string; bubble?: boolean; size?: string; skin?: string; accessory?: string; walk?: boolean };
        }>('pet_init');
        passThrough = !!r.passThrough;
        autoStart = !!r.config?.autoStart;
        voiceOn = r.config?.voice !== false;
        voiceTone = normalizeVoiceTone(typeof r.config?.voiceTone === 'string' ? r.config.voiceTone : '');
        bubbleOn = r.config?.bubble !== false;
        size = normalizeSize(typeof r.size?.id === 'string' ? r.size.id : String(r.config?.size ?? ''));
        skin = normalizeSkin(typeof r.config?.skin === 'string' ? r.config.skin : '');
        accessory = normalizeAccessory(typeof r.config?.accessory === 'string' ? r.config.accessory : '');
        walkOn = r.config?.walk === true;
        shownAtBoot = r.shown !== false;
      } catch {
        void 0;
      }
      try {
        const handler = w.__TAURI_INTERNALS__.transformCallback((envelope: any) => {
          const payload = envelope?.payload;
          if (payload && typeof payload.name === 'string') handleEvent(payload as PetEvent);
        });
        await invoke('plugin:event|listen', { event: PET_EVENT, target: { kind: 'Any' }, handler });
      } catch {
        void 0;
      }
      // P2 前台抑制：起晚的桌宠主动向宿主拉一次主窗口前台态 + 当前任务态（不补播历史事件）。
      void invoke('pet_request', { cmd: 'sync_state' }).catch(() => {});
      // v0.7 启动声音回应：页面就绪且桌宠实际可见（非隐藏 / 非全屏避让）时问候一句；静音不响。
      if (shownAtBoot && voiceOn) {
        greetTimer = setTimeout(() => {
          if (!voiceOn) return;
          setState('happy', 1400);
          petLog('greet shown');
          speakAloud(APP_GREET_TEXT, 'app.launch');
        }, GREET_DELAY_MS);
      }
      resetIdle();
    })();
    const onResize = () => void tick().then(reportHits);
    window.addEventListener('resize', onResize);
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      if (menuOpen) {
        menuOpen = false;
        void tick().then(reportHits);
      } else if (bubble && !bubble.critical) {
        finishBubble();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    // 预热本机音色列表（WebView2 首次 getVoices() 可能为空，voiceschanged 后再取即稳定）。
    warmVoices();
    if (synth && typeof synth.addEventListener === 'function') {
      synth.addEventListener('voiceschanged', warmVoices);
    }
    return () => {
      window.removeEventListener('resize', onResize);
      window.removeEventListener('keydown', onKeyDown);
      if (synth && typeof synth.removeEventListener === 'function') {
        synth.removeEventListener('voiceschanged', warmVoices);
      }
      if (greetTimer) clearTimeout(greetTimer);
      clearTalkTimers();
      clearAllBubbles();
      stopAloud();
    };
  });

  function menuQuit() {
    menuOpen = false;
    void invoke('pet_quit').catch(() => {});
  }
</script>

{#snippet handSide(cls: string)}
  <!-- 小手套单侧（左手）；右手由外层 translate(160) scale(-1,1) 镜像复用。
       手臂胶囊 + 圆手掌 + 上侧小拇指：手掌贴在身体侧前方，手臂根部融进身体色里不描边。 -->
  <g class="hand {cls}">
    <ellipse class="hand-arm" cx="27.5" cy="108.6" rx="12" ry="6.6" transform="rotate(-24 27.5 108.6)" fill="url(#limbGrad)" />
    <ellipse class="hand-thumb" cx="26.6" cy="103.4" rx="4.1" ry="5.6" transform="rotate(32 26.6 103.4)" fill="url(#limbGrad)" />
    <ellipse class="hand-palm" cx="19.2" cy="113.6" rx="12" ry="11.4" fill="url(#limbGrad)" />
    <path class="hand-crease" d="M 13.6 109.4 C 15.4 112.6 15 116.4 13.2 119.4" />
    <path class="hand-crease" d="M 19.4 108.8 C 21.2 112.4 20.6 116.6 18.4 120" />
    <ellipse class="arm-shine" cx="14.2" cy="109" rx="3.3" ry="2.1" transform="rotate(-34 14.2 109)" />
  </g>
{/snippet}

{#snippet capeSide()}
  <!-- 小披风单侧（左侧）；右侧由外层 translate(160) scale(-1,1) 镜像复用 -->
  <g class="cape-side">
    <path class="cape-panel" d="M 60 46 C 46 50 30 64 26 86 C 24 102 24 120 20 136 C 18 144 13 150 8 153 C 18 158 34 155 46 148 C 40 132 38 112 41 94 C 43 76 49 60 60 46 Z" />
    <path class="cape-fold" d="M 35 82 C 29 104 26 128 21 148" />
    <path class="cape-trim" d="M 60 46 C 49 60 43 76 41 94 C 38 112 40 132 46 148" />
    <path class="cape-trim cape-trim-hem" d="M 8 153 C 18 158 34 155 46 148" />
    <circle class="cape-pin" cx="56" cy="52" r="2.1" />
  </g>
{/snippet}

<div class="stage" data-skin={skin} style="--pet-scale:{petScale}; --pet-h:{petH}px">
  {#if bubble}
    <div
      bind:this={bubbleEl}
      class="bubble"
      class:critical={bubble.critical}
      class:clickable={!bubble.critical}
      onclick={() => { if (!bubble || bubble.critical) return; if (bubble.sticky) stopAloud(); else finishBubble(); }}
    >
      <div class="bubble-main">
        <div class="bubble-text">{bubble.text}</div>
        {#if bubble.detail}<div class="bubble-detail">{bubble.detail}</div>{/if}
      </div>
      {#if bubble.critical}
        <button class="bubble-x" onclick={clearBubble} aria-label="关闭提示">×</button>
      {/if}
    </div>
  {/if}

  <div
    bind:this={bodyEl}
    class="pet state-{mood}"
    class:dragging
    class:walking
    class:dir-left={walkDir < 0}
    role="img"
    aria-label="桌宠果果"
    onpointerdown={onPointerDown}
    onpointermove={onPointerMove}
    onpointerup={onPointerUp}
    onpointercancel={onPointerCancel}
    oncontextmenu={openMenu}
  >
    <svg viewBox="0 0 160 176" width="160" height="176" aria-hidden="true">
      <defs>
        <radialGradient id="bodyGrad" cx="36%" cy="24%" r="88%">
          <stop offset="0%" class="g0" />
          <stop offset="30%" class="g1" />
          <stop offset="66%" class="g2" />
          <stop offset="100%" class="g3" />
        </radialGradient>
        <radialGradient id="bellyGrad" cx="50%" cy="50%" r="50%">
          <stop offset="0%" stop-color="#ffffff" stop-opacity="0.42" />
          <stop offset="100%" stop-color="#ffffff" stop-opacity="0" />
        </radialGradient>
        <radialGradient id="limbGrad" cx="34%" cy="28%" r="78%">
          <stop offset="0%" class="l0" />
          <stop offset="100%" class="l1" />
        </radialGradient>
        <radialGradient id="footGrad" cx="38%" cy="28%" r="78%">
          <stop offset="0%" class="f0" />
          <stop offset="100%" class="f1" />
        </radialGradient>
        <linearGradient id="eyeGrad" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#3a5068" />
          <stop offset="100%" stop-color="#09111a" />
        </linearGradient>
        <radialGradient id="bulbGrad" cx="36%" cy="28%" r="78%">
          <stop offset="0%" stop-color="#fff9d6" />
          <stop offset="42%" stop-color="#ffd25e" />
          <stop offset="100%" stop-color="#dd8417" />
        </radialGradient>
        <radialGradient id="haloGrad" cx="50%" cy="50%" r="50%">
          <stop offset="0%" stop-color="#ffd76a" stop-opacity="0.6" />
          <stop offset="100%" stop-color="#ffd76a" stop-opacity="0" />
        </radialGradient>
        <radialGradient id="blushGrad" cx="50%" cy="50%" r="50%">
          <stop offset="0%" stop-color="#ff8fa8" stop-opacity="0.82" />
          <stop offset="100%" stop-color="#ff8fa8" stop-opacity="0" />
        </radialGradient>
        <radialGradient id="shadowGrad" cx="50%" cy="50%" r="50%">
          <stop offset="0%" stop-color="#081a24" stop-opacity="0.38" />
          <stop offset="100%" stop-color="#081a24" stop-opacity="0" />
        </radialGradient>
        <radialGradient id="sweatGrad" cx="38%" cy="28%" r="78%">
          <stop offset="0%" stop-color="#f2fbff" />
          <stop offset="100%" stop-color="#74c5ee" />
        </radialGradient>
        <radialGradient id="sparkGrad" cx="50%" cy="50%" r="50%">
          <stop offset="0%" stop-color="#fffbe0" />
          <stop offset="100%" stop-color="#ffb937" />
        </radialGradient>
        <radialGradient id="mouthGrad" cx="50%" cy="20%" r="90%">
          <stop offset="0%" stop-color="#7a3040" />
          <stop offset="100%" stop-color="#431722" />
        </radialGradient>
        <!-- P3 配饰：蝴蝶结 / 小皇冠 / 围巾 / 小披风的固定配色与裁剪（不随皮肤变） -->
        <radialGradient id="bowGrad" cx="38%" cy="30%" r="80%">
          <stop offset="0%" stop-color="#ffa6b6" />
          <stop offset="55%" stop-color="#f0506e" />
          <stop offset="100%" stop-color="#c22b4c" />
        </radialGradient>
        <linearGradient id="crownGrad" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#fff6c2" />
          <stop offset="48%" stop-color="#ffd15c" />
          <stop offset="100%" stop-color="#e0961f" />
        </linearGradient>
        <linearGradient id="capeGrad" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="#ea6a80" />
          <stop offset="52%" stop-color="#c23a55" />
          <stop offset="100%" stop-color="#8a2440" />
        </linearGradient>
        <clipPath id="scarfClip">
          <path d="M 38 130 Q 80 143 122 130 L 113 142 Q 80 154 47 142 Z" />
        </clipPath>
        <clipPath id="scarfTailClip">
          <path d="M 108 137 C 118 141 122 150 120 158 C 119 163 120 166 121 169 L 111 168 C 109 160 107 152 103 145 Z" />
        </clipPath>
      </defs>

      <!-- 地面软影 -->
      <ellipse class="shadow" cx="80" cy="168" rx="42" ry="7.5" />

      <g class="rig">
        <!-- 小脚：软圆靴 + 脚背高光 -->
        <ellipse class="foot foot-l" cx="61" cy="158" rx="12.4" ry="7.2" fill="url(#footGrad)" />
        <ellipse class="foot foot-r" cx="99" cy="158" rx="12.4" ry="7.2" fill="url(#footGrad)" />
        <ellipse class="foot-shine" cx="56.4" cy="154.4" rx="4.2" ry="1.8" transform="rotate(-14 56.4 154.4)" />
        <ellipse class="foot-shine" cx="94.4" cy="154.4" rx="4.2" ry="1.8" transform="rotate(-14 94.4 154.4)" />
        <!-- 信号天线（暖黄发光小球 + 两侧信号弧） -->
        <g class="antenna">
          <circle class="halo" cx="80" cy="12" r="17" fill="url(#haloGrad)" />
          <path class="stalk" d="M80 30 C 80 25 80 21 80 16" />
          <ellipse class="antenna-base" cx="80" cy="30.2" rx="5" ry="2.2" fill="url(#limbGrad)" />
          <path class="wave wave-1" d="M70 6 A 12 12 0 0 0 70 20" />
          <path class="wave wave-2" d="M62 2 A 19 19 0 0 0 62 24" />
          <path class="wave wave-3" d="M90 6 A 12 12 0 0 1 90 20" />
          <path class="wave wave-4" d="M98 2 A 19 19 0 0 1 98 24" />
          <circle class="bulb" cx="80" cy="13" r="7" fill="url(#bulbGrad)" />
          <circle class="bulb-shine" cx="77.6" cy="10.2" r="2.1" />
        </g>

        {#if mood === 'busy'}
          <!-- 下载中（P2 busy）：天线灯泡外一圈进度环；percent 已知画弧，未知（0）转圈。 -->
          <g class="task-ring" transform="rotate(-90 80 13)">
            <circle class="ring-track" cx="80" cy="13" r="12.5" />
            <circle
              class="ring-fill"
              class:indeterminate={taskPercent <= 0}
              cx="80"
              cy="13"
              r="12.5"
              stroke-dasharray={taskPercent > 0 ? `${((taskPercent / 100) * 78.5).toFixed(1)} 78.5` : '18 60.5'}
            />
          </g>
        {/if}

        <!-- 水滴身体（径向渐变 + 边缘描边 + 高光 + 反光 + 腮红 + 柔光肚皮） -->
        <path
          class="body"
          d="M80 26 C 110 26 134 50 134 90 C 134 128 112 152 80 152 C 48 152 26 128 26 90 C 26 50 50 26 80 26 Z"
          fill="url(#bodyGrad)"
        />
        <ellipse class="belly" cx="80" cy="123" rx="43" ry="26" fill="url(#bellyGrad)" />
        <path class="spec" d="M45 62 C 51 45 63 36 78 34" />
        <path class="spec spec-2" d="M42 74 C 43 70 44 67 45 64" />
        <path class="rim" d="M113 134 C 120 126 124 115 125 102" />
        <ellipse class="blush blush-l" cx="46" cy="107" rx="12.5" ry="6.5" fill="url(#blushGrad)" />
        <ellipse class="blush blush-r" cx="114" cy="107" rx="12.5" ry="6.5" fill="url(#blushGrad)" />

        <!-- 小手套：手臂 + 手掌 + 小拇指 + 指缝弧 + 高光，左右镜像；待机轻摆 / 走路摆臂 / 开心举手 -->
        {@render handSide('')}
        <g transform="translate(160 0) scale(-1 1)">{@render handSide('hand-r')}</g>

        {#if accessory === 'cape'}
          <!-- P3 配饰·小披风：搭在双肩、沿身体两侧垂下的酒红披风（金边 + 折线 + 小扣钉），走路时回风飘动 -->
          <g class="acc-cape">
            {@render capeSide()}
            <g transform="translate(160 0) scale(-1 1)">{@render capeSide()}</g>
          </g>
        {:else if accessory === 'scarf'}
          <!-- P3 配饰·围巾：奶油色围巾 + 珊瑚红条纹绕身一圈，右侧垂下一截带流苏的尾巴 -->
          <g class="acc-scarf">
            <g class="scarf-tail">
              <path class="scarf-tail-shape" d="M 108 137 C 118 141 122 150 120 158 C 119 163 120 166 121 169 L 111 168 C 109 160 107 152 103 145 Z" />
              <g clip-path="url(#scarfTailClip)">
                <path class="scarf-stripe" d="M 101 148 L 124 144 L 124 150 L 101 154 Z" />
                <path class="scarf-stripe" d="M 103 158 L 124 155 L 124 161 L 103 164 Z" />
                <path class="scarf-shade" d="M 103 145 C 108 152 110 160 111 168 L 121 169 C 120 166 119 163 120 158 C 114 157 108 152 103 145 Z" />
              </g>
              <path class="scarf-edge" d="M 108 137 C 118 141 122 150 120 158 C 119 163 120 166 121 169 L 111 168 C 109 160 107 152 103 145 Z" />
              <path class="scarf-fringe" d="M 112 167 L 111 172 M 115.5 168 L 114.5 173 M 119 168.5 L 118.5 173" />
            </g>
            <path class="scarf-body" d="M 38 130 Q 80 143 122 130 L 113 142 Q 80 154 47 142 Z" />
            <g clip-path="url(#scarfClip)">
              <path class="scarf-shade" d="M 38 138 Q 80 152 122 138 L 122 146 Q 80 158 38 146 Z" />
              <path class="scarf-stripe" d="M 56 130 L 66 131 L 62 152 L 52 150 Z" />
              <path class="scarf-stripe" d="M 92 131 L 102 130 L 106 150 L 96 152 Z" />
            </g>
            <path class="scarf-edge" d="M 38 130 Q 80 143 122 130 L 113 142 Q 80 154 47 142 Z" />
            <path class="scarf-fold" d="M 48 135 Q 82 147 116 134" />
          </g>
        {/if}

        {#if accessory === 'bow'}
          <!-- P3 配饰·蝴蝶结：系在左肩上方（头侧）的玫瑰色蝴蝶结，轻轻晃动 -->
          <g transform="translate(47 38) rotate(-16)">
            <g class="acc-bow">
              <path class="bow-tail" d="M -4 4 L -11 19 L -4 17 L 0 7 Z" />
              <path class="bow-tail" d="M 4 4 L 11 19 L 4 17 L 0 7 Z" />
              <path class="bow-loop" d="M 0 0 C -6 -11 -20 -13 -24 -5 C -27 3 -16 9 -1 4 Z" />
              <path class="bow-loop" d="M 0 0 C 6 -11 20 -13 24 -5 C 27 3 16 9 1 4 Z" />
              <path class="bow-fold" d="M -6 -1 C -12 -6 -18 -7 -22 -3" />
              <path class="bow-fold" d="M 6 -1 C 12 -6 18 -7 22 -3" />
              <ellipse class="bow-shine" cx="-15" cy="-5" rx="5" ry="2.3" transform="rotate(-18 -15 -5)" />
              <ellipse class="bow-shine" cx="15" cy="-5" rx="5" ry="2.3" transform="rotate(18 15 -5)" />
              <ellipse class="bow-knot" cx="0" cy="1.5" rx="5.2" ry="6.2" />
              <circle class="bow-shine" cx="-1.6" cy="-1" r="1.6" />
            </g>
          </g>
        {:else if accessory === 'crown'}
          <!-- P3 配饰·小皇冠：歪戴在左肩上方（头侧）的暖金三尖小皇冠，宝石微微闪光 -->
          <g transform="translate(48 44) rotate(-20)">
            <g class="acc-crown">
              <path class="crown-body" d="M -16 0 L -18 -13 L -8 -6.5 L 0 -18 L 8 -6.5 L 18 -13 L 16 0 Z" />
              <rect class="crown-band" x="-17" y="-3.4" width="34" height="5.6" rx="2.6" />
              <circle class="crown-tip" cx="-18" cy="-13" r="2" />
              <circle class="crown-tip" cx="0" cy="-18" r="2.2" />
              <circle class="crown-tip" cx="18" cy="-13" r="2" />
              <circle class="crown-gem gem-pink" cx="-11" cy="-0.6" r="1.7" />
              <circle class="crown-gem gem-cyan" cx="0" cy="-0.6" r="1.9" />
              <circle class="crown-gem gem-pink" cx="11" cy="-0.6" r="1.7" />
            </g>
          </g>
        {/if}

        {#if mood === 'happy'}
          <!-- 开心：弯弯笑眼 + 张嘴大笑 + 小舌头 + 星星 -->
          <path class="eye-line" d="M50 90 Q 62 75 74 90" />
          <path class="eye-line" d="M86 90 Q 98 75 110 90" />
          <path class="mouth-open" d="M66 108 Q 80 134 94 108 Q 80 114 66 108 Z" fill="url(#mouthGrad)" />
          <ellipse class="tongue" cx="80" cy="121" rx="6" ry="3.2" />
          <g transform="translate(17 62)"><path class="spark spark-1" d="M0 -8 L2.2 -2.2 L8 0 L2.2 2.2 L0 8 L-2.2 2.2 L-8 0 L-2.2 -2.2 Z" fill="url(#sparkGrad)" /></g>
          <g transform="translate(143 74)"><path class="spark spark-2" d="M0 -6 L1.7 -1.7 L6 0 L1.7 1.7 L0 6 L-1.7 1.7 L-6 0 L-1.7 -1.7 Z" fill="url(#sparkGrad)" /></g>
        {:else if mood === 'error'}
          <!-- 委屈：> < 眼 + 波浪嘴 + 汗滴 -->
          <path class="eye-line" d="M53 82 L 67 90 L 53 98" />
          <path class="eye-line" d="M107 82 L 93 90 L 107 98" />
          <path class="mouth-pout" d="M69 115 Q 74 110 79 115 T 91 115" />
          <path class="sweat" d="M118 58 C 113 67 111 72 111 76 A 7.2 7.2 0 0 0 125.4 76 C 125.4 72 123 67 118 58 Z" fill="url(#sweatGrad)" />
        {:else if mood === 'sleeping'}
          <!-- 睡着：闭眼弧 + 小圆嘴 + 三个 z -->
          <path class="eye-line eye-soft" d="M52 90 Q 62 98 72 90" />
          <path class="eye-line eye-soft" d="M88 90 Q 98 98 108 90" />
          <circle class="mouth-o" cx="80" cy="114" r="2.8" />
          <text class="zzz z1" x="112" y="52">z</text>
          <text class="zzz z2" x="124" y="38">z</text>
          <text class="zzz z3" x="134" y="26">z</text>
        {:else if mood === 'thinking'}
          <!-- 思考：眼睛向右上看 + 小圆嘴 -->
          <g class="eyes eyes-look">
            <ellipse class="eye" cx="64" cy="88" rx="7.5" ry="9.5" fill="url(#eyeGrad)" />
            <ellipse class="eye" cx="100" cy="88" rx="7.5" ry="9.5" fill="url(#eyeGrad)" />
            <circle class="shine" cx="62" cy="84.5" r="2.6" />
            <circle class="shine" cx="98" cy="84.5" r="2.6" />
          </g>
          <ellipse class="mouth-o" cx="84" cy="113" rx="4.2" ry="3.6" />
        {:else if mood === 'speaking'}
          <!-- 播报：眯眼弯弯 + 开合口型（带小舌头） -->
          <path class="eye-line" d="M52 90 Q 62 79 72 90" />
          <path class="eye-line" d="M88 90 Q 98 79 108 90" />
          <g class="mouth-speak">
            <ellipse cx="80" cy="113" rx="9.5" ry="5.5" fill="url(#mouthGrad)" stroke="#12303b" stroke-width="2" />
            <ellipse class="tongue" cx="80" cy="115.4" rx="5.2" ry="2.4" />
          </g>
        {:else if mood === 'listening'}
          <!-- 聆听：亮晶晶大眼 + 期待的小嘴 -->
          <g class="eyes eyes-wide">
            <ellipse class="eye" cx="62" cy="90" rx="10.5" ry="13" fill="url(#eyeGrad)" />
            <ellipse class="eye" cx="98" cy="90" rx="10.5" ry="13" fill="url(#eyeGrad)" />
            <circle class="shine" cx="58" cy="84" r="3.6" />
            <circle class="shine" cx="94" cy="84" r="3.6" />
            <circle class="shine shine-sm" cx="65.5" cy="95.5" r="1.7" />
            <circle class="shine shine-sm" cx="101.5" cy="95.5" r="1.7" />
            <g transform="translate(58 85)"><path class="eye-star" d="M0 -4 L1.2 -1.2 L4 0 L1.2 1.2 L0 4 L-1.2 1.2 L-4 0 L-1.2 -1.2 Z" /></g>
          </g>
          <path class="mouth" d="M72 112 Q 80 121 88 112" />
        {:else}
          <!-- 默认（idle / dragging）：亮面大眼 + 微笑 -->
          <g class="eyes">
            <ellipse class="eye" cx="62" cy="90" rx="9.5" ry="12" fill="url(#eyeGrad)" />
            <ellipse class="eye" cx="98" cy="90" rx="9.5" ry="12" fill="url(#eyeGrad)" />
            <circle class="shine" cx="58.4" cy="85" r="3.3" />
            <circle class="shine" cx="94.4" cy="85" r="3.3" />
            <circle class="shine shine-sm" cx="65.4" cy="95" r="1.5" />
            <circle class="shine shine-sm" cx="101.4" cy="95" r="1.5" />
          </g>
          <path class="mouth" d="M71 112 Q 80 121 89 112" />
        {/if}

        {#if talking}
          <!-- 正在念提示：嘴边的小声波 -->
          <g class="sound">
            <path d="M104 105 A 8 8 0 0 1 104 119" />
            <path d="M111 101 A 13 13 0 0 1 111 123" />
            <path d="M118 97 A 18 18 0 0 1 118 127" />
          </g>
        {/if}
      </g>
    </svg>
  </div>

  {#if menuOpen}
    <div bind:this={menuEl} class="menu" oncontextmenu={(e) => { e.preventDefault(); menuOpen = false; void tick().then(reportHits); }} aria-label="果果菜单">
      <button class="menu-row" onclick={menuShowMain}>
        <span>显示主界面</span>
        <kbd class="menu-key">Ctrl+Alt+M</kbd>
      </button>
      <button class="menu-row" onclick={menuHide}>
        <span>隐藏桌宠</span>
        <kbd class="menu-key">Ctrl+Alt+H</kbd>
      </button>
      <button class="menu-row menu-toggle" class:on={passThrough} onclick={menuLock}>
        <span>锁定位置</span>
        <kbd class="menu-key">Ctrl+Alt+L</kbd>
      </button>
      <div class="menu-sep" aria-hidden="true"></div>
      <button class="menu-row menu-toggle" class:on={voiceOn} onclick={menuVoice}>
        <span>{voiceOn ? '关闭语音提示' : '开启语音提示'}</span>
        <kbd class="menu-key">Ctrl+Alt+V</kbd>
      </button>
      <button class="menu-row" onclick={menuTone}>
        <span>音色：{TONE_LABEL[voiceTone]}</span>
        <span class="menu-key">切换</span>
      </button>
      <button class="menu-row menu-toggle" class:on={bubbleOn} onclick={menuBubble}>
        <span>{bubbleOn ? '关闭气泡提示' : '开启气泡提示'}</span>
        <kbd class="menu-key">Ctrl+Alt+B</kbd>
      </button>
      <div class="menu-sep" aria-hidden="true"></div>
      <button class="menu-row" onclick={menuSize}>
        <span>大小：{SIZE_LABEL[size]}</span>
        <kbd class="menu-key">Ctrl+Alt+S</kbd>
      </button>
      <button class="menu-row" onclick={menuSkin}>
        <span>皮肤：{SKIN_LABEL[skin]}</span>
      </button>
      <button class="menu-row" onclick={menuAccessory}>
        <span>配饰：{ACC_LABEL[accessory]}</span>
      </button>
      <div class="menu-sep" aria-hidden="true"></div>
      <button class="menu-row menu-toggle" class:on={walkOn} onclick={menuWalk}>
        <span>桌面漫步：{walkOn ? '开' : '关'}</span>
        <kbd class="menu-key">Ctrl+Alt+W</kbd>
      </button>
      <button class="menu-row menu-toggle" class:on={autoStart} onclick={menuAutoStart}>
        <span>{autoStart ? '取消开机自启' : '随软件开机自启'}</span>
      </button>
      <div class="menu-sep" aria-hidden="true"></div>
      <button class="menu-quit" onclick={menuQuit}>退出桌宠</button>
    </div>
  {/if}
</div>

<style>
  :root {
    --pet: #2fa8a0; --ink: #12202b; --amber: #f0b232;
    --danger: #d64545; --bubble-bg: #ffffff; --bubble-fg: #16222e;
    --muted: #5b6c7c; --shadow: rgba(10, 20, 30, 0.28);
  }
  @media (prefers-color-scheme: dark) {
    :root { --bubble-bg: #1b2530; --bubble-fg: #eef4fa; --muted: #9fb0c0; --shadow: rgba(0, 0, 0, 0.5); }
  }
  /* P3 皮肤四套配色：经典（青绿，既有观感）/ 蜜桃 / 葡萄 / 海蓝；只换配色不改形象。 */
  .stage[data-skin='classic'] { --skin-0: #b6fff6; --skin-1: #5fe0d2; --skin-2: #2aa9a3; --skin-3: #0f5f73; --skin-l0: #8af0e4; --skin-l1: #1d8791; --skin-f0: #4cc4bd; --skin-f1: #14697a; --skin-line: #0b5a69; --skin-rim: #b9fff4; }
  .stage[data-skin='peach'] { --skin-0: #ffe7dd; --skin-1: #ffb7a4; --skin-2: #ef7f74; --skin-3: #8e3b4f; --skin-l0: #ffcbba; --skin-l1: #c85a6e; --skin-f0: #ffa695; --skin-f1: #9c4258; --skin-line: #7f3046; --skin-rim: #ffe2da; }
  .stage[data-skin='grape'] { --skin-0: #ece3ff; --skin-1: #bfa4ff; --skin-2: #8463dd; --skin-3: #3d2b80; --skin-l0: #d3c0ff; --skin-l1: #5e40c0; --skin-f0: #a58fed; --skin-f1: #42308f; --skin-line: #38276f; --skin-rim: #e8deff; }
  .stage[data-skin='ocean'] { --skin-0: #dcf2ff; --skin-1: #93d3ff; --skin-2: #4d9fe8; --skin-3: #1c4e8a; --skin-l0: #bde5ff; --skin-l1: #3079c8; --skin-f0: #82c1f6; --skin-f1: #265c9f; --skin-line: #1d4671; --skin-rim: #d9efff; }
  .g0 { stop-color: var(--skin-0); }
  .g1 { stop-color: var(--skin-1); }
  .g2 { stop-color: var(--skin-2); }
  .g3 { stop-color: var(--skin-3); }
  .l0 { stop-color: var(--skin-l0); }
  .l1 { stop-color: var(--skin-l1); }
  .f0 { stop-color: var(--skin-f0); }
  .f1 { stop-color: var(--skin-f1); }
  .stage { position: relative; width: 300px; height: 340px; overflow: hidden; font-family: 'Segoe UI', 'Microsoft YaHei', system-ui, sans-serif; }
  /* P2 大小三档：窗口恒 300×340，形象以底边中点为锚点按 --pet-scale 缩放（小 96 / 中 128 / 大 160 逻辑宽）。 */
  .pet {
    position: absolute; left: 50%; bottom: 2px; width: 160px; height: 176px; margin-left: -80px;
    transform: scale(var(--pet-scale, 1)); transform-origin: 50% 100%;
    cursor: grab; touch-action: none;
  }
  .pet.dragging { cursor: grabbing; }
  .pet svg { display: block; overflow: visible; transform-origin: 80px 164px; animation: breathe 3.2s ease-in-out infinite; }

  /* 体积与材质：径向渐变 + 边缘描边 + 高光/反光 + 柔光肚皮 + 腮红 */
  .shadow { fill: url(#shadowGrad); }
  .foot { stroke: var(--skin-line); stroke-width: 1.2; stroke-opacity: 0.4; }
  .foot-shine { fill: #ffffff; opacity: 0.38; pointer-events: none; }
  .antenna-base { stroke: var(--skin-line); stroke-width: 0.9; stroke-opacity: 0.35; }
  /* 小手套（v0.10）：手掌 + 小拇指 + 指缝弧 + 高光；待机轻摆，走路交替摆臂，开心举手。 */
  .hand { transform-box: fill-box; transform-origin: 50% 42%; animation: handBob 3.4s ease-in-out infinite; }
  .hand.hand-r { animation-delay: -1.7s; }
  .hand-arm { stroke: none; }
  .hand-palm { stroke: var(--skin-line); stroke-width: 1.2; stroke-opacity: 0.42; }
  .hand-thumb { stroke: var(--skin-line); stroke-width: 1.1; stroke-opacity: 0.4; }
  .hand-crease { fill: none; stroke: var(--skin-line); stroke-opacity: 0.3; stroke-width: 1.1; stroke-linecap: round; }
  .arm-shine { fill: #ffffff; opacity: 0.55; }
  .body { stroke: var(--skin-line); stroke-width: 1.8; stroke-opacity: 0.42; }
  /* P3 漫步转身：方向向左时镜像形象（.rig 以身体中线为轴），切换带 140ms 过渡。 */
  .rig { transform-box: view-box; transform-origin: 80px 90px; transition: transform 140ms ease-out; }
  .pet.dir-left .rig { transform: scaleX(-1); }
  .belly { pointer-events: none; }
  .spec { fill: none; stroke: #ffffff; stroke-opacity: 0.62; stroke-width: 5.2; stroke-linecap: round; }
  .spec-2 { stroke-width: 4; stroke-opacity: 0.5; }
  .rim { fill: none; stroke: var(--skin-rim); stroke-opacity: 0.42; stroke-width: 4; stroke-linecap: round; }
  .blush { pointer-events: none; }

  /* 天线 */
  .antenna { animation: sway 4.2s ease-in-out infinite; transform-origin: 80px 30px; }
  .antenna .stalk { fill: none; stroke: #ecab2e; stroke-width: 4; stroke-linecap: round; }
  .antenna .bulb { stroke: #d48418; stroke-width: 1; }
  .antenna .bulb-shine { fill: #fffbe8; opacity: 0.92; }
  .antenna .wave { fill: none; stroke: #f0b232; stroke-width: 2.4; stroke-linecap: round; opacity: 0.7; animation: wave 2.6s ease-in-out infinite; }
  .antenna .wave-2, .antenna .wave-4 { opacity: 0.38; animation-delay: 0.45s; }
  .antenna .halo { animation: glow 2.6s ease-in-out infinite; }

  /* 眼睛与嘴 */
  .eyes { animation: blink 4.8s infinite; transform-origin: 80px 90px; }
  .eyes-wide { animation-duration: 5.6s; }
  .eyes-look { animation: none; }
  .eye { stroke: #05101a; stroke-width: 0.8; stroke-opacity: 0.5; }
  .shine { fill: #ffffff; opacity: 0.95; }
  .shine-sm { opacity: 0.72; }
  .eye-star { fill: #ffffff; opacity: 0.92; transform-box: fill-box; transform-origin: center; animation: twinkle 1.6s ease-in-out infinite; }
  .eye-line { fill: none; stroke: #12303b; stroke-width: 4; stroke-linecap: round; stroke-linejoin: round; }
  .eye-soft { stroke-width: 3.4; opacity: 0.85; }
  .mouth { fill: none; stroke: #12303b; stroke-width: 3.2; stroke-linecap: round; }
  .mouth-pout { fill: none; stroke: #12303b; stroke-width: 3; stroke-linecap: round; }
  .mouth-open { stroke: #12303b; stroke-width: 2; stroke-linejoin: round; }
  .tongue { fill: #ff8b9e; }
  .mouth-o { fill: #12303b; }
  .mouth-speak { animation: talk 0.26s ease-in-out infinite alternate; transform-origin: 80px 113px; }
  .sweat { animation: drip 1.7s ease-in-out infinite; }
  .spark { transform-box: fill-box; transform-origin: center; animation: twinkle 1.1s ease-in-out infinite; }
  .spark-2 { animation-delay: 0.4s; }
  .zzz { fill: var(--bubble-fg); font-size: 19px; font-weight: 600; opacity: 0; animation: float 2.4s ease-in-out infinite; }
  .z2 { font-size: 15px; animation-delay: 0.6s; }
  .z3 { font-size: 12px; animation-delay: 1.2s; }
  .sound path { fill: none; stroke: #eafffb; stroke-width: 2.6; stroke-linecap: round; opacity: 0.85; transform-box: fill-box; transform-origin: left center; animation: ring 0.85s ease-in-out infinite; }
  .sound path:nth-child(2) { animation-delay: 0.14s; }
  .sound path:nth-child(3) { animation-delay: 0.28s; }

  /* busy 进度环（天线灯泡外圈）：轨道淡、进度暖黄，与灯泡呼应。 */
  .task-ring .ring-track { fill: none; stroke: rgba(234, 255, 251, 0.3); stroke-width: 2.6; }
  .task-ring .ring-fill { fill: none; stroke: #fff3b0; stroke-width: 2.6; stroke-linecap: round; transition: stroke-dasharray 240ms linear; }
  .task-ring .ring-fill.indeterminate { stroke-dasharray: 18 60.5; animation: spin 1.1s linear infinite; transform-origin: 80px 13px; }

  /* P3 第二批配饰：固定配色、不随皮肤变；不遮眼睛、嘴、天线灯泡与状态图标（z 字 / 汗滴 / 声波）。 */
  .acc-bow { transform-box: fill-box; transform-origin: 50% 88%; animation: accSway 4.2s ease-in-out infinite; }
  .bow-loop { fill: url(#bowGrad); stroke: #8f1f3a; stroke-opacity: 0.45; stroke-width: 1.1; stroke-linejoin: round; }
  .bow-tail { fill: #e04f6c; stroke: #8f1f3a; stroke-opacity: 0.42; stroke-width: 1; stroke-linejoin: round; }
  .bow-fold { fill: none; stroke: #9c2440; stroke-opacity: 0.4; stroke-width: 1.3; stroke-linecap: round; }
  .bow-knot { fill: #d63a5c; stroke: #8f1f3a; stroke-opacity: 0.5; stroke-width: 1; }
  .bow-shine { fill: #ffffff; opacity: 0.42; }
  .acc-crown { transform-box: fill-box; transform-origin: 50% 100%; animation: accSway 5.4s ease-in-out infinite; }
  .crown-body { fill: url(#crownGrad); stroke: #a56810; stroke-opacity: 0.6; stroke-width: 1.1; stroke-linejoin: round; }
  .crown-band { fill: #e8a02c; stroke: #a56810; stroke-opacity: 0.5; stroke-width: 0.9; }
  .crown-tip { fill: #fff4b8; stroke: #c98516; stroke-width: 0.8; }
  .crown-gem { stroke: #7a4a08; stroke-opacity: 0.35; stroke-width: 0.5; transform-box: fill-box; transform-origin: center; animation: twinkle 2.8s ease-in-out infinite; }
  .gem-pink { fill: #ff7d92; }
  .gem-cyan { fill: #7fe3ff; animation-delay: 0.7s; }
  .acc-scarf .scarf-body { fill: #fff3dd; stroke: #8a3a34; stroke-opacity: 0.45; stroke-width: 1.2; }
  .scarf-tail-shape { fill: #fff3dd; stroke: #8a3a34; stroke-opacity: 0.45; stroke-width: 1.1; stroke-linejoin: round; }
  .scarf-stripe { fill: #e2574f; }
  .scarf-shade { fill: #d8b993; opacity: 0.5; }
  .scarf-edge { fill: none; stroke: #8a3a34; stroke-opacity: 0.48; stroke-width: 1.2; stroke-linejoin: round; }
  .scarf-fold { fill: none; stroke: #c9a57e; stroke-opacity: 0.7; stroke-width: 1.2; stroke-linecap: round; }
  .scarf-fringe { fill: none; stroke: #d8b993; stroke-width: 1.6; stroke-linecap: round; }
  .scarf-tail { transform-box: view-box; transform-origin: 110px 139px; animation: tailSway 3.6s ease-in-out infinite; }
  .acc-cape .cape-panel { fill: url(#capeGrad); stroke: #6f1b31; stroke-opacity: 0.5; stroke-width: 1.2; stroke-linejoin: round; }
  .cape-fold { fill: none; stroke: #7a1c33; stroke-opacity: 0.35; stroke-width: 1.4; stroke-linecap: round; }
  .cape-trim { fill: none; stroke: #ffd76a; stroke-opacity: 0.92; stroke-width: 1.8; stroke-linecap: round; }
  .cape-trim-hem { opacity: 0.75; stroke-width: 1.5; }
  .cape-pin { fill: #ffd76a; stroke: #a56810; stroke-opacity: 0.6; stroke-width: 0.7; }
  .cape-side { transform-box: view-box; transform-origin: 60px 46px; animation: capeWave 4.6s ease-in-out infinite; }
  /* 走路时配饰跟着加快：蝴蝶结 / 皇冠小摆，围巾尾巴甩起来，披风回风飘动（减动效下全部关闭）。 */
  .pet.walking .acc-bow { animation-duration: 0.88s; }
  .pet.walking .acc-crown { animation-duration: 1.1s; }
  .pet.walking .scarf-tail { animation: tailSway 0.5s ease-in-out infinite; }
  .pet.walking .cape-side { animation: capeFlutter 0.44s ease-in-out infinite; }

  /* 状态动作 */
  .state-happy svg { animation: bounce 0.55s ease-in-out 2; }
  .state-error svg { animation: shake 0.32s linear 3; }
  .state-error .antenna { animation: none; transform: rotate(-26deg); transition: transform 0.2s ease-out; }
  .state-sleeping svg { animation: sleep 6s ease-in-out infinite; }
  .state-sleeping .antenna { animation: sway 6s ease-in-out infinite; }
  .state-listening svg { animation: lean 1.1s ease-in-out infinite; }
  .state-busy .antenna { animation: sway 2.4s ease-in-out infinite; }
  .state-thinking .antenna { animation: spin 1.2s linear infinite; }
  .pet.dragging svg { animation: wobble 0.5s ease-in-out infinite; }
  /* P3 漫步：壳在挪窗，页面只做走路摇摆（左右轻摆 + 轻微起伏），方向翻转见 .dir-left。 */
  .pet.walking svg { animation: waddle 0.44s ease-in-out infinite; }
  .pet.walking .hand { animation: handSwing 0.44s ease-in-out infinite; }
  .pet.walking .hand.hand-r { animation-delay: -0.22s; }
  .state-happy .hand { animation: handCheer 0.55s ease-in-out 2; }
  .state-happy .hand.hand-r { animation-delay: 0.06s; }

  @keyframes breathe { 0%, 100% { transform: scale(1, 1); } 50% { transform: scale(1.015, 1.03); } }
  @keyframes sway { 0%, 100% { transform: rotate(-3.5deg); } 50% { transform: rotate(3.5deg); } }
  @keyframes blink { 0%, 91%, 100% { transform: scaleY(1); } 95% { transform: scaleY(0.08); } }
  @keyframes bounce { 0%, 100% { transform: translateY(0) scale(1, 1); } 45% { transform: translateY(-10px) scale(0.97, 1.04); } }
  @keyframes shake { 0%, 100% { transform: translateX(0); } 25% { transform: translateX(-4px) rotate(-2deg); } 75% { transform: translateX(4px) rotate(2deg); } }
  @keyframes sleep { 0%, 100% { transform: scale(1, 1); } 50% { transform: scale(1.02, 0.975); } }
  @keyframes lean { 0%, 100% { transform: rotate(0deg); } 50% { transform: rotate(-4deg); } }
  @keyframes spin { to { transform: rotate(360deg); } }
  @keyframes wobble { 0%, 100% { transform: rotate(-5deg); } 50% { transform: rotate(5deg); } }
  @keyframes waddle { 0%, 100% { transform: rotate(-3.2deg) translateY(-2px); } 50% { transform: rotate(3.2deg) translateY(0); } }
  @keyframes handBob { 0%, 100% { transform: rotate(0deg); } 50% { transform: rotate(4.5deg) translateY(-1px); } }
  @keyframes handSwing { 0%, 100% { transform: rotate(-7deg); } 50% { transform: rotate(7deg); } }
  @keyframes handCheer { 0%, 100% { transform: rotate(0deg); } 50% { transform: rotate(-14deg) translateY(-2px); } }
  @keyframes accSway { 0%, 100% { transform: rotate(-2.5deg); } 50% { transform: rotate(2.5deg); } }
  @keyframes tailSway { 0%, 100% { transform: rotate(-3.5deg); } 50% { transform: rotate(3.5deg); } }
  @keyframes capeWave { 0%, 100% { transform: rotate(-1.6deg); } 50% { transform: rotate(1.6deg); } }
  @keyframes capeFlutter { 0%, 100% { transform: rotate(-3.2deg) skewX(-2deg); } 50% { transform: rotate(3.2deg) skewX(2deg); } }
  @keyframes talk { from { transform: scaleY(0.45); } to { transform: scaleY(1.3); } }
  @keyframes float { 0% { transform: translate(0, 0); opacity: 0; } 30% { opacity: 0.75; } 100% { transform: translate(5px, -14px); opacity: 0; } }
  @keyframes wave { 0%, 100% { opacity: 0.22; } 50% { opacity: 0.8; } }
  @keyframes glow { 0%, 100% { opacity: 0.65; } 50% { opacity: 1; } }
  @keyframes ring { 0% { opacity: 0; transform: translateX(-2px) scale(0.85); } 45% { opacity: 0.9; } 100% { opacity: 0; transform: translateX(3px) scale(1.08); } }
  @keyframes drip { 0% { transform: translateY(-2px); opacity: 0; } 30% { opacity: 1; } 100% { transform: translateY(7px); opacity: 0; } }
  @keyframes twinkle { 0%, 100% { transform: scale(0.55); opacity: 0.35; } 50% { transform: scale(1.1); opacity: 1; } }

  .bubble {
    position: absolute; left: 50%; bottom: calc(2px + var(--pet-h, 176px) + 8px); transform: translateX(-50%);
    max-width: 276px; width: max-content; display: flex; align-items: flex-start; gap: 8px;
    background: var(--bubble-bg); color: var(--bubble-fg); border: 0.5px solid rgba(0, 0, 0, 0.12);
    border-radius: 14px; padding: 8px 10px; box-sizing: border-box; box-shadow: 0 3px 10px rgba(0, 0, 0, 0.16);
  }
  .bubble::after {
    content: ''; position: absolute; left: 50%; bottom: -6px; width: 11px; height: 11px; margin-left: -5.5px;
    background: var(--bubble-bg); transform: rotate(45deg); border-right: 0.5px solid rgba(0, 0, 0, 0.12);
    border-bottom: 0.5px solid rgba(0, 0, 0, 0.12); border-radius: 0 0 3px 0;
  }
  .bubble.critical { border: 1px solid var(--danger); }
  .bubble-main { min-width: 0; }
  .bubble-text { font-size: 13px; font-weight: 500; line-height: 1.45; overflow-wrap: anywhere; white-space: pre-line; }
  .bubble-detail { font-size: 11px; line-height: 1.4; margin-top: 2px; color: var(--muted); }
  .bubble-x {
    flex: none; width: 18px; height: 18px; border: 0; border-radius: 50%; cursor: pointer;
    background: transparent; color: var(--muted); font-size: 14px; line-height: 1; padding: 0;
  }
  .menu {
    position: absolute; left: 50%; bottom: calc(4px + var(--pet-h, 176px) * 0.14); width: 220px; padding: 6px; box-sizing: border-box;
    max-height: calc(100% - 8px); overflow-y: auto;
    transform: translateX(-50%);
    display: flex; flex-direction: column; gap: 0;
    background: var(--bubble-bg); color: var(--bubble-fg); border: 0.5px solid rgba(0, 0, 0, 0.14);
    border-radius: 12px; box-shadow: 0 4px 14px rgba(0, 0, 0, 0.18);
  }
  .menu::-webkit-scrollbar { width: 5px; }
  .menu::-webkit-scrollbar-thumb { background: rgba(127, 127, 127, 0.35); border-radius: 3px; }
  .menu button {
    appearance: none; border: 0; background: transparent; color: inherit; text-align: left;
    font: inherit; font-size: 12px; line-height: 1.25; padding: 3px 8px; border-radius: 7px; cursor: pointer; white-space: nowrap;
  }
  .menu button:hover { background: rgba(127, 127, 127, 0.16); }
  .menu button.menu-row { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  /* 开关态圆点（伪元素，不改既有文案结构）：开启时点亮桌宠主色，一眼看清语音 / 气泡 / 漫步等是否开着。 */
  .menu button.menu-toggle > span:first-child { display: inline-flex; align-items: center; gap: 7px; min-width: 0; }
  .menu button.menu-toggle > span:first-child::before {
    content: ''; flex: none; width: 6px; height: 6px; border-radius: 50%;
    background: rgba(127, 127, 127, 0.35); box-shadow: inset 0 0 0 1px rgba(0, 0, 0, 0.06);
    transition: background 140ms ease-out, box-shadow 140ms ease-out;
  }
  .menu button.menu-toggle.on > span:first-child::before { background: var(--pet); box-shadow: 0 0 0 2px rgba(47, 168, 160, 0.2); }
  /* 右菜单分组细线：窗口 / 提醒 / 外观 / 行为 / 退出，替代原先按子元素序号硬写的分隔。 */
  .menu-sep { height: 1px; margin: 3px 6px; background: rgba(127, 127, 127, 0.22); }
  .menu-key { font: inherit; font-size: 10px; font-weight: 400; opacity: 0.55; letter-spacing: 0.2px; }

  /* 视觉打磨层：气泡 / 菜单浮层的入场、悬停与焦点反馈（只改样式，不动结构与逻辑）。 */
  .bubble {
    box-shadow: 0 8px 22px rgba(10, 20, 30, 0.2), 0 1px 2px rgba(10, 20, 30, 0.14);
    animation: petBubbleIn 150ms ease-out;
  }
  .bubble.critical {
    box-shadow: 0 8px 22px rgba(214, 69, 69, 0.26), 0 1px 2px rgba(10, 20, 30, 0.14);
  }
  .bubble.clickable { cursor: pointer; }
  .bubble-x {
    display: inline-flex; align-items: center; justify-content: center;
    transition: background 140ms ease-out, color 140ms ease-out;
  }
  .bubble-x:hover { background: rgba(127, 127, 127, 0.16); color: var(--bubble-fg); }
  .bubble-x:focus-visible { outline: 2px solid var(--pet); outline-offset: 1px; }
  @keyframes petBubbleIn {
    from { opacity: 0; transform: translate(-50%, 6px) scale(0.96); }
    to { opacity: 1; transform: translate(-50%, 0) scale(1); }
  }
  .menu {
    box-shadow: 0 12px 30px rgba(10, 20, 30, 0.24), 0 1px 2px rgba(10, 20, 30, 0.14);
    animation: petMenuIn 140ms ease-out;
  }
  @keyframes petMenuIn {
    from { opacity: 0; transform: translate(-50%, 5px) scale(0.97); }
    to { opacity: 1; transform: translate(-50%, 0) scale(1); }
  }
  .menu button {
    transition: background 140ms ease-out, color 140ms ease-out;
  }
  .menu button:hover { background: rgba(127, 127, 127, 0.18); }
  .menu button:focus-visible { outline: 2px solid var(--pet); outline-offset: -2px; }
  .menu button.menu-quit { color: var(--danger); }
  .menu button.menu-quit:hover { background: rgba(214, 69, 69, 0.14); }
  @media (prefers-reduced-motion: reduce) {
    .pet svg, .pet.walking svg, .antenna, .antenna .wave, .antenna .halo, .eyes, .eye-star, .mouth-speak, .zzz, .sweat, .spark, .sound path, .task-ring .ring-fill, .acc-bow, .acc-crown, .crown-gem, .scarf-tail, .cape-side, .hand, .pet.walking .acc-bow, .pet.walking .acc-crown, .pet.walking .scarf-tail, .pet.walking .cape-side, .pet.walking .hand, .state-happy .hand, .bubble, .menu { animation: none; }
    .rig { transition: none; }
    .pet.walking .hand, .state-happy .hand { animation: none; }
    .sound path { opacity: 0.85; }
    .zzz { opacity: 0.6; }
  }
</style>
