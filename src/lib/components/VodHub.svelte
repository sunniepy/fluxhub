<script lang="ts">
  /**
   * 点播页（ vod.md §5.5，P2c ）：配置 → 探活 → 入库 → 浏览/搜索 → 详情/分集 → 起播。
   *
   * - 片库是壳侧进程内投影（不落盘）：重启后片库为空，页面提示重新「探活并入库」；
   * - 「观看记录」分段读 `watch_history_recent`（watchStore），可续播 / 移除 / 清空（二次确认）；
   * - 起播链（R5）：`source_vod_resolve` → `setPlayerContext({watch:'vod', source:'vodhub', …})`
   *   → `play_open {path, title, embedded:true, relay:false, headers, start_ms?}` → 等 `player:opened`；
   * - 下一集（D14）：当前集已看完且有下一集 → 主按钮变「下一集：…」，以新 `episodeId`、`startMs: 0` 起播；
   * - 与直播源爬取彻底独立：不引用直播源 store、不调用直播源爬取命令（P1-5 边界）。
   */
  import { onMount } from 'svelte';
  import { get } from 'svelte/store';
  import { bridge } from '../bridge';
  import { modalFocus } from '../a11y/modalFocus';
  import { formatDuration } from '../format';
  import {
    VOD_CONFIG_MAX_BYTES,
    VOD_PLUGIN_ID,
    clearVodSearch,
    commitVodSources,
    configBytes,
    defaultVodConfig,
    discoverVodSources,
    fetchVodDetail,
    loadVodBrowse,
    normalizeVodConfig,
    probeVodSources,
    readVodConfig,
    reloadVodBrowseFromLibrary,
    resolveVodTarget,
    runVodSearch,
    saveVodConfig,
    showMoreVodBrowse,
    showMoreVodSearch,
    validateVodConfig,
    vodBrowse,
    vodConfig,
    vodDiscoverReport,
    vodEpisodeLabel,
    vodLibrary,
    vodNextEpisode,
    vodProbeElapsed,
    vodProbes,
    vodSearch,
    vodWatchForEpisode,
    vodWatchForMovie,
    vodWatchProgressText,
    type VodCandidate,
    type VodDetail,
    type VodEpisode,
    type VodHubConfig,
    type VodItem,
    type VodPlayTarget,
    type VodResolveTarget,
  } from '../stores/vodStore';
  import {
    watchHistory,
    loadWatchHistory,
    removeWatchItem,
    clearWatchHistory,
    resumeMs,
    type WatchItem,
  } from '../stores/watchStore';
  import { setPlayerContext } from '../stores/playerContext';
  import { denyPlayback, clearPlaybackDenied } from '../stores/playbackDenied';

  type NoticeKind = 'ok' | 'warn' | 'err';
  type PlayCtx = { source?: string; sourceId?: string; seriesId?: string; episodeId?: string; episodeLabel?: string };

  let tab = $state<'library' | 'history'>('library');
  let notice = $state<{ kind: NoticeKind; text: string } | null>(null);
  let busy = $state('');
  let playing = $state(false);
  let kwDraft = $state('');
  let clearConfirm = $state(false);

  // 配置抽屉（草稿只活在抽屉里：表单与高级 JSON 两路，保存时才写 plugin_config）
  let configOpen = $state(false);
  let cfgDraft = $state<VodHubConfig>(defaultVodConfig());
  let cfgJson = $state('');
  let jsonEdited = $state(false);
  let cfgError = $state('');
  let probePicked = $state<string[]>([]);

  // 详情抽屉
  let detailItem = $state<VodItem | null>(null);
  let detail = $state<VodDetail | null>(null);
  let detailLoading = $state(false);
  let detailError = $state('');
  let selectedEpId = $state('');
  let detailSeq = 0;

  const libSources = $derived($vodLibrary.sources);
  const cfgSources = $derived($vodConfig.sources);
  const activeLib = $derived(
    libSources.find((s) => s.id === ($vodBrowse.sourceId || $vodLibrary.activeSourceId)) ?? libSources[0] ?? null,
  );
  const isXtream = $derived(activeLib?.brand === 'xtream');
  const viewItems = $derived($vodSearch.active ? $vodSearch.items : $vodBrowse.items);
  const viewShown = $derived($vodSearch.active ? $vodSearch.shown : $vodBrowse.shown);
  const shownItems = $derived(viewItems.slice(0, viewShown));
  const viewLoading = $derived($vodSearch.active ? $vodSearch.loading : $vodBrowse.loading);
  const canMore = $derived(
    !viewLoading && (viewItems.length > viewShown || ($vodSearch.active ? $vodSearch.hasMore : $vodBrowse.hasMore)),
  );
  const totalText = $derived(
    $vodSearch.active
      ? `搜索「${$vodSearch.kw}」· 共 ${$vodSearch.total} 条`
      : `共 ${$vodBrowse.total} 条`,
  );
  const cfgBytes = $derived(configBytes($state.snapshot(cfgDraft)));
  const cfgJsonBytes = $derived(new TextEncoder().encode(cfgJson).length);

  const episodes = $derived(detail?.episodes ?? []);
  const selectedEp = $derived(episodes.find((e) => e.id === selectedEpId) ?? null);
  const nextEp = $derived(selectedEp ? vodNextEpisode(episodes, selectedEp.id) : null);
  const selectedEpWatch = $derived(
    selectedEp && detailItem ? vodWatchForEpisode($watchHistory, detailItem.sourceId || '', selectedEp.id) : null,
  );
  const movieWatch = $derived(
    detailItem && !detailLoading && episodes.length === 0
      ? vodWatchForMovie($watchHistory, detailItem.sourceId || '', detailItem.id)
      : null,
  );
  const detailPrimary = $derived.by(
    (): { kind: 'next' | 'play'; label: string; ep?: VodEpisode; startMs: number } | null => {
      if (!detail || detailLoading) return null;
      if (episodes.length > 0) {
        if (!selectedEp) return null;
        const label = vodEpisodeLabel(selectedEp);
        const w = selectedEpWatch;
        if (w?.finished === true && nextEp) {
          return { kind: 'next', label: `下一集：${vodEpisodeLabel(nextEp)}`, ep: nextEp, startMs: 0 };
        }
        const resume = resumeMs(w);
        if (resume > 0) {
          return { kind: 'play', label: `继续播放：${label}（${formatDuration(resume)}）`, ep: selectedEp, startMs: resume };
        }
        if (w?.finished === true) return { kind: 'play', label: `从头重播：${label}`, ep: selectedEp, startMs: 0 };
        return { kind: 'play', label: `播放：${label}`, ep: selectedEp, startMs: 0 };
      }
      const resume = resumeMs(movieWatch);
      if (resume > 0) return { kind: 'play', label: `继续播放（${formatDuration(resume)}）`, startMs: resume };
      if (movieWatch?.finished === true) return { kind: 'play', label: '从头重播', startMs: 0 };
      return { kind: 'play', label: '播放', startMs: 0 };
    },
  );

  function msg(error: unknown): string {
    return String((error as Error)?.message ?? error);
  }
  /** 错误文案归一：壳侧 message 已带 `E_SOURCE_*: ` 前缀时不再重复拼码。 */
  function errText(code?: string | null, message?: string | null): string {
    const c = String(code ?? '').trim();
    const m = String(message ?? '').trim();
    if (c && m && (m === c || m.startsWith(c + ':') || m.startsWith(c + '：'))) return m;
    if (c && m) return `${c}: ${m}`;
    return m || c || 'E_SOURCE';
  }
  function say(text: string, kind: NoticeKind = 'ok'): void {
    notice = { kind, text };
  }

  onMount(() => {
    void loadWatchHistory(100);
    void (async () => {
      try {
        await readVodConfig();
      } catch (error) {
        say(`读取点播配置失败：${msg(error)}`, 'err');
      }
      const b = get(vodBrowse);
      if (get(vodLibrary).sources.length > 0 && b.items.length === 0 && !b.loading && !b.error) {
        await loadVodBrowse();
      }
    })();
  });

  function onKey(e: KeyboardEvent): void {
    if (e.key !== 'Escape') return;
    if (configOpen) {
      e.preventDefault();
      closeConfig();
    } else if (detailItem) {
      e.preventDefault();
      closeDetail();
    }
  }

  // ------------------------------------------------------------------ 分段 / 浏览 / 搜索

  function switchTab(next: 'library' | 'history'): void {
    tab = next;
    notice = null;
    clearConfirm = false;
    if (next === 'history') void loadWatchHistory(100);
  }

  async function switchSource(id: string): Promise<void> {
    notice = null;
    if ($vodSearch.active) clearVodSearch();
    await loadVodBrowse({ sourceId: id, category: '' });
  }

  async function switchCategory(cat: string): Promise<void> {
    if ($vodBrowse.category === cat) return;
    notice = null;
    if ($vodSearch.active) clearVodSearch();
    await loadVodBrowse({ sourceId: $vodBrowse.sourceId, category: cat });
  }

  async function submitSearch(): Promise<void> {
    notice = null;
    const q = kwDraft.trim();
    if (!q) {
      clearVodSearch();
      return;
    }
    await runVodSearch(q);
    const s = get(vodSearch);
    if (s.error) say(`搜索失败：${s.error}`, 'err');
  }

  function endSearch(): void {
    clearVodSearch();
  }

  async function moreResults(): Promise<void> {
    if ($vodSearch.active) await showMoreVodSearch();
    else await showMoreVodBrowse();
  }

  function isSeriesItem(it: VodItem): boolean {
    return it.needResolve === true || it.id.startsWith('xtream-series-');
  }

  function sourceName(id?: string | null): string {
    const sid = String(id ?? '');
    return libSources.find((s) => s.id === sid)?.label || sid;
  }

  // ------------------------------------------------------------------ 起播（R5 / D14）

  async function openPlayer(opts: {
    title: string;
    url: string;
    headers?: [string, string][];
    startMs: number;
    ctx?: PlayCtx;
  }): Promise<void> {
    const startMs = Math.max(0, Math.floor(Number(opts.startMs) || 0));
    setPlayerContext({
      title: opts.title,
      url: opts.url,
      startMs,
      watch: 'vod',
      source: opts.ctx?.source,
      sourceId: opts.ctx?.sourceId,
      seriesId: opts.ctx?.seriesId,
      episodeId: opts.ctx?.episodeId,
      episodeLabel: opts.ctx?.episodeLabel,
    });
    const headers = (opts.headers ?? []).filter((h) => Array.isArray(h) && h.length === 2);
    await bridge.sendCommand('play_open', {
      path: opts.url,
      title: opts.title,
      embedded: true,
      relay: false,
      ...(headers.length ? { headers } : {}),
      ...(startMs > 0 ? { start_ms: startMs } : {}),
    });
    clearPlaybackDenied();
  }

  async function startVodhubPlay(opts: {
    sourceId: string;
    title: string;
    target: VodResolveTarget;
    ctx: PlayCtx;
    startMs: number;
    fallbackUrl?: string;
  }): Promise<void> {
    if (playing) return;
    playing = true;
    notice = null;
    try {
      let pt: VodPlayTarget;
      try {
        pt = await resolveVodTarget(opts.sourceId, opts.target);
      } catch (error) {
        // 只有「从观看记录续播」允许退回记录里保存的地址（片库未重新入库/源已删除时仍可播）
        if (!opts.fallbackUrl) throw error;
        console.warn('[vod] resolve 失败，按记录地址直接起播：', msg(error));
        pt = { url: opts.fallbackUrl, headers: [] };
      }
      await openPlayer({
        title: opts.title,
        url: pt.url,
        headers: pt.headers,
        startMs: opts.startMs,
        ctx: { source: 'vodhub', ...opts.ctx },
      });
    } catch (error) {
      const text = `起播失败：${msg(error)}`;
      say(text, 'err');
      denyPlayback(text);
    } finally {
      playing = false;
    }
  }

  function playEpisode(ep: VodEpisode, startMs: number): void {
    const item = detailItem;
    if (!item) return;
    const sourceId = item.sourceId || '';
    const label = vodEpisodeLabel(ep);
    void startVodhubPlay({
      sourceId,
      title: `${item.title} · ${label}`,
      target: {
        type: 'episode',
        episode: {
          id: ep.id,
          series_id: ep.series_id ?? '',
          title: ep.title,
          season: ep.season,
          number: ep.number,
          url: ep.url,
          need_resolve: !!ep.need_resolve,
        },
        seriesId: item.id,
        title: item.title,
      },
      ctx: { sourceId, seriesId: item.id, episodeId: ep.id, episodeLabel: label },
      startMs,
    });
  }

  function playDetail(): void {
    const act = detailPrimary;
    const item = detailItem;
    if (!act || !item) return;
    if (act.kind === 'next' && act.ep) {
      // D14：下一集 = 新 episodeId、startMs 0、watch 'vod'（写新记录、不串集）
      playEpisode(act.ep, 0);
      return;
    }
    if (act.ep) {
      playEpisode(act.ep, act.startMs);
      return;
    }
    // 电影：seriesId = item.id（稳定观看记录 key：vodhub::{sourceId}::{seriesId}）
    const sourceId = item.sourceId || '';
    void startVodhubPlay({
      sourceId,
      title: item.title,
      target: {
        type: 'item',
        item: {
          id: item.id,
          kind: 'vod',
          title: item.title,
          url: item.url,
          group: item.group ?? '',
          logo: item.logo ?? '',
          needResolve: false,
        },
      },
      ctx: { sourceId, seriesId: item.id },
      startMs: act.startMs,
    });
  }

  async function resumeWatch(w: WatchItem): Promise<void> {
    if (playing) return;
    const startMs = resumeMs(w);
    const ctx: PlayCtx = {
      sourceId: w.sourceId || undefined,
      seriesId: w.seriesId || undefined,
      episodeId: w.episodeId || undefined,
      episodeLabel: w.episodeLabel || undefined,
    };
    if (w.source === 'vodhub' && w.sourceId) {
      await startVodhubPlay({
        sourceId: w.sourceId,
        title: w.title,
        target: {
          type: 'item',
          item: {
            id: w.episodeId || w.seriesId || w.url,
            kind: 'vod',
            title: w.title,
            url: w.url,
            needResolve: false,
          },
        },
        ctx,
        startMs,
        fallbackUrl: w.url,
      });
      return;
    }
    playing = true;
    notice = null;
    try {
      await openPlayer({
        title: w.title,
        url: w.url,
        startMs,
        ctx: {
          source: w.source === 'local' || w.source === 'playlist' ? w.source : undefined,
          ...ctx,
        },
      });
    } catch (error) {
      const text = `起播失败：${msg(error)}`;
      say(text, 'err');
      denyPlayback(text);
    } finally {
      playing = false;
    }
  }

  function resumeLabel(w: WatchItem): string {
    const ms = resumeMs(w);
    if (ms > 0) return `续播 ${formatDuration(ms)}`;
    return w.finished ? '从头重播' : '播放';
  }

  async function doRemove(w: WatchItem): Promise<void> {
    notice = null;
    const ok = await removeWatchItem(w.id);
    if (ok) say(`已移除观看记录：${w.title}`);
    else say('移除观看记录失败', 'err');
  }

  async function doClearAll(): Promise<void> {
    clearConfirm = false;
    const ok = await clearWatchHistory();
    say(ok ? '已清空观看记录' : '清空观看记录失败', ok ? 'ok' : 'err');
  }

  // ------------------------------------------------------------------ 详情抽屉

  async function openDetail(it: VodItem): Promise<void> {
    const seq = ++detailSeq;
    configOpen = false;
    detailItem = it;
    detail = null;
    detailError = '';
    selectedEpId = '';
    detailLoading = true;
    notice = null;
    try {
      const d = await fetchVodDetail(it.sourceId || '', it.id);
      if (seq !== detailSeq) return;
      detail = d;
      if (d.episodes.length > 0) {
        // 预选最近观看的分集（无记录则第一集）：若该集已看完，主按钮直接变「下一集」
        let pick = d.episodes[0].id;
        let best = -1;
        for (const ep of d.episodes) {
          const w = vodWatchForEpisode(get(watchHistory), it.sourceId || '', ep.id);
          if (w && w.updatedAt > best) {
            best = w.updatedAt;
            pick = ep.id;
          }
        }
        selectedEpId = pick;
      }
    } catch (error) {
      if (seq === detailSeq) detailError = msg(error);
    } finally {
      if (seq === detailSeq) detailLoading = false;
    }
  }

  function closeDetail(): void {
    detailSeq += 1;
    detailItem = null;
    detail = null;
    detailError = '';
    detailLoading = false;
    selectedEpId = '';
  }

  // ------------------------------------------------------------------ 配置抽屉

  function plainDraft(): VodHubConfig {
    return JSON.parse(JSON.stringify($state.snapshot(cfgDraft))) as VodHubConfig;
  }

  function refreshJson(): void {
    cfgJson = JSON.stringify(plainDraft(), null, 2);
    jsonEdited = false;
  }

  function openConfig(): void {
    cfgDraft = normalizeVodConfig(JSON.parse(JSON.stringify($vodConfig)));
    refreshJson();
    cfgError = '';
    probePicked = $vodProbes.filter((p) => p.ok).map((p) => p.id);
    closeDetail();
    configOpen = true;
  }

  function closeConfig(): void {
    configOpen = false;
    cfgError = '';
  }

  function addSource(): void {
    const ids = plainDraft().sources.map((s) => s.id);
    let n = 1;
    while (ids.includes(`s${n}`)) n += 1;
    cfgDraft.sources = [
      ...cfgDraft.sources,
      { id: `s${n}`, brand: 'xtream', baseUrl: '', username: '', password: '', script: '', label: '', priority: 0, enabled: true },
    ];
  }

  function removeSource(i: number): void {
    cfgDraft.sources = cfgDraft.sources.filter((_, idx) => idx !== i);
  }

  function addDiscovery(): void {
    const ids = plainDraft().discovery.map((d) => d.id);
    let n = 1;
    while (ids.includes(`d${n}`)) n += 1;
    cfgDraft.discovery = [
      ...cfgDraft.discovery,
      { id: `d${n}`, kind: 'subscribe_json', url: '', enabled: true, extractRules: [] },
    ];
  }

  function removeDiscovery(i: number): void {
    cfgDraft.discovery = cfgDraft.discovery.filter((_, idx) => idx !== i);
  }

  function applyJsonToForm(): void {
    cfgError = '';
    const raw = cfgJson.trim();
    const bytes = new TextEncoder().encode(raw).length;
    if (bytes > VOD_CONFIG_MAX_BYTES) {
      cfgError = `JSON 超过上限（${bytes} > ${VOD_CONFIG_MAX_BYTES} 字节）`;
      return;
    }
    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch (error) {
      cfgError = `JSON 解析失败：${msg(error)}`;
      return;
    }
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      cfgError = 'JSON 顶层必须是对象';
      return;
    }
    const cfg = normalizeVodConfig(parsed);
    cfgDraft = JSON.parse(JSON.stringify(cfg));
    cfgJson = JSON.stringify(cfg, null, 2);
    jsonEdited = false;
    cfgError = validateVodConfig(cfg);
  }

  /** 应用 JSON（若在编辑）→ 校验 → 写 plugin_config；返回是否成功。 */
  async function applyAndSaveDraft(): Promise<boolean> {
    cfgError = '';
    if (jsonEdited) {
      applyJsonToForm();
      if (cfgError) return false;
    }
    const cfg = plainDraft();
    const err = validateVodConfig(cfg);
    if (err) {
      cfgError = err;
      return false;
    }
    try {
      await saveVodConfig(cfg);
    } catch (error) {
      cfgError = msg(error);
      return false;
    }
    return true;
  }

  async function saveDraft(): Promise<void> {
    if (busy) return;
    busy = 'save';
    notice = null;
    try {
      if (await applyAndSaveDraft()) say('点播配置已保存');
    } finally {
      busy = '';
    }
  }

  async function runProbe(): Promise<void> {
    if (busy) return;
    busy = 'probe';
    notice = null;
    try {
      if (!(await applyAndSaveDraft())) return;
      const rep = await probeVodSources();
      probePicked = rep.probes.filter((p) => p.ok).map((p) => p.id);
      const ok = probePicked.length;
      if (rep.probes.length === 0) say('没有可探活的源（配置里没有启用的源）', 'warn');
      else say(`探活完成：${ok} / ${rep.probes.length} 通过（${rep.elapsedMs} ms）`, ok > 0 ? 'ok' : 'err');
    } catch (error) {
      cfgError = msg(error);
      say(`探活失败：${msg(error)}`, 'err');
    } finally {
      busy = '';
    }
  }

  function togglePick(id: string): void {
    probePicked = probePicked.includes(id) ? probePicked.filter((x) => x !== id) : [...probePicked, id];
  }

  async function runCommit(): Promise<void> {
    if (busy) return;
    const ids = [...probePicked];
    if (ids.length === 0) return;
    busy = 'commit';
    notice = null;
    try {
      const rep = await commitVodSources(ids);
      const failedText = rep.failed.length
        ? `；失败 ${rep.failed.length} 源：${rep.failed.map((f) => `${f.id}「${f.code}」`).join('、')}`
        : '';
      if (rep.committed > 0) {
        say(`已入库 ${rep.committed} 源${failedText}`, rep.failed.length ? 'warn' : 'ok');
        await reloadVodBrowseFromLibrary();
        tab = 'library';
        // 入库成功即收起配置抽屉：让用户直接看到片库与「已入库」提示（主页面 notice 在抽屉打开时不显示）
        configOpen = false;
        cfgError = '';
      } else {
        const first = rep.failed[0];
        say(
          `入库失败：没有源通过（旧片库保持不变）${first ? `；${first.id}：${errText(first.code, first.message)}` : ''}`,
          'err',
        );
      }
    } catch (error) {
      cfgError = msg(error);
      say(`入库失败：${msg(error)}`, 'err');
    } finally {
      busy = '';
    }
  }

  async function quickProbeCommit(): Promise<void> {
    if (busy) return;
    busy = 'quick';
    notice = null;
    try {
      const rep = await probeVodSources();
      const okIds = rep.probes.filter((p) => p.ok).map((p) => p.id);
      if (okIds.length === 0) {
        const bad = rep.probes.find((p) => !p.ok);
        say(bad ? `探活全部失败：${errText(bad.code, bad.message)}` : '没有已启用的点播源', 'err');
        return;
      }
      const c = await commitVodSources(okIds);
      if (c.committed > 0) {
        const failedText = c.failed.length
          ? `；失败 ${c.failed.length} 源：${c.failed.map((f) => `${f.id}「${f.code}」`).join('、')}`
          : '';
        say(`已入库 ${c.committed} 源${failedText}`, c.failed.length ? 'warn' : 'ok');
        await reloadVodBrowseFromLibrary();
      } else {
        const first = c.failed[0];
        say(
          `入库失败：${first ? `${first.id}「${errText(first.code, first.message)}」` : '没有源通过探活'}（旧片库保持不变）`,
          'err',
        );
      }
    } catch (error) {
      say(`探活/入库失败：${msg(error)}`, 'err');
    } finally {
      busy = '';
    }
  }

  async function runDiscover(): Promise<void> {
    if (busy) return;
    busy = 'discover';
    notice = null;
    try {
      if (!(await applyAndSaveDraft())) return;
      const rep = await discoverVodSources();
      const errText = rep.errors.length ? `，失败 ${rep.errors.length} 个发现源` : '';
      say(
        `发现完成：${rep.candidates.length} 个候选${errText}`,
        rep.errors.length && rep.candidates.length === 0 ? 'err' : 'ok',
      );
    } catch (error) {
      cfgError = msg(error);
      say(`发现失败：${msg(error)}`, 'err');
    } finally {
      busy = '';
    }
  }

  function addCandidate(c: VodCandidate): void {
    const draft = plainDraft();
    if (draft.sources.some((s) => s.brand === c.brand && s.baseUrl === c.baseUrl)) {
      say(`候选已在源列表：${c.label || c.baseUrl}`, 'warn');
      return;
    }
    let n = 1;
    while (draft.sources.some((s) => s.id === `s${n}`)) n += 1;
    cfgDraft.sources = [
      ...cfgDraft.sources,
      {
        id: `s${n}`,
        brand: c.brand,
        baseUrl: c.baseUrl,
        username: c.username,
        password: c.password,
        script: '',
        label: c.label,
        priority: 0,
        enabled: true,
      },
    ];
    refreshJson();
    say(`已加入源列表（未保存）：${c.label || c.baseUrl}；点「保存配置」后生效`);
  }
</script>

<svelte:window onkeydown={onKey} />

{#snippet results()}
  <p class="count">{totalText}</p>
  <div class="grid">
    {#each shownItems as it (`${it.sourceId ?? ''}|${it.id}`)}
      <button class="card" onclick={() => void openDetail(it)} title={it.title}>
        <span class="poster">
          <span class="ph" aria-hidden="true">{it.title.slice(0, 1)}</span>
          {#if it.logo}
            <img
              src={it.logo}
              alt=""
              loading="lazy"
              referrerpolicy="no-referrer"
              onerror={(e) => {
                (e.currentTarget as HTMLImageElement).style.display = 'none';
              }}
            />
          {/if}
          {#if isSeriesItem(it)}<span class="corner">剧集</span>{/if}
        </span>
        <span class="name">{it.title}</span>
        {#if $vodSearch.active}
          <span class="sub">{sourceName(it.sourceId)}{it.group ? ` · ${it.group}` : ''}</span>
        {:else if it.group}
          <span class="sub">{it.group}</span>
        {/if}
      </button>
    {/each}
  </div>
  {#if canMore}
    <div class="more">
      <button class="btn" onclick={() => void moreResults()} disabled={viewLoading}>
        {viewLoading ? '加载中…' : '加载更多'}
      </button>
    </div>
  {:else}
    <p class="hint end">已显示全部 {shownItems.length} 条</p>
  {/if}
{/snippet}

<section class="vod">
  <header class="vhead vod-head">
    <div class="v-title">
      <h3>点播 <small>点播源与片库：配置 → 探活 → 入库 → 浏览与播放</small></h3>
      <p class="v-sub">支持 Xtream / LibreTV / TVBox（BoxJS 脚本，内核 QuickJS 执行）；观看进度自动记入观看记录，可按集续播。</p>
    </div>
    <div class="v-hud vod-hud">
      {#if libSources.length > 0}
        <span class="v-pill ok"><span class="dot ok" aria-hidden="true"></span>片库 {libSources.length} 源</span>
      {:else if cfgSources.length > 0}
        <span class="v-pill warn">已配置 {cfgSources.length} 源 · 未入库</span>
      {:else}
        <span class="v-pill">未配置点播源</span>
      {/if}
      <button class="btn" aria-expanded={configOpen} onclick={() => (configOpen ? closeConfig() : openConfig())}>配置</button>
    </div>
  </header>

  {#if !configOpen && notice}
    <div class="bar {notice.kind}" role={notice.kind === 'err' ? 'alert' : 'status'}>{notice.text}</div>
  {/if}

  <div class="seg" role="tablist" aria-label="点播分段">
    <button class="seg-btn" class:on={tab === 'library'} role="tab" aria-selected={tab === 'library'} onclick={() => switchTab('library')}>片库</button>
    <button class="seg-btn" class:on={tab === 'history'} role="tab" aria-selected={tab === 'history'} onclick={() => switchTab('history')}>
      观看记录<span class="seg-n">{$watchHistory.length}</span>
    </button>
  </div>

  {#if tab === 'library'}
    {#if $vodSearch.active}
      <div class="toolbar">
        <span class="search-pill">搜索「{$vodSearch.kw}」</span>
        {#if $vodSearch.errors.length > 0}
          <span class="v-pill warn" title={$vodSearch.errors.map((e) => `${e.sourceId}: ${e.code} ${e.message}`).join('\n')}>
            {$vodSearch.errors.length} 源失败
          </span>
        {/if}
        <button class="btn ghost" onclick={endSearch}>清除搜索</button>
      </div>
    {:else if activeLib}
      <div class="toolbar">
        {#if libSources.length > 1}
          <label class="lbl">源
            <select value={activeLib.id} onchange={(e) => void switchSource((e.currentTarget as HTMLSelectElement).value)}>
              {#each libSources as s (s.id)}
                <option value={s.id}>{s.label || s.id}（{s.brand}）</option>
              {/each}
            </select>
          </label>
        {:else}
          <span class="src-name" title={activeLib.id}>{activeLib.label || activeLib.id} <span class="tag">{activeLib.brand}</span></span>
        {/if}
        {#if isXtream}
          <div class="chips" role="group" aria-label="分类">
            <button class="chip" class:on={$vodBrowse.category === ''} onclick={() => void switchCategory('')}>电影</button>
            <button class="chip" class:on={$vodBrowse.category === 'series'} onclick={() => void switchCategory('series')}>剧集</button>
          </div>
        {/if}
      </div>
    {/if}

    <form class="search-row" onsubmit={(e) => { e.preventDefault(); void submitSearch(); }}>
      <input type="search" placeholder="搜索片名（跨已入库源）" bind:value={kwDraft} aria-label="搜索点播" spellcheck="false" />
      <button class="btn" type="submit" disabled={$vodSearch.loading}>{$vodSearch.loading ? '搜索中…' : '搜索'}</button>
    </form>

    {#if $vodSearch.active}
      {#if $vodSearch.error}
        <div class="empty">
          <p class="empty-title">搜索失败</p>
          <p class="empty-sub">{$vodSearch.error}</p>
        </div>
      {:else if $vodSearch.loading && $vodSearch.items.length === 0}
        <p class="hint" role="status">搜索中…</p>
      {:else if $vodSearch.items.length === 0}
        <div class="empty">
          <p class="empty-title">没有找到匹配「{$vodSearch.kw}」的条目</p>
          <p class="empty-sub">换个关键词试试。LibreTV 只搜当前页；Xtream 搜直播 / 电影 / 剧集三类。</p>
        </div>
      {:else}
        {@render results()}
      {/if}
    {:else if !activeLib}
      {#if cfgSources.length === 0}
        <div class="empty">
          <p class="empty-title">还没有配置点播源</p>
          <p class="empty-sub">不内置任何源：点「配置」添加你信任的 Xtream（baseUrl + 账号）或 LibreTV（CMS 接口地址），只访问公网地址。</p>
          <button class="btn primary" onclick={openConfig}>打开配置</button>
        </div>
      {:else}
        <div class="empty">
          <p class="empty-title">片库为空</p>
          <p class="empty-sub">片库是进程内投影（不落盘），重启后需重新入库。已配置 {cfgSources.length} 个源。</p>
          <div class="empty-ops">
            <button class="btn primary" onclick={() => void quickProbeCommit()} disabled={!!busy}>
              {busy === 'quick' ? '探活并入库中…' : '探活并入库'}
            </button>
            <button class="btn" onclick={openConfig}>打开配置</button>
          </div>
        </div>
      {/if}
    {:else if $vodBrowse.error}
      <div class="empty">
        <p class="empty-title">片库加载失败</p>
        <p class="empty-sub">{$vodBrowse.error}</p>
        <button class="btn" onclick={() => void loadVodBrowse()} disabled={$vodBrowse.loading}>重试</button>
      </div>
    {:else if $vodBrowse.loading && $vodBrowse.items.length === 0}
      <p class="hint" role="status">正在加载片库…</p>
    {:else if $vodBrowse.items.length === 0}
      <div class="empty">
        <p class="empty-title">该分类暂无内容</p>
        <p class="empty-sub">换个分类，或在「配置」里重新探活入库。</p>
      </div>
    {:else}
      {@render results()}
    {/if}
  {/if}

  {#if tab === 'history'}
    <div class="hist-head">
      <span class="hint">共 {$watchHistory.length} 条观看记录（点播 / 本地视频）</span>
      {#if $watchHistory.length > 0}
        {#if clearConfirm}
          <span class="confirm">确定清空全部观看记录？
            <button class="btn danger" onclick={() => void doClearAll()}>确认清空</button>
            <button class="btn ghost" onclick={() => (clearConfirm = false)}>取消</button>
          </span>
        {:else}
          <button class="btn ghost" onclick={() => (clearConfirm = true)}>清空全部</button>
        {/if}
      {/if}
    </div>
    {#if $watchHistory.length === 0}
      <div class="empty">
        <p class="empty-title">还没有观看记录</p>
        <p class="empty-sub">点播页起播或播放本地视频后，进度会记到这里，下次可以从上次位置继续。</p>
      </div>
    {:else}
      <ul class="hist-list">
        {#each $watchHistory as w (w.id)}
          <li class="hist-row">
            <div class="hist-main">
              <span class="hist-title" title={w.title}>{w.title}</span>
              <span class="hist-sub">
                {vodWatchProgressText(w)}{w.episodeLabel ? ` · ${w.episodeLabel}` : ''}
              </span>
            </div>
            <div class="hist-ops">
              <button class="btn primary" onclick={() => void resumeWatch(w)} disabled={playing}>{resumeLabel(w)}</button>
              <button class="btn ghost" onclick={() => void doRemove(w)}>移除</button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  {/if}

  {#if configOpen}
    <div class="drawer-scrim" role="presentation" onclick={closeConfig}></div>
    <div class="drawer cfg-drawer" role="dialog" aria-modal="true" aria-label="点播源配置" use:modalFocus>
      <header class="drawer-head">
        <div>
          <strong>点播源配置</strong>
          <span>存于 plugin_config · {VOD_PLUGIN_ID}</span>
        </div>
        <button class="x" onclick={closeConfig} aria-label="关闭配置">×</button>
      </header>
      <div class="drawer-body">
        {#if notice}
          <div class="bar {notice.kind}" role={notice.kind === 'err' ? 'alert' : 'status'}>{notice.text}</div>
        {/if}
        {#if cfgError}
          <div class="bar err" role="alert">{cfgError}</div>
        {/if}
        <div class="cfg-acts">
          <button class="btn primary" onclick={() => void saveDraft()} disabled={!!busy}>
            {busy === 'save' ? '保存中…' : '保存配置'}
          </button>
          <span class="hint">当前 {cfgBytes} / {VOD_CONFIG_MAX_BYTES} 字节（≤ 32 KiB）</span>
        </div>

        <section class="sec">
          <div class="sec-head">
            <h4>源列表</h4>
            <button class="btn" onclick={addSource} disabled={!!busy}>添加源</button>
          </div>
          {#if cfgDraft.sources.length === 0}
            <p class="hint">还没有源。「添加源」后填写地址：Xtream 需 baseUrl + 用户名 + 密码；LibreTV 填 CMS 接口地址（含 <code>api.php/provide/vod</code> 的地址）。</p>
          {/if}
          {#each cfgDraft.sources as s, i (i)}
            <div class="src-row" class:off={!s.enabled}>
              <div class="row-line">
                <select bind:value={s.brand} aria-label="品牌">
                  <option value="xtream">Xtream</option>
                  <option value="libretv">LibreTV</option>
                  <option value="tvbox">TVBox（BoxJS 脚本）</option>
                </select>
                <input class="grow" placeholder="显示名（可选）" bind:value={s.label} aria-label="显示名" />
                <label class="chk"><input type="checkbox" bind:checked={s.enabled} />启用</label>
                <button class="btn ghost" onclick={() => removeSource(i)} disabled={!!busy}>删除</button>
              </div>
              <div class="row-line">
                <input class="grow" placeholder="https://example.com（Xtream 源地址）" bind:value={s.baseUrl} aria-label="源地址" spellcheck="false" />
              </div>
              {#if s.brand === 'xtream'}
                <div class="row-line">
                  <input class="grow" placeholder="用户名" bind:value={s.username} aria-label="用户名" spellcheck="false" autocomplete="off" />
                  <input class="grow" placeholder="密码" type="password" bind:value={s.password} aria-label="密码" autocomplete="off" />
                </div>
              {:else if s.brand === 'tvbox'}
                <textarea
                  class="grow tvbox-script"
                  rows="5"
                  placeholder="粘贴 BoxJS 脚本源码（需定义 home / categoryContent / detailContent / searchContent / playerContent 中的至少一个）"
                  bind:value={s.script}
                  aria-label="BoxJS 脚本"
                  spellcheck="false"
                ></textarea>
                <p class="hint">TVBox 源由内核 QuickJS 执行 BoxJS（getJson / post / req / setResult / log）；脚本为空时探活返回 E_SOURCE_INCOMPATIBLE。</p>
              {/if}
              <p class="src-id">id：{s.id}</p>
            </div>
          {/each}
        </section>

        <section class="sec">
          <div class="sec-head">
            <h4>发现源（可选）</h4>
            <button class="btn" onclick={addDiscovery} disabled={!!busy}>添加发现源</button>
          </div>
          {#each cfgDraft.discovery as d, i (i)}
            <div class="row-line">
              <select bind:value={d.kind} aria-label="发现类型">
                <option value="subscribe_json">subscribe_json</option>
                <option value="cms_home">cms_home</option>
              </select>
              <input class="grow" placeholder="订阅 JSON 或 CMS 首页地址" bind:value={d.url} aria-label="发现源地址" spellcheck="false" />
              <label class="chk"><input type="checkbox" bind:checked={d.enabled} />启用</label>
              <button class="btn ghost" onclick={() => removeDiscovery(i)} disabled={!!busy}>删除</button>
            </div>
          {/each}
          <div class="row-line">
            <button class="btn" onclick={() => void runDiscover()} disabled={!!busy}>
              {busy === 'discover' ? '发现中…' : '发现候选'}
            </button>
            <span class="hint">先自动保存当前配置，再按启用的发现源抓候选（只读、不入库）</span>
          </div>
          {#if $vodDiscoverReport}
            {#if $vodDiscoverReport.errors.length > 0}
              <ul class="errs">
                {#each $vodDiscoverReport.errors as er (er.entryId + er.code)}
                  <li>{er.entryId} · {errText(er.code, er.message)}</li>
                {/each}
              </ul>
            {/if}
            {#if $vodDiscoverReport.candidates.length === 0}
              <p class="hint">没有新候选。</p>
            {:else}
              {#each $vodDiscoverReport.candidates as c (c.key)}
                <div class="cand-row">
                  <span class="tag">{c.brand}</span>
                  <span class="url" title={c.baseUrl}>{c.label} · {c.baseUrl}</span>
                  <button class="btn" onclick={() => addCandidate(c)} disabled={!!busy}>添加为源</button>
                </div>
              {/each}
            {/if}
          {/if}
        </section>

        <section class="sec">
          <div class="sec-head">
            <h4>探活与入库</h4>
          </div>
          <div class="row-line">
            <button class="btn primary" onclick={() => void runProbe()} disabled={!!busy}>
              {busy === 'probe' ? '探活中…' : '探活已配置源'}
            </button>
            <button class="btn" onclick={() => void runCommit()} disabled={!!busy || probePicked.length === 0}>
              {busy === 'commit' ? '入库中…' : `入库所选（${probePicked.length}）`}
            </button>
            <span class="hint">探活复用首屏列表、不写片库；只有入库成功才进片库</span>
          </div>
          {#if $vodProbes.length > 0}
            <ul class="probes">
              {#each $vodProbes as p (p.id)}
                <li class:off={!p.ok}>
                  <label class="chk">
                    <input
                      type="checkbox"
                      checked={probePicked.includes(p.id)}
                      disabled={!p.ok}
                      onchange={() => togglePick(p.id)}
                      aria-label={`选择 ${p.label || p.id}`}
                    />
                  </label>
                  <div class="probe-main">
                    <span class="p-name">{p.label || p.id} <span class="tag">{p.brand || '?'}</span></span>
                    {#if p.ok}
                      <span class="p-sub">样本 {p.sampleCount} 条 · 分类 {p.categories.length} · {p.latencyMs} ms</span>
                    {:else}
                      <span class="p-err">{errText(p.code, p.message ?? '探活失败')}</span>
                    {/if}
                  </div>
                </li>
              {/each}
            </ul>
            {#if $vodProbeElapsed > 0}
              <p class="hint">探活耗时 {$vodProbeElapsed} ms（只读，未改动片库）</p>
            {/if}
          {:else}
            <p class="hint">还没有探活结果。保存配置后点「探活已配置源」。</p>
          {/if}
        </section>

        <section class="sec">
          <div class="sec-head">
            <h4>高级 JSON</h4>
            <span class="hint">≤ 32 KiB · 当前 {cfgJsonBytes} / {VOD_CONFIG_MAX_BYTES} B</span>
          </div>
          <textarea
            class="json"
            rows="8"
            spellcheck="false"
            bind:value={cfgJson}
            oninput={() => (jsonEdited = true)}
            aria-label="点播配置 JSON"
          ></textarea>
          {#if cfgJsonBytes > VOD_CONFIG_MAX_BYTES}
            <p class="hint err-line">JSON 超过 32 KiB 上限，无法应用/保存。</p>
          {/if}
          <div class="row-line">
            <button class="btn" onclick={applyJsonToForm} disabled={!!busy}>应用 JSON 到表单</button>
            <button class="btn ghost" onclick={refreshJson} disabled={!!busy}>从表单刷新 JSON</button>
            {#if jsonEdited}
              <span class="hint warn-line">JSON 文本有未应用改动（保存/探活前会先应用并校验）</span>
            {/if}
          </div>
        </section>
      </div>
    </div>
  {/if}

  {#if detailItem}
    <div class="drawer-scrim" role="presentation" onclick={closeDetail}></div>
    <div class="drawer detail-drawer" role="dialog" aria-modal="true" aria-label="片目详情" use:modalFocus>
      <header class="drawer-head">
        <div>
          <strong>{detailItem.title}</strong>
          <span>{detailItem.group || sourceName(detailItem.sourceId) || '详情'}</span>
        </div>
        <button class="x" onclick={closeDetail} aria-label="关闭详情">×</button>
      </header>
      <div class="drawer-body">
        {#if detailLoading}
          <p class="hint">正在读取详情…</p>
        {:else if detailError}
          <div class="bar err" role="alert">读取详情失败：{detailError}</div>
        {:else if detail}
          <div class="d-meta">
            <div class="d-poster">
              <span class="ph" aria-hidden="true">{(detail.meta.title || detailItem.title).slice(0, 1)}</span>
              {#if detail.meta.poster}
                <img
                  src={detail.meta.poster}
                  alt=""
                  referrerpolicy="no-referrer"
                  onerror={(e) => {
                    (e.currentTarget as HTMLImageElement).style.display = 'none';
                  }}
                />
              {/if}
            </div>
            <div class="d-info">
              <p class="d-title">{detail.meta.title || detailItem.title}</p>
              <p class="d-tags">
                {#if detail.meta.year}<span class="tag">{detail.meta.year}</span>{/if}
                {#if detail.meta.group}<span class="tag">{detail.meta.group}</span>{/if}
                {#if detail.episodes.length > 0}<span class="tag">{detail.episodes.length} 集</span>{/if}
              </p>
              {#if detail.meta.plot}<p class="d-plot">{detail.meta.plot}</p>{/if}
            </div>
          </div>

          {#if movieWatch && episodes.length === 0}
            <p class="d-watch">观看记录：{vodWatchProgressText(movieWatch)}</p>
          {/if}

          {#if episodes.length > 0}
            <h4 class="d-h">分集（{episodes.length}）</h4>
            <ul class="eps">
              {#each episodes as ep (ep.id)}
                {@const w = vodWatchForEpisode($watchHistory, detailItem.sourceId || '', ep.id)}
                <li>
                  <button class="ep" class:on={ep.id === selectedEpId} onclick={() => (selectedEpId = ep.id)}>
                    <span class="ep-name">{vodEpisodeLabel(ep)}</span>
                    <span class="ep-tag">S{ep.season}E{ep.number}</span>
                    {#if w?.finished === true}<span class="ep-st done">已看完</span>
                    {:else if w && resumeMs(w) > 0}<span class="ep-st">续播 {formatDuration(resumeMs(w))}</span>{/if}
                  </button>
                </li>
              {/each}
            </ul>
          {/if}
        {/if}
      </div>
      {#if detail && !detailLoading && detailPrimary}
        <footer class="drawer-foot">
          <button class="btn primary big" onclick={playDetail} disabled={playing}>
            {playing ? '起播中…' : detailPrimary.label}
          </button>
        </footer>
      {/if}
    </div>
  {/if}
</section>

<style>
  /* 只用 shell.css 语义令牌与 --fs-* 字号刻度：不写裸 hex / 回落 / 裸 px 字号、不写 clamp()。 */
  /* 页边距交给壳体 <main>：自己再加一圈 16/20/28 会与时间轴/设置页错位。 */
  .vod {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 0;
    min-height: 0;
    overflow: auto;
  }
  .vod .vhead { margin-bottom: 0; }
  .vod-head { align-items: center; }
  .vod .v-sub { margin: 4px 0 0; color: var(--text-2); font-size: var(--fs-12); line-height: 1.5; }
  .vod-hud { gap: 8px; justify-content: flex-end; }
  .dot { width: 6px; height: 6px; border-radius: 50%; background: var(--text-3); }
  .dot.ok { background: var(--ok-fg); }
  /* 与 shell .v-banner 同一口径：软底 + 语义字 + 透明边，字号 12 档。 */
  .bar { border: 1px solid transparent; border-radius: 8px; padding: 8px 12px; font-size: var(--fs-12); }
  .bar.ok { background: var(--ok-soft); border-color: transparent; color: var(--ok-fg); }
  .bar.warn { background: var(--warn-soft); border-color: transparent; color: var(--warn-fg); }
  .bar.err { background: var(--err-soft); border-color: transparent; color: var(--err-fg); }
  /* 与 shell .v-btn 对齐：定高 --ctl-h（桌面 32 / 触控 44–48）+ 12px 内距。 */
  .btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    min-height: var(--ctl-h);
    background: var(--surface-2);
    color: var(--text-1);
    border: 1px solid var(--btn-border);
    border-radius: 8px;
    padding: 0 12px;
    font: inherit;
    font-size: var(--fs-12);
    line-height: 1;
    white-space: nowrap;
    cursor: pointer;
  }
  .btn.primary { background: var(--accent); color: var(--text-on-accent); border-color: transparent; }
  .btn.danger { background: var(--danger); color: var(--text-on-accent); border-color: transparent; }
  .btn.ghost { background: transparent; color: var(--text-2); }
  .btn:disabled { opacity: .5; cursor: default; }
  .btn.big { flex: 1 1 auto; padding: 9px 14px; font-size: var(--fs-14); font-weight: 600; }
  .hint { margin: 0; font-size: var(--fs-12); color: var(--text-3); line-height: 1.55; }
  .hint.end { text-align: center; padding: 6px 0 2px; }
  .hint.warn-line { color: var(--warn-fg); }
  .hint.err-line { color: var(--err-fg); }
  .tag {
    flex: none;
    font-size: var(--fs-11);
    color: var(--text-3);
    border: 1px solid var(--btn-border);
    border-radius: 4px;
    padding: 0 4px;
  }
  .seg {
    align-self: flex-start;
    display: inline-flex;
    gap: 4px;
    padding: 3px;
    border-radius: 10px;
    background: var(--surface-2);
    border: 1px solid var(--card-border);
  }
  .seg-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-height: var(--ctl-h);
    border: none;
    background: transparent;
    color: var(--text-2);
    border-radius: 8px;
    padding: 0 14px;
    font-size: var(--fs-12);
    cursor: pointer;
  }
  /* 选中页签：软底 + text-1 字（accent 作 12px 文字压 accent-soft 仅 3.92:1），
     实底 accent 只留给「打开配置」这一处主操作。border: none 的件不加边。 */
  .seg-btn.on { background: var(--accent-soft); color: var(--text-1); font-weight: 600; box-shadow: inset 0 0 0 1px var(--accent-edge); }
  .seg-n { margin-left: 6px; font-size: var(--fs-11); opacity: .8; }
  .toolbar { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .lbl { display: inline-flex; align-items: center; gap: 6px; color: var(--text-2); font-size: var(--fs-12); }
  .src-name { font-size: var(--fs-13); color: var(--text-1); font-weight: 600; display: inline-flex; align-items: center; gap: 6px; }
  .search-pill { font-size: var(--fs-12); color: var(--text-1); }
  .chips { display: inline-flex; gap: 6px; flex-wrap: wrap; }
  .chip {
    border: 1px solid var(--btn-border);
    background: transparent;
    color: var(--text-2);
    border-radius: 999px;
    padding: 3px 12px;
    font-size: var(--fs-12);
    cursor: pointer;
  }
  .chip.on { background: var(--accent-soft); border-color: var(--accent-edge); color: var(--text-1); font-weight: 600; }
  .search-row { display: flex; gap: 6px; }
  .search-row input {
    flex: 1 1 auto;
    min-width: 0;
    background: var(--surface-2);
    color: var(--text-1);
    border: 1px solid var(--btn-border);
    border-radius: 8px;
    padding: 6px 10px;
    font-size: var(--fs-12);
  }
  .count { margin: 0; font-size: var(--fs-12); color: var(--text-3); }
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(132px, 1fr)); gap: 10px; }
  .card {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 0;
    border: 1px solid var(--card-border);
    border-radius: 10px;
    background: var(--card-bg);
    color: var(--text-1);
    text-align: left;
    cursor: pointer;
    overflow: hidden;
    min-width: 0;
  }
  .card:hover { border-color: var(--accent); }
  .poster {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: center;
    aspect-ratio: 2 / 3;
    background: var(--surface-2);
    overflow: hidden;
  }
  .poster .ph { color: var(--text-3); font-size: var(--fs-24); font-weight: 600; }
  .poster img { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover; }
  .corner {
    position: absolute;
    top: 6px;
    right: 6px;
    padding: 1px 6px;
    border-radius: 4px;
    background: var(--accent);
    color: var(--text-on-accent);
    font-size: var(--fs-11);
    font-weight: 600;
  }
  .card .name {
    padding: 0 8px;
    font-size: var(--fs-12);
    line-height: 1.4;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 100%;
  }
  .card .sub {
    padding: 0 8px 8px;
    font-size: var(--fs-11);
    color: var(--text-3);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 100%;
  }
  .more { display: flex; justify-content: center; padding: 4px 0 2px; }
  .empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    padding: 34px 18px;
    border: 1px dashed var(--card-border-strong);
    border-radius: var(--radius-md);
    background: var(--card-bg-soft);
    text-align: center;
  }
  .empty-title { margin: 0; font-size: var(--fs-14); color: var(--text-1); font-weight: 600; }
  .empty-sub { margin: 0; max-width: 520px; font-size: var(--fs-12); color: var(--text-2); line-height: 1.6; }
  .empty-ops { display: flex; gap: 8px; flex-wrap: wrap; justify-content: center; }
  .hist-head { display: flex; align-items: center; justify-content: space-between; gap: 10px; flex-wrap: wrap; }
  .confirm { display: inline-flex; align-items: center; gap: 6px; flex-wrap: wrap; font-size: var(--fs-12); color: var(--warn-fg); }
  .hist-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 6px; }
  .hist-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 12px;
    border: 1px solid var(--card-border);
    border-radius: 10px;
    background: var(--card-bg);
  }
  .hist-main { display: flex; flex-direction: column; gap: 2px; min-width: 0; flex: 1 1 auto; }
  .hist-title { font-size: var(--fs-13); color: var(--text-1); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .hist-sub { font-size: var(--fs-11); color: var(--text-3); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .hist-ops { display: inline-flex; gap: 6px; flex: none; }
  .drawer-scrim { position: fixed; inset: 0; z-index: 30; background: rgba(0, 0, 0, .46); }
  .drawer {
    position: fixed;
    top: 0;
    right: 0;
    bottom: 0;
    z-index: 31;
    width: min(470px, 100vw);
    display: flex;
    flex-direction: column;
    background: var(--bg-app);
    color: var(--text-1);
    border-left: 1px solid var(--card-border-strong);
    box-shadow: 0 0 30px rgba(0, 0, 0, .4);
  }
  .drawer-head {
    flex: none;
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 10px;
    padding: 14px 16px;
    border-bottom: 1px solid var(--divider);
  }
  .drawer-head > div { display: grid; gap: 2px; min-width: 0; }
  .drawer-head strong { font-size: var(--fs-15); font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .drawer-head span { font-size: var(--fs-11); color: var(--text-3); }
  .x {
    flex: none;
    width: 28px;
    height: 28px;
    padding: 0;
    border: 1px solid var(--btn-border);
    border-radius: 8px;
    background: var(--btn-bg);
    color: var(--text-2);
    font-size: var(--fs-15);
    cursor: pointer;
  }
  .drawer-body { flex: 1 1 auto; min-height: 0; overflow-y: auto; padding: 14px 16px; display: flex; flex-direction: column; gap: 12px; }
  .drawer-foot { flex: none; display: flex; padding: 12px 16px; border-top: 1px solid var(--divider); }
  .cfg-acts { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .sec { display: flex; flex-direction: column; gap: 8px; padding-top: 10px; border-top: 1px solid var(--divider); }
  .sec-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  .sec-head h4 { margin: 0; font-size: var(--fs-13); color: var(--text-2); font-weight: 600; }
  .row-line { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
  .row-line select,
  .row-line input:not([type='checkbox']),
  .json {
    background: var(--surface-2);
    color: var(--text-1);
    border: 1px solid var(--btn-border);
    border-radius: 8px;
    padding: 5px 8px;
    font-size: var(--fs-12);
    min-width: 0;
  }
  .row-line .grow { flex: 1 1 150px; }
  .json { width: 100%; box-sizing: border-box; resize: vertical; font-family: ui-monospace, SFMono-Regular, Menlo, monospace; line-height: 1.5; }
  .tvbox-script { width: 100%; box-sizing: border-box; min-height: 96px; resize: vertical; background: var(--surface-2); color: var(--text-1); border: 1px solid var(--btn-border); border-radius: 8px; padding: 6px 8px; font-size: var(--fs-12); font-family: ui-monospace, SFMono-Regular, Menlo, monospace; line-height: 1.5; }
  .chk { display: inline-flex; align-items: center; gap: 6px; font-size: var(--fs-12); color: var(--text-2); flex: none; cursor: pointer; }
  .src-row {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px;
    border: 1px solid var(--card-border);
    border-radius: 10px;
    background: var(--card-bg);
  }
  .src-row.off { opacity: .62; }
  .src-id { margin: 0; font-size: var(--fs-11); color: var(--text-3); font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }
  .errs { margin: 0; padding-left: 18px; font-size: var(--fs-12); color: var(--err-fg); line-height: 1.6; }
  .cand-row {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 5px 8px;
    border-radius: 8px;
    background: var(--surface-2);
    font-size: var(--fs-12);
  }
  .url { flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-1); }
  .probes { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 6px; }
  .probes li {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    padding: 7px 9px;
    border: 1px solid var(--ok-fg);
    border-radius: 8px;
    background: var(--ok-soft);
  }
  .probes li.off { border-color: var(--err-fg); background: var(--err-soft); }
  .probe-main { display: flex; flex-direction: column; gap: 2px; min-width: 0; flex: 1 1 auto; }
  .p-name { font-size: var(--fs-12); color: var(--text-1); display: inline-flex; align-items: center; gap: 5px; flex-wrap: wrap; }
  .p-sub { font-size: var(--fs-11); color: var(--text-2); }
  .p-err { font-size: var(--fs-11); color: var(--err-fg); line-height: 1.5; overflow-wrap: anywhere; }
  .d-meta { display: flex; gap: 12px; }
  .d-poster {
    position: relative;
    flex: none;
    width: 92px;
    height: 132px;
    border-radius: 8px;
    overflow: hidden;
    background: var(--surface-2);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .d-poster .ph { color: var(--text-3); font-size: var(--fs-24); font-weight: 600; }
  .d-poster img { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover; }
  .d-info { display: flex; flex-direction: column; gap: 6px; min-width: 0; flex: 1 1 auto; }
  .d-title { margin: 0; font-size: var(--fs-16); font-weight: 600; color: var(--text-1); line-height: 1.35; }
  .d-tags { margin: 0; display: flex; gap: 5px; flex-wrap: wrap; }
  .d-plot { margin: 0; font-size: var(--fs-12); color: var(--text-2); line-height: 1.6; overflow-wrap: anywhere; }
  .d-watch { margin: 0; font-size: var(--fs-12); color: var(--text-2); }
  .d-h { margin: 4px 0 0; font-size: var(--fs-13); color: var(--text-2); font-weight: 600; }
  .eps { list-style: none; margin: 0; padding: 0; display: grid; grid-template-columns: repeat(auto-fill, minmax(200px, 1fr)); gap: 6px; }
  .ep {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 6px 8px;
    border: 1px solid var(--btn-border);
    border-radius: 8px;
    background: var(--surface-2);
    color: var(--text-1);
    font-size: var(--fs-12);
    text-align: left;
    cursor: pointer;
    min-width: 0;
  }
  .ep.on { border-color: var(--accent-edge); background: var(--accent-soft); }
  .ep-name { flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .ep-tag { flex: none; font-size: var(--fs-11); color: var(--text-3); }
  .ep-st { flex: none; font-size: var(--fs-11); color: var(--text-2); }
  .ep.on .ep-st { color: var(--text-1); }
  .ep-st.done { color: var(--ok-fg); }
  @media (max-width: 560px) {
    .vod { padding: 0; }
    .grid { grid-template-columns: repeat(auto-fill, minmax(104px, 1fr)); gap: 8px; }
  }

  /* ── 视觉打磨层：点播卡片层次、剧集行与搜索反馈 ── */
  .card {
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  :global([data-theme="C"]) .card { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .card:hover {
    border-color: var(--accent);
    box-shadow: 0 6px 16px rgba(0, 0, 0, .22);
  }
  :global([data-theme="C"]) .card:hover { box-shadow: 0 6px 16px rgba(11, 18, 32, .08); }
  .poster .ph { letter-spacing: .04em; }
  .ep, .hist-row, .btn, .chip, .seg-btn {
    transition: background-color 140ms var(--ease), border-color 140ms var(--ease), color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .ep:hover { border-color: var(--accent); background: var(--row-hover); }
  .hist-row:hover { border-color: var(--card-border-strong); background: var(--row-hover); }
  .search-row input:focus {
    outline: none;
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
</style>
