<script lang="ts">
  /**
   * 插件市场（S11 · §4.10 安装链 / O8 常用集 / §661 卡片规格）。
   *
   * 判定全部来自 `marketModel.ts`（与 Rust `shell/market.rs` 同构）：
   * 这张卡该显示「安装 / 更新 / 已装 / 不可用」由 `decide()` 算，视图不重写规则。
   * 演示索引的数据取自工作区真实清单（id / 分类 / 权限 / 版本），不是编的。
   *
   * 详情抽屉：卡片「详情 / 配置」打开右侧详情，把权限人话解释、信任与摘要、
   * 依赖/互斥逐项状态、宿主插件的配置表单（plugin_config_get/set/delete）放在一处；
   * 宿主注册表里已装载但不在索引里的插件列在网格末尾「本机已装 · 未上架」。
   */
  import {
    browse, decide, risk, KERNEL_VERSION, CATEGORIES, DANGEROUS_PERMISSIONS,
    MARKET_SIDEBAR_W, MARKET_ICON, MARKET_DANGER_BAR, MAX_PACKAGE_BYTES,
    permissionInfo, trustInfo, updateLevelLabel, UPDATE_LEVEL_LABEL,
    dependencyStates, conflictStates, runtimeLabel,
    type MarketEntry, type SortBy,
  } from '../stores/marketModel';
  import { onMount, tick } from 'svelte';
  import { get } from 'svelte/store';
  import {
    pluginStore, pluginError, pluginStateStorage, pluginConfigs, pluginConfigError,
    scanPlugins, loadPluginConfigs, setPluginEnabled, uninstallPlugin,
    readPluginConfig, savePluginConfig, clearPluginConfig,
  } from '../stores/pluginStore';
  import {
    marketQuery, rememberMarketQuery, type MarketFilter,
  } from '../stores/marketSession';
  import { globalJump, takeGlobalJump } from '../stores/globalSearch';
  import { bridge } from '../bridge';
  import { fmtBytes, readBase64 } from '../format';
  import { isTyping } from '../dom';
  import { fieldDefault } from '../pluginConfig';
  import type { PluginMeta } from '../bridge/types';

  /** 索引展示文案（摘要/标签/评分/下载量/发布者/内核门槛）。事实字段（版本/分类/权限/信任/
   *  依赖/摘要/体积）一律来自宿主：仓库条目取 `plugin_repo_list` 的 .fxp 清单，本机未上架
   *  的内置插件取 `plugin_scan_all` 的 manifest 事实；这里只补清单里没有的展示元数据。 */
  interface MarketCopy {
    summary: string;
    tags: string[];
    rating: number;
    downloads: number;
    publisher: string;
    min_kernel: string;
  }

  const INDEX_COPY: Record<string, MarketCopy> = {
    // ── 本地仓库 .fxp（13 个，与 shell/market_repo.rs::PACKAGES 一一对应） ──
    'com.acme.asr': {
      summary: '本地语音识别：优先 FunASR SenseVoice / Fun-ASR-Nano，未配置时回落 whisper-cli 或系统语音识别。',
      tags: ['内置', '语音'], rating: 4.5, downloads: 8150, publisher: 'acme', min_kernel: '0.6.0',
    },
    'com.acme.fluxdown': {
      summary: 'HLS 分片与图集下载：优先调用外部 fluxdown，缺省用 FFmpeg 无重编码封装为 MP4。',
      tags: ['内置', '下载'], rating: 4.3, downloads: 6790, publisher: 'acme', min_kernel: '0.6.0',
    },
    'com.acme.gallery-dl': {
      summary: '图站下载适配：调用本机 gallery-dl 抓取图集，路径留空则从 PATH 查找。',
      tags: ['内置', '下载'], rating: 4.1, downloads: 3420, publisher: 'acme', min_kernel: '0.6.0',
    },
    'com.acme.translate': {
      summary: '字幕逐句翻译，双语对照，本地优先 provider；失败只降级译文层，不阻塞播放。',
      tags: ['内置', '常用集'], rating: 4.8, downloads: 12840, publisher: 'acme', min_kernel: '0.6.0',
    },
    'com.acme.epg-xmltv': {
      summary: '解析 XMLTV 节目单，注入时间轴与节目网格；支持多源合并与去重。',
      tags: ['内置', '常用集'], rating: 4.6, downloads: 9310, publisher: 'acme', min_kernel: '0.6.0',
    },
    'com.acme.tts': {
      summary: '阅读器与字幕朗读，按段落切分；不可用时静默关闭朗读入口。',
      tags: ['内置', '常用集'], rating: 4.4, downloads: 7620, publisher: 'acme', min_kernel: '0.6.0',
    },
    'com.acme.subtitle-parser': {
      summary: 'SRT / ASS / VTT 统一解析与时间轴对齐，双语轨合并。',
      tags: ['内置', '常用集'], rating: 4.5, downloads: 8805, publisher: 'acme', min_kernel: '0.6.0',
    },
    'com.acme.local-file': {
      summary: '扫描本地媒体目录，生成可播放条目；支持目录监听与增量刷新。',
      tags: ['内置', '常用集'], rating: 4.3, downloads: 6180, publisher: 'acme', min_kernel: '0.6.0',
    },
    'com.acme.download-direct': {
      summary: 'HTTP 直链分段下载与断点续传，落盘后自动入库。',
      tags: ['内置', '常用集'], rating: 4.2, downloads: 5400, publisher: 'acme', min_kernel: '0.6.0',
    },
    'com.acme.xtream': {
      summary: 'XTream Codes 接口接入，频道与 VOD 分类拉取；凭据走配置不落日志。',
      tags: ['长尾源'], rating: 4.1, downloads: 4120, publisher: 'acme', min_kernel: '0.6.0',
    },
    'com.acme.libretv': {
      summary: 'LibreTV 兼容源：分类、搜索与播放地址解析，内置运行时。',
      tags: ['长尾源'], rating: 4.0, downloads: 2380, publisher: 'acme', min_kernel: '0.6.0',
    },
    'com.acme.tvbox': {
      summary: 'TVBox BoxJS 薄壳：QuickJS 脚本运行时；未签名包安装前必须二次确认。',
      tags: ['社区', '脚本'], rating: 3.8, downloads: 1640, publisher: 'community', min_kernel: '0.6.0',
    },
    'com.acme.g23pro': {
      summary: '具名设备 profile：40+ 物理键值映射与红外学习目标。',
      tags: ['设备'], rating: 4.0, downloads: 980, publisher: 'acme', min_kernel: '0.6.0',
    },
    // ── 本机未上架的内置插件（随宿主发行，不在仓库 .fxp 里） ──
    'com.fluxhub.core.mpv': {
      summary: '内核唯一播放驱动：直连 mpv 出帧与音频；硬解、字幕字号、记忆播放位置可配，停用会拒绝所有播放。',
      tags: ['内置', '核心', '常用集'], rating: 4.9, downloads: 15230, publisher: 'fluxhub', min_kernel: '0.6.0',
    },
    'com.fluxhub.core.m3u': {
      summary: 'M3U / M3U8 列表解析为频道条目：EXTINF 属性、GBK 检测、分批返回。停用后无法导入新列表，已导入的仍可播。',
      tags: ['内置', '核心', '常用集'], rating: 4.5, downloads: 10420, publisher: 'fluxhub', min_kernel: '0.6.0',
    },
    'com.fluxhub.core.storage': {
      summary: '内核存储 seam 的核心归属：配置与插件数据落到应用数据目录的本地库。',
      tags: ['内置', '核心', '常用集'], rating: 4.3, downloads: 8610, publisher: 'fluxhub', min_kernel: '0.6.0',
    },
    'com.fluxhub.core.keyboard': {
      summary: '键盘输入提供器：按键归一为动作映射（core 动作 + 播放器动作），设备级不进内核。',
      tags: ['内置', '核心', '常用集'], rating: 4.2, downloads: 7430, publisher: 'fluxhub', min_kernel: '0.6.0',
    },
    'com.fluxhub.core.theme-a': {
      summary: 'A 纯黑主题：全量核心令牌整包激活，不允许插件单独覆写，保证对比度。',
      tags: ['内置', '核心', '主题'], rating: 4.4, downloads: 6890, publisher: 'fluxhub', min_kernel: '0.6.0',
    },
    'com.fluxhub.core.list-single': {
      summary: '单列视图：焦点顺序 + 分页（page_next / page_prev），主区不重排。',
      tags: ['内置', '核心', '视图'], rating: 4.1, downloads: 5720, publisher: 'fluxhub', min_kernel: '0.6.0',
    },
  };

  /** 宿主 `plugin_repo_list` 的一条仓库记录（全部是包内清单与真实字节派生的事实）。 */
  interface RepoItem {
    id: string;
    name: string;
    version: string;
    category: string;
    runtime: string;
    permissions: string[];
    dependsOn: string[];
    conflictsWith: string[];
    trust: string;
    sha256: string;
    size: number;
    /** 'repo' = 编译期嵌入的本地仓库；'local' = FLUXHUB_LOCAL_REPO_DIR 本机目录源（未上架）。 */
    source?: 'repo' | 'local';
    path?: string;
  }

  /** 宿主 `plugin_install_inspect`（内核九步 ①–⑥）产出的安装计划。 */
  interface InstallPlan {
    ticket: string;
    id: string;
    name: string;
    version: string;
    category: string;
    runtime: string;
    permissions: string[];
    dangerousPermissions: string[];
    trust: string;
    needsSecondConfirm: boolean;
    needsUserConfirm: boolean;
    mode: 'install' | 'update';
    replaces: string | null;
    sha256: string;
    size: number;
    source: string;
    steps: string[];
  }

  /** 宿主 `plugin_install_commit`（内核九步 ⑦–⑨）的回执。 */
  interface InstallReport {
    id: string;
    name: string;
    version: string;
    trust: string;
    enabled: boolean;
    mode: 'install' | 'update';
    replaced: string | null;
    sha256: string;
    size: number;
    source: string;
    storage: string;
    path: string | null;
    problem: string | null;
  }

  /** 市场目录：由宿主本地仓库（真实 .fxp）装配，不再用演示写死的假摘要/假已装。 */
  let demo = $state<MarketEntry[]>([]);
  let repoLoading = $state(true);
  let repoErr = $state('');
  // 浏览条件随会话保留：视图切换卸载重挂载后仍停在原来的搜索/分类/排序/筛选。
  const restoredQuery = get(marketQuery);
  let cat = $state<string | null>(restoredQuery.category);
  let text = $state(restoredQuery.text);
  let sort = $state<SortBy>(restoredQuery.sort);
  let filter = $state<MarketFilter>(restoredQuery.filter);
  $effect(() => {
    rememberMarketQuery({ category: cat, text, sort, filter });
  });
  // 全局搜索跳转：重置分类/筛选并写入检索词，结果立即可见。
  $effect(() => {
    if ($globalJump?.kind === 'market') {
      const j = takeGlobalJump('market');
      if (j) {
        cat = null;
        filter = 'all';
        text = j.query;
      }
    }
  });
  let toast = $state('');
  let toastErr = $state(false);
  /** 正在 inspect/commit 的条目 id（或 'file'）：按钮变「处理中…」并防重复点击。 */
  let busy = $state('');
  /** 待二次确认的安装计划（未签名 / 危险权限 / 主版本更新）；null = 无待确认。 */
  let pending = $state<{ plan: InstallPlan; entry: MarketEntry | null } | null>(null);
  /** 两条确认条（安装 / 卸载）的容器与触发元素：开时首焦点给「取消」，关后把焦点还回去。 */
  let installConfirmEl = $state<HTMLDivElement | null>(null);
  let uninstallConfirmEl = $state<HTMLDivElement | null>(null);
  let confirmReturn: HTMLElement | null = null;
  /** 打开详情抽屉前的触发元素：关闭（× / Esc）后把焦点还回去，不落到 body。 */
  let detailReturn: HTMLElement | null = null;
  /** 待二次确认的卸载目标（只可能是侧载 .fxp；内置插件不提供卸载）。 */
  let pendingUninstall = $state<PluginMeta | null>(null);
  /** 刚卸载的插件（用于「一键重装」恢复条；规格 §578 要求卸载可恢复）。 */
  let justUninstalled = $state<{ id: string; name: string } | null>(null);
  /** 从文件安装的「本机路径」输入（文件选择框打不开时的入口）。 */
  let fxpPath = $state('');
  /** 右侧详情抽屉：选中的是索引条目还是宿主注册表条目。 */
  let selected = $state<{ kind: 'entry' | 'host'; id: string } | null>(null);
  let showMarketInfo = $state(false);
  let searchInput: HTMLInputElement | null = $state(null);
  let fileInput: HTMLInputElement | null = $state(null);
  let fxpPathEl: HTMLInputElement | null = $state(null);

  // ── 宿主插件配置表单（详情抽屉内） ─────────────────────────
  // 草稿只在抽屉打开期间存在：关掉或切卡片即丢。库里那份由 `readPluginConfig` 读，
  // 保存走 `savePluginConfig` 整份覆盖，不在这里做「合并」。
  let cfgFor = $state('');
  let cfgDraft = $state<Record<string, unknown> | null>(null);
  let cfgBusy = $state(false);
  let cfgMsg = $state('');
  let cfgErr = $state('');

  function errText(error: unknown): string {
    if (typeof error === 'string') return error;
    if (error instanceof Error) return error.message;
    return String(error);
  }

  function notify(message: string, isErr = false): void {
    toast = message;
    toastErr = isErr;
  }

  /** 仓库列表请求序号：并发刷新（挂载/安装后/重试）晚到的旧响应不许覆盖新结果。 */
  let repoSeq = 0;

  async function loadRepo(): Promise<void> {
    const seq = ++repoSeq;
    repoLoading = true;
    repoErr = '';
    try {
      const items = await bridge.sendCommand<RepoItem[]>('plugin_repo_list');
      if (seq !== repoSeq) return;
      demo = (items ?? []).map((it) => {
        const c = INDEX_COPY[it.id];
        const localSrc = it.source === 'local';
        return {
          id: it.id,
          name: it.name,
          version: it.version,
          summary: c?.summary ?? (localSrc ? `${it.name}（本机目录源 .fxp，未上架）` : `${it.name}（本地仓库 .fxp）`),
          category: it.category,
          tags: c?.tags ?? (localSrc ? [] : ['本地仓库']),
          rating: c?.rating ?? 0,
          downloads: c?.downloads ?? 0,
          publisher: c?.publisher ?? (localSrc ? '本机' : 'local'),
          min_kernel: c?.min_kernel ?? '0.6.0',
          permissions: it.permissions ?? [],
          trust: it.trust,
          sha256: it.sha256,
          size: it.size,
          depends_on: it.dependsOn ?? [],
          conflicts_with: it.conflictsWith ?? [],
          source: localSrc ? 'local' : 'repo',
          runtime: it.runtime,
        };
      });
    } catch (error) {
      if (seq !== repoSeq) return;
      repoErr = errText(error);
    } finally {
      if (seq === repoSeq) repoLoading = false;
    }
  }

  onMount(() => {
    if (get(pluginStore).length === 0) void scanPlugins();
    void loadPluginConfigs();
    void loadRepo();
  });

  let hostMap = $derived(new Map($pluginStore.map((p) => [p.id, p])));
  let installedIds = $derived([...new Set($pluginStore.map((p) => p.id))]);
  let updateCount = $derived(demo.filter((e) => decide(e, verOf(e), installedIds, KERNEL_VERSION).kind === 'update').length);
  /** 宿主已装载但不在本地索引里的插件：不能从市场装，但能开关与改配置。 */
  let localOnly = $derived($pluginStore.filter((p) => !demo.some((e) => e.id === p.id)));
  /** 本机未上架插件组装成索引条目，与仓库条目共用同一套搜索/分类/排序（browse）。 */
  let localEntries = $derived(localOnly.map(localEntryOf));
  /** 本机目录源（FLUXHUB_LOCAL_REPO_DIR）列进来的侧载包：与仓库条目共用卡片/九步安装，但不计入「上架」。 */
  let localSrcCount = $derived(demo.filter((e) => e.source === 'local').length);
  let repoCount = $derived(demo.length - localSrcCount);
  /** 未上架来源拆分：侧载 .fxp（app.plugins/installed 有记录）vs 随宿主发行。 */
  let localSideload = $derived(localOnly.filter((p) => p.origin === 'sideload').length);
  let localBuiltin = $derived(localOnly.length - localSideload);
  /** 「本机已装 · 未上架」的命中列表：跟随搜索词、分类侧栏与排序；「仅可更新」不列未上架插件。 */
  let localList = $derived(
    filter === 'updates' ? [] : browse(localEntries, { category: cat, text, sort }),
  );
  let selEntry = $derived(
    selected?.kind === 'entry' ? (demo.find((e) => e.id === selected!.id) ?? null) : null,
  );
  let selHost = $derived(
    selected?.kind === 'host' ? ($pluginStore.find((p) => p.id === selected!.id) ?? null) : null,
  );

  let list = $derived.by(() => {
    const base = browse(demo, { category: cat, text, sort });
    if (filter === 'all') return base;
    if (filter === 'installed') return base.filter((e) => verOf(e) !== null);
    return base.filter((e) => actionOf(e).kind === 'update');
  });

  /** 已装版本：只认宿主注册表（plugin_scan_all）——安装/更新落库后重启仍在。 */
  function verOf(e: MarketEntry): string | null {
    return hostMap.get(e.id)?.version ?? null;
  }

  function switchOn(e: MarketEntry): boolean {
    return hostMap.get(e.id)?.enabled ?? false;
  }

  /** 分类计数一次遍历算好：侧栏每次渲染要问 11 个键，不再各扫一遍合并数组。 */
  let categoryCounts = $derived.by(() => {
    const all = [...demo, ...localEntries];
    const counts = new Map<string, number>();
    for (const e of all) counts.set(e.category, (counts.get(e.category) ?? 0) + 1);
    return counts;
  });

  function countOf(key: string | null): number {
    return key === null ? demo.length + localEntries.length : (categoryCounts.get(key) ?? 0);
  }

  /** 空态「清空筛选」：搜索词/分类/筛选一起清，保留排序偏好。 */
  function resetFilters(): void {
    cat = null;
    text = '';
    filter = 'all';
  }

  /** 分类键归一：索引与本地索引用 snake_case，宿主 plugin_scan_all 回的是 PascalCase（PlayEngine）。 */
  function snakeOf(key: string): string {
    return key.replace(/([a-z0-9])([A-Z])/g, '$1_$2').toLowerCase();
  }

  /** 分类标签：两种写法（snake_case / PascalCase）都认。 */
  function labelOf(key: string): string {
    const snake = snakeOf(key);
    return CATEGORIES.find((c) => c.key === key || c.key === snake)?.label ?? key;
  }

  /** 本机未上架插件的索引元数据：版本/分类/权限/信任/依赖取宿主 manifest 事实
   *  （plugin_scan_all），展示元数据按 id 查 INDEX_COPY；随宿主发行没有 .fxp 包，摘要/体积留空。 */
  function localEntryOf(p: PluginMeta): MarketEntry {
    const c = INDEX_COPY[p.id];
    const sideload = p.origin === 'sideload';
    return {
      id: p.id,
      name: p.name,
      version: p.version,
      summary: c?.summary ?? (sideload
        ? '从本机安装的插件，暂无简介。'
        : '随应用安装的插件，暂无简介。'),
      category: snakeOf(p.category),
      tags: c?.tags ?? (sideload ? ['侧载'] : ['内置']),
      rating: c?.rating ?? 0,
      downloads: c?.downloads ?? 0,
      publisher: c?.publisher ?? '本机',
      min_kernel: c?.min_kernel ?? '0.6.0',
      permissions: p.permissions ?? [],
      trust: p.trust ?? 'official',
      // 侧载 .fxp 的已装记录带真实摘要/体积（plugin_scan_all 下发）；内置插件为 null → 无包。
      sha256: p.sha256 ?? '',
      size: p.size ?? 0,
      depends_on: p.dependsOn ?? [],
      conflicts_with: p.conflictsWith ?? [],
    };
  }

  /** 侧载 .fxp 的信任说明：不在仓库索引里，没有索引摘要可对——完整性以已装记录
   *  （plugin_install_commit 写入的真实包 sha256/体积）为准，不套用仓库条目的说法。 */
  function sideloadTrustText(trust: string): string {
    if (trust === 'official') {
      return '包内清单声明 trust_level=official；由于是侧载 .fxp（未上架本地仓库），完整性以已装记录里的真实包摘要为准。';
    }
    if (trust === 'signed') {
      return '包内签名在安装链里校验过；侧载 .fxp 不在本地仓库索引里，完整性以已装记录里的真实包摘要为准。';
    }
    return `${trustInfo(trust).desc} 侧载 .fxp 未上架本地仓库，摘要以已装记录为准。`;
  }

  /** 本机目录源条目的信任说明：未上架本地仓库，摘要取目录内真实包字节（列表时现算），
   *  验签仍在内核九步 ⑤ 的 inspect 里做——不套用「索引锁定摘要」的口径。 */
  function localSourceTrustText(trust: string): string {
    if (trust === 'official') {
      return '包内清单声明 trust_level=official；本机目录源（FLUXHUB_LOCAL_REPO_DIR）未上架本地仓库，摘要取目录内真实包字节，验签仍在九步预检里做。';
    }
    if (trust === 'signed') {
      return '包内签名在九步预检里校验；本机目录源未上架本地仓库，摘要取目录内真实包字节（列表时现算）。';
    }
    return `${trustInfo(trust).desc} 本机目录源未上架本地仓库，摘要取目录内真实包字节。`;
  }

  function hasSchema(p: PluginMeta | undefined | null): p is PluginMeta {
    return !!p && !!p.configSchema && Object.keys(p.configSchema.properties ?? {}).length > 0;
  }

  function actionOf(e: MarketEntry) {
    return decide(e, verOf(e), installedIds, KERNEL_VERSION);
  }

  function actionText(e: MarketEntry): string {
    const d = actionOf(e);
    if (d.kind === 'install') return '安装';
    if (d.kind === 'upToDate') return `已装 · v${verOf(e)}`;
    if (d.kind === 'update') return `更新 v${e.version}`;
    if (d.reason.kind === 'kernelTooOld') return `需内核 ${d.reason.need}`;
    if (d.reason.kind === 'depsMissing') return '缺依赖';
    if (d.reason.kind === 'conflict') return '与已装冲突';
    if (d.reason.kind === 'downgrade') return '不可降级';
    if (d.reason.kind === 'runtimeUnsupported') return `需 ${runtimeLabel(d.reason.runtime)}`;
    return '不可用';
  }

  function actionable(e: MarketEntry): boolean {
    const k = actionOf(e).kind;
    return k === 'install' || k === 'update';
  }

  function reasonText(e: MarketEntry): string {
    const d = actionOf(e);
    if (d.kind !== 'blocked') return '';
    if (d.reason.kind === 'kernelTooOld') return `需要内核 ${d.reason.need}，当前 ${d.reason.current}`;
    if (d.reason.kind === 'depsMissing') return `缺少依赖：${d.reason.missing.join('、')}`;
    if (d.reason.kind === 'conflict') return `与已装插件冲突：${d.reason.conflicts.join('、')}`;
    if (d.reason.kind === 'downgrade') return `已装 v${d.reason.from}，市场不做降级`;
    if (d.reason.kind === 'runtimeUnsupported')
      return `需要 ${runtimeLabel(d.reason.runtime)} 运行时，当前内核只支持 builtin / QuickJS 插件`;
    return d.reason.detail;
  }

  async function act(e: MarketEntry): Promise<void> {
    if (busy) return;
    if (pending) {
      notify('请先处理上方的安装确认条（确认或取消），再操作其他插件', true);
      return;
    }
    const d = actionOf(e);
    if (d.kind === 'blocked') {
      notify(reasonText(e), true);
      return;
    }
    if (d.kind !== 'install' && d.kind !== 'update') return;
    busy = e.id;
    notify('');
    try {
      const plan = await bridge.sendCommand<InstallPlan>('plugin_install_inspect', {
        entryId: e.id,
        expectSha256: e.sha256,
        expectSize: e.size,
        mode: d.kind === 'update' ? 'update' : 'install',
      });
      await planReady(plan, e);
    } catch (error) {
      notify(`预检失败：${errText(error)}`, true);
    } finally {
      busy = '';
    }
  }

  /** 预检通过：未签名 / 危险权限 / 主版本更新先亮确认条，其余直接提交（内核九步 ⑦–⑨）。 */
  async function planReady(plan: InstallPlan, entry: MarketEntry | null): Promise<void> {
    const d = entry ? actionOf(entry) : null;
    const major = d?.kind === 'update' && d.level === 'major';
    if (plan.needsUserConfirm || major) {
      confirmReturn = (document.activeElement as HTMLElement | null) ?? null;
      pending = { plan, entry };
      return;
    }
    await commitPlan(plan, false);
  }

  /** 确认条出现 → 焦点落到「取消」；两条都消失 → 焦点还给触发按钮（不落 body）。 */
  $effect(() => {
    if (pending) {
      requestAnimationFrame(() => installConfirmEl?.querySelector<HTMLButtonElement>('[data-confirm-cancel]')?.focus());
      return;
    }
    if (pendingUninstall) {
      requestAnimationFrame(() => uninstallConfirmEl?.querySelector<HTMLButtonElement>('[data-confirm-cancel]')?.focus());
      return;
    }
    const back = confirmReturn;
    confirmReturn = null;
    if (back?.isConnected && (document.activeElement === document.body || document.activeElement === null)) {
      back.focus();
    }
  });

  async function confirmPending(): Promise<void> {
    if (!pending || busy) return;
    const { plan } = pending;
    pending = null;
    await commitPlan(plan, true);
  }

  /** 侧载插件卸载：宿主清注册表 + 五处落库（含配置域），重扫后从界面消失，重启不复活。 */
  /** 打开卸载确认条前记住触发按钮（确认/取消后把焦点还回去）。 */
  function askUninstall(h: PluginMeta): void {
    if (busy || pending) {
      notify('请先处理上方的确认条，再操作卸载', true);
      return;
    }
    confirmReturn = (document.activeElement as HTMLElement | null) ?? null;
    pendingUninstall = h;
  }

  async function confirmUninstall(): Promise<void> {
    const h = pendingUninstall;
    if (!h || busy) return;
    if (h.origin !== 'sideload') {
      notify('随宿主发行的插件不能卸载（只能停用）：它没有 .fxp 安装记录', true);
      pendingUninstall = null;
      return;
    }
    pendingUninstall = null;
    justUninstalled = null;
    busy = `uninstall:${h.id}`;
    try {
      await uninstallPlugin(h.id);
      const err = get(pluginError);
      if (err) {
        notify(`卸载失败：${errText(err)}`, true);
        return;
      }
      await loadRepo(); // 目录源里若还有同 id 包，刷新后应变成「可安装」卡片，而非残留的已装行
      // 详情抽屉正开着这个插件：关掉，否则会看到「插件已不在注册表里」的空壳。
      if (selected?.id === h.id) closeDetail();
      justUninstalled = { id: h.id, name: h.name };
      notify(`已卸载「${h.name}」（内核零残留 · 配置/插槽/已装记录一并清除）`);
    } catch (error) {
      notify(`卸载失败：${errText(error)}`, true);
    } finally {
      busy = '';
    }
  }

  /** 一键重装（§578）：优先从仓库/本机源按 id 找回条目走九步；找不到则引导贴 .fxp 路径。 */
  async function reinstallJustUninstalled(): Promise<void> {
    const u = justUninstalled;
    if (!u || busy) return;
    if (pending) {
      notify('请先处理上方的安装确认条（确认或取消）', true);
      return;
    }
    justUninstalled = null;
    const entry = demo.find((e) => e.id === u.id);
    if (!entry) {
      // 纯文件路径侧载（不在仓库也不在本机目录源）：没有可取的包，引导用户贴原 .fxp。
      notify(`「${u.name}」不在仓库/本机目录源里：请在「从文件安装」贴回原 .fxp 重装`, true);
      filter = 'all';
      void tick().then(() => fxpPathEl?.focus());
      return;
    }
    await act(entry); // 同 id 已卸载 → decide=install，走标准两段式九步
  }

  async function commitPlan(plan: InstallPlan, confirm: boolean): Promise<void> {
    busy = plan.id || 'file';
    try {
      const report = await bridge.sendCommand<InstallReport>('plugin_install_commit', {
        ticket: plan.ticket,
        confirm,
      });
      await scanPlugins();
      // 本机目录源可能在装/升级后换了文件：顺手重读仓库列表，卡片状态与目录一致。
      await loadRepo();
      // 装完就能在详情里配置：若当前抽屉正开着这个条目，顺手把宿主清单里的 schema 表单拉起来。
      const fresh = get(pluginStore).find((p) => p.id === plan.id);
      if (fresh && hasSchema(fresh) && selected?.kind === 'entry' && selected.id === plan.id && cfgFor !== fresh.id) {
        void loadCfg(fresh);
      }
      const storage = report.storage === 'ephemeral'
        ? ' · 临时库，本次进程有效'
        : report.storage === 'persistent' ? ' · 已落盘' : '';
      const warn = report.problem ? ` · 落库提示：${report.problem}` : '';
      const trust = trustInfo(report.trust).label;
      if (report.mode === 'update') {
        notify(
          `已更新「${plan.name}」${report.replaced ? `v${report.replaced} → ` : ''}v${report.version}` +
            `（.fxp 九步 · ${trust}${report.enabled ? ' · 保持启用' : ' · 已停用'}${storage}）${warn}`,
          !!report.problem,
        );
      } else {
        notify(
          `已安装「${plan.name}」v${report.version}` +
            `（.fxp 九步完成 · ${trust} · 默认禁用${storage}）${warn}`,
          !!report.problem,
        );
      }
    } catch (error) {
      notify(`${plan.mode === 'update' ? '更新' : '安装'}失败：${errText(error)}`, true);
    } finally {
      pending = null;
      busy = '';
    }
  }

  function planConfirmText(plan: InstallPlan): string {
    const parts: string[] = [];
    if (plan.trust === 'unsigned' || plan.needsSecondConfirm) parts.push('未签名包（无法验证发布者）');
    const danger = plan.permissions.filter((p) => DANGEROUS_PERMISSIONS.includes(p));
    if (danger.length) parts.push(`含 ${danger.length} 项危险权限（${danger.join('、')}）`);
    if (plan.mode === 'update') parts.push(plan.replaces ? `从 v${plan.replaces} 覆盖更新到 v${plan.version}` : '覆盖更新');
    return parts.join(' · ') || '签名与权限检查通过';
  }

  function pendingMajorHint(entry: MarketEntry | null): string {
    if (!entry) return '';
    const d = actionOf(entry);
    return d.kind === 'update' && d.level === 'major' ? `（${UPDATE_LEVEL_LABEL.major.hint}）` : '';
  }

  /** 「＋ 从文件安装 .fxp」：File → base64 → 宿主九步 ①–⑥（无索引摘要可对，仍验包内签名）。 */
  async function onFilePicked(ev: Event): Promise<void> {
    const input = ev.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file || busy) return;
    if (pending) {
      notify('请先处理上方的安装确认条（确认或取消）', true);
      return;
    }
    if (file.size > MAX_PACKAGE_BYTES) {
      notify(`包过大：${fmtBytes(file.size)}（上限 ${fmtBytes(MAX_PACKAGE_BYTES)}）`, true);
      return;
    }
    busy = 'file';
    notify('');
    try {
      const base64 = await readBase64(file);
      const plan = await bridge.sendCommand<InstallPlan>('plugin_install_inspect', {
        base64,
        fileName: file.name,
        // auto：宿主按「同 id 已装且版本更高 → update，否则 install」判定
        mode: 'auto',
      });
      await planReady(plan, null);
    } catch (error) {
      notify(`预检失败：${errText(error)}`, true);
    } finally {
      busy = '';
    }
  }

  /** 「按路径预检」：本机 .fxp 绝对路径 → 宿主自己读盘（≤64MB）→ 同样走九步 ①–⑥。 */
  async function inspectPath(): Promise<void> {
    const path = fxpPath.trim();
    if (!path || busy) return;
    if (pending) {
      notify('请先处理上方的安装确认条（确认或取消）', true);
      return;
    }
    busy = 'file';
    notify('');
    try {
      const plan = await bridge.sendCommand<InstallPlan>('plugin_install_inspect', {
        path,
        mode: 'auto',
      });
      await planReady(plan, null);
    } catch (error) {
      notify(`预检失败：${errText(error)}`, true);
    } finally {
      busy = '';
    }
  }

  /** 启用开关（宿主插件改的是注册表，真值 + 落库）；仅演示条目才改本地。
   *  防连点：同一时间只允许一个开关在途，回读期间再点直接用旧 enabled 重复下发。 */
  let toggleBusy = $state('');
  async function toggleHost(h: PluginMeta): Promise<void> {
    if (toggleBusy || busy) return;
    if (h.playDriver && h.enabled) {
      notify(`「${h.name}」是播放驱动：停用它会让所有播放被拒绝，请到设置页确认启停`, true);
      return;
    }
    toggleBusy = h.id;
    try {
      await setPluginEnabled(h.id, !h.enabled);
      const err = get(pluginError);
      if (err) {
        notify(`切换失败：${err}`, true);
        return;
      }
      const storage = get(pluginStateStorage);
      const fresh = get(pluginStore).find((p) => p.id === h.id);
      const nowOn = fresh ? fresh.enabled : !h.enabled;
      notify(`「${h.name}」已${nowOn ? '启用' : '停用'}（宿主注册表）${storage === 'ephemeral' ? ' · 临时库，本次进程有效' : storage === 'persistent' ? ' · 已落盘' : ''}`);
    } finally {
      toggleBusy = '';
    }
  }

  async function toggle(e: MarketEntry): Promise<void> {
    const h = hostMap.get(e.id);
    if (!h) return; // 未装载的条目没有开关；安装后由宿主注册表提供启用开关
    await toggleHost(h);
  }

  function cfgText(id: string): string {
    const c = $pluginConfigs[id];
    if (!c) return '';
    return `已存配置 ${c.bytes} B`;
  }

  /** 下载量缩写：卡片窄，四位以上用「万」，避免与按钮挤在同一行。 */
  function fmtDownloads(n: number): string {
    return n >= 10000 ? `${(n / 10000).toFixed(1)} 万` : `${n}`;
  }

  // ── 详情抽屉 ───────────────────────────────────────────────

  function resetCfg(): void {
    cfgFor = '';
    cfgDraft = null;
    cfgBusy = false;
    cfgMsg = '';
    cfgErr = '';
  }

  /** 记住打开详情前的触发元素：关闭后把焦点还回去，不落 body。 */
  function rememberDetailTrigger(): void {
    const active = document.activeElement;
    detailReturn = active instanceof HTMLElement ? active : null;
  }

  /** 关闭详情：触发元素已随列表刷新消失时退回搜索框；gotoSideloadUpdate 自己送焦点，传 false 跳过。 */
  function closeDetail(restoreFocus = true): void {
    const back = restoreFocus ? detailReturn : null;
    detailReturn = null;
    selected = null;
    resetCfg();
    if (!restoreFocus) return;
    if (back?.isConnected) {
      back.focus();
      return;
    }
    if (document.activeElement === document.body || document.activeElement === null) searchInput?.focus();
  }

  function draftDefaults(p: PluginMeta): Record<string, unknown> {
    const next: Record<string, unknown> = {};
    for (const [key, spec] of Object.entries(p.configSchema?.properties ?? {})) next[key] = fieldDefault(spec);
    return next;
  }

  async function loadCfg(p: PluginMeta): Promise<void> {
    cfgFor = p.id;
    cfgDraft = null;
    cfgBusy = true;
    cfgMsg = '';
    cfgErr = '';
    const stored = await readPluginConfig(p.id);
    if (cfgFor !== p.id) return;
    const next: Record<string, unknown> = {};
    for (const [key, spec] of Object.entries(p.configSchema?.properties ?? {})) {
      next[key] = Object.prototype.hasOwnProperty.call(stored, key) ? stored[key] : fieldDefault(spec);
    }
    cfgDraft = next;
    cfgBusy = false;
  }

  function setCfg(key: string, value: unknown): void {
    if (!cfgDraft) return;
    cfgDraft = { ...cfgDraft, [key]: value };
    cfgMsg = '';
    cfgErr = '';
  }

  /** 保存前按 schema 做两道前端校验：必填缺失、数值越界；其余原样交给宿主存。 */
  function validateCfg(p: PluginMeta, draft: Record<string, unknown>): string {
    const schema = p.configSchema!;
    const missing = (schema.required ?? []).filter(
      (key) => draft[key] === undefined || draft[key] === '' || draft[key] === null,
    );
    if (missing.length) return `必填项未填写：${missing.join('、')}`;
    for (const [key, spec] of Object.entries(schema.properties ?? {})) {
      if (spec.type !== 'number') continue;
      const v = draft[key];
      if (v === '' || v === undefined || v === null) continue;
      if (typeof v !== 'number' || Number.isNaN(v)) return `「${spec.title ?? key}」必须是数字`;
      if (spec.minimum !== undefined && v < spec.minimum) return `「${spec.title ?? key}」不能小于 ${spec.minimum}`;
      if (spec.maximum !== undefined && v > spec.maximum) return `「${spec.title ?? key}」不能大于 ${spec.maximum}`;
    }
    return '';
  }

  /** 抽屉内容会随提示变长：把提示滚进可视区，避免「点了保存却像没反应」（按钮被挤出折叠线）。 */
  async function revealCfg(): Promise<void> {
    await tick();
    document.querySelector('.detail .cfg-msg')?.scrollIntoView({ block: 'nearest' });
  }

  async function saveCfg(p: PluginMeta): Promise<void> {
    if (!cfgDraft || cfgBusy) return;
    const bad = validateCfg(p, cfgDraft);
    if (bad) {
      cfgErr = bad;
      cfgMsg = '';
      void revealCfg();
      return;
    }
    cfgBusy = true;
    await savePluginConfig(p.id, cfgDraft);
    cfgBusy = false;
    const err = get(pluginConfigError);
    if (err) {
      cfgErr = `保存失败：${err}`;
      cfgMsg = '';
      void revealCfg();
      return;
    }
    const c = get(pluginConfigs)[p.id];
    cfgErr = '';
    cfgMsg = `已保存「${p.name}」配置（plugin_config_set）${c ? ` · ${c.bytes} B` : ''}`;
    void revealCfg();
  }

  async function clearCfg(p: PluginMeta): Promise<void> {
    if (cfgBusy) return;
    if (!get(pluginConfigs)[p.id]) {
      cfgErr = '';
      cfgMsg = '这个插件还没有已存配置，无需清空。';
      void revealCfg();
      return;
    }
    cfgBusy = true;
    await clearPluginConfig(p.id);
    cfgBusy = false;
    if (cfgFor !== p.id) return;
    cfgDraft = draftDefaults(p);
    cfgErr = '';
    cfgMsg = `已清空「${p.name}」的配置（plugin_config_delete），表单回到清单默认值。`;
    void revealCfg();
  }

  async function jumpToCfg(): Promise<void> {
    await tick();
    document.getElementById('d-cfg')?.scrollIntoView({ block: 'start' });
  }

  function openEntry(e: MarketEntry, focusCfg = false): void {
    if (selected?.kind === 'entry' && selected.id === e.id && focusCfg) {
      void jumpToCfg();
      return;
    }
    rememberDetailTrigger();
    resetCfg();
    selected = { kind: 'entry', id: e.id };
    const h = hostMap.get(e.id);
    if (hasSchema(h)) {
      void loadCfg(h);
      if (focusCfg) void jumpToCfg();
    }
  }

  function openHost(p: PluginMeta, focusCfg = false): void {
    rememberDetailTrigger();
    resetCfg();
    selected = { kind: 'host', id: p.id };
    if (hasSchema(p)) {
      void loadCfg(p);
      if (focusCfg) void jumpToCfg();
    }
  }

  /** 侧载插件没有仓库「更新」按钮：收起抽屉与筛选，把焦点送到「从文件安装」的路径入口。
   *  宿主按 mode=auto 判定同 id 更高版本 → update（保留启停）；不在这里另起一套更新逻辑。 */
  async function gotoSideloadUpdate(p: PluginMeta): Promise<void> {
    closeDetail(false);
    text = '';
    cat = null;
    filter = 'all';
    fxpPath = '';
    await tick();
    document.querySelector('.fxp-pick')?.scrollIntoView({ block: 'center' });
    fxpPathEl?.focus();
    notify(`「${p.name}」是侧载插件：在下面填同 ID、更高版本的 .fxp 路径预检（自动判定为「更新」并保留启停状态）`);
  }

  function onKey(ev: KeyboardEvent): void {
    if (ev.key === 'Escape' && showMarketInfo) {
      showMarketInfo = false;
      return;
    }
    if (ev.key === 'Escape' && selected) {
      closeDetail();
      return;
    }
    if (ev.key === '/' && !isTyping(ev.target) && !ev.ctrlKey && !ev.metaKey && !ev.altKey) {
      ev.preventDefault();
      searchInput?.focus();
    }
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="market">
  <header class="vhead">
    <div class="v-title">
      <h3>插件市场</h3>
      <p class="v-sub">浏览、安装与管理本地插件</p>
    </div>
    <button class="ghost market-help" aria-expanded={showMarketInfo} aria-controls="market-info" onclick={() => (showMarketInfo = !showMarketInfo)}>说明</button>
    {#if showMarketInfo}
      <div class="info-backdrop" onclick={() => (showMarketInfo = false)} role="presentation"></div>
      <div class="market-info" id="market-info" role="dialog" aria-label="插件市场说明">
        <header class="info-head">
          <div><strong>关于插件市场</strong><span>安装、更新与安全校验</span></div>
          <button class="x" onclick={() => (showMarketInfo = false)} aria-label="关闭说明">×</button>
        </header>
        <p>从本地仓库或插件文件安装。安装前可检查权限与签名，确认后才会写入宿主；新插件默认停用。</p>
        <dl class="kv">
          <dt>本地仓库</dt><dd>随应用发行，包含已上架的 .fxp 插件包。</dd>
          <dt>本机目录源</dt><dd>用于放置自行下载的 .fxp，需配置 <code>FLUXHUB_LOCAL_REPO_DIR</code>。</dd>
          <dt>安全校验</dt><dd>检查包结构、清单、签名、冲突与完整性；未签名或高风险操作需要再次确认。</dd>
          <dt>更新方式</dt><dd>市场内更新同 ID 的更高版本；随宿主发行的插件随应用一起升级。</dd>
          <dt>查看详情</dt><dd>单个插件的权限、签名、依赖与版本信息，均在「查看详情」中按需展开。</dd>
        </dl>
        <div class="info-acts"><button class="primary" onclick={() => (showMarketInfo = false)}>知道了</button></div>
      </div>
    {/if}
  </header>

  <div class="toolbar">
    <div class="search-box">
      <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round">
        <circle cx="10.5" cy="10.5" r="6" /><path d="M15 15l4.5 4.5" />
      </svg>
      <input bind:this={searchInput} class="search" placeholder="搜索插件名称、标签或 ID" bind:value={text} aria-label="搜索插件" />
      {#if text}<button class="qclear" onclick={() => (text = '')} aria-label="清除搜索">×</button>{/if}
    </div>
    <div class="toolbar-end">
      <div class="market-status" aria-label="插件状态">
        <span>已装 <b>{installedIds.length}</b></span>
        <i></i>
        <span class:has-update={updateCount > 0}>可更新 <b>{updateCount}</b></span>
      </div>
      <div class="seg" role="group" aria-label="筛选">
        <button class="v-btn sm" class:on={filter === 'all'} aria-pressed={filter === 'all'} onclick={() => (filter = 'all')}>全部</button>
        <button class="v-btn sm" class:on={filter === 'installed'} aria-pressed={filter === 'installed'} onclick={() => (filter = 'installed')}>已安装</button>
        <button class="v-btn sm" class:on={filter === 'updates'} aria-pressed={filter === 'updates'} onclick={() => (filter = 'updates')}>可更新{#if updateCount > 0} {updateCount}{/if}</button>
      </div>
      <select class="v-select" bind:value={sort} aria-label="排序">
        <option value="rating">推荐排序</option>
        <option value="downloads">下载最多</option>
        <option value="name">名称排序</option>
      </select>
    </div>
  </div>

  {#if $pluginError}<div class="v-banner err" role="alert">插件注册表：{$pluginError}</div>{/if}
  {#if repoErr}
    <div class="v-banner err repo-err" role="alert">
      <span>本地仓库：{repoErr}</span>
      <button class="ghost" onclick={() => void loadRepo()} disabled={repoLoading}>重新加载</button>
    </div>
  {/if}
  {#if toast}
    <div class="v-banner" class:err={toastErr} role={toastErr ? 'alert' : 'status'}>{toast}</div>
  {/if}

  {#if pending}
    {@const p = pending.plan}
    <div class="confirm" role="alertdialog" aria-label="安装确认" bind:this={installConfirmEl}>
      <div class="confirm-text">
        <strong>{p.mode === 'update' ? '更新' : '安装'}「{p.name} v{p.version}」需要确认</strong>
        <span>
          {planConfirmText(p)}；{p.mode === 'update' ? '更新后保留原启停状态' : '安装后默认禁用'}，启用前可先看权限明细。
          {pendingMajorHint(pending.entry)}
        </span>
      </div>
      <div class="confirm-acts">
        <button class="ghost" data-confirm-cancel onclick={() => (pending = null)}>取消</button>
        <button class="primary danger" onclick={() => void confirmPending()}>{p.mode === 'update' ? '确认更新' : '确认安装'}</button>
      </div>
    </div>
  {/if}

  {#if pendingUninstall}
    {@const h = pendingUninstall}
    {@const slotsText = [...(h.seams ?? []), ...(h.slots ?? [])].join('、') || '无'}
    {@const dependents = $pluginStore.filter((p) => p.dependsOn?.includes(h.id)).map((p) => p.name)}
    <div class="confirm" role="alertdialog" aria-label="卸载确认" bind:this={uninstallConfirmEl}>
      <div class="confirm-text">
        <strong>卸载「{h.name} v{h.version}」？此操作不可撤销</strong>
        <span>
          ID <code>{h.id}</code>　影响服务/插槽：{slotsText}。
          将清除它的配置、插槽贡献与已装记录，重启后不会复活；{dependents.length ? `依赖它的已装插件（${dependents.join('、')}）会失去依赖，` : ''}
          {h.permissions?.length ? `让出的权限：${h.permissions.join('、')}。` : ''}
          卸载后可用下方「重装」恢复，或重新用 .fxp 按九步安装。随宿主发行的插件不在此列。
        </span>
      </div>
      <div class="confirm-acts">
        <button class="ghost" data-confirm-cancel onclick={() => (pendingUninstall = null)}>取消</button>
        <button class="primary danger" onclick={() => void confirmUninstall()}>确认卸载</button>
      </div>
    </div>
  {/if}

  {#if justUninstalled}
    <div class="confirm restored" role="status" aria-label="卸载后可恢复">
      <div class="confirm-text">
        <strong>已卸载「{justUninstalled.name}」</strong>
        <span>误删了？可从仓库/本机目录源按九步重装（保留权限与完整性校验）。</span>
      </div>
      <div class="confirm-acts">
        <button class="ghost" onclick={() => (justUninstalled = null)}>关闭</button>
        <button class="primary" onclick={() => void reinstallJustUninstalled()}>重装</button>
      </div>
    </div>
  {/if}

  <div class="body">
    <aside class="side" style="width:{MARKET_SIDEBAR_W}px">
      <div class="side-h">分类</div>
      <button class="cat" class:on={cat === null} onclick={() => (cat = null)}>
        <span>全部</span><i>{countOf(null)}</i>
      </button>
      {#each CATEGORIES as c (c.key)}
        {#if countOf(c.key) > 0}
          <button class="cat" class:on={cat === c.key} onclick={() => (cat = c.key)}>
            <span>{c.label}</span><i>{countOf(c.key)}</i>
          </button>
        {/if}
      {/each}
    </aside>

    <main class="grid">
      {#if repoLoading && demo.length === 0}
        <div class="no-hit" role="status">正在加载插件…</div>
      {:else if list.length === 0 && localList.length === 0}
        {#if filter === 'updates' && updateCount === 0}
          <div class="no-hit up-to-date" role="status">
            <strong>已是最新：没有可更新的插件</strong>
            <span>已安装的插件都是当前可用的最新版本。</span>
            <button class="ghost" onclick={() => resetFilters()}>查看全部插件</button>
          </div>
        {:else}
          <div class="no-hit">
            <span>没有匹配的插件：清掉搜索词或把筛选切回「全部」。</span>
            <button class="ghost" onclick={() => resetFilters()}>清空筛选</button>
          </div>
        {/if}
      {/if}
      {#each list as e (e.id)}
        {@const d = actionOf(e)}
        {@const r = risk(e)}
        <article class="card" class:enabled={switchOn(e)}>
          {#if r.unsigned}
            <div class="danger-bar" style="height:{MARKET_DANGER_BAR}px"></div>
          {/if}
          <div class="head">
            <div class="icon" style="width:{MARKET_ICON}px;height:{MARKET_ICON}px">
              {e.name.slice(0, 1)}
            </div>
            <div class="meta">
              <div class="name">
                <button class="nm namebtn" title={`${e.name} · 查看详情`} onclick={() => openEntry(e)}>{e.name}</button>
                {#if r.unsigned}<em class="untrusted">未签名</em>{/if}
                {#if e.trust === 'official'}<em class="official">官方</em>{/if}
              </div>
              <div class="ver">v{e.version} · {e.publisher}</div>
            </div>
          </div>

          <p class="desc">{e.summary}</p>

          <div class="card-meta">
            <div class="tags">
              <span class="tag">{labelOf(e.category)}</span>
              {#if d.kind === 'update'}
                <span class="tag upd" class:major={d.level === 'major'} title={UPDATE_LEVEL_LABEL[d.level].hint}>可更新</span>
              {/if}
              {#if e.source === 'local'}<span class="tag src">本机源</span>{/if}
            </div>
            {#if e.rating > 0}
              <span class="rating" title={`评分 ${e.rating.toFixed(1)} · ${fmtDownloads(e.downloads)} 次下载`}>
                <span aria-hidden="true">★</span> {e.rating.toFixed(1)}
              </span>
            {/if}
          </div>

          <div class="foot">
            <button class="ghost detail-btn" onclick={() => openEntry(e)} aria-label={`${e.name} 详情`}>查看详情</button>
            <button
              class="primary"
              class:muted={!actionable(e) && d.kind !== 'upToDate'}
              class:done={d.kind === 'upToDate'}
              disabled={!actionable(e) || !!busy}
              title={reasonText(e)}
              onclick={() => void act(e)}
            >{busy === e.id ? '处理中…' : actionText(e)}</button>
          </div>
        </article>
      {/each}

      <!-- 从文件安装是「动作」不是结果：有搜索词 / 分类 / 非全部筛选时收起，避免盖住命中的卡片与本机条目。 -->
      {#if !text.trim() && cat === null && filter === 'all'}
        <!-- label 包住隐藏的 file input：原生激活文件选择框。WebView2 个别版本会吞掉文件选择框， -->
        <!-- 所以下面再给一个「本机路径」入口（宿主 resolve_install_bytes 同样收 path）。 -->
        <div class="fxp-pick">
        <label class="file-pick" class:busy={busy === 'file'} aria-label="从文件安装 .fxp">
          <input
            bind:this={fileInput}
            class="file-input"
            type="file"
            accept=".fxp"
            disabled={!!busy}
            onchange={(ev) => void onFilePicked(ev)}
          />
          <span>{busy === 'file' ? '正在预检 .fxp…' : '从文件安装 .fxp'}</span>
          <em>支持 .fxp 格式</em>
        </label>
        <div class="fxp-path">
          <input
            bind:this={fxpPathEl}
            type="text"
            bind:value={fxpPath}
            placeholder="或粘贴本机 .fxp 完整路径"
            aria-label="本机 .fxp 路径"
            spellcheck="false"
            disabled={!!busy}
            onkeydown={(ev) => {
              if (ev.key === 'Enter') {
                ev.preventDefault();
                void inspectPath();
              }
            }}
          />
          <button
            class="ghost"
            disabled={!!busy || !fxpPath.trim()}
            onclick={() => void inspectPath()}
          >{busy === 'file' ? '预检中…' : '按路径预检'}</button>
        </div>
        </div>
      {/if}

      {#if localList.length > 0}
        <section class="local-block" aria-label="本机已装未上架">
          <div class="lb-h">
            <strong>本机已装 · 未上架</strong>
            <span>{localSideload} 个侧载插件 · {localBuiltin} 个随宿主发行</span>
          </div>
          <div class="lb-rows">
            {#each localList as m (m.id)}
              {@const p = hostMap.get(m.id)}
              {#if p}
              <div class="lrow" class:enabled={p.enabled}>
                <span class="lc-ico" aria-hidden="true">{p.name.slice(0, 1)}</span>
                <div class="lc-meta">
                  <div class="name">
                    <button class="nm namebtn" title={`${p.name} · 查看详情`} onclick={() => openHost(p)}>{p.name}</button>
                    {#if m.trust === 'official'}<em class="official">官方</em>{/if}
                    {#if p.origin === 'sideload'}<em class="local">侧载</em>{/if}
                  </div>
                  <div class="ver">v{p.version} · {labelOf(m.category)}</div>
                  <p class="lc-desc">{m.summary}</p>
                </div>
                <button
                  class="switch"
                  class:on={p.enabled}
                  onclick={() => void toggleHost(p)}
                  role="switch"
                  aria-checked={p.enabled}
                  disabled={!!toggleBusy}
                  aria-label={`${p.name} 本机启用开关`}
                  title={p.playDriver ? '播放驱动：停用会拒绝所有播放，请到设置页确认' : `当前${p.enabled ? '启用' : '停用'}`}
                ><span></span></button>
                <button class="ghost" onclick={() => openHost(p, hasSchema(p))} aria-label={`${p.name} 详情`}>详情</button>
              </div>
              {/if}
            {/each}
          </div>
        </section>
      {/if}
    </main>

    {#if selected}
      <div class="detail" role="dialog" aria-modal="false" aria-label="插件详情">
        {#if selEntry}
          {@const e = selEntry}
          {@const d = actionOf(e)}
          {@const r = risk(e)}
          {@const host = hostMap.get(e.id)}
          {@const ti = trustInfo(e.trust)}
          <div class="d-overview">
          <header class="d-head">
            <div class="icon" style="width:{MARKET_ICON}px;height:{MARKET_ICON}px">{e.name.slice(0, 1)}</div>
            <div class="d-title">
              <strong>{e.name}</strong>
              <span class="d-sub">v{e.version} · {labelOf(e.category)}</span>
            </div>
            <button class="x" onclick={() => closeDetail()} aria-label="关闭详情" title="关闭（Esc）">×</button>
          </header>

          <div class="d-badges">
            <span class="trust {ti.tone}">{ti.label}</span>
            {#if e.source === 'local'}<span class="trust accent">本机源 · 未上架</span>{/if}
            {#if e.runtime && e.runtime.toLowerCase() !== 'builtin'}<span class="trust warn">运行时 · {runtimeLabel(e.runtime)}</span>{/if}
            {#if host}<span class="trust accent">本机已装载{host.version !== e.version ? ` v${host.version}` : ''}</span>{/if}
            {#if d.kind === 'update'}<span class="trust warn">可更新 · {updateLevelLabel(d.level)}</span>{/if}
          </div>

          <p class="d-desc">{e.summary}</p>

          {#if d.kind === 'update'}
            <p class="d-note">{UPDATE_LEVEL_LABEL[d.level].hint} 当前已装 v{verOf(e)} → v{e.version}。</p>
          {:else if d.kind === 'blocked'}
            <p class="d-blocked" role="status">不可安装：{reasonText(e)}</p>
          {/if}

          <div class="d-acts">
            <button
              class="primary"
              class:muted={!actionable(e) && d.kind !== 'upToDate'}
              class:done={d.kind === 'upToDate'}
              disabled={!actionable(e) || !!busy}
              title={reasonText(e)}
              onclick={() => void act(e)}
            >{busy === e.id ? '处理中…' : actionText(e)}</button>
            {#if verOf(e)}
              <button
                class="switch"
                class:on={switchOn(e)}
                onclick={() => void toggle(e)}
                role="switch"
                aria-checked={switchOn(e)}
                disabled={!!toggleBusy}
                aria-label={`${e.name} 详情启用开关`}
                title={host ? '改宿主注册表（plugin_set_enabled）' : '演示开关（宿主未装载该插件）'}
              ><span></span></button>
              <span class="d-switch-label">{switchOn(e) ? '已启用' : '已停用'}</span>
            {/if}
          </div>
          </div>

          <section class="d-sec" id="d-cfg">
            <h4>插件配置 <small>{host ? (cfgText(host.id) || '尚未保存') : '安装后可配置'}</small></h4>
            {#if host}
              {#if hasSchema(host)}
                {#if !cfgDraft}
                  <p class="d-empty">正在读取配置…</p>
                {:else}
                  {@render cfgPanel(host)}
                {/if}
              {:else}
                <p class="d-empty">没有可配置项。</p>
              {/if}
            {:else}
              <p class="d-empty">安装并启用后，可在这里配置插件。</p>
            {/if}
          </section>

          {#if r.dangerous > 0 || r.unsigned}
            <p class="d-risk-note">{r.dangerous > 0 ? `此插件申请了 ${r.dangerous} 项危险权限，请先查看说明。` : '此插件未签名，安装前需要额外确认。'}</p>
          {/if}
          <details class="d-disclosure" class:warn={r.dangerous > 0 || r.unsigned}>
            <summary><span>权限与安全</span><small>{r.permissions} 项{r.dangerous > 0 ? ` · ${r.dangerous} 项危险` : r.unsigned ? ' · 未签名' : ''}</small></summary>
            <div class="d-disclosure-body">
              {#if e.permissions.length === 0}
                <p class="d-empty">未申请任何权限（最小权限）。</p>
              {:else}
                <ul class="perm-full">
                  {#each e.permissions as p (p)}
                    {@const pi = permissionInfo(p)}
                    <li class:hot={pi.dangerous}>
                      <div class="pf-top"><code>{p}</code><span>{pi.label}</span>{#if pi.dangerous}<em>危险</em>{/if}</div>
                      <p>{pi.desc}</p>
                    </li>
                  {/each}
                </ul>
              {/if}
            </div>
          </details>

          <details class="d-disclosure">
            <summary><span>技术信息</span><small>{ti.label} · {e.depends_on.length} 项依赖 · v{e.version}</small></summary>
            <div class="d-disclosure-body d-tech">
              <section class="d-tech-group">
                <h5>信任与完整性</h5>
                <p class="d-note"><strong class={ti.tone}>{ti.label}</strong>：{e.source === 'local' ? localSourceTrustText(e.trust) : ti.desc}</p>
                <dl class="kv">
                  {#if e.source === 'local'}<dt>包来源</dt><dd>本机目录源 · 未上架</dd>{/if}
                  <dt>sha256</dt><dd><code class="hash">{e.sha256}</code></dd>
                  <dt>包大小</dt><dd>{fmtBytes(e.size)}</dd>
                  <dt>内核门槛</dt><dd>≥ {e.min_kernel} · 当前 {KERNEL_VERSION}</dd>
                </dl>
              </section>
              <section class="d-tech-group">
                <h5>依赖与互斥</h5>
                {#if e.depends_on.length === 0 && e.conflicts_with.length === 0}
                  <p class="d-empty">无依赖、无互斥声明。</p>
                {:else}
                  <ul class="refs">
                    {#each dependencyStates(e, installedIds) as dep (dep.id)}
                      <li class:ok={dep.installed} class:bad={!dep.installed}><span class="rk">依赖</span><code>{dep.id}</code><em>{dep.installed ? '已装' : '缺少'}</em></li>
                    {/each}
                    {#each conflictStates(e, installedIds) as c (c.id)}
                      <li class:bad={c.installed} class:ok={!c.installed}><span class="rk">互斥</span><code>{c.id}</code><em>{c.installed ? '已装 · 冲突' : '未装'}</em></li>
                    {/each}
                  </ul>
                {/if}
              </section>
              <section class="d-tech-group">
                <h5>发布信息</h5>
                <dl class="kv"><dt>插件 ID</dt><dd><code>{e.id}</code></dd><dt>发布者</dt><dd>{e.publisher}</dd></dl>
                <div class="d-tags">{#each e.tags as t (t)}<span class="tag">{t}</span>{/each}</div>
              </section>
            </div>
          </details>
        {:else if selHost}
          {@const p = selHost}
          {@const m = localEntryOf(p)}
          {@const ti = trustInfo(m.trust)}
          {@const r = risk(m)}
          {@const sideload = p.origin === 'sideload'}
          <div class="d-overview">
          <header class="d-head">
            <div class="icon" style="width:{MARKET_ICON}px;height:{MARKET_ICON}px">{p.name.slice(0, 1)}</div>
            <div class="d-title">
              <strong>{p.name}</strong>
              <span class="d-sub">v{p.version} · {labelOf(m.category)}</span>
            </div>
            <button class="x" onclick={() => closeDetail()} aria-label="关闭详情" title="关闭（Esc）">×</button>
          </header>

          <div class="d-badges">
            <span class="trust {ti.tone}">{ti.label}</span>
            <span class="trust accent">{sideload ? '侧载 .fxp · 未上架' : '随宿主发行 · 未上架'}</span>
            {#if p.playDriver}<span class="trust warn">播放驱动</span>{/if}
          </div>

          <p class="d-desc">{m.summary}</p>

          {#if p.playDriver}
            <p class="d-note">播放驱动：停用后内核会拒绝所有播放请求；停用前请到设置页确认。</p>
          {/if}

          <div class="d-acts">
            <button
              class="switch"
              class:on={p.enabled}
              onclick={() => void toggleHost(p)}
              role="switch"
              aria-checked={p.enabled}
              disabled={!!toggleBusy}
              aria-label={`${p.name} 详情启用开关`}
              title="改宿主注册表（plugin_set_enabled）"
            ><span></span></button>
            <span class="d-switch-label">{p.enabled ? '已启用' : '已停用'}</span>
          </div>
          </div>

          <section class="d-sec" id="d-cfg">
            <h4>插件配置 <small>{cfgText(p.id) || '尚未保存'}</small></h4>
            {#if hasSchema(p)}
              {#if !cfgDraft}
                <p class="d-empty">正在读取配置…</p>
              {:else}
                {@render cfgPanel(p)}
              {/if}
            {:else}
              <p class="d-empty">没有可配置项。</p>
            {/if}
          </section>

          {#if sideload}
            <section class="d-sec">
              <h4>更新与卸载</h4>
              <p class="d-note">从同 ID、更高版本的 .fxp 更新，保留当前启停状态；不支持降级或同版本重装。</p>
              <div class="d-acts">
                <button class="ghost" onclick={() => void gotoSideloadUpdate(p)}>选择 .fxp 更新</button>
                <button class="ghost danger-ghost" onclick={() => askUninstall(p)}>卸载插件</button>
              </div>
            </section>
          {/if}

          {#if r.dangerous > 0}
            <p class="d-risk-note">此插件申请了 {r.dangerous} 项危险权限，启用前请先查看说明。</p>
          {/if}
          <details class="d-disclosure" class:warn={r.dangerous > 0}>
            <summary><span>权限与安全</span><small>{r.permissions} 项{r.dangerous > 0 ? ` · ${r.dangerous} 项危险` : ''}</small></summary>
            <div class="d-disclosure-body">
              {#if m.permissions.length === 0}
                <p class="d-empty">未申请任何权限（最小权限）。</p>
              {:else}
                <ul class="perm-full">
                  {#each m.permissions as perm (perm)}
                    {@const pi = permissionInfo(perm)}
                    <li class:hot={pi.dangerous}>
                      <div class="pf-top"><code>{perm}</code><span>{pi.label}</span>{#if pi.dangerous}<em>危险</em>{/if}</div>
                      <p>{pi.desc}</p>
                    </li>
                  {/each}
                </ul>
              {/if}
            </div>
          </details>

          <details class="d-disclosure">
            <summary><span>技术信息</span><small>{ti.label} · {m.depends_on.length} 项依赖 · v{p.version}</small></summary>
            <div class="d-disclosure-body d-tech">
              <section class="d-tech-group">
                <h5>信任与完整性</h5>
                <p class="d-note">
                  <strong class={ti.tone}>{ti.label}</strong>：
                  {sideload ? sideloadTrustText(m.trust) : '随宿主发行，版本与应用一起升级，不经过市场单独安装。'}
                </p>
                <dl class="kv">
                  <dt>插件 ID</dt><dd><code>{p.id}</code></dd>
                  <dt>包来源</dt><dd>{sideload ? '侧载 .fxp · 未上架' : '随宿主发行 · 未上架'}</dd>
                  {#if sideload && m.sha256}<dt>sha256</dt><dd><code class="hash">{m.sha256}</code></dd>{/if}
                  {#if m.rating > 0}<dt>评分 / 下载</dt><dd>★ {m.rating.toFixed(1)} · {fmtDownloads(m.downloads)} 次下载</dd>{/if}
                  <dt>内核门槛</dt><dd>≥ {m.min_kernel} · 当前 {KERNEL_VERSION}</dd>
                </dl>
              </section>
              <section class="d-tech-group">
                <h5>依赖与互斥</h5>
                {#if m.depends_on.length === 0 && m.conflicts_with.length === 0}
                  <p class="d-empty">无依赖、无互斥声明。</p>
                {:else}
                  <ul class="refs">
                    {#each dependencyStates(m, installedIds) as dep (dep.id)}
                      <li class:ok={dep.installed} class:bad={!dep.installed}><span class="rk">依赖</span><code>{dep.id}</code><em>{dep.installed ? '已装' : '缺少'}</em></li>
                    {/each}
                    {#each conflictStates(m, installedIds) as c (c.id)}
                      <li class:bad={c.installed} class:ok={!c.installed}><span class="rk">互斥</span><code>{c.id}</code><em>{c.installed ? '已装 · 冲突' : '未装'}</em></li>
                    {/each}
                  </ul>
                {/if}
              </section>
              <section class="d-tech-group">
                <h5>发布信息</h5>
                <dl class="kv"><dt>发布者</dt><dd>{m.publisher}</dd><dt>分类</dt><dd>{labelOf(m.category)}</dd></dl>
                <div class="d-tags">{#each m.tags as t (t)}<span class="tag">{t}</span>{/each}</div>
              </section>
            </div>
          </details>
        {:else}
          <p class="d-empty">插件已不在注册表里（可能刚被停用或卸载）。</p>
          <div class="d-acts"><button class="ghost" onclick={() => closeDetail()}>关闭</button></div>
        {/if}
      </div>
    {/if}
  </div>
</div>

{#snippet cfgPanel(p: PluginMeta)}
  {#if $pluginConfigError}<p class="cfg-msg err" role="alert">配置表：{$pluginConfigError}</p>{/if}
  {#each Object.entries(p.configSchema!.properties ?? {}) as [key, spec] (key)}
    <div class="fld">
      <label for={`mcfg-${p.id}-${key}`}>
        <span class="fld-title">
          {spec.title ?? key}
          {#if (p.configSchema!.required ?? []).includes(key)}<em>必填</em>{/if}
        </span>
        <small>{key}</small>
      </label>
      {#if spec.description}<p class="fld-desc">{spec.description}</p>{/if}
      {#if spec.type === 'boolean'}
        <button
          type="button"
          class="switch"
          role="switch"
          aria-checked={!!cfgDraft?.[key]}
          aria-label={`${spec.title ?? key} 的值`}
          class:on={!!cfgDraft?.[key]}
          onclick={() => setCfg(key, !cfgDraft?.[key])}
        ><span></span></button>
      {:else if spec.type === 'enum'}
        <select
          id={`mcfg-${p.id}-${key}`}
          class="fld-in"
          value={String(cfgDraft?.[key] ?? '')}
          onchange={(ev) => setCfg(key, ev.currentTarget.value)}
        >
          {#each spec.enum ?? [] as opt (opt)}<option value={opt}>{opt}</option>{/each}
        </select>
      {:else if spec.type === 'number'}
        <input
          id={`mcfg-${p.id}-${key}`}
          class="fld-in"
          type="number"
          min={spec.minimum}
          max={spec.maximum}
          value={cfgDraft?.[key] ?? ''}
          oninput={(ev) => setCfg(key, ev.currentTarget.value === '' ? '' : Number(ev.currentTarget.value))}
        />
      {:else if spec.type === 'array'}
        <textarea
          id={`mcfg-${p.id}-${key}`}
          class="fld-in"
          rows="2"
          value={Array.isArray(cfgDraft?.[key]) ? (cfgDraft?.[key] as unknown[]).join('\n') : ''}
          oninput={(ev) => setCfg(key, ev.currentTarget.value.split('\n').filter((line) => line.trim() !== ''))}
        ></textarea>
      {:else}
        <input
          id={`mcfg-${p.id}-${key}`}
          class="fld-in"
          type="text"
          value={String(cfgDraft?.[key] ?? '')}
          oninput={(ev) => setCfg(key, ev.currentTarget.value)}
        />
      {/if}
    </div>
  {/each}
  {#if cfgErr}<p class="cfg-msg err" role="alert">{cfgErr}</p>{/if}
  {#if cfgMsg}<p class="cfg-msg ok" role="status">{cfgMsg}</p>{/if}
  <div class="cfg-acts">
    <button class="primary" onclick={() => void saveCfg(p)} disabled={cfgBusy}>保存配置</button>
    <button class="ghost" onclick={() => void clearCfg(p)} disabled={cfgBusy}>清空已存</button>
  </div>
{/snippet}

<style>
  .market {
    display: flex;
    flex-direction: column;
    gap: var(--density-space-4);
    color: var(--text-1);
    min-width: 0;
    /* 整页定高：卡片网格自己滚，页头/工具栏不跟着滚出屏。 */
    height: calc(100vh - 176px);
  }
  .market :global(.vhead) { position: relative; align-items: center; gap: 24px; }
  .market :global(.v-sub) {
    margin: 6px 0 0;
    color: var(--text-2);
    font-size: var(--fs-12);
    line-height: 1.6;
  }
  .market-status {
    display: flex; align-items: center; gap: 10px; flex: none;
    color: var(--text-2); font-size: var(--fs-11); white-space: nowrap;
  }
  .market-status b { color: var(--text-1); font-weight: 600; font-variant-numeric: tabular-nums; }
  .market-status i { width: 1px; height: 10px; background: var(--divider); }
  .market-status .has-update, .market-status .has-update b { color: var(--accent); }
  .market-help { flex: none; min-height: 32px; padding-inline: 12px; margin-left: auto; }
  .info-backdrop { position: fixed; inset: 0; z-index: 20; background: transparent; }
  .market-info {
    position: absolute; right: 0; top: calc(100% + 8px); z-index: 21;
    width: min(420px, calc(100vw - 40px)); display: grid; gap: 16px; padding: 20px;
    border: 1px solid var(--card-border-strong); border-radius: 16px;
    background: var(--card-bg); color: var(--text-1);
  }
  .info-head { display: flex; align-items: flex-start; justify-content: space-between; gap: 16px; }
  .info-head > div { display: grid; gap: 4px; }
  .info-head strong { font-size: var(--fs-15); font-weight: 600; }
  .info-head span { font-size: var(--fs-11); color: var(--text-2); }
  .market-info > p { margin: 0; font-size: var(--fs-12); line-height: 1.7; color: var(--text-2); }
  .info-acts { display: flex; justify-content: flex-end; }
  .toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding-bottom: 16px;
    border-bottom: 1px solid var(--divider);
  }
  .toolbar-end { display: flex; align-items: center; flex-wrap: wrap; justify-content: flex-end; gap: 10px; }
  .seg {
    display: inline-flex; gap: 2px; padding: 3px;
    border: 1px solid var(--card-border); border-radius: 10px; background: var(--surface-1);
  }
  .seg .v-btn { border-color: transparent; background: transparent; min-height: var(--ctl-h); padding-inline: 12px; }
  .seg .v-btn:hover { background: var(--chip-bg); border-color: transparent; }
  .seg .v-btn.on { background: var(--card-bg); color: var(--text-1); box-shadow: 0 1px 3px rgba(0, 0, 0, .12); }
  .search-box {
    display: flex; align-items: center; gap: 8px; height: 38px; padding: 0 12px; width: min(360px, 38vw);
    border: 1px solid var(--btn-border); border-radius: 10px; background: var(--surface-1); color: var(--text-2);
  }
  .search-box:focus-within { border-color: var(--accent); background: var(--card-bg); }
  .search {
    flex: 1; min-width: 0; border: 0; outline: none; background: transparent;
    color: var(--text-1); font: inherit; font-size: var(--fs-12);
  }
  .search::placeholder { color: var(--text-3); }
  .qclear {
    flex: none; width: 20px; height: 20px; padding: 0; border: 0; border-radius: 50%;
    background: var(--chip-bg); color: var(--text-2); font: inherit; font-size: var(--fs-12);
    line-height: 1; cursor: pointer;
  }
  .qclear:hover { background: var(--surface-3); color: var(--text-1); }
  /* 右侧留 26px 给自绘下拉箭头（padding-inline:12 会把箭头压到文字上、裁掉末字）。 */
  .v-select { min-height: 38px; padding: 0 26px 0 12px; }

  .confirm {
    display: flex; align-items: center; justify-content: space-between; gap: 12px;
    padding: 10px 12px; border: 1px solid var(--warn-fg); border-radius: 12px;
    background: var(--warn-soft); color: var(--text-1);
  }
  .confirm-text { display: grid; gap: 2px; min-width: 0; }
  .confirm-text strong { font-size: var(--fs-12); font-weight: 600; }
  .confirm-text span { font-size: var(--fs-11); color: var(--text-2); line-height: 1.5; }
  .confirm-acts { display: flex; gap: 6px; flex: none; }
  .confirm.restored { border-color: var(--ok-fg); background: var(--ok-soft); }
  /* 实底用 --warning（不是派生文字色 --warn-fg：C 主题里后者更深，会成深底深字）。 */
  .primary.danger { background: var(--warning); border-color: var(--warning); color: var(--text-on-accent); }
  /* C 主题：--warn-fg(#B37A18) 上白字仅 3.68:1；改用正文深色 #0B1220 = 5.09:1，A/B 不受影响 */
  :global([data-theme='C']) .primary.danger { color: var(--text-1); }
  .repo-err { display: flex; align-items: center; justify-content: space-between; gap: 12px; }
  .repo-err .ghost { flex: none; min-height: 30px; padding: 0 10px; }
  .no-hit { grid-column: 1 / -1; padding: 18px 14px; border: 1px dashed var(--card-border-strong); border-radius: 12px; color: var(--text-2); font-size: var(--fs-12); text-align: center; }
  .no-hit:not(.up-to-date) { display: flex; flex-wrap: wrap; align-items: center; justify-content: center; gap: 8px; }
  .no-hit.up-to-date { display: grid; justify-items: center; gap: 6px; padding: 22px 16px; }
  .no-hit.up-to-date strong { color: var(--ok-fg); font-size: var(--fs-13); font-weight: 600; }
  .no-hit.up-to-date span { max-width: 460px; font-size: var(--fs-11); line-height: 1.6; color: var(--text-2); }

  .body {
    position: relative;
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: 28px;
    flex: 1;
    min-height: 0;
    align-items: stretch;
  }
  .side {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding-right: 16px;
    border-right: 1px solid var(--divider);
    align-self: stretch;
    overflow: auto;
  }
  .side-h {
    padding: 2px 8px 6px;
    color: var(--text-2);
    font-size: var(--fs-11);
    font-weight: 600;
    letter-spacing: .6px;
  }
  .cat {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    height: 38px;
    padding: 0 8px;
    border: 0;
    border-left: 2px solid transparent;
    border-radius: 8px;
    background: transparent;
    color: var(--text-2);
    font: inherit;
    font-size: var(--fs-13);
    cursor: pointer;
    text-align: left;
    transition: background 120ms var(--ease), color 120ms var(--ease);
  }
  .cat:hover { background: var(--row-hover); color: var(--text-1); }
  .cat.on { background: var(--surface-2); border-left-color: var(--accent); color: var(--text-1); }
  .cat i {
    font-style: normal;
    min-width: 22px;
    padding: 1px 6px;
    border-radius: 999px;
    background: var(--chip-bg);
    color: var(--text-2);
    font-size: var(--fs-11);
    text-align: center;
    font-variant-numeric: tabular-nums;
  }
  .cat.on i { background: var(--accent); color: var(--text-on-accent); }

  /* 两列大卡片：减少同屏信息密度，让名称、简介和主操作各自有呼吸空间。 */
  .grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    grid-auto-rows: max-content;
    gap: var(--density-space-4);
    overflow: auto;
    align-content: start;
    padding: 2px 4px var(--density-space-5) 0;
    min-width: 0;
  }
  .card {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: var(--density-card-gap);
    min-width: 0;
    min-height: var(--density-card-min-h);
    padding: var(--density-space-5);
    border-radius: 16px;
    border: 1px solid var(--card-border);
    background: var(--card-bg);
    color: var(--text-1);
    overflow: hidden;
    text-align: left;
    font: inherit;
    transition: border-color 160ms var(--ease);
  }
  /* 选中态不再整圈描 accent（一屏十几张卡变成彩虹）：左侧 3px 竖条足够辨认，
     悬停才用 accent-edge 把边提亮一档（原先是 hover 比 enabled 暗，层级反了）。 */
  article.card:hover { border-color: var(--accent-edge); }
  .card.enabled { box-shadow: inset 3px 0 0 var(--accent); }
  .danger-bar {
    position: absolute;
    left: 0; right: 0; top: 0;
    background: var(--warning);
  }
  .head { display: flex; align-items: center; gap: 14px; min-width: 0; }
  .icon {
    display: grid;
    place-items: center;
    flex: none;
    border-radius: 10px;
    background: var(--chip-bg);
    color: var(--accent);
    font-size: var(--fs-17);
    font-weight: 600;
  }
  .meta { min-width: 0; flex: 1; }
  .name {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 2px 6px;
    font-size: var(--fs-15);
    font-weight: 600;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  /* 省略号必须挂在「文本节点」上：flex 容器的 text-overflow 不生效，
     名字一长就把右边的「未信任/官方」徽标挤出卡片（放大字号后必现）。
     名字自己让位，徽标不许被压——徽标是安全信号，不能被裁。
     徽章多到一行放不下时折到第二行，而不是把插件名截成「XT…」。 */
  .name .nm { min-width: 0; overflow: hidden; text-overflow: ellipsis; }
  .namebtn {
    display: block;
    padding: 0;
    border: 0;
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    cursor: pointer;
  }
  .namebtn:hover { color: var(--accent); text-decoration: underline; text-underline-offset: 2px; }
  .namebtn:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; border-radius: 4px; }
  .ver { margin-top: 2px; font-size: var(--fs-11); color: var(--text-2); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .untrusted, .official, .local {
    flex: none;
    padding: 1px 6px;
    border-radius: 999px;
    border: 1px solid currentColor;
    font-style: normal;
    font-size: var(--fs-11);
    line-height: 1.4;
    font-weight: 500;
  }
  .untrusted { color: var(--warn-fg); }
  .official { color: var(--ok-fg); }
  .local { color: var(--accent); }
  .switch {
    flex: none;
    width: 34px;
    height: 20px;
    padding: 0;
    border-radius: 999px;
    border: 1px solid var(--btn-border);
    background: var(--surface-2);
    cursor: pointer;
    transition: background 120ms var(--ease), border-color 120ms var(--ease);
  }
  .switch span {
    display: block;
    width: 14px; height: 14px; margin: 2px;
    border-radius: 50%;
    background: var(--text-2);
    transition: transform 120ms var(--ease), background 120ms var(--ease);
  }
  .switch.on { background: var(--accent); border-color: var(--accent); }
  .switch.on span { background: var(--text-on-accent); transform: translateX(14px); }
  .switch:disabled { opacity: .5; cursor: progress; }
  .desc {
    margin: 0;
    font-size: var(--fs-12);
    line-height: 1.75;
    color: var(--text-2);
    /* 两行行高 = 1.75 × 12px 档；跟着字号刻度走，断点换档/整体放大都与文字同高，
       不再写死 4.2em（那等于 2.4 行，卡里留一条空带）。 */
    height: calc(var(--fs-12) * 1.75 * 2);
    min-height: calc(var(--fs-12) * 1.75 * 2);
    flex: 0 0 auto;
    overflow: hidden;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    -webkit-box-orient: vertical;
  }
  .card-meta { display: flex; align-items: center; justify-content: space-between; gap: 12px; }
  .tags { display: flex; flex-wrap: wrap; gap: 6px; align-items: center; }
  .rating { flex: none; color: var(--text-2); font-size: var(--fs-11); font-variant-numeric: tabular-nums; }
  /* 语义文字色走派生 --warn-fg：C 主题里 --warning 作小字只有 3.27:1。 */
  .rating span { color: var(--warn-fg); }
  .tag {
    padding: 1px 7px;
    border-radius: 6px;
    background: var(--chip-bg);
    color: var(--text-2);
    font-size: var(--fs-11);
    line-height: 1.5;
  }
  /* accent 作小字在 surface-2 上仅 4.23:1（A 主题 12px 达不到 4.5）：强调交给底与字重，
     字退回 text-1；边用内阴影（1px 环不占内容盒，徽标定高 24 不被压）。 */
  .tag.upd { color: var(--text-1); background: var(--accent-soft); box-shadow: inset 0 0 0 1px var(--accent-edge); font-weight: 600; }
  .tag.src { color: var(--text-1); background: var(--accent-soft); box-shadow: inset 0 0 0 1px var(--accent-edge); font-weight: 600; }
  .tag.upd.major { color: var(--warn-fg); background: var(--warn-soft); box-shadow: inset 0 0 0 1px var(--warn-fg); }
  .foot { display: flex; align-items: center; justify-content: space-between; gap: 12px; margin-top: auto; padding-top: 16px; border-top: 1px solid var(--divider); }
  .detail-btn { border-color: transparent; background: transparent; padding-inline: 0; color: var(--text-2); }
  .detail-btn:hover:not(:disabled) { border-color: transparent; color: var(--accent); }
  .primary, .ghost {
    min-height: var(--ctl-h);
    padding: 0 14px;
    border-radius: 8px;
    border: 1px solid var(--btn-border);
    background: var(--btn-bg);
    color: var(--text-1);
    font: inherit;
    font-size: var(--fs-12);
    white-space: nowrap;
    cursor: pointer;
    transition: border-color 120ms var(--ease), background-color 120ms var(--ease);
  }
  .primary { background: var(--accent); border-color: var(--accent); color: var(--text-on-accent); }
  .primary:hover:not(:disabled) { background: var(--accent-hover); border-color: var(--accent-hover); }
  .primary.done { background: var(--ok-soft); border-color: transparent; color: var(--ok-fg); }
  .primary.muted:disabled { background: var(--surface-1); border-color: var(--card-border); color: var(--text-3); cursor: not-allowed; }
  .ghost:hover:not(:disabled) { border-color: var(--accent); }
  .ghost:disabled { color: var(--text-3); cursor: not-allowed; }
  /* 卸载：危险但非主操作，沿用 warn 令牌（与 .tag.upd.major 同款配色，三主题对比度已验）。 */
  .danger-ghost { color: var(--warn-fg); border-color: var(--warn-fg); }
  .danger-ghost:hover:not(:disabled) { background: var(--warn-soft); border-color: var(--warn-fg); }
  .file-input {
    display: none;
  }
  .file-pick {
    display: grid;
    align-content: center;
    gap: 4px;
    min-height: 72px;
    padding: 16px 20px;
    border: 1px dashed var(--card-border-strong);
    border-radius: 14px;
    background: var(--surface-1);
    color: var(--text-1);
    cursor: pointer;
    transition: border-color 120ms var(--ease), background-color 120ms var(--ease);
  }
  .file-pick:hover { border-color: var(--accent); background: var(--card-bg); }
  .file-pick.busy { opacity: 0.6; cursor: progress; }
  .file-pick span { font-size: var(--fs-13); font-weight: 600; }
  .file-pick em { font-style: normal; font-size: var(--fs-11); color: var(--text-2); }
  .fxp-pick {
    grid-column: 1 / -1;
    display: grid;
    grid-template-columns: minmax(220px, .8fr) minmax(300px, 1.2fr);
    gap: 12px;
    align-items: center;
    min-width: 0;
    padding: 16px;
    border: 1px solid var(--card-border);
    border-radius: 16px;
    background: var(--card-bg);
  }
  .fxp-path { display: flex; gap: 8px; align-items: center; min-width: 0; }
  .fxp-path input {
    flex: 1;
    min-width: 0;
    height: 38px;
    padding: 0 12px;
    border-radius: 8px;
    border: 1px solid var(--btn-border);
    background: var(--surface-1);
    color: var(--text-1);
    font: inherit;
    font-size: var(--fs-11);
  }
  .fxp-path input::placeholder { color: var(--text-3); }
  .fxp-path input:focus { outline: none; border-color: var(--accent); }

  /* ── 本机已装 · 未上架 ─────────────────────────────────── */
  .local-block {
    grid-column: 1 / -1;
    display: grid;
    gap: 16px;
    padding: 24px;
    border: 1px solid var(--card-border);
    border-radius: 16px;
    background: var(--surface-1);
  }
  .lb-h { display: flex; align-items: baseline; flex-wrap: wrap; gap: 6px 12px; }
  .lb-h strong { font-size: var(--fs-14); font-weight: 600; }
  .lb-h span { font-size: var(--fs-11); color: var(--text-2); }
  .lb-rows { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 12px; }
  .lrow {
    display: flex; align-items: center; gap: 12px; min-width: 0;
    padding: 16px; border: 1px solid var(--card-border); border-radius: 12px; background: var(--card-bg);
  }
  .lrow.enabled { box-shadow: inset 3px 0 0 var(--accent); }
  .lc-ico {
    flex: none; display: grid; place-items: center; width: 28px; height: 28px; border-radius: 8px;
    background: var(--chip-bg); color: var(--accent); font-size: var(--fs-12); font-weight: 600;
  }
  .lc-meta { flex: 1; min-width: 0; }
  .lrow .name { font-size: var(--fs-12); }
  .lrow .ver { font-size: var(--fs-11); }
  .lc-desc {
    margin: 6px 0 0; font-size: var(--fs-11); line-height: 1.6; color: var(--text-2);
    overflow: hidden; display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical;
  }
  .lrow .switch, .lrow .ghost { flex: none; }

  /* ── 详情抽屉 ─────────────────────────────────────────── */
  .detail {
    position: absolute;
    top: 0; right: 0; bottom: 0;
    z-index: 6;
    width: min(420px, 94%);
    display: flex;
    flex-direction: column;
    gap: 16px;
    padding: 24px;
    border: 1px solid var(--card-border-strong);
    border-radius: 14px;
    background: var(--card-bg);
    color: var(--text-1);
    overflow: auto;
    box-shadow: -12px 0 32px rgba(0, 0, 0, .28);
  }
  .d-overview {
    position: sticky; top: -24px; z-index: 2; display: grid; gap: 12px;
    margin: -24px -24px 0; padding: 24px 24px 16px; background: var(--card-bg);
    border-bottom: 1px solid var(--divider);
  }
  .d-head { display: flex; align-items: flex-start; gap: 10px; min-width: 0; }
  .d-title { flex: 1; min-width: 0; display: grid; gap: 2px; }
  .d-title strong { font-size: var(--fs-15); font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .d-sub { font-size: var(--fs-11); color: var(--text-2); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .x {
    flex: none; width: 26px; height: 26px; padding: 0; border: 1px solid var(--btn-border); border-radius: 8px;
    background: var(--btn-bg); color: var(--text-2); font: inherit; font-size: var(--fs-14); line-height: 1;
    cursor: pointer;
  }
  .x:hover { border-color: var(--accent); color: var(--text-1); }
  .d-badges { display: flex; flex-wrap: wrap; gap: 5px; }
  .trust {
    padding: 1px 7px; border-radius: 999px; border: 1px solid currentColor;
    font-size: var(--fs-11); line-height: 1.5; font-weight: 500;
  }
  .trust.ok { color: var(--ok-fg); }
  .trust.accent { color: var(--accent); }
  .trust.warn { color: var(--warn-fg); }
  .trust.muted { color: var(--text-2); }
  .d-desc { margin: 0; font-size: var(--fs-12); line-height: 1.65; color: var(--text-1); }
  .d-note { margin: 0; font-size: var(--fs-11); line-height: 1.6; color: var(--text-2); }
  .d-note strong { font-weight: 600; }
  .d-note strong.ok { color: var(--ok-fg); }
  .d-note strong.accent { color: var(--accent); }
  .d-note strong.warn { color: var(--warn-fg); }
  .d-blocked {
    margin: 0; padding: 7px 9px; border-radius: 8px; font-size: var(--fs-11); line-height: 1.5;
    background: var(--warn-soft); color: var(--warn-fg); border: 1px solid var(--warn-fg);
  }
  .d-risk-note { margin: 0; padding: 8px 10px; border-radius: 8px; background: var(--warn-soft); color: var(--warn-fg); font-size: var(--fs-11); line-height: 1.55; }
  .d-acts { display: flex; align-items: center; gap: 8px; }
  .d-switch-label { font-size: var(--fs-11); color: var(--text-2); }
  .d-sec {
    display: grid; gap: 10px; padding-top: 16px; border-top: 1px solid var(--divider);
  }
  .d-sec h4 {
    margin: 0; display: flex; align-items: baseline; gap: 6px;
    font-size: var(--fs-12); font-weight: 600; color: var(--text-1);
  }
  .d-sec h4 small { font-size: var(--fs-11); font-weight: 400; color: var(--text-2); }
  .d-disclosure { border: 1px solid var(--card-border); border-radius: 10px; background: var(--surface-1); }
  .d-disclosure.warn { border-color: var(--warn-fg); }
  .d-disclosure summary {
    display: flex; align-items: center; justify-content: space-between; gap: 10px;
    min-height: 42px; padding: 0 12px; cursor: pointer; list-style: none;
    color: var(--text-1); font-size: var(--fs-12); font-weight: 600;
  }
  .d-disclosure summary::-webkit-details-marker { display: none; }
  .d-disclosure summary::after { content: '+'; color: var(--text-2); font-size: var(--fs-14); font-weight: 400; }
  .d-disclosure[open] summary::after { content: '−'; }
  .d-disclosure summary small { margin-left: auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-2); font-size: var(--fs-11); font-weight: 400; }
  .d-disclosure.warn summary small { color: var(--warn-fg); }
  .d-disclosure-body { display: grid; gap: 12px; padding: 0 12px 12px; }
  .d-tech { border-top: 1px solid var(--divider); padding-top: 14px; }
  .d-tech-group { display: grid; gap: 8px; }
  .d-tech-group h5 { margin: 0; font-size: var(--fs-11); font-weight: 600; color: var(--text-2); }
  .d-empty { margin: 0; font-size: var(--fs-11); line-height: 1.6; color: var(--text-2); }
  .perm-full { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
  .perm-full li {
    padding: 7px 9px; border: 1px solid var(--card-border); border-radius: 8px; background: var(--surface-1);
  }
  .perm-full li.hot { border-color: var(--warn-fg); background: var(--warn-soft); }
  .pf-top { display: flex; align-items: center; gap: 6px; font-size: var(--fs-11); }
  .pf-top code { font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; color: var(--text-1); font-weight: 600; }
  .pf-top span { color: var(--text-1); }
  .pf-top em { font-style: normal; color: var(--warn-fg); font-weight: 600; }
  .perm-full p { margin: 3px 0 0; font-size: var(--fs-11); line-height: 1.55; color: var(--text-2); }
  .kv {
    display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 4px 10px; margin: 0;
    font-size: var(--fs-11); line-height: 1.55;
  }
  .kv dt { color: var(--text-2); }
  .kv dd { margin: 0; min-width: 0; color: var(--text-1); }
  .kv code { font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; }
  .kv .hash { word-break: break-all; line-height: 1.45; }
  .refs { list-style: none; margin: 0; padding: 0; display: grid; gap: 5px; }
  .refs li {
    display: flex; align-items: center; gap: 6px; padding: 5px 8px; border-radius: 8px;
    border: 1px solid var(--card-border); background: var(--surface-1); font-size: var(--fs-11);
  }
  .refs li.ok { border-color: var(--card-border); }
  .refs li.bad { border-color: var(--warn-fg); background: var(--warn-soft); }
  .refs .rk { flex: none; color: var(--text-2); }
  .refs code {
    flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
    font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace;
  }
  .refs em { flex: none; font-style: normal; color: var(--text-2); }
  .refs li.bad em { color: var(--warn-fg); font-weight: 600; }
  .fld { display: grid; gap: 4px; }
  .fld label { display: flex; align-items: baseline; justify-content: space-between; gap: 8px; font-size: var(--fs-11); color: var(--text-1); }
  .fld-title em { font-style: normal; margin-left: 4px; color: var(--warn-fg); font-size: var(--fs-11); }
  .fld label small { color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; }
  .fld-desc { margin: 0; font-size: var(--fs-11); color: var(--text-2); line-height: 1.5; }
  .fld-in {
    width: 100%; box-sizing: border-box; min-height: 30px; padding: 4px 8px;
    border: 1px solid var(--btn-border); border-radius: 8px; background: var(--btn-bg); color: var(--text-1);
    font: inherit; font-size: var(--fs-11);
  }
  .fld-in:focus { outline: none; border-color: var(--accent); }
  .fld .switch { justify-self: start; }
  .cfg-msg { margin: 0; padding: 6px 8px; border-radius: 8px; font-size: var(--fs-11); line-height: 1.5; }
  .cfg-msg.err { background: var(--warn-soft); color: var(--warn-fg); }
  .cfg-msg.ok { background: var(--ok-soft); color: var(--ok-fg); }
  .cfg-acts { display: flex; gap: 6px; margin-top: 2px; }
  .d-tags { display: flex; flex-wrap: wrap; gap: 5px; }

  /* 1024 平板：主区仅约 770px，侧栏 237 + 间距 28 后两列卡只剩约 250px，会顶出横向滚动；
     故 <1080 收单列（1180 起两列仍宽裕）。同一断点工具栏允许换行，避免排序控件贴边裁字。 */
  @media (max-width: 1079px) {
    .toolbar { flex-wrap: wrap; row-gap: 12px; }
    .grid { grid-template-columns: minmax(0, 1fr); }
    .lb-rows { grid-template-columns: minmax(0, 1fr); }
    .fxp-pick { grid-template-columns: minmax(0, 1fr); }
  }
  @media (max-width: 760px) {
    .market { gap: 16px; }
    .toolbar { align-items: stretch; flex-direction: column; gap: 12px; }
    .search-box { width: 100%; }
    .toolbar-end { justify-content: space-between; }
    .body { grid-template-columns: minmax(0, 1fr); gap: 16px; }
    .side { width: auto !important; flex-direction: row; flex-wrap: wrap; align-items: center; gap: 6px; padding: 0 0 12px; border-right: 0; border-bottom: 1px solid var(--divider); }
    .side-h { width: 100%; padding-bottom: 2px; }
    .cat { height: 34px; border-left: 0; border-radius: 999px; background: var(--chip-bg); }
    .cat.on { border-left: 0; background: var(--accent); color: var(--text-on-accent); }
    .cat.on i { background: var(--text-on-accent); color: var(--accent); }
    .card { padding: var(--density-space-4); min-height: 220px; }
    .local-block { padding: 18px; }
    .detail { width: 100%; padding: 20px; }
    .d-overview { top: -20px; margin: -20px -20px 0; padding: 20px 20px 14px; }
  }
  /* 触控形态（≤1279 平板 / ≤767 手机）：清空键用透明命中层扩到 44/48，卡片开关整体放大；桌面保持原尺寸。 */
  @media (max-width: 1279px) {
    .qclear { position: relative; }
    .qclear::after { content: ''; position: absolute; left: 50%; top: 50%; width: var(--ctl-h); height: var(--ctl-h); transform: translate(-50%, -50%); }
    .switch { width: 44px; height: 26px; }
    .switch span { width: 20px; height: 20px; }
    .switch.on span { transform: translateX(18px); }
  }
  @media (max-width: 767px) {
    .switch { width: 48px; height: 28px; }
    .switch span { width: 22px; height: 22px; }
    .switch.on span { transform: translateX(20px); }
  }

  /* ── 视觉打磨层：卡片层次、搜索框与按钮反馈 ── */
  .search-box {
    transition: border-color 140ms var(--ease), background-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .search-box:hover { border-color: var(--card-border-strong); }
  .search-box:focus-within { box-shadow: 0 0 0 3px var(--accent-soft); }
  .card {
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
    transition: border-color 160ms var(--ease), box-shadow 160ms var(--ease);
  }
  :global([data-theme="C"]) .card { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  article.card:hover {
    border-color: var(--accent-edge);
    box-shadow: 0 6px 18px rgba(0, 0, 0, .22);
  }
  :global([data-theme="C"]) article.card:hover {
    box-shadow: 0 6px 18px rgba(11, 18, 32, .08);
  }
  article.card.enabled:hover {
    box-shadow: inset 3px 0 0 var(--accent), 0 6px 18px rgba(0, 0, 0, .22);
  }
  :global([data-theme="C"]) article.card.enabled:hover {
    box-shadow: inset 3px 0 0 var(--accent), 0 6px 18px rgba(11, 18, 32, .08);
  }
  .switch:hover:not(:disabled) { border-color: var(--accent-edge); }
  .primary { box-shadow: 0 1px 4px rgba(0, 0, 0, .18); }
  :global([data-theme="C"]) .primary { box-shadow: 0 1px 4px rgba(11, 18, 32, .10); }
  .primary:hover:not(:disabled) { box-shadow: 0 3px 10px rgba(0, 0, 0, .24); }

  /* ── 视觉打磨层（二）：详情抽屉、配置表单与分类反馈 ── */
  :global([data-theme="C"]) .detail { box-shadow: -12px 0 32px rgba(11, 18, 32, .12); }
  .x {
    transition: background-color 140ms var(--ease), border-color 140ms var(--ease), color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .x:hover { box-shadow: 0 0 0 3px var(--accent-soft); }
  .cat, .detail-btn { transition: background-color 140ms var(--ease), border-color 140ms var(--ease), color 140ms var(--ease); }
  .fld-in { transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease); }
  .fld-in:hover { border-color: var(--card-border-strong); }
  .fld-in:focus { box-shadow: 0 0 0 3px var(--accent-soft); }
  .fld .switch { transition: border-color 140ms var(--ease), background-color 140ms var(--ease), color 140ms var(--ease), box-shadow 140ms var(--ease); }
  .fld .switch.on { box-shadow: 0 0 0 2px var(--accent-soft); }
  .d-disclosure { transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease); }
  .d-disclosure summary { transition: color 140ms var(--ease); }
  .d-disclosure summary:hover { color: var(--accent); }
  .perm-full li, .refs li { transition: border-color 140ms var(--ease), background-color 140ms var(--ease); }
  .cfg-msg { box-shadow: 0 1px 2px rgba(0, 0, 0, .12); }
  :global([data-theme="C"]) .cfg-msg { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  :global([data-theme="C"]) .primary:hover:not(:disabled) { box-shadow: 0 3px 10px rgba(11, 18, 32, .12); }
</style>
