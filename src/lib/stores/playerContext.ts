/**
 * 播放上下文（运行时状态，**不**进 manifest）。
 *
 * manifest 描述「装配」：哪个插件贡献了播放页、控制条上有哪些动作、排第几。
 * 这里描述「此刻在播什么」：标题、地址、关播后回哪 —— 这些每次都不同，属于状态。
 *
 * 分开的直接好处：播放页组件可以由插槽拉起（不需要宿主传 props），
 * 而宿主仍然只在一个地方写上下文，不必让每条渲染路径各传一遍。
 */
import { writable } from 'svelte/store';

export interface RelayHint {
  /** 本次播放会话是否请求了中继（起播时开关开启且地址为 http(s)，会话级）。 */
  requested: boolean;
  /** 宿主事实：此刻是否真有中继会话存活。 */
  active: boolean;
  /** 仅 `player:opened` 提供：本机是否找到 FFmpeg（未请求/已生效时为 undefined）。 */
  ffmpeg?: boolean;
  /** 请求了但未生效时宿主回传的失败类别：`no_ffmpeg` / `dir_failed` / `spawn_failed` / `timeout`。 */
  error?: string;
}

/** 本次播放是否应进观看记录（vod 设计 §3.4 X1′）：由起播方显式声明，`PlayerView` 只认 `'vod'`。 */
export type WatchKind = 'vod' | 'none' | 'unknown';

export interface PlayerContext {
  title: string;
  url: string;
  /** 关播回调：由打开播放页的一方决定（通常是回到进来前的视图）。 */
  onClose: (() => void) | null;
  /** 中继事实来自宿主 `player:opened` / `player:track` 事件，前端不猜。 */
  relay?: RelayHint;
  /** 续播起播位（毫秒，0/缺省 = 从头）；起播方在 `play_open` 前写入，切集/切源复位 0。 */
  startMs?: number;
  /** 观看记录声明（X1′）：缺省不猜（等同不写）；直播 `'none'`、点播 `'vod'`、判不出 `'unknown'`。 */
  watch?: WatchKind;
  /**
   * 起播条目的上游类型（v2.19：中枢出口的 `fluxhub-kind` / catalog 的 `hint_kind`，经内核
   * `SourceKind` 落成 `'live'` / `'vod'` / `'book'` / `'file'`）。
   *
   * 只用于「这条是不是直播」的判定：`'vod'` 会把播放语义与观看记录一起拉成点播。
   * 其余取值不改变既有按地址判定的结果——`'live'` 也不会推翻扩展名判断（见 `kindDeclaresVod`）。
   * 起播方拿不到类型时不写，判别方式与升级前一致。
   */
  kind?: string;
  /**
   * 本次起播试了几条线路（R83，来自 `channelSwitch` 的 `TuneOutcome.tried`）。
   * `1` = 第一条就成功；`>1` = 前面几条起播失败、自动换到了第 N 条。
   *
   * 只用于「让用户看得见发生了什么」：调台横幅据此显示「备线 2/3」。
   * 它不参与任何判定，也不写回清单——失败自动切换只影响选路，不影响清单。
   */
  lineTried?: number;
  /** 该频道一共几条线路（同一时刻与 `lineTried` 一起写，横幅要显示分母）。 */
  lineTotal?: number;
  /* 以下为 P2 点播源（vodhub）经上下文带入的归属字段，P1b 仅透传、缺省不写（宿主落 `unknown`/null）。 */
  source?: string;
  sourceId?: string;
  seriesId?: string;
  episodeId?: string;
  episodeLabel?: string;
}

const initial: PlayerContext = {
  title: 'FluxHub 播放',
  url: '',
  onClose: null,
  relay: undefined,
  startMs: undefined,
  watch: undefined,
};

export const playerContext = writable<PlayerContext>(initial);

export function setPlayerContext(ctx: Partial<PlayerContext>): void {
  playerContext.update((prev) => ({ ...prev, ...ctx }));
}

export function clearPlayerContext(): void {
  playerContext.set(initial);
}
