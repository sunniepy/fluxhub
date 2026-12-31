/**
 * 用户设置的唯一真值（方案 §3.1 / L0：单键 `fluxhub.settings.v1`）。
 *
 * 为什么要有这个 store：早先 5 个散键（theme / density / player.mode / reader.theme，
 * 加上 playlist.recent）各写各的，没有默认值、没有版本号、没有迁移路径。
 * 结果是「密度不持久化」「主题三处入口互相重置」这类 bug 一个个冒出来——
 * 每一个都得单独修一次，因为它们没有共同的落点。
 *
 * 这里只做三件事，且必须只有一处做：
 *   1. 读：一次读整份 → 深合并默认值 → 校验枚举（坏值回默认，不炸启动）；
 *   2. 写：`setSettings(patch)` 深合并 → 落盘 → 广播，别处不许直接 setItem；
 *   3. 迁移：`migrateLegacy()` 把旧散键搬进来，**旧键保留**（见下）。
 *
 * 刻意不做：不在这里发网络/宿主命令。L1 的 `settings_get/settings_set` 是启动时
 * 异步拉取 + 回写缓存的另一层（方案 §4），它不改变「谁是内存里那份真值」。
 */
import { writable, get } from 'svelte/store';
import { isHiddenRecentPath } from './playlistModel';

export type Theme = 'A' | 'B' | 'C';
export type Density = 'single' | 'compact';
export type PlayMode = 'embedded' | 'external';
/** 阅读主题只有两档（真机实现），不是方案初稿里的 'global'|'A'|'B'|'C'。 */
export type ReaderTheme = 'warm' | 'night';
/** 翻译后端选择（§9.4）：auto 才允许本地/在线互为兜底，force 失败直接降级。 */
export type TranslationBackend = 'auto' | 'local' | 'online';
/** 直播双轨源语种：auto = 按每批 ASR 检测语种自动判定（缺标签回退 en）。 */
export type LiveSourceLang = 'auto' | 'en' | 'ja' | 'ko' | 'zh' | 'fr' | 'de' | 'es';
/** 直播双轨目标语种：统一译到目标语言（默认简体中文）。 */
export type LiveTargetLang = 'zh' | 'en' | 'ja' | 'ko';
export const LIVE_SOURCE_LANGS: readonly LiveSourceLang[] = ['auto', 'en', 'ja', 'ko', 'zh', 'fr', 'de', 'es'];
export const LIVE_TARGET_LANGS: readonly LiveTargetLang[] = ['zh', 'en', 'ja', 'ko'];

export interface AppSettings {
  v: 1;
  /**
   * 最后写入时间（epoch ms）。**不是用户设置**，是 L1 双写时的裁决依据：
   * localStorage 与内核库各有一份，谁新听谁的。两边都写同一个值，
   * 所以用「谁 rev 大」就够了，不需要向量时钟。
   */
  rev: number;
  appearance: {
    theme: Theme;
    density: Density;
    /** reduce = 强制关动效，不依赖系统偏好（尚未有 UI，先占位保证形状稳定）。 */
    motion: 'system' | 'reduce';
    /**
     * 整体放大（§626「支持整体放大 120% / 150%」）。只放大字号，不动触控目标：
     * 44/48 是手指与遥控的下限，跟着放大只会把控件挤出窗口。
     * 与断点自带的 ×1.15 / ×0.95 相乘（见 shell.css 的 --fs-k / --fs-ks），
     * 所以这里的 1 表示「不加额外放大」，不是「绝对 100%」。
     */
    textScale: 1 | 1.2 | 1.5;
  };
  playback: {
    /** 默认形态，不是「本次」——本次由 PlaylistImport 的局部状态管。 */
    mode: PlayMode;
    hwdec: 'auto' | 'software';
    resume: boolean;
    /** 0-100，播放页记忆。 */
    volume: number;
    /**
     * FFmpeg 本地中继：用 ffmpeg 把源端 PTS 跳变 / TS 损坏的直播流重封装成
     * 固定切片的本地 HLS 再交给 mpv（画质无损、CPU 低）。默认关。
     * 只对 http(s) 直播源生效；找不到 ffmpeg 或中继失败自动回退直连。
     */
    relay: boolean;
  };
  reader: {
    theme: ReaderTheme;
    /** 0.8 - 1.6。 */
    fontScale: number;
  };
  privacy: {
    telemetry: boolean;
    logLevel: 'error' | 'warn' | 'info' | 'debug';
  };
  /** §9.4：应用设置里的翻译后端；宿主 `translation_route` / `live_bilingual_start` 读它。 */
  translation: {
    backend: TranslationBackend;
    /** 直播双轨源语种（auto = 自动检测）；宿主 live_bilingual_start 收 from。 */
    liveFrom: LiveSourceLang;
    /** 直播双轨目标语种；宿主 live_bilingual_start 收 to。 */
    liveTo: LiveTargetLang;
  };
  /** P0-1：云端 AI 独立开关（默认 false，与 translation.backend 解耦）；关闭时全部非回环 AI 外发降级本地。 */
  ai: {
    cloudEnabled: boolean;
  };
  /**
   * 播放列表的轻量记忆（设计定稿 §3.4 #6）：最近导入的路径只留字符串，
   * 上限 5 条；旧版放在散键 `fluxhub.playlist.recent`，读到时迁移进来。
   */
  playlist: {
    recents: string[];
  };
  /**
   * 通用语音播报（技术详设 v1.0 §5.4）：统一设置深合并迁移，不新增独立库表。
   * 默认 `enabled=false` 保持既有行为不变（无新增自动播报）；`volume`（SAPI 实例音量）
   * 与 `duckPercent`（播放器压低比例）分开存储（D12）。
   */
  voice: {
    announcements: VoiceAnnouncementsSettings;
    /** R45：喊「果果」唤醒（常听一句、命中才应答）；默认关闭。 */
    wake: VoiceWakeSettings;
  };
}

/** 语音唤醒（R45）：开麦常听 + 唤醒词，两者同一分支落库。 */
export interface VoiceWakeSettings {
  enabled: boolean;
  /** 1–6 个字的唤醒词（去空白 / 标点）；默认「果果」。 */
  word: string;
}

/** 播报预设：仅严重 / 重要（默认）/ 全部。 */
export type VoiceAnnouncePreset = 'severe' | 'important' | 'all';

export interface VoiceAnnouncementsSettings {
  enabled: boolean;
  preset: VoiceAnnouncePreset;
  /** 场景开关（任务 / 播放 / 直播 / 系统）；缺省一律开启，仅显式 false 关闭。 */
  scenes: { task: boolean; playback: boolean; live: boolean; system: boolean };
  /** SAPI 音色名；`default` 用系统默认音色。 */
  voice: string;
  /** 0.5–2。 */
  rate: number;
  /** 0–100：SAPI 实例播报音量（$s.Volume），与播放器 ducking 分离。 */
  volume: number;
  /** 播报时是否压低播放器音量。 */
  duckPlayback: boolean;
  /** 播放器压低比例（10–80，默认 25）。 */
  duckPercent: number;
  /** 语音结束后的采集排空时长（50–2000ms，默认 300ms；校准 200–500）。 */
  captureDrainMs: number;
  /** 连续失败多少次进入熔断（1–10，默认 3）。 */
  maxFailuresBeforeCircuit: number;
  /** 熔断冷却秒数（5–300，默认 30）。 */
  circuitCooldownSec: number;
  /** 免打扰时段（HH:MM，24 小时制）。 */
  quietHours: { enabled: boolean; start: string; end: string };
}

export const SETTINGS_DEFAULTS: AppSettings = {
  v: 1,
  rev: 0,
  appearance: { theme: 'A', density: 'single', motion: 'system', textScale: 1 },
  playback: { mode: 'embedded', hwdec: 'auto', resume: true, volume: 100, relay: false },
  reader: { theme: 'warm', fontScale: 1 },
  privacy: { telemetry: false, logLevel: 'warn' },
  translation: { backend: 'auto', liveFrom: 'auto', liveTo: 'zh' },
  ai: { cloudEnabled: false },
  playlist: { recents: [] },
  voice: {
    announcements: {
      enabled: false,
      preset: 'important',
      scenes: { task: true, playback: true, live: true, system: true },
      voice: 'default',
      rate: 1,
      volume: 80,
      duckPlayback: true,
      duckPercent: 25,
      captureDrainMs: 300,
      maxFailuresBeforeCircuit: 3,
      circuitCooldownSec: 30,
      quietHours: { enabled: false, start: '22:00', end: '07:00' },
    },
    wake: { enabled: false, word: '果果' },
  },
};

export const SETTINGS_KEY = 'fluxhub.settings.v1';

declare global {
  interface Window {
    /**
     * 壳在加载页面**之前**注入的引导值（就是内核库里那份设置）。
     * 生产者是 `host_api::boot_settings_script()`，消费者只有下面的 `read()`。
     *
     * 为什么要它：本 store 是同步读的，而 `settings_get` 是异步的。清缓存/换壳后
     * localStorage 为空，首帧只能画默认主题、等对账回来再翻——真机 0.6s 的闪烁。
     */
    __FLUXHUB_BOOT__?: unknown;
  }
}

/**
 * 旧散键（P0-4 之前的落点）。名字冻结：迁移要读它们，读不到就当没存过。
 * 只读不写——`migrateLegacy` 之后所有写入都走 `SETTINGS_KEY`。
 */
const LEGACY_KEYS = {
  theme: 'fluxhub.theme',
  density: 'fluxhub.density',
  mode: 'fluxhub.player.mode',
  readerTheme: 'fluxhub.reader.theme',
} as const;

/** 旧版播放列表「最近导入」散键：只读不写，迁进 settings.v1 的 playlist.recents。 */
const LEGACY_PLAYLIST_RECENTS = 'fluxhub.playlist.recent';

function cleanRecents(raw: unknown): string[] {
  if (!Array.isArray(raw)) return [];
  const out: string[] = [];
  for (const item of raw) {
    if (typeof item !== 'string') continue;
    const p = item.trim();
    if (!p || out.includes(p)) continue;
    // 隐藏目录（含测试临时目录）不是用户想回看的导入：读回/迁移时一并剔除。
    if (isHiddenRecentPath(p)) continue;
    out.push(p);
    if (out.length >= 5) break;
  }
  return out;
}

export type DeepPartial<T> = {
  [K in keyof T]?: T[K] extends object ? DeepPartial<T[K]> : T[K];
};

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

/**
 * 本次启动的第一帧设置是从哪来的。
 *
 * 只读诊断：`read()` 在模块初始化时跑一次，记下它走了哪条分支。没有这个的话，
 * 「清缓存后闪一下」这类退化只能靠肉眼盯帧，看不出是壳没注入、还是注入被盖掉。
 */
export type SettingsOrigin = 'local' | 'legacy' | 'boot' | 'defaults';
let origin: SettingsOrigin = 'defaults';

export function settingsOrigin(): SettingsOrigin {
  return origin;
}

/** 壳有没有把库里的设置注进来（`host_api::boot_settings_script()`）。 */
export function bootInjected(): boolean {
  const boot = typeof window !== 'undefined' ? window.__FLUXHUB_BOOT__ : undefined;
  return isPlainObject(boot) && boot.v === 1;
}

/** 深合并：只合并已知分支，`saved` 里多出来的未知键保留（前向兼容）。 */
function merge<T>(base: T, patch: unknown): T {
  if (!isPlainObject(patch)) return base;
  if (!isPlainObject(base)) return patch as T;
  const out: Record<string, unknown> = { ...base };
  for (const [k, v] of Object.entries(patch)) {
    const cur = (base as Record<string, unknown>)[k];
    out[k] = isPlainObject(v) && isPlainObject(cur) ? merge(cur, v) : v;
  }
  return out as T;
}

/** 枚举兜底。`number` 也收：字号三档是 1 / 1.2 / 1.5，用字符串存会多一层转换。 */
function pick<T extends string | number>(raw: unknown, allowed: readonly T[], fallback: T): T {
  return allowed.includes(raw as T) ? (raw as T) : fallback;
}

function clamp(raw: unknown, min: number, max: number, fallback: number): number {
  const n = typeof raw === 'number' && Number.isFinite(raw) ? raw : fallback;
  return Math.min(max, Math.max(min, n));
}

/** HH:MM（24 小时制）校验：写脏回默认，避免免打扰时段出现 25:99。 */
function cleanClock(raw: unknown, fallback: string): string {
  const m = /^([01]\d|2[0-3]):([0-5]\d)$/.exec(typeof raw === 'string' ? raw.trim() : '');
  return m ? `${m[1]}:${m[2]}` : fallback;
}

/**
 * 语音播报分支校验（§5.4）：旧设置没有 `voice` 分支时由深合并补默认值，
 * 因此无需 bump `v`；单个坏字段回默认而不是整份作废。
 */
function sanitizeVoiceAnnouncements(raw: unknown): VoiceAnnouncementsSettings {
  const d = SETTINGS_DEFAULTS.voice.announcements;
  const a = isPlainObject(raw) ? raw : {};
  const scenes = isPlainObject(a.scenes) ? a.scenes : {};
  const quiet = isPlainObject(a.quietHours) ? a.quietHours : {};
  const voiceRaw = typeof a.voice === 'string' ? a.voice.trim() : '';
  return {
    enabled: a.enabled === true,
    preset: pick(a.preset, ['severe', 'important', 'all'] as const, d.preset),
    scenes: {
      task: scenes.task !== false,
      playback: scenes.playback !== false,
      live: scenes.live !== false,
      system: scenes.system !== false,
    },
    voice: voiceRaw || d.voice,
    rate: Math.round(clamp(a.rate, 0.5, 2, d.rate) * 100) / 100,
    volume: Math.round(clamp(a.volume, 0, 100, d.volume)),
    duckPlayback: a.duckPlayback !== false,
    duckPercent: Math.round(clamp(a.duckPercent, 10, 80, d.duckPercent)),
    captureDrainMs: Math.round(clamp(a.captureDrainMs, 50, 2000, d.captureDrainMs)),
    maxFailuresBeforeCircuit: Math.round(
      clamp(a.maxFailuresBeforeCircuit, 1, 10, d.maxFailuresBeforeCircuit),
    ),
    circuitCooldownSec: Math.round(clamp(a.circuitCooldownSec, 5, 300, d.circuitCooldownSec)),
    quietHours: {
      enabled: quiet.enabled === true,
      start: cleanClock(quiet.start, d.quietHours.start),
      end: cleanClock(quiet.end, d.quietHours.end),
    },
  };
}

/**
 * 语音唤醒（R45）：默认关闭（常听会一直占着麦克风）。
 * 唤醒词只留字面字符（去空白 / 标点），1–6 字；写脏或写空回默认「果果」。
 */
function sanitizeVoiceWake(raw: unknown): VoiceWakeSettings {
  const d = SETTINGS_DEFAULTS.voice.wake;
  const a = isPlainObject(raw) ? raw : {};
  const stripped =
    typeof a.word === 'string'
      ? a.word.replace(/[\s,，.。!！?？、;；:：'"“”‘’「」『』（）()《》…～~·—-]/g, '')
      : '';
  const word = Array.from(stripped).slice(0, 6).join('');
  return { enabled: a.enabled === true, word: word || d.word };
}

/**
 * 坏值回默认，而不是整份作废。
 *
 * 为什么要逐字段校验：设置是「用户会手改、插件会写、旧版本会留」的数据，
 * 一个字段被写脏（`theme: "D"`）不该让整个外观回出厂设置。抛错更糟——
 * 用户会看到应用起不来，却不知道为什么。
 */
function sanitize(raw: unknown): AppSettings {
  const merged = merge(SETTINGS_DEFAULTS, raw);
  // `...merged` 是必须的：未知字段（未来版本写的、插件写的）要原样留住。
  // 早先这里是「新建一个干净对象」，结果每读一次就把未知键抹一次——
  // 装了新版、回退旧版，再升级回去时用户在新版里设的东西全没了。
  return {
    ...merged,
    v: 1,
    // 时间戳被写脏（字符串、负数、NaN）就回 0：那代表「谁也不知道多新」，
    // 交给 L1 同步按「本地优先」处理，而不是让一次坏值永久赢过对端。
    rev:
      typeof merged.rev === 'number' && Number.isFinite(merged.rev) && merged.rev > 0
        ? Math.floor(merged.rev)
        : 0,
    appearance: {
      ...merged.appearance,
      theme: pick(merged.appearance.theme, ['A', 'B', 'C'] as const, 'A'),
      density: pick(merged.appearance.density, ['single', 'compact'] as const, 'single'),
      motion: pick(merged.appearance.motion, ['system', 'reduce'] as const, 'system'),
      // 只认三档：手改出来的 1.13 会让「字号」控件没有选中态，也让排版无法预期。
      textScale: pick(merged.appearance.textScale, [1, 1.2, 1.5] as const, 1),
    },
    playback: {
      ...merged.playback,
      mode: pick(merged.playback.mode, ['embedded', 'external'] as const, 'embedded'),
      hwdec: pick(merged.playback.hwdec, ['auto', 'software'] as const, 'auto'),
      resume: merged.playback.resume === true,
      volume: clamp(merged.playback.volume, 0, 100, 100),
      relay: merged.playback.relay === true,
    },
    reader: {
      ...merged.reader,
      theme: pick(merged.reader.theme, ['warm', 'night'] as const, 'warm'),
      fontScale: clamp(merged.reader.fontScale, 0.8, 1.6, 1),
    },
    privacy: {
      ...merged.privacy,
      telemetry: merged.privacy.telemetry === true,
      logLevel: pick(merged.privacy.logLevel, ['error', 'warn', 'info', 'debug'] as const, 'warn'),
    },
    translation: {
      ...merged.translation,
      backend: pick(merged.translation.backend, ['auto', 'local', 'online'] as const, 'auto'),
      liveFrom: pick(merged.translation.liveFrom, LIVE_SOURCE_LANGS, 'auto'),
      liveTo: pick(merged.translation.liveTo, LIVE_TARGET_LANGS, 'zh'),
    },
    ai: {
      ...merged.ai,
      cloudEnabled: merged.ai.cloudEnabled === true,
    },
    playlist: {
      ...merged.playlist,
      recents: cleanRecents(merged.playlist.recents),
    },
    voice: {
      // 未知键保留（前向兼容），只收敛已知的 announcements / wake 分支。
      ...(isPlainObject(merged.voice) ? merged.voice : {}),
      announcements: sanitizeVoiceAnnouncements(
        isPlainObject(merged.voice) ? merged.voice.announcements : undefined,
      ),
      wake: sanitizeVoiceWake(isPlainObject(merged.voice) ? merged.voice.wake : undefined),
    },
  };
}

function safeParse(raw: string | null): unknown {
  if (!raw) return null;
  try { return JSON.parse(raw); } catch { return null; }
}

/**
 * 把 5 个旧散键搬进新键。**不删旧键**：回滚到上一版二进制时用户的主题还在，
 * 不会突然全变成 A。旧键从此不再被读，一个版本周期后可以删。
 */
function migrateLegacy(): AppSettings | null {
  try {
    const has =
      localStorage.getItem(LEGACY_KEYS.theme) !== null ||
      localStorage.getItem(LEGACY_KEYS.density) !== null ||
      localStorage.getItem(LEGACY_KEYS.mode) !== null ||
      localStorage.getItem(LEGACY_KEYS.readerTheme) !== null ||
      localStorage.getItem(LEGACY_PLAYLIST_RECENTS) !== null;
    if (!has) return null;
    return sanitize({
      appearance: {
        theme: localStorage.getItem(LEGACY_KEYS.theme) ?? undefined,
        density: localStorage.getItem(LEGACY_KEYS.density) ?? undefined,
      },
      playback: { mode: localStorage.getItem(LEGACY_KEYS.mode) ?? undefined },
      reader: { theme: localStorage.getItem(LEGACY_KEYS.readerTheme) ?? undefined },
      playlist: { recents: cleanRecents(safeParse(localStorage.getItem(LEGACY_PLAYLIST_RECENTS))) },
    });
  } catch {
    return null;
  }
}

/**
 * 深链（`#theme=B` / `#density=compact` / `#textScale=1.5`）只影响**本次启动的首帧**，不落盘。
 *
 * 它本来就是给真机对照截图用的临时开关；一旦落盘，QA 的一次 `#theme=C`
 * 就会变成用户的永久设置，下次启动还以为自己选过浅色。
 * 只在「什么都没存过」时生效，避免盖掉用户自己的选择。
 */
function hashSeed(base: AppSettings): AppSettings {
  try {
    const p = new URLSearchParams(location.hash.slice(1));
    const theme = p.get('theme');
    const density = p.get('density');
    // 字号深链收 `1.5` 而不是 `150`：和 store 里的单位一致，少一层换算。
    const scaleRaw = p.get('textScale');
    const textScale = scaleRaw === null ? undefined : Number(scaleRaw);
    if (!theme && !density && textScale === undefined) return base;
    return sanitize({
      ...base,
      appearance: {
        ...base.appearance,
        ...(theme ? { theme } : {}),
        ...(density ? { density } : {}),
        ...(textScale === undefined || Number.isNaN(textScale) ? {} : { textScale }),
      },
    });
  } catch {
    return base;
  }
}

function read(): AppSettings {
  try {
    const raw = localStorage.getItem(SETTINGS_KEY);
    if (raw) {
      const parsed: unknown = JSON.parse(raw);
      // v 不匹配 → 交给迁移；迁移拿不到东西就回默认，绝不把坏 JSON 往下传。
      if (isPlainObject(parsed) && parsed.v === 1) {
        origin = 'local';
        const loaded = sanitize(parsed);
        // 老版本把「最近导入」写在散键里：已落成 v1 的机器上补一次迁移
        // （只补空位，不覆盖新键里用户已有的列表）。
        if (!isPlainObject((parsed as Record<string, unknown>).playlist) && loaded.playlist.recents.length === 0) {
          const legacy = cleanRecents(safeParse(localStorage.getItem(LEGACY_PLAYLIST_RECENTS)));
          if (legacy.length > 0) {
            loaded.playlist.recents = legacy;
            try { localStorage.setItem(SETTINGS_KEY, JSON.stringify(loaded)); } catch { /* 下次再试 */ }
          }
        }
        return loaded;
      }
    }
    const migrated = migrateLegacy();
    if (migrated) {
      // 迁移结果立刻落成 v1：下次启动不再走迁移分支。
      localStorage.setItem(SETTINGS_KEY, JSON.stringify(migrated));
      origin = 'legacy';
      return migrated;
    }
    // 壳注入的引导值（库里的那份）。只有 localStorage 为空时才用——它可能比
    // 本机的 localStorage 旧，真有差异时 `settingsSync` 的对账会按 rev 判。
    const boot = typeof window !== 'undefined' ? window.__FLUXHUB_BOOT__ : undefined;
    if (isPlainObject(boot) && boot.v === 1) {
      const seeded = sanitize(boot);
      // 顺手写回本地：下次启动走快路径，不必再靠注入。
      localStorage.setItem(SETTINGS_KEY, JSON.stringify(seeded));
      origin = 'boot';
      return seeded;
    }
    origin = 'defaults';
    return hashSeed(sanitize(null));
  } catch {
    /* 隐私模式 / 坏 JSON / 无 localStorage：一律回默认，不影响启动 */
  }
  return sanitize(null);
}

function persist(next: AppSettings): void {
  try {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify(next));
  } catch {
    /* 落盘失败不阻塞使用，与 setTheme 早先的行为一致 */
  }
}

/** 对外只读订阅用的 store。写入请调 `setSettings`，不要 `settings.set`。 */
export const settings = writable<AppSettings>(read());

/** 落盘 + 广播。所有写入路径的唯一出口，免得出现「写了一半」的中间态。 */
function commit(next: AppSettings): AppSettings {
  persist(next);
  settings.set(next);
  return next;
}

/**
 * 唯一用户写入点：深合并 → 校验 → 打时间戳 → 落盘 → 广播。
 *
 * 返回合并后的整份设置，方便调用方需要时直接用（多数场景不需要）。
 */
export function setSettings(patch: DeepPartial<AppSettings>): AppSettings {
  const merged = sanitize(merge(get(settings), patch));
  // rev 只在「用户真的改了东西」时前进；`adoptSettings` 不走这里，
  // 否则从库里读回自己刚写的值会把时间戳一路推高，谁都判不出谁更新。
  return commit({ ...merged, rev: Date.now() });
}

/**
 * 整份替换，**保留来源的 rev**。只给 L1 同步层用（从内核库取回时）。
 *
 * 为什么不复用 `setSettings`：那会重打时间戳，于是「最后启动的壳」会
 * 盖掉「最后修改的壳」——用户在多壳之间来回切一次，改动就白丢了。
 */
export function adoptSettings(next: AppSettings): AppSettings {
  return commit(sanitize(next));
}

/** 当前值快照。等价于 `get(settings)`，给不想引入 svelte/store 的调用方用。 */
export function getSettings(): AppSettings {
  return get(settings);
}

/**
 * `applyStoredAppearance` 的落点：任何写入路径（设置页、深链、迁移）都过这里，
 * 所以「改设置」与「改 DOM 属性」不会分裂成两套。
 */
export function applyAppearanceTo(root: HTMLElement = document.documentElement): void {
  const s = get(settings);
  root.dataset.theme = s.appearance.theme;
  root.dataset.density = s.appearance.density;
  root.dataset.motion = s.appearance.motion;
  // 字号整体放大走 CSS 变量（shell.css §1.5）：只挂档位属性，
  // 具体 px 由 --fs-N 令牌乘出来，组件里不出现任何一处「放大后要改的字号」。
  root.dataset.textScale = String(Math.round(s.appearance.textScale * 100));
}
