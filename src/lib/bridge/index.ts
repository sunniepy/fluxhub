import type { HostBridge, NativeEvent } from './types';
import type { ResolvedSlot } from '../types/slots';
import { detectWebKit, WebKitBridge } from './webkit';
import { QtBridge } from './qwebchannel';
import { TauriBridge } from './tauri';
import { defaultSourceConfig } from '../stores/sourceModel';

/** 预览模式的观看记录 key 归一（照宿主 watch_key 的 http/本地两分支；真归一在宿主）。 */
function previewWatchKey(
  url: string,
  source?: unknown,
  episodeId?: unknown,
  sourceId?: unknown,
  seriesId?: unknown,
): string {
  const sid = String(sourceId ?? '').trim();
  if (String(source ?? '').trim() === 'vodhub') {
    const ep = String(episodeId ?? '').trim();
    if (ep) return `vodhub::${sid}::${ep}`;
    const ser = String(seriesId ?? '').trim();
    if (ser) return `vodhub::${sid}::${ser}`;
  }
  const raw = url.trim();
  const base = /^https?:\/\//i.test(raw)
    ? raw.split('#')[0].replace(/^([A-Za-z][A-Za-z0-9+.-]*:\/\/)([^/?]*)/, (_m, s: string, h: string) => `${s.toLowerCase()}${h.toLowerCase()}`)
    : raw.split(/[?#]/)[0].replace(/\\/g, '/').toLowerCase();
  return sid ? `${sid}::${base}` : base;
}

class BrowserBridge implements HostBridge {
  readonly platform = 'browser' as const;
  private events = new Set<(event: NativeEvent) => void>();
  /** 预览模式下的启停状态：不记就变成「点了弹回」，看不出开关到底有没有连上。 */
  private previewDisabled = new Set<string>();
  /** 预览里的频道号累计（模拟宿主的 ChannelBuffer，提交后清空）。 */
  private previewChannel = '';
  /** 预览模式没有库：配置存在内存里，关掉页面就没了（与 ephemeral 的语义一致）。 */
  private previewConfigs = new Map<string, Record<string, unknown>>();
  /** 预览里的「本地仓库 .fxp」安装结果与待提交计划（只做界面通路演示，真解析/验签在宿主）。 */
  private previewInstalled = new Map<string, {
    id: string; name: string; version: string; category: string;
    runtime: string; permissions: string[]; trust: string; sha256: string; size: number;
    slots?: string[]; seams?: string[];
  }>();
  private previewPlans = new Map<string, { plan: Record<string, unknown>; item: Record<string, unknown> }>();
  /** 直播源爬取预览态：与宿主 SourceConfig 同形状（含一条已提醒的 health，便于演示徽标 → 确认）。 */
  private previewSourceConfig: ReturnType<typeof defaultSourceConfig> | null = null;
  private previewSeq = 0;
  /** 观看记录预览镜像（kv watch_history 的内存版；真落盘只在宿主）。 */
  private previewWatch: Array<Record<string, unknown>> = [];
  private previewWatchSeq = 0;

  /** 浏览器预览的直链下载内存任务（演示进度/暂停/取消撤销；真下载只在桌面壳）。 */
  private previewDownloads: Array<{
    id: string;
    url: string;
    fileName: string;
    savePath: string;
    state: 'queued' | 'running' | 'paused' | 'done' | 'failed' | 'cancelled';
    bytesDone: number;
    bytesTotal: number;
    error: string | null;
    cancelAt: number;
    speedBps: number;
  }> = [];
  private previewDlSeq = 0;

  private previewDlJson(t: (typeof this.previewDownloads)[number], now: number): Record<string, unknown> {
    const undoRemainingMs = t.state === 'cancelled' ? Math.max(0, 5000 - (now - t.cancelAt)) : 0;
    return {
      id: t.id, url: t.url, fileName: t.fileName, savePath: t.savePath, state: t.state,
      bytesDone: t.bytesDone, bytesTotal: t.bytesTotal, error: t.error,
      percent: t.bytesTotal > 0 ? Math.min(100, (t.bytesDone / t.bytesTotal) * 100) : 0,
      speedBps: t.state === 'running' ? t.speedBps : 0,
      undoRemainingMs, createdMs: now, updatedMs: now, preview: true,
    };
  }

  private previewDownloadCommand(name: string, args: Record<string, unknown> | undefined): unknown {
    const now = Date.now();
    const find = (id: unknown) => this.previewDownloads.find((t) => t.id === String(id ?? ''));
    const advance = () => {
      for (const t of this.previewDownloads) {
        if (t.state === 'running') {
          t.bytesDone = Math.min(t.bytesTotal, t.bytesDone + 1_600_000);
          t.speedBps = 1_600_000 * 1.4;
          if (t.bytesDone >= t.bytesTotal) t.state = 'done';
        }
      }
      this.previewDownloads = this.previewDownloads.filter(
        (t) => !(t.state === 'cancelled' && now - t.cancelAt >= 5000),
      );
    };
    if (name === 'download_start') {
      const url = String(args?.url ?? '').trim();
      if (!/^https?:\/\//i.test(url)) throw new Error('download_start: 只支持 http/https 直链');
      const id = `dl-${String(++this.previewDlSeq).padStart(4, '0')}`;
      let last = '';
      try {
        last = decodeURIComponent(new URL(url).pathname.split('/').filter(Boolean).pop() ?? '');
      } catch { /* 非法 URL 交给后面的空名分支 */ }
      const fileName = last || `download-${id}.bin`;
      const task = {
        id, url, fileName, savePath: `C:\\Users\\demo\\Downloads\\FluxHub\\${fileName}`,
        state: 'running' as const, bytesDone: 0, bytesTotal: 24_000_000, error: null,
        cancelAt: now, speedBps: 1_600_000 * 1.4,
      };
      this.previewDownloads.unshift(task);
      return this.previewDlJson(task, now);
    }
    if (name === 'download_list') {
      advance();
      return {
        tasks: this.previewDownloads.map((t) => this.previewDlJson(t, now)),
        dir: 'C:\\Users\\demo\\Downloads\\FluxHub',
        undoWindowMs: 5000,
        preview: true,
      };
    }
    const task = find(args?.id);
    if (name === 'download_remove') {
      if (!task) throw new Error('download_remove: 任务不存在');
      if (task.state === 'running' || task.state === 'queued' || task.state === 'paused') {
        throw new Error('download_remove: 任务仍在进行，请先取消');
      }
      this.previewDownloads = this.previewDownloads.filter((t) => t !== task);
      return { removed: task.id, preview: true };
    }
    if (!task) throw new Error(`${name}: 任务不存在`);
    if (name === 'download_pause') {
      if (task.state === 'running' || task.state === 'queued') task.state = 'paused';
      return this.previewDlJson(task, now);
    }
    if (name === 'download_resume') {
      if (task.state === 'paused' || task.state === 'failed') task.state = 'running';
      return this.previewDlJson(task, now);
    }
    if (name === 'download_cancel') {
      if (task.state !== 'done' && task.state !== 'cancelled') {
        task.state = 'cancelled';
        task.cancelAt = now;
      }
      return this.previewDlJson(task, now);
    }
    if (name === 'download_undo') {
      if (task.state !== 'cancelled' || now - task.cancelAt >= 5000) {
        throw new Error('download_undo: 撤销窗口已过');
      }
      task.state = 'paused';
      return this.previewDlJson(task, now);
    }
    throw new Error(`unsupported in browser preview: ${name}`);
  }

  /** 浏览器预览的直播源配置种子（只在内存里，关掉页面即失）。 */
  private previewSourceSeed(): ReturnType<typeof defaultSourceConfig> {
    const cfg = defaultSourceConfig();
    cfg.discovery = [
      { id: 'd-demo', kind: 'm3u', url: 'https://demo.local/live.m3u', enabled: true },
    ];
    cfg.sources = [
      { id: 's-demo', url: 'https://demo.local/live.m3u', kind: 'm3u', priority: 10, enabled: true },
    ];
    cfg.health = [
      // notified=1：预览里直接能看到「部分源失效」徽标；点「确认」走 source_alert_ack 清掉。
      { h: 2, s: 1, n: 3, t: Date.now() - 3_600_000, last_success_t: Date.now() - 7_200_000, notified: 1 },
    ];
    return cfg;
  }

  async ready() {
    return { version: __APP_VERSION__, platform: this.platform };
  }

  onHoleRect(callback: (rect: { x: number; y: number; width: number; height: number }) => void): () => void {
    const listener = (event: Event) => callback((event as CustomEvent).detail);
    window.addEventListener('fluxhub-hole', listener);
    return () => window.removeEventListener('fluxhub-hole', listener);
  }

  async setHitRegions() {
    return {
      ok: false,
      accepted: 0,
      applied: false,
      input_capture: 'webview',
      error: 'browser preview has no native window input shape',
    };
  }

  /** 浏览器预览用的固定节目单；原生壳走 host_api 的真实 XMLTV 导入。 */
  private epgDemo(dayStart: number) {
    const channels = [
      { id: 'cctv1', name: 'CCTV-1 综合' },
      { id: 'cctv5', name: 'CCTV-5 体育' },
      { id: 'bjtv', name: '北京卫视' },
    ];
    const titles = ['早间新闻', '生活提示', '午间剧场', '体育现场', '纪录片', '晚间新闻', '夜场电影'];
    const programmes = [];
    for (let ci = 0; ci < channels.length; ci++) {
      for (let h = 0; h < 24; h += 2) {
        programmes.push({
          channel_id: channels[ci].id,
          title: titles[(h / 2 + ci) % titles.length],
          start_ms: dayStart + h * 3_600_000,
          stop_ms: dayStart + (h + 2) * 3_600_000,
          continues_prev: false,
          continues_next: false,
        });
      }
    }
    programmes.push({
      channel_id: 'cctv1',
      title: '深夜剧场',
      start_ms: dayStart + 23 * 3_600_000 + 30 * 60_000,
      stop_ms: dayStart + 25 * 3_600_000,
      continues_prev: false,
      continues_next: true,
    });
    return { channels, programmes };
  }

  /** 播放列表预览演示数据（m3u_import / m3u_url_import 共用同一份结构）。 */
  private previewPlaylist(path: string): Record<string, unknown> {
    const items = [
      { index: 0, id: 'demo-1', title: 'CCTV-1 综合', url: 'http://demo.local/cctv1.m3u8', group: '央视', logo: null },
      { index: 1, id: 'demo-2', title: 'CCTV-5 体育', url: 'http://demo.local/cctv5.m3u8', group: '央视', logo: null },
      { index: 2, id: 'demo-3', title: '凤凰中文', url: 'http://demo.local/fhzw.m3u8', group: '港台', logo: null },
    ];
    return {
      path, encoding: 'utf-8', gbkDetected: false, warning: null,
      count: items.length, total: items.length, truncated: false,
      groups: [{ name: '央视', count: 2 }, { name: '港台', count: 1 }], items, preview: true,
    };
  }

  /** 与宿主 `plugin_repo_list` 同形状的预览仓库（界面上真点「安装」也能走完两段式）。 */
  private previewRepo() {
    const mk = (id: string, name: string, version: string, category: string, permissions: string[], trust: string, runtime = 'Builtin') => ({
      id, name, version, category, runtime, permissions, dependsOn: [], conflictsWith: [],
      trust, sha256: id.split('').reduce((acc, ch) => acc + (ch.charCodeAt(0) % 16).toString(16), '').padEnd(64, '0').slice(0, 64),
      size: 1024,
      source: 'repo',
    });
    return [
      mk('com.acme.download-direct', '直链下载', '0.6.0', 'download_provider', ['network', 'local_file'], 'signed'),
      mk('com.acme.epg-xmltv', 'XMLTV 节目单', '0.6.0', 'epg_provider', ['network', 'local_file'], 'signed'),
      mk('com.acme.g23pro', 'G23 Pro 遥控器 Profile', '0.6.0', 'input_provider', ['device'], 'official'),
      mk('com.acme.libretv', 'LibreTV 源', '0.7.0', 'source_provider', ['network'], 'signed'),
      mk('com.acme.local-file', '本地文件源', '0.6.0', 'source_provider', ['local_file'], 'signed'),
      mk('com.acme.subtitle-parser', '字幕解析器', '0.6.0', 'ui_extension', ['local_file'], 'signed'),
      mk('com.acme.translate', '双语翻译', '0.6.0', 'translate_provider', ['network'], 'signed'),
      mk('com.acme.tts', '语音朗读', '0.6.0', 'tts_provider', ['system'], 'signed'),
      mk('com.acme.tvbox', 'TVBox BoxJS 薄壳', '0.7.0', 'source_provider', ['network'], 'unsigned', 'QuickJs'),
      mk('com.acme.xtream', 'XTream Codes 源', '0.7.0', 'source_provider', ['network'], 'signed'),
    ];
  }

  async sendCommand<T = unknown>(name: string, args?: Record<string, unknown>): Promise<T> {
    if (name === 'plugin_scan_all') {
      const extra = [...this.previewInstalled.values()].map((p) => ({
        id: p.id,
        name: p.name,
        version: p.version,
        category: p.category,
        enabled: !this.previewDisabled.has(p.id),
        playDriver: false,
        configSchema: null,
        permissions: p.permissions,
        trust: p.trust,
        dependsOn: [],
        conflictsWith: [],
        slots: p.slots ?? [],
        seams: p.seams ?? [],
        origin: 'sideload',
        sha256: null,
        size: null,
      }));
      return [{
        id: 'browser.preview',
        name: '浏览器预览',
        version: __APP_VERSION__,
        category: 'demo',
        enabled: !this.previewDisabled.has('browser.preview'),
        // 预览桥视作播放驱动：设置页的「播放驱动」标记与停用预警在浏览器里也要能演示。
        playDriver: true,
        permissions: [],
        trust: 'official',
        dependsOn: [],
        conflictsWith: [],
        slots: [],
        seams: ['preview'],
        origin: 'builtin',
        sha256: null,
        size: null,
        // 预览里也要能点开表单，否则 P3 的界面在浏览器里永远是空壳。
        configSchema: {
          properties: {
            demoText: { type: 'string', title: '示例文本', default: 'hello' },
            demoNum: { type: 'number', title: '示例数字', default: 18, minimum: 0, maximum: 100 },
            demoFlag: { type: 'boolean', title: '示例开关', default: true },
            demoEnum: { type: 'enum', title: '示例枚举', enum: ['auto', 'on', 'off'], default: 'auto' },
            demoList: { type: 'array', title: '示例列表（每行一项）', default: ['one', 'two'] },
          },
          required: [],
        },
      }, ...extra] as T;
    }
    // ---- 本地仓库与 .fxp 九步安装：浏览器预览给内存态模拟（真解析/验签只在原生宿主） ----
    if (name === 'plugin_repo_list') {
      return this.previewRepo() as T;
    }
    if (name === 'plugin_install_inspect') {
      if (args?.base64 || args?.path) {
        throw new Error('E_PACKAGE_READ: 浏览器预览不能读本机 .fxp 字节，请到桌面壳从文件安装');
      }
      const id = String(args?.entryId ?? '');
      const item = this.previewRepo().find((r) => r.id === id);
      if (!item) throw new Error(`E_NO_PACKAGE: 本地仓库没有 ${id} 的 .fxp`);
      const existing = this.previewInstalled.get(item.id);
      if (args?.mode === 'install' && existing) {
        throw new Error(`E_CONFLICT: 已安装 ${item.id} v${existing.version}；请走更新（mode=update）`);
      }
      if (args?.mode === 'update' && !existing) {
        throw new Error(`E_NOT_INSTALLED: 未安装 ${item.id}，无法更新`);
      }
      if (existing && existing.version >= String(item.version)) {
        throw new Error(`E_CONFLICT: ${item.id} 已安装 v${existing.version}，候选 v${item.version} 不是更高版本`);
      }
      if (args?.expectSize !== undefined && Number(args.expectSize) !== Number(item.size)) {
        throw new Error('E_SIZE_MISMATCH: 索引声称体积与包字节不符');
      }
      if (args?.expectSha256 && String(args.expectSha256) !== String(item.sha256)) {
        throw new Error('E_HASH_MISMATCH: 索引 sha256 与包字节摘要不符');
      }
      const perms = item.permissions as string[];
      const dangerous = perms.filter((p) => p === 'device' || p === 'system');
      const ticket = `preview-${++this.previewSeq}`;
      const plan = {
        ticket,
        id: item.id,
        name: item.name,
        version: item.version,
        category: item.category,
        runtime: item.runtime,
        permissions: perms,
        dangerousPermissions: dangerous,
        trust: item.trust,
        needsSecondConfirm: item.trust === 'unsigned',
        needsUserConfirm: item.trust === 'unsigned' || dangerous.length > 0,
        mode: existing ? 'update' : 'install',
        replaces: existing ? existing.version : null,
        sha256: item.sha256,
        size: item.size,
        source: `repo:${item.id}`,
        steps: ['SelectPackage', 'TempExtract', 'ValidateManifest', 'ConflictCheck', 'SignatureCheck', 'StaticPrecheck'],
      };
      this.previewPlans.set(ticket, { plan, item: item as unknown as Record<string, unknown> });
      return plan as T;
    }
    if (name === 'plugin_install_commit') {
      const ticket = String(args?.ticket ?? '');
      const staged = this.previewPlans.get(ticket);
      if (!staged) throw new Error('E_NO_PLAN: 没有待安装计划（先调用 plugin_install_inspect）');
      const plan = staged.plan as {
        mode: string; replaces: string | null; trust: string; source: string;
        needsUserConfirm: boolean; sha256: string; size: number;
      };
      if (plan.needsUserConfirm && !args?.confirm) {
        throw new Error('E_NEED_CONFIRM: 未签名包或含危险权限，需要用户二次确认（confirm=true）');
      }
      this.previewPlans.delete(ticket);
      const item = staged.item as unknown as {
        id: string; name: string; version: string; category: string;
        runtime: string; permissions: string[]; trust: string; sha256: string; size: number;
      };
      const old = this.previewInstalled.get(item.id);
      const wasEnabled = old ? !this.previewDisabled.has(old.id) : false;
      this.previewInstalled.set(item.id, { ...item });
      if (plan.mode === 'update' && wasEnabled) this.previewDisabled.delete(item.id);
      else this.previewDisabled.add(item.id);
      return {
        id: item.id,
        name: item.name,
        version: item.version,
        trust: plan.trust,
        enabled: plan.mode === 'update' ? wasEnabled : false,
        mode: plan.mode,
        replaced: plan.replaces,
        sha256: item.sha256,
        size: item.size,
        source: plan.source,
        storage: 'ephemeral',
        path: null,
        problem: null,
      } as T;
    }
    if (name === 'plugin_set_enabled') {
      const id = String(args?.pluginId ?? '');
      const on = Boolean(args?.enabled);
      if (!id) throw new Error('plugin_set_enabled: 缺少 pluginId');
      if (on) this.previewDisabled.delete(id);
      else this.previewDisabled.add(id);
      return {
        pluginId: id,
        enabled: on,
        changed: true,
        disabled: [...this.previewDisabled],
        storage: 'ephemeral',
        preview: true,
      } as T;
    }
    if (name === 'plugin_uninstall') {
      const id = String(args?.pluginId ?? '');
      if (!id) throw new Error('plugin_uninstall: 缺少 pluginId');
      if (!this.previewInstalled.has(id)) {
        throw new Error('E_NOT_INSTALLED: 预览里没有该插件的已安装记录');
      }
      this.previewInstalled.delete(id);
      this.previewDisabled.delete(id);
      return {
        id,
        residue: 0,
        storage: 'ephemeral',
        path: null,
        problem: null,
        preview: true,
      } as T;
    }
    if (name === 'epg_import') {
      return { parsed: 37, stored: 37, channels: 3, preview: true } as T;
    }
    if (name === 'epg_clear') {
      return { deleted: 0, preview: true } as T;
    }
    if (name === 'epg_fetch') {
      // 地址导入由 Windows 壳的 WinHTTP 实现；浏览器预览没有这条通路，明确拒绝而不是伪造成功。
      throw new Error('预览环境无法从地址下载节目单：请用桌面版，或粘贴 / 选择本地 XMLTV');
    }
    // 插件配置：预览环境没有库，回空列表 + `ephemeral`。
    // 不能让它落到末尾的 `unsupported`——设置页会把那条异常画成红字，
    // 「预览模式没有库」看起来就像「功能坏了」。
    if (name === 'plugin_config_list') {
      return {
        items: [...this.previewConfigs].map(([pluginId, config]) => ({
          pluginId, bytes: JSON.stringify(config).length, updatedAt: Date.now(),
        })),
        count: this.previewConfigs.size, storage: 'ephemeral', preview: true,
      } as T;
    }
    if (name === 'plugin_config_get') {
      const id = String(args?.pluginId ?? '');
      const config = this.previewConfigs.get(id) ?? null;
      return { config, updatedAt: config ? Date.now() : null, storage: 'ephemeral', preview: true } as T;
    }
    if (name === 'plugin_config_set') {
      const id = String(args?.pluginId ?? '');
      const config = args?.config;
      if (!id || !config || typeof config !== 'object' || Array.isArray(config)) {
        throw new Error('plugin_config_set: 需要 pluginId 与对象 config');
      }
      this.previewConfigs.set(id, config as Record<string, unknown>);
      return { saved: true, storage: 'ephemeral', preview: true } as T;
    }
    if (name === 'plugin_config_delete') {
      const id = String(args?.pluginId ?? '');
      return { deleted: this.previewConfigs.delete(id), storage: 'ephemeral', preview: true } as T;
    }
    if (name === 'plugin_config_export') {
      return {
        format: 'fluxhub.plugin-config', v: 1, exportedAt: Date.now(), skipped: 0,
        configs: [...this.previewConfigs].map(([pluginId, config]) => ({
          pluginId, config, updatedAt: Date.now(),
        })),
        storage: 'ephemeral', preview: true,
      } as T;
    }
    if (name === 'plugin_config_import') {
      const payload = args?.payload as { v?: number; configs?: Array<{ pluginId: string; config: Record<string, unknown> }> } | undefined;
      if (!payload || payload.v !== 1 || !Array.isArray(payload.configs)) {
        throw new Error('plugin_config_import: 不支持的备份格式');
      }
      for (const item of payload.configs) {
        if (!item?.pluginId || !item.config || typeof item.config !== 'object') {
          throw new Error('plugin_config_import: 备份条目不合法');
        }
        this.previewConfigs.set(item.pluginId, item.config);
      }
      return { applied: payload.configs.length, skipped: [], storage: 'ephemeral', preview: true } as T;
    }
    if (name === 'epg_channels') {
      return { channels: this.epgDemo(0).channels } as T;
    }
    if (name === 'epg_query') {
      const day = Number(args?.day_start_ms ?? 0);
      return { day_start_ms: day, programmes: this.epgDemo(day).programmes } as T;
    }
    if (name === 'subtitle_query') {
      // 浏览器预览：本地词典同款译文，命中即译、未命中只留原文（与原生壳降级口径一致）。
      const dict: Record<string, string> = {
        hello: '你好', world: '世界', play: '播放', pause: '暂停',
        loading: '加载中', ok: '确认', back: '返回', settings: '设置',
        next: '下一个', 'volume up': '音量加',
      };
      const cues = [
        { start_ms: 1000, end_ms: 3000, text: 'hello' },
        { start_ms: 3000, end_ms: 5000, text: 'world' },
        { start_ms: 5000, end_ms: 7000, text: 'play' },
        { start_ms: 7000, end_ms: 9000, text: 'mystery phrase' },
      ].map((c) => ({
        start_ms: c.start_ms, end_ms: c.end_ms, original: c.text,
        translated: dict[c.text.toLowerCase()] ?? null,
        hasTranslation: !!dict[c.text.toLowerCase()],
      }));
      return {
        cues,
        count: cues.length,
        translated: cues.filter((c) => c.hasTranslation).length,
        originalOnly: cues.filter((c) => !c.hasTranslation).length,
        pill: { source: '§7.5 (authoritative per §858)', sizePxAt1080: 26, radius: 6, maxWidthPct: 60, gapToControlsPx: 8, brightBg: 'rgba(0,0,0,.88)', darkBg: 'rgba(0,0,0,.64)', padding: '12x8', maxLines: 2 },
        chain: ['com.acme.translate.local'],
        degraded: false,
        preview: true,
      } as T;
    }
    // ---- S8 阅读器：浏览器预览 mock，结构与 host_api 的 4 个纯函数命令一致 ----
    if (name === 'book_open') {
      // 本地书籍源（只认 local_file 权限语义）；漫画复用同一四方法契约。
      const comic = args?.kind === 'comic';
      const book = comic
        ? { bookId: 'comic-xinghai', title: '星海拾遗', author: '拾遗社', cover: null, kind: 'comic', language: null, chapterCount: 2 }
        : { bookId: 'local-shanju', title: '山居笔记', author: '林涧', cover: 'covers/shanju.png', kind: 'text', language: 'zh', chapterCount: 2 };
      const catalog = comic
        ? [{ chapterId: 'ch-1', index: 0, title: '第一话 · 起航' }, { chapterId: 'ch-2', index: 1, title: '第二话 · 灯塔' }]
        : [{ chapterId: 'ch-1', index: 0, title: '第一章 · 初雪' }, { chapterId: 'ch-2', index: 1, title: '第二章 · 炉边' }];
      return {
        book, catalog, source: 'local_file',
        progressDomain: 's8.reader.book_progress', progressTable: 'book_progress',
        theme: 'warm', preview: true,
      } as T;
    }
    if (name === 'book_chapter') {
      const comic = String(args?.book_id ?? '').startsWith('comic-');
      const chapterId = String(args?.chapter_id ?? 'ch-1');
      const renderer = String(args?.renderer ?? (comic ? 'plain' : 'epub-rich'));
      const rendererId = renderer === 'epub-rich' || renderer === 'rich' || renderer === 'epub'
        ? 'com.acme.renderer.epub-rich' : 'com.acme.renderer.plain';
      const title = comic
        ? (chapterId === 'ch-2' ? '第二话 · 灯塔' : '第一话 · 起航')
        : (chapterId === 'ch-2' ? '第二章 · 炉边' : '第一章 · 初雪');
      const blocks = comic
        ? [{ kind: 'heading', text: title },
           { kind: 'image', src: `comic/xinghai/${chapterId}/p1.png`, alt: '第 1 页', width: 800, height: 1200 },
           { kind: 'image', src: `comic/xinghai/${chapterId}/p2.png`, alt: '第 2 页', width: 800, height: 1200 },
           { kind: 'image', src: `comic/xinghai/${chapterId}/p3.png`, alt: '第 3 页', width: 800, height: 1200 }]
        : [{ kind: 'heading', text: title },
           { kind: 'paragraph', text: '山居的第一个清晨，雪落得很轻。', indent: true },
           { kind: 'paragraph', text: '窗外的松枝压着一层白，风一过便簌簌地掉。', indent: true },
           { kind: 'paragraph', text: '我把炉火拨旺，翻开了随身带来的那本旧书。', indent: true },
           { kind: 'rich', nodes: [{ Text: 'hello world，是书页间夹着的一行批注。' }] }];
      const offset = Number(args?.offset ?? 0);
      return {
        chapter: { bookId: String(args?.book_id ?? 'local-shanju'), chapterId, title },
        rendererId, blocks, count: blocks.length,
        progress: { bookId: String(args?.book_id ?? 'local-shanju'), chapterId, offset, updatedAt: 0 },
        progressDomain: 's8.reader.book_progress', ttsTopic: 'book:text_for_read',
        preview: true,
      } as T;
    }
    if (name === 'translate_selection') {
      // 与 LocalDictProvider 同款词典：命中即译，未命中降级只留原文（不伪造译文）。
      const dict: Record<string, string> = {
        hello: '你好', world: '世界', play: '播放', pause: '暂停',
        loading: '加载中', ok: '确认', back: '返回', settings: '设置',
        next: '下一个', 'volume up': '音量加',
      };
      const text = String(args?.text ?? '');
      const hit = dict[text.toLowerCase()];
      const degraded = !hit;
      return {
        text, translated: hit ?? text, hasTranslation: !degraded, degraded,
        hint: 'plain', pluginId: degraded ? 'none' : 'com.acme.translate.local', time: 0,
        attempts: degraded ? ['exhausted:show-original'] : ['hit:com.acme.translate.local'],
        chain: ['com.acme.translate.local'], originalOnly: degraded, preview: true,
      } as T;
    }
    if (name === 'read_chapter') {
      const text = String(args?.text ?? '');
      // 空文本与原生壳一样明确报错，不伪造朗读指令。
      if (!text.trim()) throw new Error('read_chapter: text is empty, nothing to read');
      return {
        topic: 'book:text_for_read', text, rate: 1, pauseMs: 0, voice: 'default',
        engine: 'local', pending: 1, pluginId: 'com.acme.reader.s8', time: 0, preview: true,
      } as T;
    }
    // ---- 播放列表导入：浏览器预览给演示数据，结构与 host_api 的 m3u_import 一致 ----
    if (name === 'm3u_import') {
      return this.previewPlaylist(String(args?.path ?? 'demo.m3u')) as T;
    }
    if (name === 'm3u_url_import') {
      const url = String(args?.url ?? '').trim();
      if (!/^https?:\/\//i.test(url)) {
        throw new Error('m3u_url_import: 订阅地址需以 http:// 或 https:// 开头');
      }
      if (url.includes('/fail') || url.includes('fail.local')) {
        throw new Error('m3u_url_import: 无法连接订阅地址（浏览器预览模拟失败）');
      }
      return this.previewPlaylist(url) as T;
    }
    // ---- 插槽解析：浏览器预览按 core.mpv 的 manifest 给同样 5 条控制动作 ----
    if (name === 'slots_resolve') {
      const slot = String(args?.slot ?? '');
      const demo: Record<string, ResolvedSlot[]> = {
        control_action: [
          { slot, key: 'seek_backward', plugin_id: 'com.fluxhub.core.mpv', component: null, payload: { action: 'x.fluxhub.player.seek_backward', label: '快退 10s' }, priority: 0, pinned: false },
          { slot, key: 'media_play_pause', plugin_id: 'com.fluxhub.core.mpv', component: null, payload: { action: 'x.fluxhub.player.media_play_pause', label: '播放/暂停' }, priority: 0, pinned: false },
          { slot, key: 'seek_forward', plugin_id: 'com.fluxhub.core.mpv', component: null, payload: { action: 'x.fluxhub.player.seek_forward', label: '快进 10s' }, priority: 0, pinned: false },
          { slot, key: 'media_prev', plugin_id: 'com.fluxhub.core.mpv', component: null, payload: { action: 'x.fluxhub.player.media_prev', label: '上一个' }, priority: 0, pinned: false },
          { slot, key: 'media_next', plugin_id: 'com.fluxhub.core.mpv', component: null, payload: { action: 'x.fluxhub.player.media_next', label: '下一个' }, priority: 0, pinned: false },
        ],
        view: [
          { slot, key: 'player', plugin_id: 'com.fluxhub.core.mpv', component: 'core.player.view', payload: null, priority: 0, pinned: false },
          { slot, key: 'single-column', plugin_id: 'com.fluxhub.core.list-single', component: null, payload: null, priority: 0, pinned: false },
        ],
      };
      return { slot, items: demo[slot] ?? [], overflow: [], preview: true } as T;
    }
    // ---- 遥控器：浏览器预览也走同一套键名与动作 id，否则预览里按音量键毫无反应 ----
    if (name === 'input_key') {
      const key = String(args?.key ?? '');
      const actions: Array<{ id: string; count: number }> = [];
      const volume = /^(Audio)?Volume(Up|Down)$/.test(key);
      if (key === 'AudioVolumeUp' || key === 'VolumeUp') actions.push({ id: 'volume_up', count: 1 });
      else if (key === 'AudioVolumeDown' || key === 'VolumeDown') actions.push({ id: 'volume_down', count: 1 });
      else if (key === 'AudioVolumeMute' || key === 'VolumeMute') actions.push({ id: 'x.fluxhub.player.volume_mute', count: 1 });
      else if (key === 'MediaPlayPause') actions.push({ id: 'x.fluxhub.player.media_play_pause', count: 1 });
      else if (/^[0-9]$/.test(key)) {
        this.previewChannel = `${this.previewChannel}${key}`.slice(-4);
        actions.push({ id: 'x.fluxhub.player.channel_digit', count: 1 });
      }
      return {
        actions,
        pending: this.previewChannel,
        channel: null,
        reason: actions.length === 0 && !volume ? '预览里只支持音量/静音/媒体/数字键' : null,
      } as T;
    }
    if (name === 'input_commit') {
      const n = this.previewChannel ? Number(this.previewChannel) : null;
      this.previewChannel = '';
      return { channel: n } as T;
    }
    if (name === 'input_state') {
      return {
        mode: 'remote',
        pending: this.previewChannel,
        profiles: [{ plugin: 'com.acme.g23pro', model: 'G23 Pro', profile_id: 'com.acme.g23pro' }],
        keyboard: true,
        preview: true,
      } as T;
    }
    // ---- 点播源（source_vod_*，P2b）：预览环境没有壳侧 HTTP 通道，一律明确报错、不伪造成功 ----
    if (name.startsWith('source_vod_')) {
      throw new Error('预览环境无点播源：source_vod_* 只在桌面壳可用');
    }
    // ---- 直播源爬取（source_*）：三态 mock，不一律伪造成功 ----
    // 配置读写 / 发现 / 确认提醒：结构正确的假数据（预览里能走通 UI）；
    // 刷新：明确报错（与 epg_fetch 一致，预览环境不能联网拉源）；回滚：空列表并提示无快照。
    if (name === 'source_config_get') {
      if (!this.previewSourceConfig) this.previewSourceConfig = this.previewSourceSeed();
      return {
        pluginId: String(args?.pluginId ?? 'com.fluxhub.source.iptv'),
        config: this.previewSourceConfig,
        found: true, migrated: false,
        storage: 'ephemeral', path: null, problem: null, preview: true,
      } as T;
    }
    if (name === 'source_config_set') {
      const config = args?.config;
      if (!config || typeof config !== 'object' || Array.isArray(config)) {
        throw new Error('source_config_set: 需要对象 config');
      }
      this.previewSourceConfig = { ...(config as ReturnType<typeof defaultSourceConfig>), version: 2 };
      return {
        pluginId: String(args?.pluginId ?? 'com.fluxhub.source.iptv'),
        saved: true,
        bytes: JSON.stringify(config).length,
        storage: 'ephemeral', path: null, problem: null, preview: true,
      } as T;
    }
    if (name === 'source_discover') {
      if (!this.previewSourceConfig) this.previewSourceConfig = this.previewSourceSeed();
      const dismissed = new Set(this.previewSourceConfig.dismissed);
      const candidates = [
        { id: 'c-1', url: 'https://demo.local/live.m3u', kind: 'm3u', label: '示例 M3U 订阅', trust: 'high', selected: true },
        { id: 'c-2', url: 'https://demo.local/list.txt', kind: 'txt', label: '示例 TXT 列表', trust: 'medium', selected: false },
        { id: 'c-3', url: 'https://demo.local/box.json', kind: 'tvbox', label: '示例 TVBox 配置', trust: 'low', selected: false },
      ].filter((c) => !dismissed.has(c.url));
      return {
        candidates,
        dismissed: [...dismissed],
        epgHints: ['https://demo.local/epg.xml'],
        errors: [],
        preview: true,
      } as T;
    }
    if (name === 'source_refresh') {
      throw new Error('预览环境无法联网采集与验效直播源：请用桌面版');
    }
    if (name === 'source_relay_probe') {
      const url = String(args?.url ?? '').trim();
      if (!url) throw new Error('source_relay_probe: 缺少 url');
      // R65：按请求口径给不同形状的演示回报，让目录分支在预览模式下也能验。
      if (String(args?.format ?? '') === 'catalog') {
        return {
          ok: true, online: true, status: 200, format: 'catalog',
          channels: 3, liveChannels: 2, withAltChannels: 1,
          statusDist: { ok: 2, pending: 1 },
          elapsedMs: 12, preview: true,
        } as T;
      }
      return { ok: true, online: true, status: 200, format: 'm3u', channels: 3, elapsedMs: 12, preview: true } as T;
    }
    if (name === 'source_rollback') {
      return {
        path: 'source:snapshot', encoding: 'utf-8', gbkDetected: false,
        warning: '预览模式无快照，返回空列表', count: 0, total: 0, truncated: false,
        groups: [], items: [], preview: true,
      } as T;
    }
    if (name === 'source_refresh_pause' || name === 'source_refresh_resume') {
      return { paused: name === 'source_refresh_pause', preview: true } as T;
    }
    if (name === 'source_candidate_dismiss') {
      const url = String(args?.url ?? '').trim();
      if (!url) throw new Error('source_candidate_dismiss: 缺少 url');
      if (!this.previewSourceConfig) this.previewSourceConfig = this.previewSourceSeed();
      if (!this.previewSourceConfig.dismissed.includes(url)) this.previewSourceConfig.dismissed.push(url);
      return { dismissed: true, url, preview: true } as T;
    }
    if (name === 'source_alert_ack') {
      if (!this.previewSourceConfig) this.previewSourceConfig = this.previewSourceSeed();
      const sourceId = args?.sourceId ? String(args.sourceId) : '';
      let cleared = 0;
      for (const h of this.previewSourceConfig.health) {
        if (h.notified > 0 && (!sourceId || String(h.s) === sourceId)) {
          h.notified = 0;
          cleared += 1;
        }
      }
      return { notified: 0, cleared, preview: true } as T;
    }
    // ---- 观看记录（kv watch_history，P1）：预览用内存镜像走通 UI；真落盘只在宿主 ----
    if (name === 'watch_progress_save') {
      const url = String(args?.url ?? '').trim();
      if (!url) throw new Error('watch_progress_save: url required');
      const now = Date.now();
      const title = String(args?.title ?? '').trim();
      const source = String(args?.source ?? '').trim();
      const episodeLabel = String(args?.episodeLabel ?? '').trim();
      const key = previewWatchKey(url, args?.source, args?.episodeId, args?.sourceId, args?.seriesId);
      const posIn = Math.max(0, Math.min(0x7fffffff, Math.floor(Number(args?.positionMs ?? 0) || 0)));
      const durIn = Math.floor(Number(args?.durationMs ?? 0) || 0);
      const ended = args?.ended === true;
      const finishedIn = args?.finished === true;
      const idx = this.previewWatch.findIndex((w) => w.key === key);
      let item: Record<string, unknown>;
      if (idx >= 0) {
        const old = this.previewWatch[idx];
        const oldDur = Math.max(0, Number(old.durationMs ?? 0) || 0);
        const oldOpen = old.endedAt === null;
        const dur = durIn > 0 ? durIn : oldDur;
        const pos = dur > 0 ? Math.min(posIn, dur) : posIn;
        const finished = finishedIn || (dur > 0 && pos * 100 >= dur * 90);
        const plays = Number(old.plays ?? 0) + (ended && oldOpen && finished ? 1 : 0);
        const lastStartedAt = !ended && !oldOpen ? now : Number(old.lastStartedAt ?? now);
        item = {
          ...old,
          url,
          ...(title ? { title } : {}),
          ...(source ? { source } : {}),
          ...(args?.sourceId ? { sourceId: String(args.sourceId) } : {}),
          ...(args?.seriesId ? { seriesId: String(args.seriesId) } : {}),
          ...(args?.episodeId ? { episodeId: String(args.episodeId) } : {}),
          ...(episodeLabel ? { episodeLabel } : {}),
          lastStartedAt,
          endedAt: ended ? Math.max(now, lastStartedAt) : null,
          updatedAt: now,
          positionMs: pos,
          durationMs: dur,
          plays,
          finished,
        };
        this.previewWatch[idx] = item;
      } else {
        const dur = durIn > 0 ? durIn : 0;
        const finished = finishedIn || (dur > 0 && posIn * 100 >= dur * 90);
        item = {
          id: `w-${now}-${++this.previewWatchSeq}`,
          key,
          title,
          url,
          kind: 'vod',
          source: source || 'unknown',
          sourceId: args?.sourceId ? String(args.sourceId) : null,
          seriesId: args?.seriesId ? String(args.seriesId) : null,
          episodeId: args?.episodeId ? String(args.episodeId) : null,
          episodeLabel,
          startedAt: now,
          lastStartedAt: now,
          endedAt: ended ? now : null,
          updatedAt: now,
          positionMs: posIn,
          durationMs: dur,
          plays: ended && finished ? 1 : 0,
          finished,
        };
        this.previewWatch.push(item);
        this.previewWatch.sort((a, b) => Number(a.updatedAt) - Number(b.updatedAt));
        if (this.previewWatch.length > 100) this.previewWatch.splice(0, this.previewWatch.length - 100);
      }
      return { saved: true, item, total: this.previewWatch.length, preview: true } as T;
    }
    if (name === 'watch_history_recent') {
      const kind = String(args?.kind ?? '').trim();
      const rawLimit = args?.limit === undefined ? 20 : Math.floor(Number(args.limit));
      const limit = Math.max(1, Math.min(100, Number.isFinite(rawLimit) ? rawLimit : 20));
      const filtered = this.previewWatch
        .filter((w) => !kind || w.kind === kind)
        .slice()
        .sort((a, b) => Number(b.updatedAt) - Number(a.updatedAt));
      return { ns: 'watch_history', items: filtered.slice(0, limit), total: filtered.length, preview: true } as T;
    }
    if (name === 'watch_history_remove') {
      const all = args?.all === true;
      const id = String(args?.id ?? '').trim();
      if (!all && !id) throw new Error('watch_history_remove: id or all required');
      const before = this.previewWatch.length;
      if (all) this.previewWatch = [];
      else this.previewWatch = this.previewWatch.filter((w) => w.id !== id);
      return { removed: before - this.previewWatch.length, total: this.previewWatch.length, preview: true } as T;
    }
    // ---- 播放：预览模式没有原生视频面，给一个成功的占位回包（真起播只在桌面壳） ----
    if (name === 'play_open') {
      const path = String(args?.path ?? '');
      if (!path) throw new Error('play_open: 缺少 path');
      return { opened: true, embedded: args?.embedded !== false, path, title: String(args?.title ?? ''), preview: true } as T;
    }
    // ---- com.acme.local-file：浏览器预览给演示条目（真扫描只在桌面壳读得到磁盘） ----
    if (name === 'local_scan') {
      const p = String(args?.path ?? '').trim();
      if (!p) throw new Error('local_scan: 缺少本地目录路径');
      if (/\.(mp4|mkv|avi|ts|flv|webm|mov|m4v|wmv|mpg|mpeg|mp3|flac|wav|aac|m4a|ogg|opus)$/i.test(p)) {
        const name = p.split(/[\\/]/).filter(Boolean).pop() ?? p;
        const audio = /\.(mp3|flac|wav|aac|m4a|ogg|opus)$/i.test(name);
        const group = audio ? '本地音频' : '本地视频';
        const items = [{ index: 0, id: 'local-dl-1', title: name.replace(/\.[^.]+$/, ''), url: p, group, logo: null }];
        return {
          path: p, encoding: 'local', gbkDetected: false, warning: null,
          count: 1, total: 1, truncated: false, groups: [{ name: group, count: 1 }],
          items, source: 'local-file', booksSkipped: 0, dirsVisited: 0, preview: true,
        } as T;
      }
      const items = [
        { index: 0, id: 'local-demo-1', title: '示例电影', url: 'D:/demo/movie.mp4', group: '本地视频', logo: null },
        { index: 1, id: 'local-demo-2', title: '示例剧集 01', url: 'D:/demo/series/01.mkv', group: '本地视频', logo: null },
        { index: 2, id: 'local-demo-3', title: '示例音乐', url: 'D:/demo/music.mp3', group: '本地音频', logo: null },
      ];
      return {
        path: p, encoding: 'local', gbkDetected: false, warning: null,
        count: items.length, total: items.length, truncated: false,
        groups: [{ name: '本地视频', count: 2 }, { name: '本地音频', count: 1 }],
        items, source: 'local-file', booksSkipped: 0, dirsVisited: 1, preview: true,
      } as T;
    }
    // ---- com.acme.tts：浏览器预览用 Web Speech API 真发声（原生壳走系统 SAPI） ----
    if (name === 'tts_speak') {
      const text = String(args?.text ?? '');
      if (!text.trim()) throw new Error('tts_speak: 没有可朗读的文本');
      const synth = typeof window !== 'undefined' ? window.speechSynthesis : undefined;
      if (!synth || typeof SpeechSynthesisUtterance === 'undefined') {
        throw new Error('tts_speak: 当前环境没有系统语音');
      }
      const rate = Math.min(3, Math.max(0.5, Number(args?.rate ?? 1) || 1));
      const voice = String(args?.voice ?? 'default');
      synth.cancel();
      const u = new SpeechSynthesisUtterance(text);
      u.rate = rate;
      if (voice && voice !== 'default') {
        const v = synth.getVoices().find((x) => x.name === voice);
        if (v) u.voice = v;
      }
      synth.speak(u);
      return {
        speaking: true, engine: 'web', voice, rate, chars: text.length,
        topic: 'book:text_for_read', pluginId: 'com.acme.tts', preview: true,
      } as T;
    }
    if (name === 'tts_stop') {
      window.speechSynthesis?.cancel();
      return { speaking: false, engine: 'web', stopped: true, preview: true } as T;
    }
    if (name === 'tts_status') {
      const speaking = !!window.speechSynthesis?.speaking;
      return { speaking, engine: 'web', voice: 'default', rate: 1, chars: 0, elapsedMs: 0, available: true, preview: true } as T;
    }
    if (name === 'tts_voices') {
      const voices = (window.speechSynthesis?.getVoices() ?? []).map((v) => ({ name: v.name, culture: v.lang }));
      return { engine: 'web', voices, neural: false, preview: true } as T;
    }
    // ---- com.acme.download-direct：预览用内存假任务演示进度/暂停/取消撤销（真下载只在桌面壳） ----
    if (name.startsWith('download_')) {
      return this.previewDownloadCommand(name, args) as T;
    }
    throw new Error(`unsupported in browser preview: ${name}`);
  }

  onNativeEvent(callback: (event: NativeEvent) => void): () => void {
    this.events.add(callback);
    return () => this.events.delete(callback);
  }

  async nativeMenu() {
    return { ok: false, error: 'native menu is unavailable in browser preview' };
  }

  async setSubtitle() {
    return { ok: false, error: 'native player is unavailable in browser preview' };
  }
}

export function createBridge(): HostBridge {
  if (window.qt?.webChannelTransport && window.QWebChannel) return new QtBridge();
  if (window.__TAURI_INTERNALS__) return new TauriBridge();
  if (detectWebKit()) return new WebKitBridge();
  return new BrowserBridge();
}

export const bridge = createBridge();
export type { HostBridge, PluginMeta, NativeEvent, HoleRect, HitRegion } from './types';
