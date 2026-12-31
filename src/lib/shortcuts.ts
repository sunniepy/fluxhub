/**
 * 全栈快捷键真值表。
 *
 * 为什么单独一份：主窗按键处理（App.svelte）、左栏 tooltip、快捷键面板、
 * 契约探针四处都要知道「哪个视图是 Ctrl+几」。写三遍迟早对不上；这里按
 * 左栏 NAV 顺序给每一屏一个稳定编号——前 9 个走 Ctrl+1…9，后 4 个走
 * Ctrl+Shift+1…4（设置另有 Ctrl+, 习惯键）。
 *
 * 桌宠的 Ctrl+Alt 字母键由 pet-shell 的 RegisterHotKey 在系统层注册，
 * 这里只收一份展示用清单（快捷键面板与设置页共用同一口径）。
 */
export type ViewId =
  | 'chrono' | 'playlist' | 'vod' | 'flux' | 'market' | 'epg'
  | 'source' | 'subtitle' | 'reader' | 'memory' | 'theme' | 'settings' | 'debug';

/** 与 App.svelte 的 NAV 同序（探针会核对两者一致）。 */
export const SHORTCUT_VIEWS: ViewId[] = [
  'chrono', 'playlist', 'vod', 'flux', 'market', 'epg',
  'source', 'subtitle', 'reader', 'memory', 'theme', 'settings', 'debug',
];

/** 主数字行（Ctrl+1…9）放前 9 个视图；其余（系统组）落到 Ctrl+Shift+1…4。 */
const PRIMARY_SLOTS = 9;

export function viewShortcut(id: ViewId): string {
  const i = SHORTCUT_VIEWS.indexOf(id);
  if (i < 0) return '';
  return i < PRIMARY_SLOTS ? `Ctrl+${i + 1}` : `Ctrl+Shift+${i - PRIMARY_SLOTS + 1}`;
}

/**
 * 把一次按键映射到视图：用 `event.code`（Digit1…Digit9）而不是 `event.key`——
 * 按住 Shift 时 key 会变成 `!` `@` `#`，中文输入法下更不可靠；code 永远是物理键位。
 */
export function matchViewShortcut(e: KeyboardEvent): ViewId | null {
  if (!(e.ctrlKey || e.metaKey) || e.altKey) return null;
  const m = /^Digit([1-9])$/.exec(e.code || '');
  if (!m) return null;
  const n = Number(m[1]) - 1;
  const idx = e.shiftKey ? PRIMARY_SLOTS + n : n;
  return SHORTCUT_VIEWS[idx] ?? null;
}

/**
 * 全局快捷键（主窗口内生效；面板按此顺序展示）。
 *
 * 分三组：导航 → 外观 → 面板。`[` / `]` 与 Alt+← / Alt+Home 走的是和遥控同一套
 * 视图栈与逐层出口（R36），外观三键只经 `setSettings` 写（R37），不在按键层碰 DOM。
 * F6 / Shift+F6 是焦点分组跳转（R38）：按 DOM 顺序在分组之间循环、首尾绕回；
 * 组内不另设键——Tab / Shift+Tab 是原生线性移动，←↑↓→ 是本仓库的空间导航（遥控同一条路径）。
 * 分组优先取 `[data-focus-group]`，没打标记的视图按"视图根顶层块"兜底。
 * 刻意避开 WebView2 自带加速键（Ctrl+ +/- / Ctrl+0 缩放、F5 / Ctrl+R 刷新、Ctrl+F 查找）——
 * 那些页面拦不住，抢同一组键只会出现「按一下缩两次」。
 */
export const GLOBAL_SHORTCUTS: { keys: string; label: string }[] = [
  { keys: 'Ctrl+1 … 9', label: '切换前 9 个视图（时间轴 → 阅读器）' },
  { keys: 'Ctrl+Shift+1 … 4', label: '切换 状态记忆 / 主题 / 设置 / 调试壳' },
  { keys: '[ / ]', label: '上一个 / 下一个视图（按左栏顺序循环）' },
  { keys: 'Alt+←', label: '返回上一层（浮层 → 抽屉 → 视图栈）' },
  { keys: 'Alt+Home', label: '回到时间轴主页' },
  { keys: 'F6 / Shift+F6', label: '切换焦点分组（按页面顺序，首尾循环）' },
  { keys: 'Ctrl+Shift+T', label: '循环主题 A → B → C' },
  { keys: 'Ctrl+Shift+D', label: '切换密度（单档 / 紧凑）' },
  { keys: 'Ctrl+Shift+M', label: '减少动效开关' },
  { keys: 'Alt+= / Alt+-', label: '放大 / 缩小文字（100% → 120% → 150%）' },
  { keys: 'Alt+0', label: '文字缩放复位 100%' },
  { keys: 'Ctrl+K', label: '聚焦视图搜索（设置页内为搜索设置项）' },
  { keys: 'Ctrl+,', label: '打开设置' },
  { keys: '? / F1', label: '打开 / 关闭本快捷键面板' },
  { keys: 'Esc', label: '关闭浮层 / 抽屉 / 清空搜索' },
];

/** 桌宠全局快捷键（pet-shell RegisterHotKey，任意软件前台都生效）。 */
export const PET_SHORTCUTS: { keys: string; label: string }[] = [
  { keys: 'Ctrl+Alt+H', label: '隐藏 / 显示桌宠果果' },
  { keys: 'Ctrl+Alt+M', label: '显示主界面' },
  { keys: 'Ctrl+Alt+L', label: '锁定位置（点击穿透）开关' },
  { keys: 'Ctrl+Alt+V', label: '语音提示开关' },
  { keys: 'Ctrl+Alt+B', label: '气泡提示开关' },
  { keys: 'Ctrl+Alt+S', label: '切换果果大小（小 / 中 / 大）' },
  { keys: 'Ctrl+Alt+W', label: '桌面漫步开关' },
];

export const SHORTCUT_NOTE = '输入框内不触发单键提示；Ctrl / Alt 组合在搜索框内同样生效，组字中不抢键。';
