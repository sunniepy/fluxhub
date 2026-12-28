<script lang="ts">
  /**
   * 状态记忆全量演示（规格 v0.6 §7A.10 / O4 / S11 收口）。
   * 五域快照写入 localStorage（模拟重启持久化），刷新页面后按 stateMemoryModel
   * 的还原函数恢复——视图只渲染，不写第二份兜底语义。
   * 真机验收：改状态 → 刷新 → 还原偏差=0（10 轮稳定由门禁锁定）。
   *
   * 本轮加强：五域补齐（第五域「侧栏开合」此前只在模型里、界面上缺卡）、
   * 未写入改动提示、还原快照（L）、10 轮还原体检（调 restoreIsStable）、S/L/Del 键盘。
   */
  import { formatDuration } from '../format';
  import {
    ALL_DOMAINS, DOMAIN_META, type MemoryDomain,
    type HomeFocusState, type FluxWeightsState, type GraphViewState, type PlayerState,
    restoreHomeFocus, restoreFluxWeights, restoreGraphView, restorePlayer, restoreSidebar,
    restoreDomain, restoreIsStable,
  } from '../stores/stateMemoryModel';

  const LS = 'fluxhub.state.snapshot.v1';
  const LS_AT = 'fluxhub.state.snapshot.v1.at';

  interface Snapshot {
    HomeFocus: HomeFocusState;
    FluxWeights: FluxWeightsState;
    GraphView: GraphViewState;
    Player: PlayerState;
    Sidebar: boolean;
  }

  const defaults: Snapshot = {
    HomeFocus: { card_id: 'hero-3', module_enabled: true, neighbors: ['hero-2', 'hero-4'] },
    FluxWeights: { theme: 0.5, source: 0.3, duration: 0.2, filter_on: true },
    GraphView: { zoom: 1.0, pan_x: 0, pan_y: 0, selected_node: 'n1', online_nodes: ['n1', 'n2', 'n3'] },
    Player: { position_s: 725, subtitle_track: 'zh', is_live: false, live_ended: false, replay_available: true, sidebar_open: true },
    Sidebar: true,
  };

  function readRaw(): string | null {
    try { return localStorage.getItem(LS); } catch { return null; }
  }
  function readAt(): number | null {
    try {
      const n = Number(localStorage.getItem(LS_AT));
      return Number.isFinite(n) && n > 0 ? n : null;
    } catch { return null; }
  }

  function isObj(v: unknown): v is Record<string, unknown> {
    return !!v && typeof v === 'object' && !Array.isArray(v);
  }

  /** 单域形状校验：缺域 / 类型不对 / 残缺对象都不硬塞进视图，按该域默认兜底。 */
  function wellFormed(domain: MemoryDomain, v: unknown): boolean {
    switch (domain) {
      case 'HomeFocus':
        return isObj(v) && typeof v.card_id === 'string' && typeof v.module_enabled === 'boolean' && Array.isArray(v.neighbors);
      case 'FluxWeights':
        return isObj(v) && typeof v.theme === 'number' && typeof v.source === 'number'
          && typeof v.duration === 'number' && typeof v.filter_on === 'boolean';
      case 'GraphView':
        return isObj(v) && typeof v.zoom === 'number' && typeof v.pan_x === 'number' && typeof v.pan_y === 'number'
          && typeof v.selected_node === 'string' && Array.isArray(v.online_nodes);
      case 'Player':
        return isObj(v) && typeof v.position_s === 'number' && typeof v.subtitle_track === 'string'
          && typeof v.is_live === 'boolean' && typeof v.live_ended === 'boolean'
          && typeof v.replay_available === 'boolean' && typeof v.sidebar_open === 'boolean';
      case 'Sidebar':
        return typeof v === 'boolean';
    }
    return false;
  }

  function defaultOf<K extends MemoryDomain>(domain: K): Snapshot[K] {
    return structuredClone((defaults as Snapshot)[domain]);
  }

  /**
   * 单域还原：缺域/畸形回默认，合法则过 restoreDomain（同构 Rust restore_domain）。
   * 早先 normalize 是「任一域抛错 → 整份快照回默认」，缺一域会把另外四域也拖丢；
   * 现在逐域兜底，坏哪一域只赔哪一域。
   */
  function restoreOne<K extends MemoryDomain>(domain: K, value: unknown): Snapshot[K] {
    if (!wellFormed(domain, value)) return defaultOf(domain);
    const out = restoreDomain(domain, JSON.stringify(value));
    if (out === null) return defaultOf(domain);
    try {
      return JSON.parse(out) as Snapshot[K];
    } catch {
      return defaultOf(domain);
    }
  }

  function normalize(parsed: Partial<Snapshot> | null | undefined): Snapshot {
    const p = (isObj(parsed) ? parsed : {}) as Partial<Snapshot>;
    return {
      HomeFocus: restoreOne('HomeFocus', p.HomeFocus),
      FluxWeights: restoreOne('FluxWeights', p.FluxWeights),
      GraphView: restoreOne('GraphView', p.GraphView),
      Player: restoreOne('Player', p.Player),
      Sidebar: restoreOne('Sidebar', p.Sidebar),
    };
  }

  function load(): Snapshot {
    try {
      const raw = readRaw();
      if (!raw) return structuredClone(defaults);
      return normalize(JSON.parse(raw) as Partial<Snapshot>);
    } catch {
      return structuredClone(defaults);
    }
  }

  const initial = load();
  let snap = $state<Snapshot>(initial);
  let saved = $state<string>(JSON.stringify(initial));
  let hasSnap = $state(readRaw() !== null);
  let savedAt = $state<number | null>(readAt());
  let notice = $state('');
  /** 演示用：面板是否允许展开（决定 Sidebar 域是否触发「强制收起」兜底）。 */
  let panelEnabled = $state(true);
  let checkResult = $state<{ domain: MemoryDomain; ok: boolean }[] | null>(null);
  type RestoreStatus = 'same' | 'adjusted' | 'default';
  let restoreReport = $state<{ domain: MemoryDomain; status: RestoreStatus }[] | null>(null);

  /** 当前编辑与已写入快照是否有差异（不依赖重渲染时顺手读 localStorage）。 */
  let dirty = $derived(JSON.stringify(snap) !== saved);

  /** 已写入/已注入的那份快照（解析失败则为 null，此时不标「已改」）。 */
  let savedSnap = $derived.by<Record<string, unknown> | null>(() => {
    try {
      const p: unknown = JSON.parse(saved);
      return isObj(p) ? p : null;
    } catch {
      return null;
    }
  });

  /** 逐域改动标记：当前编辑值 vs 上次写入/注入的快照。 */
  function isChanged(d: MemoryDomain): boolean {
    if (!savedSnap) return false;
    return JSON.stringify((snap as unknown as Record<string, unknown>)[d]) !== JSON.stringify(savedSnap[d]);
  }

  function persist(): void {
    const raw = JSON.stringify(snap);
    const now = Date.now();
    try {
      localStorage.setItem(LS, raw);
      localStorage.setItem(LS_AT, String(now));
    } catch { /* 隐私模式：本次不落盘，但内存里的快照状态照常更新 */ }
    saved = raw;
    hasSnap = true;
    savedAt = now;
    restoreReport = null;
    notice = `快照已写入 localStorage（${raw.length} B · 五域）· 刷新页面即可验证重启恢复`;
  }

  /** 还原快照：丢开当前未写入的改动，按 localStorage 里的那份逐域走 restoreDomain。 */
  function restoreSaved(): void {
    const raw = readRaw();
    if (!raw) {
      notice = '还没有快照：先点「写入快照」（S）';
      return;
    }
    try {
      const parsed: unknown = JSON.parse(raw);
      const p = (isObj(parsed) ? parsed : {}) as Partial<Snapshot>;
      const next = normalize(p);
      // 逐域判因：原样 / 兜底调整（restoreDomain 改了值）/ 缺域或畸形回默认。
      const report = ALL_DOMAINS.map((domain) => {
        const before = (p as Record<string, unknown>)[domain];
        const status: RestoreStatus = !wellFormed(domain, before)
          ? 'default'
          : JSON.stringify(before) === JSON.stringify(next[domain]) ? 'same' : 'adjusted';
        return { domain, status };
      });
      snap = next;
      saved = JSON.stringify(next);
      savedAt = readAt();
      hasSnap = true;
      checkResult = null;
      restoreReport = report;
      const n = (s: RestoreStatus) => report.filter((r) => r.status === s).length;
      const tail = [
        n('adjusted') ? `${n('adjusted')} 域兜底调整` : '',
        n('default') ? `${n('default')} 域缺域/畸形回默认` : '',
      ].filter(Boolean).join(' · ');
      notice = `已从快照还原 5 域：${n('same')} 域原样${tail ? ` · ${tail}` : ''}（逐域走 restoreDomain）`;
    } catch {
      restoreReport = null;
      notice = '快照不是合法 JSON，未还原（可「清除快照」回默认）';
    }
  }

  function reset(): void {
    try {
      localStorage.removeItem(LS);
      localStorage.removeItem(LS_AT);
    } catch { /* 隐私模式忽略 */ }
    snap = structuredClone(defaults);
    saved = JSON.stringify(snap);
    hasSnap = false;
    savedAt = null;
    checkResult = null;
    restoreReport = null;
    notice = '已清除快照，恢复默认值';
  }

  /**
   * 故障演练：把坏 JSON / 缺域 / 全零权重写进 localStorage（只动存储，不动当前编辑），
   * 再按 L 还原，看兜底是「真跑出来的」而不是写死的文案。
   */
  function injectFault(kind: 'bad' | 'missing' | 'zero'): void {
    let raw: string;
    if (kind === 'bad') {
      raw = '{"HomeFocus":';
    } else if (kind === 'missing') {
      raw = JSON.stringify({
        HomeFocus: { card_id: 'hero-4', module_enabled: true, neighbors: ['hero-2', 'hero-4'] },
      });
    } else {
      // snap 是 Svelte 5 的 $state 代理，structuredClone 克隆不了代理；走 JSON 深拷贝成普通对象。
      const base = JSON.parse(JSON.stringify(snap)) as Snapshot;
      base.FluxWeights = { theme: 0, source: 0, duration: 0, filter_on: true };
      raw = JSON.stringify(base);
    }
    const now = Date.now();
    try {
      localStorage.setItem(LS, raw);
      localStorage.setItem(LS_AT, String(now));
    } catch { /* 隐私模式忽略 */ }
    saved = raw;
    hasSnap = true;
    savedAt = now;
    checkResult = null;
    restoreReport = null;
    notice = kind === 'bad'
      ? '已注入坏 JSON 快照：按 L「还原快照」应如实报错，不改当前值、不崩'
      : kind === 'missing'
        ? '已注入缺域快照（只有 HomeFocus = hero-4）：按 L 还原，其余四域兜底回默认'
        : '已注入「权重全零」快照：按 L 还原，内容场权重回默认 0.5 / 0.3 / 0.2';
  }

  /** 10 轮还原体检：直接调模型里的 restoreIsStable，逐域给「稳定 / 漂移」。 */
  function runStability(): void {
    const rows = ALL_DOMAINS.map((domain) => ({
      domain,
      ok: restoreIsStable(domain, JSON.stringify((snap as unknown as Record<string, unknown>)[domain]), 10),
    }));
    checkResult = rows;
    const bad = rows.filter((r) => !r.ok).length;
    notice = bad === 0 ? '10 轮还原校验：5 域全部偏差 0（首轮兜底收敛后恒定）' : `10 轮还原校验：${bad} 域有漂移，见下方体检卡`;
  }

  function onKey(event: KeyboardEvent): void {
    const el = event.target as HTMLElement | null;
    if (el && el.closest('input, textarea, select, [contenteditable="true"]')) return;
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    if (event.key === 's' || event.key === 'S') { event.preventDefault(); persist(); }
    else if (event.key === 'l' || event.key === 'L') { event.preventDefault(); restoreSaved(); }
    else if (event.key === 'Delete') { event.preventDefault(); reset(); }
  }

  function fmtClock(ms: number | null): string {
    return ms ? new Date(ms).toLocaleTimeString() : '时间未知';
  }

  // 还原结果预览（不改写 snap，仅展示冲突兜底后的落点）。
  let homeRestored = $derived(restoreHomeFocus(snap.HomeFocus));
  let weightsResult = $derived(restoreFluxWeights(snap.FluxWeights));
  let graphResult = $derived(restoreGraphView(snap.GraphView));
  let playerResult = $derived(restorePlayer(snap.Player));
  let sidebarOpen = $derived(restoreSidebar(snap.Sidebar, panelEnabled));
  let sidebarForced = $derived(snap.Sidebar && !panelEnabled);
</script>

<svelte:window onkeydown={onKey} />

<section class="state-demo">
  <div class="vhead">
    <div class="v-title">
      <p class="v-eyebrow">状态 · MEMORY</p>
      <h3>状态记忆全量 <small>五域快照 · 四类还原 · 冲突兜底 · 重启零偏差</small></h3>
    </div>
    <div class="v-hud">
      <span class="v-pill">五域 {ALL_DOMAINS.length}</span>
      <span class="v-pill">还原类 4</span>
      <span class="v-pill" class:ok={hasSnap} class:warn={!hasSnap}>
        {hasSnap ? `有快照 · ${fmtClock(savedAt)}` : '无快照'}
      </span>
      <span class="v-pill" class:warn={dirty} class:ok={!dirty}>
        {dirty ? '有未写入改动' : hasSnap ? '已与快照一致' : '默认值'}
      </span>
    </div>
  </div>

  {#if notice}<div class="v-banner ok" role="status">{notice}</div>{/if}
  {#if restoreReport}
    <div class="report" role="status" aria-label="上次还原摘要">
      <span class="report-ttl">上次还原</span>
      {#each restoreReport as r (r.domain)}
        <span class="rp {r.status}"><code>{DOMAIN_META[r.domain].ns}</code>{r.status === 'same' ? '原样' : r.status === 'adjusted' ? '兜底调整' : '回默认'}</span>
      {/each}
    </div>
  {/if}

  <div class="grid">
    <article class="card">
      <div class="card-head">
        <span class="tag">页面级</span>
        <strong>首页焦点</strong>
        {#if isChanged('HomeFocus')}<span class="chg">已改</span>{/if}
        <code>state.home/focus_id</code>
      </div>
      <div class="ctl">
        <span class="ctl-label">焦点卡片</span>
        <select class="v-select" bind:value={snap.HomeFocus.card_id} aria-label="焦点卡片">
          <option value="hero-2">hero-2</option>
          <option value="hero-3">hero-3</option>
          <option value="hero-4">hero-4</option>
        </select>
      </div>
      <label class="check"><input type="checkbox" bind:checked={snap.HomeFocus.module_enabled} /> 模块启用</label>
      <p class="result">还原落点：<b>{homeRestored}</b> {!snap.HomeFocus.module_enabled ? '· 就近相邻卡兜底' : ''}</p>
      <p class="fallback">兜底：{DOMAIN_META.HomeFocus.fallback}</p>
    </article>

    <article class="card">
      <div class="card-head">
        <span class="tag">模块级</span>
        <strong>内容场权重</strong>
        {#if isChanged('FluxWeights')}<span class="chg">已改</span>{/if}
        <code>state.flux/weights</code>
      </div>
      <div class="ctl">
        <div class="ctl-row"><span class="ctl-label">主题</span><span class="ctl-val">{snap.FluxWeights.theme.toFixed(1)}</span></div>
        <input type="range" min="0" max="1" step="0.1" bind:value={snap.FluxWeights.theme} aria-label="主题权重" />
      </div>
      <div class="ctl">
        <div class="ctl-row"><span class="ctl-label">同源</span><span class="ctl-val">{snap.FluxWeights.source.toFixed(1)}</span></div>
        <input type="range" min="0" max="1" step="0.1" bind:value={snap.FluxWeights.source} aria-label="同源权重" />
      </div>
      <div class="ctl">
        <div class="ctl-row"><span class="ctl-label">时长</span><span class="ctl-val">{snap.FluxWeights.duration.toFixed(1)}</span></div>
        <input type="range" min="0" max="1" step="0.1" bind:value={snap.FluxWeights.duration} aria-label="时长权重" />
      </div>
      <p class="result">还原：{weightsResult.state.theme.toFixed(1)} / {weightsResult.state.source.toFixed(1)} / {weightsResult.state.duration.toFixed(1)}
        {weightsResult.prompted ? '· 全零已回默认并提示' : '· 全保留'}</p>
      <p class="fallback">兜底：{DOMAIN_META.FluxWeights.fallback}</p>
    </article>

    <article class="card">
      <div class="card-head">
        <span class="tag">模块级</span>
        <strong>图谱视图</strong>
        {#if isChanged('GraphView')}<span class="chg">已改</span>{/if}
        <code>state.graph/view</code>
      </div>
      <div class="ctl">
        <div class="ctl-row"><span class="ctl-label">缩放</span><span class="ctl-val">{snap.GraphView.zoom.toFixed(1)}×</span></div>
        <input type="range" min="0.5" max="3" step="0.1" bind:value={snap.GraphView.zoom} aria-label="图谱缩放" />
      </div>
      <div class="ctl">
        <span class="ctl-label">选中节点</span>
        <select class="v-select" bind:value={snap.GraphView.selected_node} aria-label="选中节点">
          <option value="n1">n1</option><option value="n2">n2</option>
          <option value="n3">n3</option><option value="offline">offline（下线）</option>
        </select>
      </div>
      <p class="result">还原选中：<b>{graphResult.state.selected_node}</b>
        {graphResult.prompted ? '· 聚最近邻' : ''} · 缩放 {graphResult.state.zoom.toFixed(1)}× / 平移全保留</p>
      <p class="fallback">兜底：{DOMAIN_META.GraphView.fallback}</p>
    </article>

    <article class="card">
      <div class="card-head">
        <span class="tag">会话级</span>
        <strong>播放器进度</strong>
        {#if isChanged('Player')}<span class="chg">已改</span>{/if}
        <code>state.player/progress</code>
      </div>
      <div class="ctl">
        <div class="ctl-row"><span class="ctl-label">播放头</span><span class="ctl-val">{formatDuration(snap.Player.position_s * 1000)}</span></div>
        <input type="range" min="0" max="3600" step="5" bind:value={snap.Player.position_s} aria-label="播放头位置" />
      </div>
      <div class="ctl">
        <span class="ctl-label">字幕轨</span>
        <select class="v-select" bind:value={snap.Player.subtitle_track} aria-label="字幕轨">
          <option value="zh">中文</option><option value="en">英文</option><option value="off">关闭</option>
        </select>
      </div>
      <div class="checks">
        <label class="check"><input type="checkbox" bind:checked={snap.Player.is_live} /> 直播</label>
        <label class="check"><input type="checkbox" bind:checked={snap.Player.live_ended} /> 直播已结束</label>
      </div>
      <p class="result">还原播放头：<b>{formatDuration(playerResult.state.position_s * 1000)}</b>
        {playerResult.prompted ? '· 提示并给回看入口' : ''} · 侧栏 {snap.Player.sidebar_open ? '开' : '收'}</p>
      <p class="fallback">兜底：{DOMAIN_META.Player.fallback}</p>
    </article>

    <article class="card">
      <div class="card-head">
        <span class="tag">会话级</span>
        <strong>侧栏开合</strong>
        {#if isChanged('Sidebar')}<span class="chg">已改</span>{/if}
        <code>state.sidebar/open</code>
      </div>
      <div class="checks">
        <label class="check"><input type="checkbox" bind:checked={snap.Sidebar} /> 侧栏展开</label>
        <label class="check"><input type="checkbox" bind:checked={panelEnabled} /> 面板允许</label>
      </div>
      <p class="result">还原结果：<b>{sidebarOpen ? '开' : '收'}</b>
        {sidebarForced ? '· 面板被禁，强制收起并焦点落播放键' : '· 保持用户选择'}</p>
      <p class="fallback">兜底：{DOMAIN_META.Sidebar.fallback}</p>
    </article>

    <article class="card check-card">
      <div class="card-head">
        <span class="tag">体检</span>
        <strong>10 轮还原稳定性</strong>
        <code>restoreIsStable(domain, json, 10)</code>
      </div>
      {#if checkResult}
        <ul class="check-list">
          {#each checkResult as r (r.domain)}
            <li class:bad={!r.ok}>
              <b>{DOMAIN_META[r.domain].ns}</b>
              <span>{r.ok ? '10 轮偏差 0 · 稳定' : '有漂移'}</span>
            </li>
          {/each}
        </ul>
      {:else}
        <p class="fallback">还没跑过：点「10 轮还原体检」，按当前五个域逐域重复还原 10 轮，检查是否收敛后不再变化。</p>
      {/if}
      <p class="fallback">这是一次真实计算（不是写死的结果）：把当前域状态 JSON 喂给 <code>restoreIsStable</code>。</p>
    </article>
  </div>

  <div class="faults">
    <span class="faults-ttl">故障演练</span>
    <span class="faults-hint">注入测试快照写进 localStorage → 按 L 还原看兜底</span>
    <button class="v-btn sm" onclick={() => injectFault('bad')}>坏 JSON</button>
    <button class="v-btn sm" onclick={() => injectFault('missing')}>缺域快照</button>
    <button class="v-btn sm" onclick={() => injectFault('zero')}>全零权重</button>
  </div>

  <div class="actions">
    <button class="v-btn primary" onclick={persist}>写入快照 <kbd>S</kbd></button>
    <button class="v-btn" onclick={restoreSaved}>还原快照 <kbd>L</kbd></button>
    <button class="v-btn" onclick={() => location.reload()}>模拟重启（刷新）</button>
    <button class="v-btn" onclick={reset}>清除快照 <kbd>Del</kbd></button>
    <button class="v-btn" onclick={runStability}>10 轮还原体检</button>
    <span class="actions-note">
      {dirty ? '当前有未写入改动：写入后刷新才算真持久化。' : '快照只落在本机 localStorage，不上传。'}
    </span>
  </div>
</section>

<style>
  /* 颜色走 shell.css 语义令牌；字号 11/12/14/18（§7A.2）。 */
  .state-demo {
    margin-top: 4px; color: var(--text-1);
    /* 整页定高：卡片区自己滚，页头与底部动作条（写入/还原/体检）始终在屏内。 */
    display: flex; flex-direction: column; gap: 10px;
    height: calc(100vh - 176px);
  }
  .vhead { flex: none; }
  .grid {
    flex: 1; min-height: 0; overflow: auto;
    display: grid; grid-template-columns: repeat(auto-fit, minmax(320px, 1fr));
    grid-auto-rows: max-content;
    gap: 12px; align-items: start; align-content: start; padding-right: 4px;
  }
  .card { background: var(--card-bg); border: 1px solid var(--card-border); border-radius: 12px; padding: 14px 16px; min-width: 0; }
  .card.check-card { grid-column: 1 / -1; }
  .card-head { display: flex; align-items: center; gap: 8px; margin-bottom: 12px; min-width: 0; }
  .card-head .tag {
    flex: none; padding: 2px 8px; border-radius: 6px;
    background: var(--chip-bg); color: var(--accent);
    font: var(--fs-11)/1.5 ui-monospace, SFMono-Regular, Menlo, monospace;
  }
  .card-head strong { flex: none; font-size: var(--fs-14); font-weight: 600; white-space: nowrap; }
  .chg {
    flex: none; padding: 1px 7px; border-radius: 999px;
    background: var(--accent-soft);
    border: 1px solid var(--accent-edge);
    color: var(--text-1);
    font: var(--fs-11)/1.5 ui-monospace, SFMono-Regular, Menlo, monospace;
  }
  .card-head code {
    margin-left: auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
    color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace;
  }

  .ctl { margin: 10px 0; }
  .ctl-row { display: flex; align-items: baseline; justify-content: space-between; gap: 8px; margin-bottom: 2px; }
  .ctl-label { display: block; color: var(--text-2); font-size: var(--fs-12); }
  .ctl > .ctl-label { margin-bottom: 6px; }
  .ctl-val { color: var(--text-1); font: var(--fs-12) ui-monospace, SFMono-Regular, Menlo, monospace; font-variant-numeric: tabular-nums; }
  .ctl > .v-select { width: 100%; }
  .ctl-row + input[type=range] { width: 100%; }
  input[type=range] { width: 100%; height: 20px; margin: 0; accent-color: var(--accent); }
  input[type=checkbox] { accent-color: var(--accent); }
  .checks { display: flex; gap: 16px; flex-wrap: wrap; margin: 10px 0 0; }
  .check { display: inline-flex; align-items: center; gap: 6px; font-size: var(--fs-12); color: var(--text-1); }

  .result {
    margin: 12px 0 0; padding-top: 10px; border-top: 1px solid var(--divider);
    font-size: var(--fs-12); line-height: 1.6; color: var(--text-2);
  }
  .result b { color: var(--accent); font-weight: 600; }
  .fallback { margin: 4px 0 0; font-size: var(--fs-11); line-height: 1.6; color: var(--text-2); }
  .fallback code { font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; color: var(--text-1); }

  .check-list { list-style: none; margin: 0; padding: 0; display: grid; grid-template-columns: repeat(auto-fill, minmax(230px, 1fr)); gap: 6px 10px; }
  .check-list li { display: flex; align-items: baseline; gap: 8px; padding: 6px 10px; border-radius: 8px; background: var(--surface-2); font-size: var(--fs-12); }
  .check-list b { color: var(--accent); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; }
  .check-list span { color: var(--ok-fg); }
  .check-list li.bad span { color: var(--warn-fg); }

  .report {
    flex: none; display: flex; align-items: center; gap: 6px 8px; flex-wrap: wrap;
    padding: 6px 10px; border-radius: 8px; background: var(--surface-2);
    font-size: var(--fs-11);
  }
  .report-ttl { color: var(--text-2); }
  .rp {
    display: inline-flex; align-items: baseline; gap: 5px;
    padding: 1px 7px; border-radius: 999px; background: var(--chip-bg); color: var(--text-1);
  }
  .rp code { font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; color: var(--text-2); }
  .rp.adjusted { background: var(--warn-soft); color: var(--warn-fg); }
  .rp.default { color: var(--text-2); }

  .faults { flex: none; display: flex; align-items: center; gap: 8px; flex-wrap: wrap; padding-top: 2px; }
  .faults-ttl { color: var(--text-2); font-size: var(--fs-11); }
  .faults-hint { color: var(--text-2); font-size: var(--fs-11); opacity: .8; margin-right: 2px; }

  .actions { flex: none; display: flex; align-items: center; gap: 8px; flex-wrap: wrap; padding-top: 2px; }
  .actions .v-btn { display: inline-flex; align-items: center; gap: 6px; }
  .actions kbd {
    padding: 0 5px; border: 1px solid currentColor; border-radius: 4px; opacity: .7;
    font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace;
  }
  .actions-note { color: var(--text-2); font-size: var(--fs-11); margin-left: 4px; }

  @media (max-width: 1100px) {
    .state-demo { height: auto; }
    .grid { flex: none; overflow: visible; }
  }
  @media (max-width: 720px) {
    .grid { grid-template-columns: 1fr; }
    .card-head { flex-wrap: wrap; }
    .card-head code { margin-left: 0; flex-basis: 100%; }
  }

  /* ── 视觉打磨层：卡片层次、控件与列表反馈 ── */
  .card {
    box-shadow: 0 1px 2px rgba(0, 0, 0, .14);
    transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  :global([data-theme="C"]) .card { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .card:hover { border-color: var(--card-border-strong); }
  .card-head .tag { transition: background-color 140ms var(--ease), color 140ms var(--ease); }
  .chg { transition: background-color 140ms var(--ease), border-color 140ms var(--ease); }
  .ctl > .v-select { transition: border-color 140ms var(--ease), box-shadow 140ms var(--ease); }
  .ctl > .v-select:focus { border-color: var(--accent); box-shadow: 0 0 0 3px var(--accent-soft); }
  .check-list li { transition: background-color 140ms var(--ease), box-shadow 140ms var(--ease); }
  .check-list li:hover { box-shadow: inset 0 0 0 1px var(--card-border-strong); }
  .report { box-shadow: 0 1px 2px rgba(0, 0, 0, .12); }
  .actions kbd { transition: border-color 140ms var(--ease); }
</style>
