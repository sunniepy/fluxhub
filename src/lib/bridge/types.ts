export type Platform = 'linux-webkit' | 'linux-qt' | 'windows-tauri' | 'browser';

export interface HoleRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface HitRegion {
  id: string;
  rect: HoleRect;
  passthrough: boolean;
}

export interface HitRegionsResult {
  ok: boolean;
  accepted?: number;
  applied?: boolean;
  input_capture?: 'webview' | 'window-region' | 'input-shape' | string;
  error?: string;
}

export interface HostOpResult {
  ok: boolean;
  error?: string;
}

export interface HostCommand {
  id: string;
  name: string;
  args?: Record<string, unknown>;
}

export interface HostResponse {
  id: string;
  ok: boolean;
  result?: unknown;
  error?: string;
}

export interface NativeEvent {
  topic: string;
  payload: Record<string, unknown>;
  /** 壳侧唯一代次（批 2.5 / D1）；旧代次的在途事件由前端直接丢弃。 */
  gen?: number;
}

/** 插件自己声明的配置字段（manifest 的 config_schema，宿主只按 type 渲染控件）。 */
export interface ConfigField {
  type: 'string' | 'number' | 'boolean' | 'enum' | 'array';
  title?: string;
  description?: string;
  default?: unknown;
  enum?: string[];
  minimum?: number;
  maximum?: number;
}

export interface ConfigSchema {
  properties: Record<string, ConfigField>;
  required?: string[];
}

export interface PluginMeta {
  id: string;
  name: string;
  version: string;
  category: string;
  enabled: boolean;
  /** 是否贡献 play_engine seam（宿主按 manifest 判定）。设置页据此加播放驱动标记、
   *  停用前预警——结构性判断，不硬编码具体 id。 */
  playDriver?: boolean;
  /** null = 插件没声明配置，设置页不画「配置」按钮。 */
  configSchema?: ConfigSchema | null;
  /** 清单事实（plugin_scan_all 下发）：本机未上架的内置插件也带索引元数据。 */
  permissions?: string[];
  trust?: string;
  dependsOn?: string[];
  conflictsWith?: string[];
  /** 卸载影响面（plugin_scan_all 下发）：该插件贡献的插槽名与能力缝名。 */
  slots?: string[];
  seams?: string[];
  /** 来源：builtin = 随宿主发行；sideload = 从 .fxp 安装（app.plugins/installed 有记录）。 */
  origin?: 'builtin' | 'sideload' | string;
  /** 仅侧载有：已装 .fxp 的真实摘要与体积（builtin 为 null）。 */
  sha256?: string | null;
  size?: number | null;
}

export interface HostBridge {
  readonly platform: Platform;
  ready(): Promise<{ version: string; platform: Platform }>;
  onHoleRect(callback: (rect: HoleRect) => void): () => void;
  setHitRegions(regions: HitRegion[]): Promise<HitRegionsResult>;
  sendCommand<T = unknown>(name: string, args?: Record<string, unknown>): Promise<T>;
  onNativeEvent(callback: (event: NativeEvent) => void): () => void;
  /** Windows 壳专用：订阅建立后触发一次真实后端事件，用于验证事件桥是否接通。 */
  probeNativeEvents?(): Promise<void>;
  /** 打开原生右键菜单；目前仅 Windows 播放器实现 `kind: 'player'`。 */
  nativeMenu(kind: string): Promise<HostOpResult>;
  /** 选字幕轨道（mpv 字幕 track id；0 = 关闭字幕）。 */
  setSubtitle(index: number): Promise<HostOpResult>;
}
