<script lang="ts">
  /**
   * 下载面板（三下载引擎的统一前端入口）。
   *
   * - `com.acme.download-direct` 直链：Windows 壳 `download.rs` WinHTTP 流式 GET；
   * - `com.acme.fluxdown` HLS/m3u8：壳 `fluxdown.rs` 用 FFmpeg（或外部 fluxdown）封装成 mp4；
   * - `com.acme.gallery-dl` 图站：壳 `gallery_dl.rs` 调外部 gallery-dl 进程。
   *
   * 这里只做：填地址 → 按地址选引擎发 `*_start`，轮询三份 `*_list` 汇总任务，
   * 按状态给 暂停/继续/取消/撤销/重试/移除；直链与 FluxDown 完成后可「直接播放」或
   * 「入库」到播放列表（gallery-dl 产出的是目录，不提供单文件按钮）。
   */
  import { onMount } from 'svelte';
  import { bridge } from '../bridge';
  import { bridgeStore } from '../stores/bridgeStore';
  import { cancelVoiceForPlayback } from '../stores/remote';
  import { setPlayerContext } from '../stores/playerContext';
  import { fmtBytes } from '../format';
  import UiIcon from './UiIcon.svelte';
  import { tooltip as tip } from '../a11y/tooltip';

  type Engine = 'direct' | 'fluxdown' | 'gallery-dl';

  interface DlTask {
    id: string;
    url: string;
    fileName: string;
    savePath: string;
    state: 'queued' | 'running' | 'paused' | 'done' | 'failed' | 'cancelled';
    bytesDone: number;
    bytesTotal: number;
    percent: number;
    speedBps: number;
    error: string | null;
    undoRemainingMs: number;
    engine?: Engine;
    pluginId?: string;
    createdMs?: number;
  }

  interface DlList {
    tasks: DlTask[];
    dir?: string;
    undoWindowMs?: number;
    preview?: boolean;
  }

  let { onImport }: { onImport?: (path: string) => Promise<void> | void } = $props();

  const ENGINE_LABEL: Record<Engine, string> = {
    direct: '直链',
    fluxdown: 'FluxDown',
    'gallery-dl': 'gallery-dl',
  };
  const ENGINE_PLUGIN: Record<Engine, string> = {
    direct: 'com.acme.download-direct',
    fluxdown: 'com.acme.fluxdown',
    'gallery-dl': 'com.acme.gallery-dl',
  };
  /** gallery-dl 站点域名（与内核 seam::download::GALLERY_SITE_PATTERNS 同口径）。 */
  const GALLERY_HOSTS = [
    'pixiv.net', 'danbooru.donmai.us', 'gelbooru.com', 'e-hentai.org', 'exhentai.org',
    'nhentai.net', 'twitter.com', 'x.com', 'instagram.com', 'tumblr.com',
    'deviantart.com', 'artstation.com', 'fanbox.cc', 'seiga.nicovideo.jp',
  ];

  let url = $state('');
  let tasks = $state.raw<DlTask[]>([]);
  let dir = $state('');
  let err = $state('');
  let notice = $state('');
  let busy = $state(false);
  let playBusy = $state('');
  /** 单任务操作在途锁（暂停/取消/继续/重试/撤销/移除）：防连点重复下发同一动作。 */
  let actBusy = $state('');
  let unsupported = $state(false);
  let alive = true;
  let timer: ReturnType<typeof setInterval> | null = null;
  /** 列表轮询请求序号：慢响应只让最新一次刷新写状态，防止旧列表回写造成进度倒退/任务闪没。 */
  let refreshSeq = 0;

  const STATE_LABEL: Record<DlTask['state'], string> = {
    queued: '排队中',
    running: '下载中',
    paused: '已暂停',
    done: '已完成',
    failed: '失败',
    cancelled: '已取消',
  };

  const hasTasks = $derived(tasks.length > 0);
  const activeCount = $derived(tasks.filter((t) => t.state === 'running' || t.state === 'queued').length);

  function engineOf(t: DlTask): Engine {
    return t.engine ?? 'direct';
  }

  function pluginIdOf(t: DlTask): string {
    return t.pluginId ?? ENGINE_PLUGIN[engineOf(t)];
  }

  function fmtSpeed(bps: number): string {
    return bps > 0 ? `${fmtBytes(bps)}/s` : '';
  }

  function reasonOf(e: unknown): string {
    const m = String((e as Error)?.message ?? e ?? '').trim();
    return m || '未知错误';
  }

  function isUnsupported(msg: string): boolean {
    return /(unsupported|unknown command|not supported)/i.test(msg);
  }

  /** 按地址选引擎：m3u8/HLS → FluxDown；图站域名 → gallery-dl；其余直链。 */
  function detectEngine(raw: string): Engine {
    let host = '';
    try {
      host = new URL(raw).hostname.toLowerCase();
    } catch {
      host = '';
    }
    if (host && GALLERY_HOSTS.some((h) => host === h || host.endsWith(`.${h}`))) return 'gallery-dl';
    const path = raw.split(/[?#]/)[0].toLowerCase();
    if (path.endsWith('.m3u8') || /\/hls\//.test(path)) return 'fluxdown';
    return 'direct';
  }

  async function fetchList(cmd: string, seq: number): Promise<DlTask[]> {
    try {
      const r = await bridge.sendCommand<DlList>(cmd, {});
      if (seq === refreshSeq && cmd === 'download_list' && typeof r?.dir === 'string' && r.dir) dir = r.dir;
      return Array.isArray(r?.tasks) ? r.tasks : [];
    } catch (e) {
      const msg = reasonOf(e);
      if (seq === refreshSeq && cmd === 'download_list') {
        if (isUnsupported(msg)) unsupported = true;
        else err = msg;
      }
      // 另外两引擎的列表：旧宿主 / 未上架环境没有命令时按空处理，不刷屏报错。
      return [];
    }
  }

  async function refresh(): Promise<void> {
    if (unsupported) return;
    const seq = ++refreshSeq;
    const [direct, flux, gallery] = await Promise.all([
      fetchList('download_list', seq),
      fetchList('fluxdown_list', seq),
      fetchList('gallerydl_list', seq),
    ]);
    if (!alive || seq !== refreshSeq) return;
    const merged = [...direct, ...flux, ...gallery];
    merged.sort((a, b) => (b.createdMs ?? 0) - (a.createdMs ?? 0));
    tasks = merged;
  }

  async function start(): Promise<void> {
    if (busy) return;
    const u = url.trim();
    if (!u) {
      err = '请先填下载地址（直链 / m3u8 / 图站链接）';
      return;
    }
    if (!/^https?:\/\//i.test(u)) {
      err = '只支持 http / https 地址';
      return;
    }
    const engine = detectEngine(u);
    const cmd = engine === 'fluxdown' ? 'fluxdown_start' : engine === 'gallery-dl' ? 'gallerydl_start' : 'download_start';
    busy = true;
    err = '';
    notice = '';
    try {
      await bridge.sendCommand(cmd, { url: u });
      if (!alive) return;
      url = '';
      await refresh();
    } catch (e) {
      if (alive) err = reasonOf(e);
    } finally {
      if (alive) busy = false;
    }
  }

  async function act(action: string, t: DlTask): Promise<void> {
    if (actBusy) return;
    const engine = engineOf(t);
    const cmd = engine === 'direct'
      ? `download_${action}`
      : engine === 'fluxdown'
        ? `fluxdown_${action}`
        : `gallerydl_${action}`;
    err = '';
    notice = '';
    actBusy = t.id;
    try {
      await bridge.sendCommand(cmd, { id: t.id });
      if (!alive) return;
      await refresh();
    } catch (e) {
      if (alive) err = reasonOf(e);
    } finally {
      if (alive) actBusy = '';
    }
  }

  /** 已完成任务 → 直接起播（内置播放页）：本地文件不经中继，mpv 直接读盘。 */
  async function playDone(t: DlTask): Promise<void> {
    if (playBusy) return;
    if (!t.savePath) {
      err = '任务没有保存路径，无法播放';
      return;
    }
    err = '';
    notice = '';
    playBusy = t.id;
    try {
      // X1′：下载完成直接播的是本地视频 → 起播前声明点播观看。
      setPlayerContext({ title: t.fileName, url: t.savePath, startMs: 0, watch: 'vod' });
      // P0-A：起播前先取消在听的语音（本地作废 + 壳侧 cancel）；壳侧 play_open 也兜底。
      await cancelVoiceForPlayback();
      await bridge.sendCommand('play_open', { path: t.savePath, title: t.fileName, embedded: true, relay: false });
      if (!alive) return;
      notice = `已请求播放：${t.fileName}`;
    } catch (e) {
      if (alive) err = `无法播放：${reasonOf(e)}`;
    } finally {
      if (alive) playBusy = '';
    }
  }

  /** 已完成任务 → 入库到播放列表（com.acme.local-file 单文件扫描；由 PlaylistImport 合并）。 */
  async function importDone(t: DlTask): Promise<void> {
    if (playBusy) return;
    if (!t.savePath) {
      err = '任务没有保存路径，无法入库';
      return;
    }
    if (!onImport) {
      err = '当前页面没有播放列表上下文，无法入库';
      return;
    }
    err = '';
    notice = '';
    playBusy = t.id;
    try {
      await onImport(t.savePath);
      if (!alive) return;
      notice = `已入库：${t.fileName}`;
    } catch (e) {
      if (alive) err = `入库失败：${reasonOf(e)}`;
    } finally {
      if (alive) playBusy = '';
    }
  }

  onMount(() => {
    void refresh();
    timer = setInterval(() => {
      if (activeCount > 0 || tasks.some((t) => t.state === 'cancelled' && t.undoRemainingMs > 0)) {
        void refresh();
      }
    }, 700);
    return () => {
      alive = false;
      if (timer) clearInterval(timer);
    };
  });

  function statusLine(t: DlTask): string {
    const parts: string[] = [STATE_LABEL[t.state] ?? t.state];
    if (t.state === 'running') {
      if (engineOf(t) === 'gallery-dl') {
        parts.push('抓取中');
      } else {
        if (t.percent > 0) parts.push(`${t.percent.toFixed(0)}%`);
        if (t.bytesTotal > 0) parts.push(`${fmtBytes(t.bytesDone)} / ${fmtBytes(t.bytesTotal)}`);
        else if (t.bytesDone > 0) parts.push(fmtBytes(t.bytesDone));
        const sp = fmtSpeed(t.speedBps);
        if (sp) parts.push(sp);
      }
    } else if (t.state === 'paused' || t.state === 'queued') {
      if (t.bytesDone > 0) parts.push(fmtBytes(t.bytesDone));
    } else if (t.state === 'done') {
      if (t.bytesDone > 0) parts.push(fmtBytes(t.bytesDone));
      else if (engineOf(t) === 'gallery-dl') parts.push('图集已保存');
    } else if (t.state === 'cancelled') {
      const s = Math.max(0, t.undoRemainingMs) / 1000;
      parts.push(s > 0 ? `${s.toFixed(1)} 秒内可撤销` : '即将清理');
    }
    return parts.join(' · ');
  }
</script>

<section class="dl" aria-label="下载">
  <div class="dl-head">
    <div class="dl-title">
      <b>下载</b>
      <span>链接直落本机，统一进度与取消</span>
    </div>
    {#if activeCount > 0}
      <span class="dl-badge" role="status">下载中 {activeCount}</span>
    {/if}
  </div>

  <div class="dl-row">
    <input
      class="dl-url"
      bind:value={url}
      placeholder="粘贴直链 / .m3u8 / 图站链接…"
      spellcheck="false"
      aria-label="下载地址"
      disabled={unsupported}
      onkeydown={(e) => {
        if (e.key === 'Enter') void start();
      }}
    />
    <button class="v-btn sm primary dl-go" onclick={() => void start()} disabled={busy || unsupported || !$bridgeStore.ready}>
      下载
    </button>
  </div>

  {#if unsupported}
    <p class="dl-hint">当前宿主没有下载能力（旧版桌面壳或未连接）。</p>
  {:else if !hasTasks}
    <details class="dl-more">
      <summary>保存位置与引擎</summary>
      <p class="dl-hint" title={dir}>
        {dir ? `默认保存到：${dir} · ` : ''}按地址自动选引擎：直链 / .m3u8 → FluxDown · 图站 → gallery-dl。
        支持暂停续传、HLS 转 MP4 与 gallery-dl 图集；由 com.acme.download-direct 插件提供。
      </p>
    </details>
  {/if}

  {#if err}
    <div class="banner err" role="alert">
      <span class="msg">{err}</span>
      <button class="dl-x" aria-label="关闭错误提示" onclick={() => (err = '')} use:tip={{ text: '关闭错误提示', placement: 'bottom' }}><UiIcon name="close" size={13} /></button>
    </div>
  {/if}
  {#if notice}
    <p class="dl-ok" role="status">{notice}</p>
  {/if}

  {#if hasTasks}
    <ul class="dl-list">
      {#each tasks as t (t.id)}
        {@const engine = engineOf(t)}
        <li class="dl-item" class:done={t.state === 'done'} class:failed={t.state === 'failed'}>
          <div class="dl-main">
            <div class="dl-name-row">
              <b class="dl-name" title={t.savePath || t.fileName}>{t.fileName}</b>
              <span class="dl-eng" data-engine={engine} title={`引擎：${ENGINE_LABEL[engine]} · 插件 ID：${pluginIdOf(t)}`}>{ENGINE_LABEL[engine]}</span>
              <span class="dl-state" data-state={t.state}>{statusLine(t)}</span>
            </div>
            <div class="dl-bar" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow={Math.round(t.percent)} aria-label={`${t.fileName} 下载进度`}>
              <i class="dl-fill" style={`width:${Math.max(0, Math.min(100, t.state === 'done' ? 100 : t.percent))}%`}></i>
            </div>
            <div class="dl-sub">
              {#if t.state === 'failed' && t.error}
                <span class="dl-err" title={t.error}>{t.error}</span>
              {:else if t.state === 'done'}
                <span class="dl-path" title={t.savePath}>{t.savePath}</span>
              {:else}
                <span class="dl-path" title={t.url}>{t.url}</span>
              {/if}
            </div>
          </div>
          <div class="dl-acts">
            {#if t.state === 'running' || t.state === 'queued'}
              {#if engine === 'direct'}
                <button class="v-btn sm ghost" onclick={() => void act('pause', t)} disabled={actBusy === t.id}>暂停</button>
              {/if}
              <button class="v-btn sm ghost" onclick={() => void act('cancel', t)} disabled={actBusy === t.id}>取消</button>
            {:else if t.state === 'paused'}
              <button class="v-btn sm" onclick={() => void act('resume', t)} disabled={actBusy === t.id}>继续</button>
              <button class="v-btn sm ghost" onclick={() => void act('cancel', t)} disabled={actBusy === t.id}>取消</button>
            {:else if t.state === 'failed'}
              {#if engine === 'direct'}
                <button class="v-btn sm" onclick={() => void act('resume', t)} disabled={actBusy === t.id}>重试</button>
              {/if}
              <button class="v-btn sm ghost" onclick={() => void act('remove', t)} disabled={actBusy === t.id}>移除</button>
            {:else if t.state === 'cancelled'}
              {#if engine === 'direct' && t.undoRemainingMs > 0}
                <button class="v-btn sm" onclick={() => void act('undo', t)} disabled={actBusy === t.id}>撤销</button>
              {/if}
              <button class="v-btn sm ghost" onclick={() => void act('remove', t)} disabled={actBusy === t.id}>移除</button>
            {:else}
              {#if engine !== 'gallery-dl'}
                <button class="v-btn sm primary" onclick={() => void playDone(t)} disabled={playBusy === t.id || actBusy === t.id || !$bridgeStore.ready}
                  use:tip={{ text: '直接用内置播放页播放这个本地文件', placement: 'top' }}><UiIcon name="play" size={13} /> 直接播放</button>
                <button class="v-btn sm" onclick={() => void importDone(t)} disabled={playBusy === t.id || actBusy === t.id || !$bridgeStore.ready}
                  use:tip={{ text: '加入当前播放列表（已下载文件入库）', placement: 'top' }}><UiIcon name="upload" size={13} /> 入库</button>
              {/if}
              <button class="v-btn sm ghost" onclick={() => void act('remove', t)} disabled={actBusy === t.id}>移除</button>
            {/if}
          </div>
        </li>
      {/each}
    </ul>
  {/if}
</section>

<style>
  .dl {
    flex: none; display: flex; flex-direction: column; gap: 8px; padding: 10px 12px;
    border: 1px solid var(--card-border); border-radius: 10px; background: var(--card-bg);
    min-height: 0;
  }
  .dl-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  .dl-title { display: flex; align-items: baseline; gap: 8px; min-width: 0; flex-wrap: wrap; }
  .dl-title b { font-size: var(--fs-12); font-weight: 600; color: var(--text-1); }
  .dl-title span { font-size: var(--fs-11); color: var(--text-2); }
  /* accent 作 10–11px 小字在 accent-soft 上只有 3.92:1：字退回 text-1，强调交给软底 + 1px 内环；
     信息性小字统一升到 11 档（--fs-10 只留给装饰性 caret / kbd）。 */
  .dl-badge {
    flex: none; height: 20px; line-height: 20px; padding: 0 7px; border-radius: 999px;
    background: var(--accent-soft); color: var(--text-1); font-size: var(--fs-11); font-weight: 600;
    box-shadow: inset 0 0 0 1px var(--accent-edge);
  }
  .dl-row { display: flex; gap: 6px; }
  .dl-url {
    flex: 1 1 auto; min-width: 0; height: 32px; padding: 0 10px;
    border: 1px solid var(--btn-border); border-radius: 8px;
    background: var(--bg-app); color: var(--text-1);
    font: var(--fs-12) ui-monospace, SFMono-Regular, Menlo, monospace;
  }
  .dl-url::placeholder { color: var(--text-2); }
  .dl-url:hover { border-color: var(--card-border-strong); }
  .dl-url:focus { border-color: var(--accent); }
  .dl-go { min-height: 32px; padding: 0 16px; }
  .dl-hint { margin: 0; color: var(--text-2); font-size: var(--fs-11); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .dl-more summary { cursor: pointer; color: var(--text-2); font-size: var(--fs-11); }
  .dl-more .dl-hint { margin-top: 4px; overflow: visible; white-space: normal; line-height: 1.6; }
  .dl-ok { margin: 0; color: var(--ok-fg); font-size: var(--fs-11); overflow-wrap: anywhere; }
  .banner {
    display: flex; align-items: center; justify-content: space-between; gap: 8px;
    padding: 5px 8px; border-radius: 7px; font-size: var(--fs-11);
  }
  .banner.err { background: var(--err-soft); color: var(--err-fg); }
  .banner .msg { min-width: 0; overflow-wrap: anywhere; }
  .dl-x {
    flex: none; border: 0; background: transparent; color: inherit; cursor: pointer;
    font: inherit; padding: 0 2px; opacity: .7;
  }
  .dl-x:hover { opacity: 1; }
  .dl-list {
    list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 6px;
    max-height: 168px; overflow: auto;
  }
  .dl-item {
    display: flex; align-items: center; gap: 8px; padding: 6px 8px;
    border: 1px solid var(--card-border); border-radius: 8px; background: var(--bg-app);
  }
  .dl-item.done { border-color: var(--ok-fg); }
  .dl-item.failed { border-color: var(--err-fg); }
  .dl-main { flex: 1 1 auto; min-width: 0; display: flex; flex-direction: column; gap: 3px; }
  .dl-name-row { display: flex; align-items: baseline; gap: 6px; min-width: 0; }
  .dl-name {
    min-width: 0; font-size: var(--fs-12); font-weight: 600; color: var(--text-1);
    overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
  }
  .dl-eng {
    flex: none; font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace;
    padding: 0 5px; border-radius: 4px; border: 1px solid var(--card-border); color: var(--text-2);
  }
  .dl-eng[data-engine='fluxdown'] { color: var(--text-1); border-color: var(--accent-edge); background: var(--accent-soft); }
  .dl-eng[data-engine='gallery-dl'] { color: var(--text-1); }
  .dl-state { flex: none; margin-left: auto; font-size: var(--fs-11); color: var(--text-2); white-space: nowrap; }
  .dl-item.done .dl-state { color: var(--ok-fg); }
  .dl-item.failed .dl-state { color: var(--err-fg); }
  .dl-bar { height: 4px; border-radius: 999px; background: var(--track-bg); overflow: hidden; }
  .dl-fill { display: block; height: 100%; border-radius: inherit; background: var(--accent); transition: width 200ms linear; }
  .dl-item.done .dl-fill { background: var(--ok-fg); }
  .dl-item.failed .dl-fill { background: var(--err-fg); }
  .dl-sub { font-size: var(--fs-11); color: var(--text-2); min-width: 0; }
  .dl-path, .dl-err { display: block; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .dl-err { color: var(--err-fg); overflow-wrap: anywhere; white-space: normal; }
  .dl-acts { flex: none; display: flex; align-items: center; gap: 4px; }
  @media (max-width: 560px) {
    .dl-item { flex-direction: column; align-items: stretch; }
    .dl-acts { justify-content: flex-end; }
  }

  /* ── 视觉打磨层：面板层次、输入焦点与任务行反馈 ── */
  .dl {
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  :global([data-theme="C"]) .dl { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .dl-url {
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .dl-url:focus {
    outline: none;
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .dl-item {
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease), background-color 140ms var(--ease);
  }
  .dl-item:hover { box-shadow: 0 2px 6px rgba(0, 0, 0, .16); }
  :global([data-theme="C"]) .dl-item:hover { box-shadow: 0 2px 6px rgba(11, 18, 32, .08); }
  .dl-badge, .dl-eng {
    transition: background-color 140ms var(--ease), border-color 140ms var(--ease), color 140ms var(--ease);
  }
  .dl-more summary { transition: color 140ms var(--ease); }
  .dl-more summary:hover { color: var(--accent); }
  .dl-x {
    border-radius: 6px;
    transition: opacity 140ms var(--ease), background-color 140ms var(--ease);
  }
  .dl-x:hover { background: var(--surface-2); }
  .banner.err { box-shadow: 0 1px 2px rgba(0, 0, 0, .12); }
  :global([data-theme="C"]) .banner.err { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
</style>
