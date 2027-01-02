<script lang="ts">
  /**
   * 源管理（直播源爬取）：发现源配置 → 发现候选 → 勾选 → 刷新发布 → 报告 / 回滚，
   * 以及失效提醒徽标（由 sourceConfig.health[].notified 派生，确认走 source_alert_ack）。
   * R52：左栏地址规范化 / 查重、移除可撤销；「Relay 中枢订阅」把 Relay 输出（/sub/m3u?key=）一键加入已确认源 / 发现源（本机自动开启私网放行）。
   * 设计：docs/design-source-crawl-master-2026-12-17.md / frontend-backend §2。
   */
  import { onMount, tick } from 'svelte';
  import {
    sourceConfig,
    sourceCandidates,
    sourceSelected,
    sourceReport,
    sourceRuntime,
    initSourceStore,
    discoverSources,
    refreshSources,
    pauseSourceRefresh,
    resumeSourceRefresh,
    rollbackSources,
    dismissCandidate,
    ackSourceAlert,
    resetSourceRuntime,
    addDiscoveryEntry,
    removeDiscoveryEntry,
    toggleDiscoveryEnabled,
    toggleSourceEnabled,
    setSourcePriority,
    setAllDiscoveryEnabled,
    setAllSourcesEnabled,
    removeSourceEntry,
    addSourceEntry,
    restoreDiscoveryEntry,
    restoreSourceEntry,
    saveChannelEdit,
    deleteChannelEdit,
    restoreChannelEdit,
    flushSourceConfig,
    updateSourceConfig,
    ackStartupFlags,
    sourcePendingNotice,
    dismissPendingNotice,
  } from '../stores/sourceStore';
  // R87：中枢目录变更明细的人话化（身份键解回标题、8 维字段名翻译、超限折「另有 N 条」）。
  import { summarizeChanges } from '../stores/catalogChange';
  // R89：中枢下线的线路若正好在收藏 / 最近播放里，要说出来并给出清理入口（不自动删）。
  import { hitsOffline, offlineHitCount, offlineNotice } from '../stores/offlineLink';
  import { favorites, removeFavorite } from '../stores/favoritesStore';
  import { watchHistory } from '../stores/watchStore';
  import {
    STAGE_LABEL,
    DISCOVERY_KINDS,
    alertDetail,
    alertText,
    badgeFromConfig,
    channelEditLabel,
    channelEditTags,
    channelOptions,
    findFeedDuplicate,
    formatReport,
    isRelayOutputUrl,
    maskRelayOutputUrl,
    normalizeChannelEdit,
    normalizeFeedUrl,
    parseRelayOutputUrl,
    relayOutputUrl,
    relayProbeSummary,
    type RelayProbeReply,
    trustLabel,
    type ChannelEdit,
    type DiscoveryEntry,
    type SourceEntry,
  } from '../stores/sourceModel';
  import { readStorage, writeStorage } from '../storage';
  import { bridge } from '../bridge';
  import { importRelayEpgFromUrl } from '../stores/epgStore';

  let kind = $state('m3u');
  let urlInput = $state('');
  let confirmingRefresh = $state(false);
  let confirmingRollback = $state(false);
  /** 两个原地确认条（刷新 / 回滚）：开时把焦点送到「取消」，关后还给触发按钮。 */
  let refreshConfirmEl: HTMLSpanElement | undefined = $state();
  let rollbackConfirmEl: HTMLSpanElement | undefined = $state();
  let confirmReturn: HTMLElement | null = null;

  async function askRefresh(): Promise<void> {
    confirmReturn = (document.activeElement as HTMLElement | null) ?? null;
    confirmingRefresh = true;
    await tick();
    refreshConfirmEl?.querySelector<HTMLButtonElement>('[data-confirm-cancel]')?.focus();
  }

  async function askRollback(): Promise<void> {
    confirmReturn = (document.activeElement as HTMLElement | null) ?? null;
    confirmingRollback = true;
    await tick();
    rollbackConfirmEl?.querySelector<HTMLButtonElement>('[data-confirm-cancel]')?.focus();
  }

  $effect(() => {
    if (confirmingRefresh || confirmingRollback) return;
    const back = confirmReturn;
    confirmReturn = null;
    if (back?.isConnected && (document.activeElement === document.body || document.activeElement === null)) {
      back.focus();
    }
  });
  let notice = $state('');
  let noticeKind = $state<'ok' | 'warn' | 'err'>('ok');
  /** R52：移除操作的可撤销动作（结果条上的「撤销」按钮）。 */
  let noticeUndo = $state<(() => void) | null>(null);

  /* R52：Relay 中枢对接草稿（地址 + 订阅密钥），只存本机界面缓存，不写进源配置。 */
  const RELAY_HUB_KEY = 'fluxhub.source.relay.v1';
  let relayBase = $state('http://127.0.0.1:8787');
  let relayKey = $state('');
  let relayLiveOnly = $state(false);
  /* R65：输出格式——m3u 给播放器；catalog.json 给认 JSON 目录的第三方软件（含备选/分值/状态）。 */
  let relayFormat = $state<'m3u' | 'catalog'>('m3u');
  const relayOut = $derived(relayOutputUrl(relayBase, relayKey, relayFormat, relayLiveOnly));
  const relayMasked = $derived(relayOut.url ? maskRelayOutputUrl(relayOut.url) : '');
  let relayKeyVisible = $state(false);
  let relayProbing = $state(false);
  let relayProbe = $state<RelayProbeReply | null>(null);
  const relayProbeText = $derived(relayProbeSummary(relayProbe));
  /** R69：正在从同一个中枢同步节目单（`/sub/epg.xml?bind=1`）。 */
  let relayEpgBusy = $state(false);

  /* R53：左栏列表筛选（发现源 / 已确认源共用）。 */
  let listFilter = $state('');
  const filterText = $derived(listFilter.trim().toLowerCase());
  const discoveryShown = $derived(
    filterText
      ? $sourceConfig.discovery.filter(
          (d) =>
            d.url.toLowerCase().includes(filterText) ||
            d.kind.toLowerCase().includes(filterText) ||
            (isRelayOutputUrl(d.url) && 'relay'.includes(filterText)),
        )
      : $sourceConfig.discovery,
  );
  const sourcesShown = $derived(
    filterText
      ? $sourceConfig.sources.filter(
          (s) =>
            s.url.toLowerCase().includes(filterText) ||
            s.kind.toLowerCase().includes(filterText) ||
            (isRelayOutputUrl(s.url) && 'relay'.includes(filterText)),
        )
      : $sourceConfig.sources,
  );

  /* R54：发现源 / 已确认源批量启用状态。 */
  const allDiscoveryEnabled = $derived(
    $sourceConfig.discovery.length > 0 && $sourceConfig.discovery.every((d) => d.enabled),
  );
  const allSourcesEnabled = $derived(
    $sourceConfig.sources.length > 0 && $sourceConfig.sources.every((s) => s.enabled),
  );

  function batchDiscovery(): void {
    const next = !allDiscoveryEnabled;
    setAllDiscoveryEnabled(next);
    void flushSourceConfig();
    say(`${next ? '已启用' : '已停用'}全部发现源（${$sourceConfig.discovery.length} 条）`);
  }

  function batchSources(): void {
    const next = !allSourcesEnabled;
    setAllSourcesEnabled(next);
    void flushSourceConfig();
    say(`${next ? '已启用' : '已停用'}全部已确认源（${$sourceConfig.sources.length} 条）`);
  }

  function changeSourcePriority(s: SourceEntry, e: Event): void {
    const input = e.currentTarget as HTMLInputElement;
    const raw = input.value.trim();
    const n = Number(raw);
    const p = raw !== '' && Number.isFinite(n) ? Math.max(0, Math.min(100, Math.round(n))) : s.priority;
    input.value = String(p);
    if (p === s.priority) return;
    setSourcePriority(s.id, p);
    void flushSourceConfig();
    say(`已把源优先级设为 ${p}（同分时高优先）`);
  }

  function saveRelayDraft(): void {
    relayProbe = null;
    writeStorage(
      RELAY_HUB_KEY,
      JSON.stringify({
        base: relayBase,
        key: relayKey,
        liveOnly: relayLiveOnly,
        format: relayFormat,
      }),
    );
  }

  /** R59：对当前 Relay 输出地址做一次真实在线探测（主程序走 WinHTTP，预览模式走 mock）。 */
  async function probeRelay(): Promise<void> {
    const out = relayOutputUrl(relayBase, relayKey, relayFormat, relayLiveOnly);
    if (out.error) {
      say(out.error, 'warn');
      return;
    }
    if (relayProbing) return;
    relayProbing = true;
    relayProbe = null;
    try {
      const r = await bridge.sendCommand<RelayProbeReply>('source_relay_probe', {
        url: out.url,
        format: relayFormat,
        allowPrivate: out.needsPrivate || $sourceConfig.allowPrivate,
      });
      relayProbe = r;
      const text = relayProbeSummary(r);
      say(text, r.online ? 'ok' : 'warn');
    } catch (e) {
      const err = e instanceof Error ? e.message : String(e);
      relayProbe = { ok: false, online: false, status: 0, channels: 0, elapsedMs: 0, error: err };
      say(relayProbeSummary(relayProbe), 'warn');
    } finally {
      relayProbing = false;
    }
  }

  /**
   * R69：把中枢节目单同步进客户端 EPG 库。
   *
   * 走的是 `importRelayEpgFromUrl`——地址由这里拼，因为两件事只有我们知道：
   * `?bind=1`（让中枢把 `<channel id>` 重写成出口稳定键 `rh:…`，与 m3u 的 tvg-id 同键），
   * 以及一个宽窗口（中枢默认只给 `[now-1h, now+24h]`，不带宽窗口等于只导进今天）。
   */
  async function syncRelayEpg(): Promise<void> {
    if (relayEpgBusy) return;
    const base = relayBase.trim();
    const key = relayKey.trim();
    if (!base) {
      say('先填中枢地址', 'warn');
      return;
    }
    if (!key) {
      say('先填订阅密钥（中枢「订阅密钥」里的 relay-…）', 'warn');
      return;
    }
    relayEpgBusy = true;
    try {
      const r = await importRelayEpgFromUrl(base, key);
      say(
        r.stored > 0
          ? `节目单已同步：${r.channels} 个频道 / ${r.stored} 条节目（按 tvg-id 直接对上频道）`
          : `${r.channels} 个频道已对上，但窗口内没有节目——中枢侧节目还没抓到或窗口太窄`,
        r.stored > 0 ? 'ok' : 'warn',
      );
    } catch (e) {
      const err = e instanceof Error ? e.message : String(e);
      say(`节目单同步失败：${err.replace(/^epg_(import|fetch):\s*/, '')}`, 'err');
    } finally {
      relayEpgBusy = false;
    }
  }

  /** 粘贴完整中枢输出地址时自动拆成地址 + 密钥（填在两栏任意一栏都认）。 */
  function absorbRelayOutput(raw: string): boolean {
    const parsed = parseRelayOutputUrl(raw);
    if (!parsed.ok) {
      if (!parsed.base) return false;
      relayBase = parsed.base;
      relayKey = '';
      saveRelayDraft();
      say(
        parsed.placeholder
          ? '已识别 Relay 输出地址，但密钥仍是占位符 <key>：请填中枢「订阅密钥」页签发的 key'
          : '已识别 Relay 输出地址：请填写中枢「订阅密钥」页签发的 key',
        'warn',
      );
      return true;
    }
    relayBase = parsed.base;
    relayKey = parsed.key;
    relayLiveOnly = parsed.liveOnly === true;
    relayFormat = parsed.format === 'catalog' ? 'catalog' : 'm3u';
    saveRelayDraft();
    say('已从完整输出地址解析出中枢地址与订阅密钥');
    return true;
  }

  function onRelayBaseInput(value: string): void {
    if (!absorbRelayOutput(value)) saveRelayDraft();
  }

  function onRelayKeyInput(value: string): void {
    if (!absorbRelayOutput(value)) saveRelayDraft();
  }

  /** R53：复制含订阅密钥的完整输出地址（给外部播放器或排查用），并提醒勿外传。 */
  async function copyRelayOutput(): Promise<void> {
    const out = relayOutputUrl(relayBase, relayKey, relayFormat, relayLiveOnly);
    if (out.error) {
      say(out.error, 'warn');
      return;
    }
    let copied = false;
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(out.url);
        copied = true;
      }
    } catch {
      copied = false;
    }
    if (!copied) {
      try {
        const ta = document.createElement('textarea');
        ta.value = out.url;
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        document.body.appendChild(ta);
        ta.select();
        copied = document.execCommand('copy');
        ta.remove();
      } catch {
        copied = false;
      }
    }
    if (copied) say('已复制中枢输出地址（含订阅密钥，请勿外传）', 'warn');
    else say('复制失败：请手动选中输出地址复制', 'warn');
  }

  function loadRelayDraft(): void {
    const raw = readStorage(RELAY_HUB_KEY);
    if (!raw) return;
    try {
      const o = JSON.parse(raw) as {
        base?: unknown;
        key?: unknown;
        liveOnly?: unknown;
        format?: unknown;
      };
      if (typeof o.base === 'string' && o.base.trim()) relayBase = o.base;
      if (typeof o.key === 'string') relayKey = o.key;
      if (typeof o.liveOnly === 'boolean') relayLiveOnly = o.liveOnly;
      // R65：旧草稿没有 format 字段，缺省保持 m3u，行为与 R59 一致。
      if (o.format === 'catalog' || o.format === 'm3u') relayFormat = o.format;
    } catch {
      void 0;
    }
  }

  // 编辑映射面板（master §4.3 / M6）：key 取自最近刷新报告，或手工输入。
  let editKey = $state('');
  let editRenamed = $state('');
  let editGroup = $state('');
  let editHidden = $state(false);
  let editPinned = $state(false);
  let editingKey = $state(''); // 非空表示正在编辑已有项（key 只读）
  /* 视图说明：页头轻量面板，技术口径与安全说明集中放这里，不占页面行高。 */
  let showHelp = $state(false);
  function onHelpKey(e: KeyboardEvent): void {
    if (e.key === 'Escape' && showHelp) showHelp = false;
  }
  const options = $derived(channelOptions($sourceReport));

  /** 结果条按级别着色（master §6.5：L2 强提醒 → 报告条红色；未发布且无失败源 → 黄色）。 */
  function say(text: string, kind: 'ok' | 'warn' | 'err' = 'ok', undo: (() => void) | null = null): void {
    notice = text;
    noticeKind = kind;
    noticeUndo = undo;
  }

  function clearNotice(): void {
    notice = '';
    noticeKind = 'ok';
    noticeUndo = null;
  }

  function runUndo(): void {
    const fn = noticeUndo;
    noticeUndo = null;
    fn?.();
  }

  const badge = $derived(badgeFromConfig($sourceConfig));
  const busy = $derived($sourceRuntime.busy);
  const phase = $derived($sourceRuntime.phase);
  const selectedCount = $derived($sourceSelected.size);
  const highCandidateCount = $derived($sourceCandidates.filter((c) => c.trust === 'high').length);
  const trustCounts = $derived({
    high: highCandidateCount,
    medium: $sourceCandidates.filter((c) => c.trust === 'medium').length,
    low: $sourceCandidates.filter((c) => c.trust === 'low').length,
  });

  /* R56：候选筛选 + 批量勾选作用于当前筛选结果。 */
  let candFilter = $state('');
  const candText = $derived(candFilter.trim().toLowerCase());
  const candidatesShown = $derived(
    candText
      ? $sourceCandidates.filter(
          (c) =>
            c.url.toLowerCase().includes(candText) ||
            c.trust.toLowerCase().includes(candText) ||
            trustLabel(c.trust).toLowerCase().includes(candText),
        )
      : $sourceCandidates,
  );
  const highCandidateCountShown = $derived(candidatesShown.filter((c) => c.trust === 'high').length);

  function selectAllCandidates(): void {
    sourceSelected.set(new Set(candidatesShown.map((c) => c.url)));
    say(`已勾选${candText ? '当前筛选' : '全部'}候选（${candidatesShown.length} 条）`);
  }

  function selectHighCandidates(): void {
    sourceSelected.set(new Set(candidatesShown.filter((c) => c.trust === 'high').map((c) => c.url)));
    say(`已勾选${candText ? '当前筛选' : '全部'}高可信候选（${highCandidateCountShown} 条）`);
  }

  function clearCandidateSelection(): void {
    sourceSelected.set(new Set());
    say('已清空候选勾选');
  }
  const enabledSources = $derived($sourceConfig.sources.filter((s) => s.enabled).length);
  const stageLabel = $derived(STAGE_LABEL[$sourceRuntime.stage] ?? $sourceRuntime.stage ?? '');
  const pct = $derived($sourceRuntime.total > 0 ? Math.round(($sourceRuntime.done / $sourceRuntime.total) * 100) : 0);

  onMount(() => {
    initSourceStore();
    loadRelayDraft();
  });

  function shortUrl(url: string): string {
    return url.length > 48 ? `${url.slice(0, 46)}…` : url;
  }

  function addDiscovery(): void {
    const check = normalizeFeedUrl(urlInput);
    if (check.error) {
      say(check.error, 'warn');
      return;
    }
    const dup = findFeedDuplicate($sourceConfig, check.url);
    if (dup) {
      say(dup === 'discovery' ? '该地址已在发现源列表中' : '该地址已在已确认源中', 'warn');
      return;
    }
    addDiscoveryEntry(kind, check.url);
    urlInput = '';
    say('已加入发现源（400ms 内自动保存）');
  }

  function removeDiscovery(d: DiscoveryEntry): void {
    const index = $sourceConfig.discovery.findIndex((x) => x.id === d.id);
    if (index < 0) return;
    const snapshot: DiscoveryEntry = { ...d };
    removeDiscoveryEntry(d.id);
    void flushSourceConfig();
    say(`已移除发现源：${shortUrl(snapshot.url)}`, 'ok', () => {
      restoreDiscoveryEntry(snapshot, index);
      void flushSourceConfig();
      say(`已恢复发现源：${shortUrl(snapshot.url)}`);
    });
  }

  function removeSource(s: SourceEntry): void {
    const index = $sourceConfig.sources.findIndex((x) => x.id === s.id);
    if (index < 0) return;
    const snapshot: SourceEntry = { ...s };
    removeSourceEntry(s.id);
    void flushSourceConfig();
    say(`已移除已确认源：${shortUrl(snapshot.url)}`, 'ok', () => {
      restoreSourceEntry(snapshot, index);
      void flushSourceConfig();
      say(`已恢复已确认源：${shortUrl(snapshot.url)}`);
    });
  }

  /** R52：把 Relay 中枢输出（`/sub/m3u?key=…`）直接加入已确认源或发现源。 */
  function addRelayOutput(target: 'sources' | 'discovery'): void {
    saveRelayDraft();
    const out = relayOutputUrl(relayBase, relayKey, relayFormat, relayLiveOnly);
    if (out.error) {
      say(out.error, 'warn');
      return;
    }
    const dup = findFeedDuplicate($sourceConfig, out.url);
    if (dup) {
      say(dup === 'discovery' ? '该 Relay 输出已在发现源中' : '该 Relay 输出已在已确认源中', 'warn');
      return;
    }
    const enablePrivate = out.needsPrivate && !$sourceConfig.allowPrivate;
    if (enablePrivate) updateSourceConfig((c) => ({ ...c, allowPrivate: true }));
    // R68：源类型必须跟着输出格式走。以前这里硬编码 'm3u'，用户把格式选成 catalog 后，
    // 探测显示「N 个频道、带备选」，加入源却按 m3u 去解析 JSON → 0 条，等于白导。
    const srcKind = relayFormat === 'catalog' ? 'catalog' : 'm3u';
    if (target === 'sources') addSourceEntry(out.url, srcKind);
    else addDiscoveryEntry(srcKind, out.url);
    void flushSourceConfig();
    const where = target === 'sources' ? '已确认源' : '发现源';
    say(
      `已把 Relay 中枢输出加入${where}${enablePrivate ? '，并已开启允许私网地址（本机 Relay 必需）' : ''}`,
      out.needsPrivate ? 'warn' : 'ok',
    );
  }

  function toggleSelect(url: string): void {
    sourceSelected.update((s) => {
      const n = new Set(s);
      if (n.has(url)) n.delete(url);
      else n.add(url);
      return n;
    });
  }

  /** 暂停/继续与提示条确认的在途锁：冲突时按钮禁用，防止连点重复下发。 */
  let pausing = $state(false);
  let noticeBusy = $state(false);

  async function doDiscover(): Promise<void> {
    if (busy) return;
    clearNotice();
    await discoverSources();
  }

  async function doRefresh(): Promise<void> {
    confirmingRefresh = false;
    if (busy) return;
    clearNotice();
    const urls = selectedCount > 0 ? [...$sourceSelected] : undefined;
    const rep = await refreshSources(urls);
    if (rep) {
      if (rep.published) {
        say(`刷新完成：发布 ${rep.items} 条线路 / ${rep.groups} 组`, 'ok');
      } else if (rep.failed > 0) {
        say(`刷新完成：未发布（保留上一版列表；失败 ${rep.failed} 源）`, 'err');
      } else {
        say(`刷新完成：无可用线路（验效 ${rep.probePassed}/${rep.probed}），未发布（保留上一版）`, 'warn');
      }
    }
  }

  async function doRollback(): Promise<void> {
    confirmingRollback = false;
    if (busy) return;
    const pl = await rollbackSources();
    say(
      pl ? `已回滚到上次好列表：${pl.count} 条` : '回滚失败（可能还没有好快照）',
      pl ? 'ok' : 'err',
    );
    // 崩溃恢复提示已处理：无论回滚成败都清标记，避免下次启动重复提示。
    if ($sourcePendingNotice) {
      sourcePendingNotice.set(false);
      await ackStartupFlags();
    }
  }

  async function doDismissPending(): Promise<void> {
    if (noticeBusy) return;
    noticeBusy = true;
    try {
      await dismissPendingNotice();
      say('已忽略上次未完成提示（当前列表未变）');
    } finally {
      noticeBusy = false;
    }
  }

  async function doAck(): Promise<void> {
    if (noticeBusy) return;
    noticeBusy = true;
    try {
      await ackSourceAlert();
      say('已确认失效提醒');
    } finally {
      noticeBusy = false;
    }
  }

  async function doPause(): Promise<void> {
    if (pausing) return;
    pausing = true;
    try {
      if ($sourceRuntime.paused) await resumeSourceRefresh();
      else await pauseSourceRefresh();
    } finally {
      pausing = false;
    }
  }

  function startEdit(key: string): void {
    const found = $sourceConfig.channelEdits.find((e) => e.key === key);
    editingKey = key;
    editKey = key;
    editRenamed = found?.renamed ?? '';
    editGroup = found?.group ?? '';
    editHidden = found?.hidden ?? false;
    editPinned = found?.pinned ?? false;
    clearNotice();
  }

  function resetEdit(): void {
    editingKey = '';
    editKey = '';
    editRenamed = '';
    editGroup = '';
    editHidden = false;
    editPinned = false;
  }

  function commitEdit(): void {
    const edit = normalizeChannelEdit({
      key: editKey,
      renamed: editRenamed,
      group: editGroup,
      hidden: editHidden,
      pinned: editPinned,
    });
    if (!edit) {
      say('请填写频道 key（可从下拉选择最近刷新过的频道）', 'warn');
      return;
    }
    saveChannelEdit(edit);
    void flushSourceConfig();
    const phrase = `${channelEditLabel(edit)}：${channelEditTags(edit).join(' / ') || '仅记录'}`;
    say(`已保存编辑项（${phrase}），下次刷新发布时生效`);
    resetEdit();
  }

  function doDeleteEdit(edit: ChannelEdit): void {
    const index = $sourceConfig.channelEdits.findIndex((e) => e.key === edit.key);
    if (index < 0) return;
    const snapshot: ChannelEdit = { ...edit };
    deleteChannelEdit(snapshot.key);
    void flushSourceConfig();
    if (editingKey === snapshot.key) resetEdit();
    say(`已移除编辑项：${snapshot.key}`, 'ok', () => {
      restoreChannelEdit(snapshot, index);
      void flushSourceConfig();
      say(`已恢复编辑项：${snapshot.key}`);
    });
  }
</script>

<svelte:window onkeydown={onHelpKey} />

<section class="src">
  <header class="vhead src-head">
    <div class="v-title">
      <h3>源管理</h3>
      <p class="v-sub">发现、采集、验效并发布直播源</p>
    </div>
    <div class="v-hud src-hud">
      {#if badge.count > 0}
        <button class="badge v-tag pill err tap" onclick={() => void doAck()} title={alertDetail(badge.level)}>
          <span class="badge-dot" aria-hidden="true"></span>
          {alertText(badge.level)} · {badge.count} 源（点击确认）
        </button>
      {:else}
        <span class="v-pill ok"><span class="dot ok"></span>无失效提醒</span>
      {/if}
      {#if $sourceConfig.allowPrivate}
        <span class="v-pill warn" title="SSRF 门禁已放行本机 / 内网地址">已允许私网地址</span>
      {/if}
      <span class="v-pill" class:ok={$sourceConfig.sources.length > 0}>
        已配置 {enabledSources} 源 · 候选 {$sourceCandidates.length}
      </span>
      <button class="v-btn ghost" aria-expanded={showHelp} aria-controls="source-help" onclick={() => (showHelp = !showHelp)}>说明</button>
    </div>
    {#if showHelp}
      <div class="info-backdrop" onclick={() => (showHelp = false)} role="presentation"></div>
      <div class="src-help-panel" id="source-help" role="dialog" aria-label="源管理说明">
        <header class="info-head">
          <div><strong>关于源管理</strong><span>流程、安全与诊断口径</span></div>
          <button class="help-x" onclick={() => (showHelp = false)} aria-label="关闭说明">×</button>
        </header>
        <p>按「发现 → 采集 → 验效 → 择优 → 发布」整理直播源，最终覆盖当前播放列表；源文件与上次好快照分开保存。</p>
        <dl>
          <dt>启动刷新</dt><dd>默认关闭，不设后台定时。开启后仅开机自动刷新一次，距上次成功刷新小于 TTL 则跳过。</dd>
          <dt>网络与安全</dt><dd>默认关闭：刷新与发现仅放行公网地址，localhost / 127.0.0.1 / 局域网 / 链路本地 / 保留段一律拒绝（SSRF 防护）。仅当需要刷新局域网或本机自建源时开启；开启后立即保存，下次发现/刷新生效。</dd>
          <dt>编辑映射</dt><dd>按频道 key 重放人工编辑：隐藏 / 改名 / 改组 / 置顶。key 取自最近一次刷新的列表，改动在下次「刷新并发布」时生效。</dd>
          <dt>刷新报告</dt><dd>验效通过/探测数、内容拒收、冻结、跳过、单源频道与耗时均为诊断真值；失败源可展开查看，回滚会用上次好快照覆盖当前列表。</dd>
        </dl>
        <div class="info-acts"><button class="v-btn" onclick={() => (showHelp = false)}>知道了</button></div>
      </div>
    {/if}
  </header>

  {#if $sourceRuntime.error}
    <div class="v-banner err flush" role="alert">{ $sourceRuntime.error }</div>
  {/if}
  {#if notice}
    <div class="v-banner {noticeKind} flush" role="status">
      <div class="src-notice">
        <span>{notice}</span>
        {#if noticeUndo}
          <button class="v-btn ghost" onclick={runUndo}>撤销</button>
        {/if}
      </div>
    </div>
  {/if}

  {#if $sourcePendingNotice}
    <div class="v-banner warn flush" role="alertdialog" aria-label="上次更新未完成">
      上次更新未完成（可能进程异常退出）。
      <button class="v-btn danger" disabled={busy} onclick={() => void askRollback()}>回滚到上次好列表</button>
      <button class="v-btn ghost" disabled={noticeBusy} onclick={() => void doDismissPending()}>忽略</button>
    </div>
  {/if}

  <div class="grid">
    <!-- 左：发现源配置 -->
    <div class="panel" data-focus-group="source-discover">
      <div class="sec-head">
        <h4>发现源（8 类输入格式）</h4>
        {#if $sourceConfig.discovery.length > 1}
          <button class="v-btn ghost sec-act" onclick={batchDiscovery}>
            {allDiscoveryEnabled ? '全部停用' : '全部启用'}
          </button>
        {/if}
      </div>
      <div class="addrow">
        <select class="v-select" bind:value={kind} aria-label="源类型">
          {#each DISCOVERY_KINDS as k (k.kind)}
            <option value={k.kind}>{k.label}</option>
          {/each}
        </select>
        <input
          class="v-input"
          type="url"
          placeholder="https://example.com/list.m3u"
          bind:value={urlInput}
          onkeydown={(e) => { if (e.key === 'Enter') addDiscovery(); }}
          aria-label="发现源地址"
        />
        <button class="v-btn" onclick={addDiscovery}>添加</button>
      </div>
      {#if $sourceConfig.discovery.length + $sourceConfig.sources.length > 0}
        <div class="src-filter">
          <input
            class="v-input"
            type="search"
            placeholder="筛选地址 / 类型 / Relay"
            bind:value={listFilter}
            aria-label="筛选发现源与已确认源"
          />
          {#if filterText}
            <button class="v-btn ghost" onclick={() => (listFilter = '')}>清空</button>
          {/if}
        </div>
      {/if}
      {#if $sourceConfig.discovery.length === 0}
        <p class="hint">还没有发现源。添加订阅地址后点击「发现源」。</p>
      {:else if discoveryShown.length === 0}
        <p class="hint">发现源里没有匹配「{listFilter.trim()}」的条目。</p>
      {:else}
        <ul class="rows">
          {#each discoveryShown as d (d.id)}
            <li>
              <label class="chk">
                <input type="checkbox" checked={d.enabled} onchange={() => toggleDiscoveryEnabled(d.id)} />
                <span class="v-tag">{d.kind}</span>
                {#if isRelayOutputUrl(d.url)}<span class="v-tag outline ok">Relay</span>{/if}
                <span class="url" class:off={!d.enabled} title={d.url}>{d.url}</span>
              </label>
              <button class="v-btn ghost" onclick={() => removeDiscovery(d)}>删除</button>
            </li>
          {/each}
        </ul>
      {/if}

      <div class="sec-head">
        <h4>已确认源（刷新时直连）</h4>
        {#if $sourceConfig.sources.length > 1}
          <button class="v-btn ghost sec-act" onclick={batchSources}>
            {allSourcesEnabled ? '全部停用' : '全部启用'}
          </button>
        {/if}
      </div>
      {#if $sourceConfig.sources.length === 0}
        <p class="hint">还没有已确认源。可在下方候选里勾选后刷新（选中 url 会成为源），或稍后在此看到。</p>
      {:else if sourcesShown.length === 0}
        <p class="hint">已确认源里没有匹配「{listFilter.trim()}」的条目。</p>
      {:else}
        <p class="hint">勾选启用（停用不参与刷新）；优先级 0–100，同分时高优先。</p>
        <ul class="rows">
          {#each sourcesShown as s (s.id)}
            <li>
              <label class="chk">
                <input
                  type="checkbox"
                  checked={s.enabled}
                  onchange={() => {
                    toggleSourceEnabled(s.id);
                    void flushSourceConfig();
                    say(`${s.enabled ? '已停用' : '已启用'}已确认源：${shortUrl(s.url)}`);
                  }}
                />
                <span class="v-tag">{s.kind}</span>
                {#if isRelayOutputUrl(s.url)}<span class="v-tag outline ok">Relay</span>{/if}
                <span class="url" class:off={!s.enabled} title={s.url}>{s.url}</span>
              </label>
              <input
                class="v-input prio-input"
                type="number"
                min="0"
                max="100"
                step="1"
                value={s.priority}
                onchange={(e) => changeSourcePriority(s, e)}
                aria-label={`${shortUrl(s.url)} 优先级`}
                title="优先级 0–100（同分时高优先）"
              />
              <button class="v-btn ghost" onclick={() => removeSource(s)}>移除</button>
            </li>
          {/each}
        </ul>
      {/if}

      <h4>Relay 中枢订阅</h4>
      <p class="hint">对接本机 D 盘 Relay 中枢：填入中枢地址与「订阅密钥」页签发的 key，把中枢整理后的清单加入 FluxHub。</p>
      <div class="relay-grid">
        <div class="field">
          <span>中枢地址（可粘贴完整输出地址自动解析）</span>
          <input
            class="v-input"
            bind:value={relayBase}
            oninput={(e) => onRelayBaseInput(e.currentTarget.value)}
            placeholder="http://127.0.0.1:8787"
            aria-label="Relay 中枢地址"
          />
        </div>
        <div class="field">
          <span>订阅密钥</span>
          <div class="relay-key-line">
            <input
              class="v-input"
              type={relayKeyVisible ? 'text' : 'password'}
              bind:value={relayKey}
              oninput={(e) => onRelayKeyInput(e.currentTarget.value)}
              placeholder="relay-…（中枢「订阅密钥」）"
              aria-label="Relay 订阅密钥"
              autocomplete="off"
            />
            <button
              type="button"
              class="v-btn ghost"
              aria-pressed={relayKeyVisible}
              aria-label={relayKeyVisible ? '隐藏订阅密钥' : '显示订阅密钥'}
              onclick={() => (relayKeyVisible = !relayKeyVisible)}
            >{relayKeyVisible ? '隐藏' : '显示'}</button>
          </div>
        </div>
      </div>
      <label class="chk relay-format">
        <input
          type="checkbox"
          checked={relayFormat === 'catalog'}
          onchange={(e) => {
            relayFormat = (e.currentTarget as HTMLInputElement).checked ? 'catalog' : 'm3u';
            saveRelayDraft();
            say(
              relayFormat === 'catalog'
                ? 'Relay 输出改为目录 JSON（catalog.json）：含备选线路、分值与状态'
                : 'Relay 输出改回 M3U 播放列表',
            );
          }}
        />
        目录格式（catalog.json：带备选线路、分值与状态）
      </label>
      <label class="chk relay-live">
        <input
          type="checkbox"
          checked={relayLiveOnly}
          onchange={(e) => {
            relayLiveOnly = (e.currentTarget as HTMLInputElement).checked;
            saveRelayDraft();
            say(relayLiveOnly ? 'Relay 输出仅包含直播频道（kind=live）' : 'Relay 输出包含全部流类型');
          }}
        />
        仅直播频道（输出地址追加 kind=live）
      </label>
      {#if relayOut.error}
        <p class="hint relay-tip">{relayOut.error}</p>
      {:else}
        <p class="hint relay-out" title="含订阅密钥的中枢输出地址（预览已打码）">输出地址：<span class="url">{relayMasked}</span></p>
        <p class="hint">
          {relayFormat === 'catalog'
            ? '目录 JSON 供认结构化清单的第三方软件使用；播放器请用 M3U。'
            : '默认导出中枢全部流类型（live / vod / music）；勾选「仅直播」后只拉直播流。'}
        </p>
        {#if relayOut.needsPrivate && !$sourceConfig.allowPrivate}
          <p class="hint warn-text">本机 / 局域网中枢需放行私网地址：加入时会自动开启「允许私网地址」。</p>
        {/if}
      {/if}
      <div class="actions">
        <button class="v-btn" disabled={!!relayOut.error} onclick={() => addRelayOutput('sources')}>加入已确认源</button>
        <button class="v-btn ghost" disabled={!!relayOut.error} onclick={() => addRelayOutput('discovery')}>作为发现源</button>
        <button class="v-btn ghost" disabled={!!relayOut.error} onclick={() => void copyRelayOutput()}>复制输出地址</button>
        <button class="v-btn ghost" disabled={!!relayOut.error || relayProbing} onclick={() => void probeRelay()}>
          {relayProbing ? '探测中…' : '探测中枢'}
        </button>
        <button class="v-btn ghost" disabled={!!relayOut.error || relayEpgBusy} onclick={() => void syncRelayEpg()}>
          {relayEpgBusy ? '同步中…' : '同步节目单'}
        </button>
      </div>
      {#if relayProbeText}
        <p class="hint relay-probe" class:ok-text={relayProbe?.online} class:warn-text={!relayProbe?.online} role="status">
          {relayProbeText}
        </p>
      {/if}

      <h4>启动刷新（可选，默认关）</h4>
      <div class="startup-cfg">
        <label class="chk">
          <input
            type="checkbox"
            checked={$sourceConfig.refreshOnStart}
            onchange={(e) => {
              const on = (e.currentTarget as HTMLInputElement).checked;
              updateSourceConfig((c) => ({ ...c, refreshOnStart: on }));
              void flushSourceConfig();
              say(on ? '已开启启动刷新（开机自动刷一次，12h 内不重复）' : '已关闭启动刷新');
            }}
          />
          开机自动刷新一次
        </label>
        <label class="field">
          <span>TTL（小时）</span>
          <input
            class="v-input"
            type="number"
            min="1"
            max="168"
            value={Math.round($sourceConfig.refreshOnStartTtlMs / 3600000)}
            onchange={(e) => {
              const hours = Math.min(168, Math.max(1, Number((e.currentTarget as HTMLInputElement).value) || 12));
              updateSourceConfig((c) => ({ ...c, refreshOnStartTtlMs: hours * 3600000 }));
              void flushSourceConfig();
              say(`启动刷新间隔已设为 ${hours} 小时`);
            }}
          />
        </label>
      </div>

      <h4>网络与安全</h4>
      <div class="startup-cfg">
        <label class="chk">
          <input
            type="checkbox"
            checked={$sourceConfig.allowPrivate}
            onchange={(e) => {
              const on = (e.currentTarget as HTMLInputElement).checked;
              updateSourceConfig((c) => ({ ...c, allowPrivate: on }));
              void flushSourceConfig();
              say(
                on
                  ? '已允许私网地址：本机/局域网自建源可被发现和刷新（SSRF 门禁对本机/内网放行）'
                  : '已关闭私网地址：仅允许公网地址（默认）',
                on ? 'warn' : 'ok',
              );
            }}
          />
          允许私网地址（局域网 / 本机自建源）
        </label>
      </div>

      <div class="actions">
        <button class="v-btn primary" disabled={busy} aria-busy={busy} onclick={() => void doDiscover()}>
          {phase === 'discovering' ? '发现中…' : '发现源'}
        </button>
        {#if confirmingRefresh}
          <span class="confirm" role="alertdialog" aria-label="刷新确认" bind:this={refreshConfirmEl}>
            将覆盖当前播放列表（{enabledSources} 个已确认源{selectedCount > 0 ? `，勾选 ${selectedCount} 个候选` : ''}）。
            <button class="v-btn danger" disabled={busy} onclick={() => void doRefresh()}>确认刷新</button>
            <button class="v-btn ghost" data-confirm-cancel onclick={() => (confirmingRefresh = false)}>取消</button>
          </span>
        {:else}
          <button class="v-btn" disabled={busy} aria-busy={busy} onclick={() => void askRefresh()}>刷新并发布…</button>
        {/if}
        {#if phase === 'refreshing' || $sourceRuntime.paused}
          <button class="v-btn ghost" disabled={pausing} onclick={() => void doPause()}>
            {$sourceRuntime.paused ? '继续' : '暂停'}
          </button>
        {/if}
        <button class="v-btn ghost" onclick={() => { resetSourceRuntime(); say('已重置界面状态（配置与列表未动）'); }}>
          重置界面
        </button>
      </div>

      {#if busy || phase === 'refreshing' || phase === 'paused'}
        <div class="progress" aria-live="polite">
          <span>{phase === 'discovering' ? '发现中' : $sourceRuntime.paused ? '已暂停' : stageLabel || '刷新中'}</span>
          <div class="bar-track"><div class="bar-fill" style={`width:${pct}%`}></div></div>
          <span class="num">{$sourceRuntime.done}/{$sourceRuntime.total}</span>
        </div>
      {/if}
    </div>

    <!-- 右：候选清单 -->
    <div class="panel" data-focus-group="source-candidates">
      <div class="sec-head">
        <h4>发现候选（{selectedCount} 已勾选）</h4>
        {#if $sourceCandidates.length > 0}
          <div class="cand-ops">
            <button class="v-btn ghost sec-act" disabled={highCandidateCountShown === 0} onclick={selectHighCandidates}>仅高可信</button>
            <button class="v-btn ghost sec-act" onclick={selectAllCandidates}>全选</button>
            <button class="v-btn ghost sec-act" disabled={selectedCount === 0} onclick={clearCandidateSelection}>清空</button>
          </div>
        {/if}
      </div>
      {#if $sourceCandidates.length === 0}
        <p class="hint">点击「发现源」后，候选会出现在这里（高可信默认勾选，中/低可信默认不勾选）。</p>
      {:else}
        <p class="hint">高可信 {trustCounts.high} · 中 {trustCounts.medium} · 低 {trustCounts.low}；批量勾选作用于当前筛选结果。</p>
        <div class="src-filter">
          <input
            class="v-input"
            type="search"
            placeholder="筛选候选地址 / 可信度"
            bind:value={candFilter}
            aria-label="筛选发现候选"
          />
          {#if candText}
            <button class="v-btn ghost" onclick={() => (candFilter = '')}>清空筛选</button>
          {/if}
        </div>
        {#if candidatesShown.length === 0}
          <p class="hint">没有匹配「{candFilter.trim()}」的候选。</p>
        {:else}
          <ul class="rows cand">
            {#each candidatesShown as c (c.url)}
            <li>
              <label class="chk">
                <input type="checkbox" checked={$sourceSelected.has(c.url)} onchange={() => toggleSelect(c.url)} />
                <span class="v-tag outline {c.trust === 'high' ? 'ok' : c.trust === 'medium' ? 'warn' : ''}">{trustLabel(c.trust)}</span>
                <span class="url" title={c.url}>{c.url}</span>
              </label>
              <button class="v-btn ghost" onclick={() => void dismissCandidate(c.url)} title="不再发现此源">移除</button>
            </li>
            {/each}
          </ul>
        {/if}
      {/if}
    </div>

    <!-- 编辑映射（channelEdits）：按 channel key 覆盖改名/隐藏/置顶/分组 -->
    <div class="panel edits">
      <h4>编辑映射（{$sourceConfig.channelEdits.length}）</h4>
      {#if $sourceConfig.channelEdits.length === 0}
        <p class="hint">还没有编辑项。可从最近刷新的频道里选一个，或手工输入频道 key。</p>
      {:else}
        <ul class="rows">
          {#each $sourceConfig.channelEdits as e (e.key)}
            <li>
              <span class="edit-name" title={e.key}>{channelEditLabel(e)}</span>
              <span class="edit-tags">
                {#each channelEditTags(e) as tag}
                  <span class="v-tag">{tag}</span>
                {/each}
              </span>
              <span class="edit-ops">
                <button class="v-btn ghost" onclick={() => startEdit(e.key)}>改</button>
                <button class="v-btn ghost" onclick={() => doDeleteEdit(e)} title="移除此编辑项（可撤销）">删</button>
              </span>
            </li>
          {/each}
        </ul>
      {/if}

      <div class="edit-form">
        <label class="field">
          <span>频道 key {editingKey ? '（编辑中，只读）' : ''}</span>
          <input
            class="v-input"
            bind:value={editKey}
            readonly={editingKey !== ''}
            list="source-channel-keys"
            placeholder="如 cctv-1 或 m3u-xxxx"
            aria-label="频道 key"
          />
          <datalist id="source-channel-keys">
            {#each options as o (o.key)}
              <option value={o.key}>{o.title}{o.group ? ` · ${o.group}` : ''}</option>
            {/each}
          </datalist>
        </label>
        <div class="edit-row">
          <label class="field">
            <span>改名</span>
            <input class="v-input" bind:value={editRenamed} placeholder="留空则沿用原名" aria-label="改名" />
          </label>
          <label class="field">
            <span>分组</span>
            <input class="v-input" bind:value={editGroup} placeholder="留空则沿用原分组" aria-label="分组" />
          </label>
        </div>
        <div class="edit-row flags">
          <label class="chk"><input type="checkbox" bind:checked={editHidden} /> 隐藏（该频道不进入发布列表）</label>
          <label class="chk"><input type="checkbox" bind:checked={editPinned} /> 置顶（刷新后稳定排前）</label>
        </div>
        <div class="actions">
          <button class="v-btn primary" onclick={commitEdit}>{editingKey ? '保存修改' : '添加编辑项'}</button>
          {#if editingKey}
            <button class="v-btn ghost" onclick={resetEdit}>取消编辑</button>
          {/if}
        </div>
      </div>
    </div>
  </div>

  <!-- 报告条 -->
  {#if $sourceReport}
    <div class="report" class:bad={!$sourceReport.published}>
      <div class="rep-head">
        <strong>最近一次刷新</strong>
        <span>{formatReport($sourceReport)}</span>
        <details class="rep-meta">
          <summary>诊断指标 · 耗时 {$sourceReport.elapsedMs}ms · {$sourceReport.published ? '已发布' : '未发布（保留上一版）'}</summary>
          <span class="meta">
            验效 {$sourceReport.probePassed}/{$sourceReport.probed} · 内容拒收 {$sourceReport.contentRejected} ·
            冻结 {$sourceReport.frozen} · 跳过 {$sourceReport.dismissed} ·
            单源频道 {$sourceReport.perSourceOnly} · 耗时 {$sourceReport.elapsedMs}ms ·
            {$sourceReport.published ? '已发布' : '未发布（保留上一版）'}
          </span>
          {#if $sourceReport.relayHinted > 0}
            <span class="meta">
              中枢结论 {$sourceReport.relayHinted} 条 · 其中判坏 {$sourceReport.relayBad} 条{#if $sourceReport.relayBeatsHint > 0}；{$sourceReport.relayBeatsHint} 条本机实测可用，以本机为准{/if}
            </span>
          {/if}
          <!-- R85/R87：目录同步的口径要说清「这次是整包还是增量、改了哪几项」。
               增量变成默认路径后，用户看到「频道数没变」时有权知道是「确实没变」，
               还是「中枢说变了但明细不可知」（`catalogFields` 为空且 upserted>0 就是后者）。
               R87 起明细不再是一行机器串（`rh:A|G:status; …`），而是逐条列出来：
               身份键解回标题/分组、8 维字段名翻成中文、超上限折成「另有 N 条」。 -->
          {#if ($sourceReport.catalogLines ?? 0) > 0}
            <span class="meta">
              中枢目录{#if ($sourceReport.catalogRev ?? 0) > 0} v{$sourceReport.catalogRev}{/if}
              · 本地快照 {$sourceReport.catalogLines} 条线路 ·
              {#if ($sourceReport.catalogDelta ?? 0) > 0}
                本次增量{#if $sourceReport.catalogOverflow}（本地快照超限，已重新整包打底）{:else if $sourceReport.catalogReplaced}（整包替换）{/if}：
                改 {$sourceReport.catalogUpserted} 条 / 删 {$sourceReport.catalogDeleted} 条
                {#if ($sourceReport.catalogFields?.length ?? 0) > 0}
                  · 变动明细见下
                {:else if ($sourceReport.catalogUpserted ?? 0) > 0}
                  · 变动明细不可知（中枢说改了，但没给字段）
                {:else}
                  · 中枢无变更
                {/if}
              {:else}
                本次全量拉取
              {/if}
            </span>
            {#if ($sourceReport.catalogFields?.length ?? 0) > 0}
              {@const catalogChanges = summarizeChanges(
                $sourceReport.catalogFields,
                $sourceReport.catalogFieldsMore ?? 0
              )}
              <ul class="catalog-changes">
                {#each catalogChanges.rows as row (row.key)}
                  <li>
                    <span class="ch-op ch-{row.op}">{row.opLabel}</span>
                    <span class="ch-name">{row.title}</span>{#if row.group}<span
                        class="ch-group">（{row.group}）</span
                      >{/if}
                    · {row.detail}
                  </li>
                {/each}
                {#if catalogChanges.more > 0}
                  <li class="ch-more">另有 {catalogChanges.more} 条变动未列出</li>
                {/if}
              </ul>
            {/if}
            <!-- R89：下线联动。中枢撤掉的线路若正好在收藏 / 最近播放里，它们就是死链了。
                 只在这里说清并给按钮，**绝不自动删除**：源抖动也会下线，
                 自动删收藏等于替用户做一个不可逆的决定。 -->
            {#if ($sourceReport.catalogRemoved?.length ?? 0) > 0}
              {@const offline = hitsOffline($favorites, $watchHistory, $sourceReport.catalogRemoved)}
              {@const offlineCount = offlineHitCount(offline)}
              {#if offlineCount > 0}
                <p class="offline-note">
                  {offlineNotice(
                    offline,
                    $sourceReport.catalogRemoved.length,
                    $sourceReport.catalogRemovedMore ?? 0
                  )}
                </p>
                <ul class="offline-list">
                  {#each [...offline.favorites, ...offline.recent] as hit (hit.url)}
                    <li><span class="off-name">{hit.title}</span> · {hit.url}</li>
                  {/each}
                </ul>
                {#if offline.favorites.length > 0}
                  <button
                    class="btn-ghost offline-clear"
                    onclick={() => offline.favorites.forEach((f) => removeFavorite(f.url))}
                  >
                    清理这 {offline.favorites.length} 个失效收藏
                  </button>
                {/if}
              {/if}
            {/if}
          {/if}
        </details>
      </div>
      {#if $sourceReport.sources.some((s) => !s.ok)}
        <details>
          <summary>失败源（{$sourceReport.sources.filter((s) => !s.ok).length}）</summary>
          <ul>
            {#each $sourceReport.sources.filter((s) => !s.ok) as s (s.url)}
              <li><span class="url">{s.url}</span> — {s.error ?? '失败'}</li>
            {/each}
          </ul>
        </details>
      {/if}
      <div class="actions">
        {#if confirmingRollback}
          <span class="confirm" role="alertdialog" aria-label="回滚确认" bind:this={rollbackConfirmEl}>
            将用上次好快照覆盖当前列表。
            <button class="v-btn danger" disabled={busy} onclick={() => void doRollback()}>确认回滚</button>
            <button class="v-btn ghost" data-confirm-cancel onclick={() => (confirmingRollback = false)}>取消</button>
          </span>
        {:else}
          <button class="v-btn" disabled={busy} onclick={() => void askRollback()}>回滚</button>
        {/if}
        <button class="v-btn ghost" disabled={busy} onclick={() => void doRefresh()}>重试</button>
      </div>
    </div>
  {/if}
</section>

<style>
  /* 令牌化收尾（0.6.45）：本页只用 shell.css 语义令牌 + 字号刻度。
     不再写 `var(--x, #hex)` 回落（旧 hex 在 B/C 主题下会成「色岛」）；
     也不再本地重写 .vhead / .v-pill——它与全局壳体类同一语义，交给 shell.css 统一（§7A.3）。 */
  /* 页边距由壳体 <main> 统一给（不再自己再加一圈 16/20/28，与其它视图错位）。 */
  .src { display: flex; flex-direction: column; gap: 12px; padding: 0; min-height: 0; overflow: auto; }
  .src .vhead { margin-bottom: 0; }
  /* 页头减层：标题 + 一句摘要 + 说明气泡；技术口径与安全说明集中放这里。 */
  .src-head { position: relative; align-items: center; }
  .src .v-sub { margin: 4px 0 0; color: var(--text-2); font-size: var(--fs-12); line-height: 1.5; }
  .src-hud { gap: 8px; justify-content: flex-end; }
  .info-backdrop { position: fixed; inset: 0; z-index: 20; background: transparent; }
  .src-help-panel {
    position: absolute; right: 0; top: calc(100% + 8px); z-index: 21;
    width: min(420px, calc(100vw - 40px)); display: grid; gap: 14px; padding: 20px;
    border: 1px solid var(--card-border-strong); border-radius: 14px; background: var(--card-bg); color: var(--text-1);
  }
  .info-head { display: flex; align-items: flex-start; justify-content: space-between; gap: 12px; }
  .info-head > div { display: grid; gap: 3px; }
  .info-head strong { font-size: var(--fs-14); font-weight: 600; }
  .info-head span { font-size: var(--fs-11); color: var(--text-2); }
  .src-help-panel > p { margin: 0; color: var(--text-2); font-size: var(--fs-12); line-height: 1.65; }
  .src-help-panel dl { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 7px 12px; margin: 0; font-size: var(--fs-11); line-height: 1.55; }
  .src-help-panel dt { color: var(--text-2); }
  .src-help-panel dd { margin: 0; color: var(--text-1); }
  .help-x { flex: none; width: 26px; height: 26px; padding: 0; border: 1px solid var(--btn-border); border-radius: 8px; background: var(--btn-bg); color: var(--text-2); cursor: pointer; }
  .info-acts { display: flex; justify-content: flex-end; }
  .rep-meta { margin-left: auto; font-size: var(--fs-12); color: var(--text-2); }
  .rep-meta summary { cursor: pointer; }
  .rep-meta .meta { display: block; margin-top: 4px; font-size: var(--fs-11); line-height: 1.6; }
  .dot { width: 6px; height: 6px; border-radius: 50%; background: var(--text-3); }
  .dot.ok { background: var(--ok-fg); }
  /* 只读标签/信任度走 shell 的 .v-tag（base 方角描边 / .outline 语义描边）；
     告警胶囊的命中区由 .v-tag.tap 纵向扩到 --ctl-h，本地不再重写 cursor。 */
  .badge-dot { width: 6px; height: 6px; border-radius: 50%; background: var(--err-fg); }
  /* 提示条走 shell 的 .v-banner（软底 + 语义字 + 左侧 3px 等级色条），这里不再本地定义。 */
  /* 390 手宽容器的内宽只有 350：minmax 下限若写 360 会横向撑破一列，取 300 让窄屏单列、桌面仍 3 列。 */
  .grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(300px, 1fr)); gap: 14px; }
  .panel { background: var(--card-bg); border: 1px solid var(--card-border); border-radius: var(--radius-md); padding: 12px 14px; display: flex; flex-direction: column; gap: 8px; min-width: 0; }
  .panel h4 { margin: 4px 0 0; font-size: var(--fs-13); color: var(--text-2); font-weight: 600; }
  .addrow { display: flex; gap: 6px; flex-wrap: wrap; }
  /* 输入框/下拉走 shell 的 .v-input / .v-select，这里只留「占满剩余宽度」的布局。 */
  .addrow input { flex: 1 1 180px; }
  .hint { margin: 0; font-size: var(--fs-12); color: var(--text-3); }
  .rows { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 4px; max-height: 220px; overflow: auto; }
  .rows li { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 4px 6px; border-radius: 6px; background: var(--surface-2); font-size: var(--fs-12); }
  .chk { display: flex; align-items: center; gap: 6px; min-width: 0; flex: 1 1 auto; cursor: pointer; }
  /* 长 URL 吃掉剩余宽度但允许省略号收缩，否则会把右侧「删除」挤成竖排两字。 */
  .url { flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-1); }
  .trust { flex: none; }
  .actions { display: flex; gap: 8px; flex-wrap: wrap; align-items: center; margin-top: 2px; }
  /* 与 shell .v-btn 对齐：定高 --ctl-h（桌面 32 / 触控 44–48）+ 12px 内距。 */
  .confirm { font-size: var(--fs-12); color: var(--warn-fg); display: inline-flex; align-items: center; gap: 6px; flex-wrap: wrap; }
  .progress { display: flex; align-items: center; gap: 8px; font-size: var(--fs-12); color: var(--text-2); }
  .bar-track { flex: 1 1 auto; height: 6px; background: var(--track-bg); border-radius: 3px; overflow: hidden; }
  .bar-fill { height: 100%; background: var(--accent); transition: width .15s linear; }
  .num { color: var(--text-3); }
  .edits .edit-name { flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-1); }
  .edit-tags { display: inline-flex; gap: 4px; flex: none; }
  .edit-ops { display: inline-flex; gap: 4px; flex: none; }
  .edit-ops .v-btn { padding: 2px 7px; }
  .edit-form { display: flex; flex-direction: column; gap: 6px; border-top: 1px solid var(--divider); padding-top: 8px; margin-top: 2px; }
  .field { display: flex; flex-direction: column; gap: 3px; font-size: var(--fs-11); color: var(--text-3); flex: 1 1 120px; min-width: 0; }
  .field input[readonly] { opacity: .65; }
  .sec-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  .sec-head .sec-act { padding: 2px 8px; }
  .cand-ops { display: flex; align-items: center; gap: 4px; flex-wrap: wrap; }
  .prio-input { width: 52px; flex: none; padding: 2px 4px; text-align: center; }
  .url.off { opacity: .5; }
  .relay-grid { display: flex; gap: 8px; flex-wrap: wrap; }
  .relay-grid .field { flex: 1 1 140px; }
  .relay-live { margin: 2px 0; }
  .relay-key-line { display: flex; gap: 6px; align-items: center; }
  .relay-key-line .v-input { flex: 1; min-width: 0; }
  .relay-key-line .v-btn { padding: 2px 8px; flex: none; }
  .src-filter { display: flex; gap: 6px; align-items: center; }
  .src-filter .v-input { flex: 1; min-width: 0; }
  .relay-out { display: flex; gap: 4px; min-width: 0; }
  .relay-out .url { color: var(--text-2); }
  .warn-text { color: var(--warn-fg); }
  .ok-text { color: var(--ok-fg); }
  .relay-probe { margin: 2px 0 0; }
  .src-notice { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  .src-notice .v-btn { padding: 2px 9px; }
  .startup-cfg { display: flex; align-items: flex-end; gap: 12px; flex-wrap: wrap; }
  .startup-cfg .chk { flex: 0 1 auto; }
  .startup-cfg .field { flex: 0 1 140px; }
  .edit-row { display: flex; gap: 8px; flex-wrap: wrap; }
  .edit-row.flags { font-size: var(--fs-12); color: var(--text-2); }
  .edit-row.flags .chk { flex: 1 1 160px; }
  .report { background: var(--card-bg); border: 1px solid var(--card-border); border-radius: var(--radius-md); padding: 10px 14px; display: flex; flex-direction: column; gap: 6px; font-size: var(--fs-12); }
  .rep-head { display: flex; gap: 10px; align-items: baseline; flex-wrap: wrap; color: var(--text-1); }
  .meta { color: var(--text-3); }

  /* R87：中枢目录变动明细。原来是一行机器串，现在逐条列出——每行必须能一眼看出
     「哪个频道、是更新还是下线、动了哪几项」，所以三件事分三种强调。 */
  .catalog-changes {
    margin: 4px 0 0;
    padding: 0 0 0 2px;
    list-style: none;
    font-size: var(--fs-12);
    color: var(--text-3);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .catalog-changes li { display: flex; align-items: baseline; gap: 6px; flex-wrap: wrap; }
  .ch-op {
    flex: 0 0 auto;
    padding: 0 5px;
    border-radius: 4px;
    border: 1px solid var(--line-2);
    font-size: var(--fs-11);
    line-height: 1.5;
    color: var(--text-3);
  }
  /* 下线用更弱的色：它描述的是一个「没了」的条目，不该比「更新」更抢眼。 */
  .ch-op.ch-delete { opacity: .7; text-decoration: line-through; }
  .ch-name { color: var(--text-1); }
  .ch-group { color: var(--text-3); }
  .ch-more { color: var(--text-3); font-style: italic; }
  /* R89：下线联动。用 warn 色而不是错误色——下线本身不是错误（源本来就会变），
     只有「你的收藏里有」这一层才需要人管。 */
  .offline-note {
    margin: 6px 0 0;
    color: var(--warn-fg);
    font-size: var(--fs-12);
  }
  .offline-list { margin: 4px 0 0; padding-left: 18px; font-size: var(--fs-12); }
  .offline-list .off-name { color: var(--text-2); }
  .offline-clear { margin-top: 6px; font-size: var(--fs-12); }
  .report.bad { border-color: var(--err-fg); background: var(--err-soft); }
  .report details { color: var(--text-2); }
  .report ul { margin: 4px 0 0; padding-left: 18px; }
  /* 触控形态（≤1279 平板 / ≤767 手机）：说明关闭键撑到 44/48 触控目标；桌面保持 26。 */
  @media (max-width: 1279px) {
    .help-x { width: var(--ctl-h); height: var(--ctl-h); }
  }

  /* ── 视觉打磨层：源卡片层次、列表反馈与表单焦点 ── */
  .src-help-panel { box-shadow: 0 14px 36px rgba(0, 0, 0, .42); }
  :global([data-theme="C"]) .src-help-panel { box-shadow: 0 14px 36px rgba(11, 18, 32, .16); }
  .panel, .report {
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  :global([data-theme="C"]) .panel,
  :global([data-theme="C"]) .report { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .panel:hover { border-color: var(--card-border-strong); }
  .rows li { transition: background-color 140ms var(--ease), box-shadow 140ms var(--ease); }
  .rows li:hover { box-shadow: inset 0 0 0 1px var(--card-border); }
  .help-x, .badge {
    transition: background-color 140ms var(--ease), border-color 140ms var(--ease), color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .help-x:hover, .badge:hover {
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
</style>
