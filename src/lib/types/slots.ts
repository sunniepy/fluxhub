//! 插槽契约（前端侧唯一来源）。
//!
//! 与 `src-tauri/src/kernel/slots.rs` 逐字对应：`SLOT_WHITELIST` 的顺序也必须一致，
//! 否则 `just check` / 契约门禁做逐行 diff 时会报「两端白名单不同步」。
//! 新增 Slot 先改内核，再改这里，最后同步 `host_api::slots_resolve`。

/** §4.9 插槽白名单：内核 10 类基础 + AI 六类 + 设备/动作/控制条/阅读。 */
export const SLOT_WHITELIST = [
  // 基础能力缝
  'play_engine',
  'source_provider',
  'storage_provider',
  'input_provider',
  'theme',
  'view',
  'seam:subtitle',
  'translate_provider',
  'tts_provider',
  'epg_provider',
  'download_provider',
  'book_source_provider',
  'book_renderer',
  // UI 注入类
  'control_action',
  'device',
  'action',
  // AI 六类（§8.3 插件化）
  'asr_provider',
  'ai_summary_provider',
  'ai_vocab_provider',
  'intent_provider',
] as const;

export type SlotName = (typeof SLOT_WHITELIST)[number];

/** 单占槽：只取仲裁首位（与内核 `SINGLE_OCCUPY` 一致——`view` **不**在其中，
 *  多个视图贡献可以并存，由前端按需切换）。
 *
 *  注意 `skeleton_panel`：内核 `slots.rs` 的 `SINGLE_OCCUPY` 里有它，但 `SLOT_WHITELIST`
 *  里没有——也就是说它目前是个「只能被仲裁、无法被合法声明」的槽。这是内核侧的既有
 *  不一致（不在本轮范围内），所以这里用 `string` 而不是 `SlotName`，避免把错误固化进类型。 */
export const SINGLE_OCCUPY: readonly string[] = ['theme', 'skeleton_panel', 'device'];

export function isKnownSlot(name: string): name is SlotName {
  return (SLOT_WHITELIST as readonly string[]).includes(name);
}

/** §4.9.1 插槽上下文：断点 / 输入模式 / 平台 / 洞矩形。 */
export interface SlotContext {
  breakpoint?: 'sm' | 'md' | 'lg' | 'xl';
  inputMode?: 'remote' | 'airmouse' | 'windows' | 'all';
  platform?: string;
  /** 视频洞矩形 `[x, y, w, h]`：UI 注入类据此避让视频区。 */
  holeRect?: [number, number, number, number];
}

/** 仲裁后的一条贡献（与内核 `ResolvedSlot` 字段一一对应）。 */
export interface ResolvedSlot {
  slot: string;
  key: string;
  plugin_id: string;
  /** 前端组件 id；为 null 表示「只声明了能力、没有 UI」。 */
  component: string | null;
  payload: Record<string, unknown> | null;
  priority: number;
  /** 用户置顶（`user_pin > 0`）：恒排首位。 */
  pinned: boolean;
}

export interface SlotResolution {
  slot: string;
  items: ResolvedSlot[];
  /** `control_action` 第 6 条起；其余 slot 恒为空数组。 */
  overflow: ResolvedSlot[];
}
