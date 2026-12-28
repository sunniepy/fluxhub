<script lang="ts">
  /**
   * 源管理（直播源爬取）：发现源配置 → 发现候选 → 勾选 → 刷新发布 → 报告 / 回滚，
   * 以及失效提醒徽标（由 sourceConfig.health[].notified 派生，确认走 source_alert_ack）。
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
    removeSourceEntry,
    saveChannelEdit,
    deleteChannelEdit,
    flushSourceConfig,
    updateSourceConfig,
    ackStartupFlags,
    sourcePendingNotice,
    dismissPendingNotice,
  } from '../stores/sourceStore';
  import {
    STAGE_LABEL,
    DISCOVERY_KINDS,
    alertDetail,
    alertText,
    badgeFromConfig,
    channelEditLabel,
    channelEditTags,
    channelOptions,
    formatReport,
    normalizeChannelEdit,
    trustLabel,
  } from '../stores/sourceModel';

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
  function say(text: string, kind: 'ok' | 'warn' | 'err' = 'ok'): void {
    notice = text;
    noticeKind = kind;
  }

  function clearNotice(): void {
    notice = '';
    noticeKind = 'ok';
  }

  const badge = $derived(badgeFromConfig($sourceConfig));
  const busy = $derived($sourceRuntime.busy);
  const phase = $derived($sourceRuntime.phase);
  const selectedCount = $derived($sourceSelected.size);
  const enabledSources = $derived($sourceConfig.sources.filter((s) => s.enabled).length);
  const stageLabel = $derived(STAGE_LABEL[$sourceRuntime.stage] ?? $sourceRuntime.stage ?? '');
  const pct = $derived($sourceRuntime.total > 0 ? Math.round(($sourceRuntime.done / $sourceRuntime.total) * 100) : 0);

  onMount(() => {
    initSourceStore();
  });

  function addDiscovery(): void {
    if (!urlInput.trim()) return;
    addDiscoveryEntry(kind, urlInput);
    urlInput = '';
    say('已加入发现源（400ms 内自动保存）');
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

  function doDeleteEdit(key: string): void {
    deleteChannelEdit(key);
    void flushSourceConfig();
    if (editingKey === key) resetEdit();
    say(`已移除编辑项：${key}`);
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
        <button class="badge danger" onclick={() => void doAck()} title={alertDetail(badge.level)}>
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
      <button class="btn ghost" aria-expanded={showHelp} aria-controls="source-help" onclick={() => (showHelp = !showHelp)}>说明</button>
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
        <div class="info-acts"><button class="btn" onclick={() => (showHelp = false)}>知道了</button></div>
      </div>
    {/if}
  </header>

  {#if $sourceRuntime.error}
    <div class="bar err" role="alert">{ $sourceRuntime.error }</div>
  {/if}
  {#if notice}
    <div class="bar {noticeKind}" role="status">{notice}</div>
  {/if}

  {#if $sourcePendingNotice}
    <div class="bar warn" role="alertdialog" aria-label="上次更新未完成">
      上次更新未完成（可能进程异常退出）。
      <button class="btn danger" disabled={busy} onclick={() => void askRollback()}>回滚到上次好列表</button>
      <button class="btn ghost" disabled={noticeBusy} onclick={() => void doDismissPending()}>忽略</button>
    </div>
  {/if}

  <div class="grid">
    <!-- 左：发现源配置 -->
    <div class="panel">
      <h4>发现源（8 类输入格式）</h4>
      <div class="addrow">
        <select bind:value={kind} aria-label="源类型">
          {#each DISCOVERY_KINDS as k (k.kind)}
            <option value={k.kind}>{k.label}</option>
          {/each}
        </select>
        <input
          type="url"
          placeholder="https://example.com/list.m3u"
          bind:value={urlInput}
          onkeydown={(e) => { if (e.key === 'Enter') addDiscovery(); }}
          aria-label="发现源地址"
        />
        <button class="btn" onclick={addDiscovery}>添加</button>
      </div>
      {#if $sourceConfig.discovery.length === 0}
        <p class="hint">还没有发现源。添加订阅地址后点击「发现源」。</p>
      {:else}
        <ul class="rows">
          {#each $sourceConfig.discovery as d (d.id)}
            <li>
              <label class="chk">
                <input type="checkbox" checked={d.enabled} onchange={() => toggleDiscoveryEnabled(d.id)} />
                <span class="tag">{d.kind}</span>
                <span class="url" title={d.url}>{d.url}</span>
              </label>
              <button class="btn ghost" onclick={() => { removeDiscoveryEntry(d.id); void flushSourceConfig(); }}>删除</button>
            </li>
          {/each}
        </ul>
      {/if}

      <h4>已确认源（刷新时直连）</h4>
      {#if $sourceConfig.sources.length === 0}
        <p class="hint">还没有已确认源。可在下方候选里勾选后刷新（选中 url 会成为源），或稍后在此看到。</p>
      {:else}
        <ul class="rows">
          {#each $sourceConfig.sources as s (s.id)}
            <li>
              <span class="tag">{s.kind}</span>
              <span class="url" title={s.url}>{s.url}</span>
              <button class="btn ghost" onclick={() => { removeSourceEntry(s.id); void flushSourceConfig(); }}>移除</button>
            </li>
          {/each}
        </ul>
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
        <button class="btn primary" disabled={busy} aria-busy={busy} onclick={() => void doDiscover()}>
          {phase === 'discovering' ? '发现中…' : '发现源'}
        </button>
        {#if confirmingRefresh}
          <span class="confirm" role="alertdialog" aria-label="刷新确认" bind:this={refreshConfirmEl}>
            将覆盖当前播放列表（{enabledSources} 个已确认源{selectedCount > 0 ? `，勾选 ${selectedCount} 个候选` : ''}）。
            <button class="btn danger" disabled={busy} onclick={() => void doRefresh()}>确认刷新</button>
            <button class="btn ghost" data-confirm-cancel onclick={() => (confirmingRefresh = false)}>取消</button>
          </span>
        {:else}
          <button class="btn" disabled={busy} aria-busy={busy} onclick={() => void askRefresh()}>刷新并发布…</button>
        {/if}
        {#if phase === 'refreshing' || $sourceRuntime.paused}
          <button class="btn ghost" disabled={pausing} onclick={() => void doPause()}>
            {$sourceRuntime.paused ? '继续' : '暂停'}
          </button>
        {/if}
        <button class="btn ghost" onclick={() => { resetSourceRuntime(); say('已重置界面状态（配置与列表未动）'); }}>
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
    <div class="panel">
      <h4>发现候选（{selectedCount} 已勾选）</h4>
      {#if $sourceCandidates.length === 0}
        <p class="hint">点击「发现源」后，候选会出现在这里（高可信默认勾选，中/低可信默认不勾选）。</p>
      {:else}
        <ul class="rows cand">
          {#each $sourceCandidates as c (c.url)}
            <li>
              <label class="chk">
                <input type="checkbox" checked={$sourceSelected.has(c.url)} onchange={() => toggleSelect(c.url)} />
                <span class="trust {c.trust}">{trustLabel(c.trust)}</span>
                <span class="url" title={c.url}>{c.url}</span>
              </label>
              <button class="btn ghost" onclick={() => void dismissCandidate(c.url)} title="不再发现此源">移除</button>
            </li>
          {/each}
        </ul>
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
                  <span class="tag">{tag}</span>
                {/each}
              </span>
              <span class="edit-ops">
                <button class="btn ghost" onclick={() => startEdit(e.key)}>改</button>
                <button class="btn ghost" onclick={() => doDeleteEdit(e.key)} title="移除此编辑项">删</button>
              </span>
            </li>
          {/each}
        </ul>
      {/if}

      <div class="edit-form">
        <label class="field">
          <span>频道 key {editingKey ? '（编辑中，只读）' : ''}</span>
          <input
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
            <input bind:value={editRenamed} placeholder="留空则沿用原名" aria-label="改名" />
          </label>
          <label class="field">
            <span>分组</span>
            <input bind:value={editGroup} placeholder="留空则沿用原分组" aria-label="分组" />
          </label>
        </div>
        <div class="edit-row flags">
          <label class="chk"><input type="checkbox" bind:checked={editHidden} /> 隐藏（该频道不进入发布列表）</label>
          <label class="chk"><input type="checkbox" bind:checked={editPinned} /> 置顶（刷新后稳定排前）</label>
        </div>
        <div class="actions">
          <button class="btn primary" onclick={commitEdit}>{editingKey ? '保存修改' : '添加编辑项'}</button>
          {#if editingKey}
            <button class="btn ghost" onclick={resetEdit}>取消编辑</button>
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
            <button class="btn danger" disabled={busy} onclick={() => void doRollback()}>确认回滚</button>
            <button class="btn ghost" data-confirm-cancel onclick={() => (confirmingRollback = false)}>取消</button>
          </span>
        {:else}
          <button class="btn" disabled={busy} onclick={() => void askRollback()}>回滚</button>
        {/if}
        <button class="btn ghost" disabled={busy} onclick={() => void doRefresh()}>重试</button>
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
  .badge { display: inline-flex; align-items: center; gap: 6px; border-radius: 999px; border: 1px solid var(--err-fg); background: var(--err-soft); color: var(--err-fg); font-size: var(--fs-12); padding: 4px 10px; cursor: pointer; }
  .badge-dot { width: 6px; height: 6px; border-radius: 50%; background: var(--err-fg); }
  /* 与 shell .v-banner 同一口径：软底 + 语义字 + 透明边（不再叠 1px 实边），字号走 12 档。 */
  .bar { border: 1px solid transparent; border-radius: 8px; padding: 8px 12px; font-size: var(--fs-12); }
  .bar.ok { background: var(--ok-soft); border-color: transparent; color: var(--ok-fg); }
  .bar.warn { background: var(--warn-soft); border-color: transparent; color: var(--warn-fg); }
  .bar.err { background: var(--err-soft); border-color: transparent; color: var(--err-fg); }
  /* 390 手宽容器的内宽只有 350：minmax 下限若写 360 会横向撑破一列，取 300 让窄屏单列、桌面仍 3 列。 */
  .grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(300px, 1fr)); gap: 14px; }
  .panel { background: var(--card-bg); border: 1px solid var(--card-border); border-radius: var(--radius-md); padding: 12px 14px; display: flex; flex-direction: column; gap: 8px; min-width: 0; }
  .panel h4 { margin: 4px 0 0; font-size: var(--fs-13); color: var(--text-2); font-weight: 600; }
  .addrow { display: flex; gap: 6px; flex-wrap: wrap; }
  .addrow select, .addrow input { background: var(--surface-2); color: var(--text-1); border: 1px solid var(--btn-border); border-radius: 8px; padding: 6px 8px; font-size: var(--fs-12); min-width: 0; }
  .addrow input { flex: 1 1 180px; }
  .hint { margin: 0; font-size: var(--fs-12); color: var(--text-3); }
  .rows { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 4px; max-height: 220px; overflow: auto; }
  .rows li { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 4px 6px; border-radius: 6px; background: var(--surface-2); font-size: var(--fs-12); }
  .chk { display: flex; align-items: center; gap: 6px; min-width: 0; flex: 1 1 auto; cursor: pointer; }
  .tag { flex: none; font-size: var(--fs-11); color: var(--text-3); border: 1px solid var(--btn-border); border-radius: 4px; padding: 0 4px; }
  /* 长 URL 吃掉剩余宽度但允许省略号收缩，否则会把右侧「删除」挤成竖排两字。 */
  .url { flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-1); }
  .trust { flex: none; font-size: var(--fs-11); border-radius: 4px; padding: 1px 5px; border: 1px solid transparent; }
  .trust.high { color: var(--ok-fg); border-color: var(--ok-fg); }
  .trust.medium { color: var(--warn-fg); border-color: var(--warn-fg); }
  .trust.low { color: var(--text-3); border-color: var(--btn-border); }
  .actions { display: flex; gap: 8px; flex-wrap: wrap; align-items: center; margin-top: 2px; }
  /* 与 shell .v-btn 对齐：定高 --ctl-h（桌面 32 / 触控 44–48）+ 12px 内距。 */
  .btn { display: inline-flex; align-items: center; justify-content: center; gap: 6px; min-height: var(--ctl-h); background: var(--surface-2); color: var(--text-1); border: 1px solid var(--btn-border); border-radius: 8px; padding: 0 12px; font: inherit; font-size: var(--fs-12); line-height: 1; white-space: nowrap; cursor: pointer; }
  .btn.primary { background: var(--accent); color: var(--text-on-accent); border-color: transparent; }
  .btn.danger { background: var(--danger); color: var(--text-on-accent); border-color: transparent; }
  .btn.ghost { background: transparent; color: var(--text-2); }
  .btn:disabled { opacity: .5; cursor: default; }
  .confirm { font-size: var(--fs-12); color: var(--warn-fg); display: inline-flex; align-items: center; gap: 6px; flex-wrap: wrap; }
  .progress { display: flex; align-items: center; gap: 8px; font-size: var(--fs-12); color: var(--text-2); }
  .bar-track { flex: 1 1 auto; height: 6px; background: var(--track-bg); border-radius: 3px; overflow: hidden; }
  .bar-fill { height: 100%; background: var(--accent); transition: width .15s linear; }
  .num { color: var(--text-3); }
  .edits .edit-name { flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-1); }
  .edit-tags { display: inline-flex; gap: 4px; flex: none; }
  .edit-ops { display: inline-flex; gap: 4px; flex: none; }
  .edit-ops .btn { padding: 2px 7px; }
  .edit-form { display: flex; flex-direction: column; gap: 6px; border-top: 1px solid var(--divider); padding-top: 8px; margin-top: 2px; }
  .field { display: flex; flex-direction: column; gap: 3px; font-size: var(--fs-11); color: var(--text-3); flex: 1 1 120px; min-width: 0; }
  .field input { background: var(--surface-2); color: var(--text-1); border: 1px solid var(--btn-border); border-radius: 8px; padding: 6px 8px; font-size: var(--fs-12); min-width: 0; }
  .field input[readonly] { opacity: .65; }
  .startup-cfg { display: flex; align-items: flex-end; gap: 12px; flex-wrap: wrap; }
  .startup-cfg .chk { flex: 0 1 auto; }
  .startup-cfg .field { flex: 0 1 140px; }
  .edit-row { display: flex; gap: 8px; flex-wrap: wrap; }
  .edit-row.flags { font-size: var(--fs-12); color: var(--text-2); }
  .edit-row.flags .chk { flex: 1 1 160px; }
  .report { background: var(--card-bg); border: 1px solid var(--card-border); border-radius: var(--radius-md); padding: 10px 14px; display: flex; flex-direction: column; gap: 6px; font-size: var(--fs-12); }
  .rep-head { display: flex; gap: 10px; align-items: baseline; flex-wrap: wrap; color: var(--text-1); }
  .meta { color: var(--text-3); }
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
  .addrow select, .addrow input, .field input {
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .addrow select:hover, .addrow input:hover, .field input:hover { border-color: var(--card-border-strong); }
  .addrow select:focus, .addrow input:focus, .field input:focus {
    outline: none;
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .rows li { transition: background-color 140ms var(--ease), box-shadow 140ms var(--ease); }
  .rows li:hover { box-shadow: inset 0 0 0 1px var(--card-border); }
  .btn, .help-x, .badge {
    transition: background-color 140ms var(--ease), border-color 140ms var(--ease), color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .btn:not(.primary):not(.danger):hover:not(:disabled) {
    background: var(--surface-3);
    border-color: var(--accent);
  }
  .btn.primary:hover:not(:disabled), .help-x:hover, .badge:hover {
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
</style>
