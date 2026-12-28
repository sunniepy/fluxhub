<script lang="ts">
  /**
   * Flux Field 内容场（规格 v0.6 §7B.2）。
   * 主卡居中，节点按语义距离环绕：相似度→8 扇区/五档半径，12 次切向力导向；
   * >9 折叠「更多相关」。焦点为极坐标（←→45° 步进 / ↑↓ 五档 ±1）。
   * 布局全部来自 fluxFieldModel（与 Rust 内核同构），视图只渲染，不算布局。
   *
   * 语义 r（150..420）不直接当屏幕像素：主卡半宽=150，r=150 的节点会压在主卡上；
   * 且 r=420 超出验收窗口。视图把语义档位线性映射到「主卡外缘→图边缘」的显示半径，
   * 再把整图 scale 进画布。内核输出的 similarity/sector/r 语义不变。
   */
  import {
    MAIN_W, MAIN_H, MAIN_R, NODE_W_MIN, NODE_H, NODE_R,
    MAX_NODES_PER_PAGE, FOLD_LABEL, T_BUDGET_MIN, DETAIL_W, RADII,
    DETAIL_ACTIONS, FOCUS_PAD, FOCUS_CORNER,
    type FfNode, type Degrade, type LaidNode, type PolarFocus,
    layoutFit, pageCapacity, contentExtent, fitScale,
    focusTurn, focusZoom, detailX, sourceHue, degradeProfile, SOURCE_HUE,
  } from '../stores/fluxFieldModel';
  import { pushIntent } from '../stores/intentQueue';

  /** 图例顺序 = SOURCE_HUE 的键序：色值只有一份，图例不会和画布节点对不上。 */
  const LEGEND_SOURCES = Object.keys(SOURCE_HUE);

  // 坐标原点 = 主卡中心 = 画布中心；节点 x/y 就是相对原点的偏移。
  // 不再有固定 1000×1000 画布：内容多大就 scale 到视口多大，绝不被裁。
  let cw = $state(1020);
  let ch = $state(620);

  let page = $state(0);
  let focus = $state<PolarFocus>({ sector: 0, radius_index: 2 });
  let degrade = $state<Degrade>('full');
  let detailOpen = $state(false);
  /** 详情弹层锁定的节点（点击节点时）；null = 跟随焦点节点。 */
  let selectedId = $state<string | null>(null);
  let notice = $state('');

  // 本地演示数据：多来源铺满 8 扇区，节点数 >9 以演示折叠与翻页。
  const demoNodes: FfNode[] = [
    { id: 'n0',  title: '晚间新闻·直播', source: 'm3u',    theme: [1, 0, 0], duration_min: 20 },
    { id: 'n1',  title: '球赛回放',       source: 'm3u',    theme: [1, 0, 0], duration_min: 15 },
    { id: 'n2',  title: '纪录片·地球',   source: 'local',  theme: [1, 0, 0], duration_min: 25 },
    { id: 'n3',  title: '电影·星际',     source: 'local',  theme: [1, 0, 0], duration_min: 90 },
    { id: 'n4',  title: '小说·连载',     source: 'book',   theme: [0, 1, 0], duration_min: 18 },
    { id: 'n5',  title: '晨读·专栏',     source: 'book',   theme: [0, 1, 0], duration_min: 12 },
    { id: 'n6',  title: '音乐频率',       source: 'xtream', theme: [0, 0, 1], duration_min: 22 },
    { id: 'n7',  title: '交通广播',       source: 'xtream', theme: [0, 0, 1], duration_min: 20 },
    { id: 'n8',  title: '有声书·卷一',   source: 'book',   theme: [0, 1, 0], duration_min: 30 },
    { id: 'n9',  title: '动画精选',       source: 'local',  theme: [1, 0, 0], duration_min: 24 },
    { id: 'n10', title: '午间剧场',       source: 'm3u',    theme: [1, 0, 0], duration_min: 45 },
    { id: 'n11', title: '周刊速览',       source: 'book',   theme: [0, 1, 0], duration_min: 16 },
    { id: 'n12', title: '深夜电台',       source: 'xtream', theme: [0, 0, 1], duration_min: 40 },
  ];
  const focusNode: FfNode = demoNodes[0];

  let profile = $derived(degradeProfile(degrade));
  // 每页节点数随画布短边走：矮窗口塞 9 张 200×52 的卡必然叠压。
  let cap = $derived(pageCapacity(cw, ch));
  let totalPages = $derived(Math.max(1, Math.ceil(demoNodes.length / cap)));
  let safePage = $derived(Math.min(page, totalPages - 1));
  // 语义布局 + 避让放置，x/y 已是可用的屏幕偏移（相对主卡中心）。
  let laid = $derived<LaidNode[]>(layoutFit(demoNodes, focusNode, safePage, T_BUDGET_MIN, cap));
  let ext = $derived(contentExtent(laid));
  let scale = $derived(fitScale(ext.hx, ext.hy, cw, ch, 12));
  let svgBox = $derived(`${-ext.hx} ${-ext.hy} ${ext.hx * 2} ${ext.hy * 2}`);

  // 焦点环锚在该扇区离目标半径档最近的已放置节点上（同扇区多节点时 ↑↓ 才真的换节点）；
  // 语义角度已不等于屏幕位置。
  let focusAnchor: LaidNode | undefined = $derived.by(() => {
    const inSector = laid.filter((n) => !n.folded && n.sector === focus.sector);
    if (inSector.length === 0) return undefined;
    const want = RADII[Math.min(RADII.length - 1, Math.max(0, focus.radius_index))];
    return inSector.reduce(
      (best, n) => (Math.abs(n.radius - want) < Math.abs(best.radius - want) ? n : best),
      inSector[0],
    );
  });
  // 详情弹层对象：点节点看该节点；否则看焦点节点；焦点扇区为空时退回主卡（不随便抓一个别的扇区节点）。
  let detailNode = $derived(laid.find((n) => !n.folded && n.id === selectedId) ?? focusAnchor ?? null);
  let detailSrc = $derived(detailNode ? demoNodes.find((d) => d.id === detailNode!.id) ?? null : null);
  let fx = $derived(focusAnchor ? focusAnchor.x : 0);
  let fy = $derived(focusAnchor ? focusAnchor.y : 0);
  // 详情卡锚在「当前查看的节点」上（点开的节点或焦点节点）；无焦点节点时锚主卡中心。
  let ax = $derived(detailNode ? detailNode.x : 0);
  let ay = $derived(detailNode ? detailNode.y : 0);

  // detailX 以 0..w 为坐标系，这里先把原点平移到 0 再移回来。
  let detailLeft = $derived(
    detailX(ax + NODE_W_MIN / 2 + ext.hx, ax - NODE_W_MIN / 2 + ext.hx, ext.hx * 2) - ext.hx,
  );
  /** 详情卡实际高度（图谱坐标，标题 + 2×2 元信息 + 两行说明 + 动作行 ≈ 240）：
   *  底边钳制按它算并留余量，否则卡片被画布 overflow:hidden 裁掉底部动作行。 */
  const DETAIL_EST_H = 280;
  let detailTop = $derived.by(() => {
    const lo = 8 - ext.hy;
    const hi = Math.max(lo, ext.hy - DETAIL_EST_H);
    return Math.min(hi, Math.max(lo, ay - 80));
  });

  function turnPage(delta: number): void {
    if (totalPages <= 1) {
      notice = `只有 1 页（${cap} 卡/页）`;
      return;
    }
    page = (safePage + delta + totalPages) % totalPages;
    detailOpen = false;
    selectedId = null;
    notice = `第 ${page + 1} / ${totalPages} 页`;
  }

  /** 点节点：折叠卡 → 翻到下一页；普通卡 → 聚焦并打开它的详情弹层。 */
  function selectNode(n: LaidNode): void {
    if (n.folded) {
      turnPage(1);
      return;
    }
    const idx = RADII.reduce((best, r, i) => (Math.abs(r - n.radius) < Math.abs(RADII[best] - n.radius) ? i : best), 0);
    focus = { sector: n.sector, radius_index: idx };
    selectedId = n.id;
    detailOpen = profile.polarFocus;
    notice = `选中「${n.title}」· S ${n.similarity.toFixed(2)} · r${n.radius}`;
  }

  function move(dir: 'up' | 'down' | 'left' | 'right'): void {
    if (!profile.polarFocus) {
      notice = `列表模式：${dir === 'left' || dir === 'right' ? '左右换列' : '上下换节点'}`;
      return;
    }
    if (dir === 'left' || dir === 'right') {
      focus = focusTurn(focus, dir === 'right');
    } else {
      focus = focusZoom(focus, dir === 'down');
    }
    const anchor = laid.find((n) => !n.folded && n.sector === focus.sector);
    if (!anchor) notice = `S${focus.sector} 扇区本页无节点（可翻页或换扇区）`;
    selectedId = null;
    detailOpen = false;
  }

  /** 同 ChronoRail：全局监听必须让位给左导航/搜索框/输入控件。 */
  function ownsKey(event: KeyboardEvent): boolean {
    const el = event.target as HTMLElement | null;
    if (!el || el === document.body) return true;
    if (el.closest('.field')) return true;
    return !el.closest('button, a, input, select, textarea, nav, [tabindex]');
  }

  function onKey(event: KeyboardEvent): void {
    if (!ownsKey(event)) return;
    const map: Record<string, 'up' | 'down' | 'left' | 'right'> = {
      ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right',
    };
    const dir = map[event.key];
    if (dir) { event.preventDefault(); move(dir); return; }
    if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      detailOpen = !detailOpen;
      selectedId = null;
      return;
    }
    if (event.key === 'Escape' || event.key === 'Backspace') {
      event.preventDefault();
      detailOpen = false;
      selectedId = null;
    }
    if (event.key === 'PageDown') { event.preventDefault(); turnPage(1); }
    if (event.key === 'PageUp') { event.preventDefault(); turnPage(-1); }
  }

  function act(name: string, node?: LaidNode | null): void {
    const title = node?.title ?? focusNode.title;
    const source = node?.source ?? '当前内容';
    if (name === '加入队列') {
      pushIntent({ time_ms: Date.now(), action: `稍后看：${title}`, condition: `内容场 · ${source}` });
      notice = `已加入意图队列：「${title}」→ 时间轴右栏可见`;
    } else {
      notice = `${name}：「${title}」演示数据未关联播放源`;
    }
    detailOpen = false;
    selectedId = null;
  }
</script>

<svelte:window onkeydown={onKey} />

<section class="field">
  <div class="vhead">
    <div class="v-title">
      <p class="v-eyebrow">内容场 · FLUX</p>
      <h3>内容场 <small>8 扇区 · 五档半径 · 12 次力导向 · 相似度布局</small></h3>
    </div>
    <div class="v-hud">
      <span class="v-pill accent">焦点 S{focus.sector} / R{focus.radius_index}</span>
      <span class="v-pill clip" class:warn={!focusAnchor} title={focusAnchor ? focusAnchor.title : '本扇区本页无节点'}>
        {focusAnchor ? focusAnchor.title : '空扇区'}
      </span>
      <span class="v-pill">第 {safePage + 1} / {totalPages} 页 · 每页 {cap}</span>
      <span class="v-pill" class:warn={degrade !== 'full'}>
        {degrade === 'full' ? '全效' : degrade === 'nofx' ? '档 1 · 关模糊' : '档 2 · 无 GPU'}
      </span>
    </div>
  </div>

  <div class="v-toolbar controls">
    <div class="nav-group" role="group" aria-label="焦点导航">
      <button class="v-btn sm" onclick={() => move('left')}>← 扇区</button>
      <button class="v-btn sm" onclick={() => move('right')}>扇区 →</button>
      <button class="v-btn sm" onclick={() => move('up')}>↑ 收半径</button>
      <button class="v-btn sm" onclick={() => move('down')}>↓ 放半径</button>
    </div>
    <div class="pager" role="group" aria-label="分页">
      <button class="v-btn sm" disabled={totalPages <= 1} onclick={() => turnPage(-1)}>‹ 上一页</button>
      <span class="dots" aria-hidden="true">
        {#each Array(totalPages) as _, i}<i class:on={i === safePage}></i>{/each}
      </span>
      <button class="v-btn sm" disabled={totalPages <= 1} onclick={() => turnPage(1)}>下一页 ›</button>
    </div>
    <label class="degrade">
      <span>降级</span>
      <select class="v-select" bind:value={degrade}>
        <option value="full">全效</option>
        <option value="nofx">档 1 关模糊 / 发光</option>
        <option value="nogpu">档 2 无 GPU 两列</option>
      </select>
    </label>
    <span class="hint">方向键导航 · Enter 详情 · 点节点看详情 · PgUp / PgDn 翻页</span>
  </div>

  {#if notice}<div class="v-banner">{notice}</div>{/if}

  {#if degrade === 'nogpu'}
    <!-- 档2：两列环形列表，保留来源分组、去连线，焦点退回上下/左右。 -->
    <div class="list2">
      {#each laid.filter((n) => !n.folded) as n (n.id)}
        <button class="list-card" class:focused={n.id === focusAnchor?.id}
             style="--hue:{sourceHue(n.source)}" onclick={() => selectNode(n)}>
          <span class="src">{n.source}</span>
          <span class="t">{n.title}</span>
          <span class="sim">S{n.similarity.toFixed(2)}</span>
        </button>
      {/each}
      {#if laid.some((n) => n.folded)}
        <button class="list-card fold" onclick={() => turnPage(1)}><span class="t">{FOLD_LABEL}</span></button>
      {/if}
    </div>
  {:else}
    <div class="canvas" class:nofx={degrade === 'nofx'}
         bind:clientWidth={cw} bind:clientHeight={ch}>
      <!-- 逻辑图按 scale 缩放居中；内核语义半径 → 显示半径由上方映射 -->
      <div class="graph" style="transform:scale({scale})">
        <svg class="links" aria-hidden="true"
             style="left:{-ext.hx}px; top:{-ext.hy}px; width:{ext.hx * 2}px; height:{ext.hy * 2}px"
             viewBox={svgBox}>
          {#each laid.filter((n) => !n.folded) as n (n.id)}
            <line x1="0" y1="0" x2={n.x} y2={n.y}
                  style="stroke: var(--fx-line)" stroke-opacity={0.7} stroke-width={1} />
          {/each}
        </svg>

        <!-- 主卡（原点居中 300×168/r18/描边 #4B8DFF/外发光 60px） -->
        <div class="main-card" style="left:{-MAIN_W / 2}px; top:{-MAIN_H / 2}px;
             width:{MAIN_W}px; height:{MAIN_H}px; border-radius:{MAIN_R}px">
          <span class="mc-eyebrow">当前内容</span>
          <strong>{focusNode.title}</strong>
          <span class="mc-sub">主题向量 [1,0,0] · 20min</span>
          <div class="mc-actions">
            {#each DETAIL_ACTIONS as a}<button onclick={() => act(a)}>{a}</button>{/each}
          </div>
        </div>

        <!-- 节点环 -->
        {#each laid as n (n.id)}
          <button class="node" class:folded={n.folded}
                  class:focused={focusAnchor?.id === n.id}
                  style="left:{n.x - NODE_W_MIN / 2}px; top:{n.y - NODE_H / 2}px;
                         width:{NODE_W_MIN}px; --hue:{sourceHue(n.source)};
                         border-radius:{NODE_R}px"
                  onclick={() => selectNode(n)}>
            {#if !n.folded}<span class="src-tag">{n.source}</span>{/if}
            <span class="node-title">{n.title}</span>
            <span class="node-sim">{n.folded ? `${cap}+ 项` : `S ${n.similarity.toFixed(2)} · r${n.radius}`}</span>
          </button>
        {/each}

        <!-- 极坐标焦点环：F 岛 = 2px + 3px 深垫 + 右上 8px 角标 -->
        {#if profile.polarFocus && focusAnchor}
          <div class="focus-island" style="left:{fx - NODE_W_MIN / 2 - FOCUS_PAD}px;
               top:{fy - NODE_H / 2 - FOCUS_PAD}px; width:{NODE_W_MIN + FOCUS_PAD * 2}px;
               height:{NODE_H + FOCUS_PAD * 2}px">
            <span class="corner" style="width:{FOCUS_CORNER}px; height:{FOCUS_CORNER}px"></span>
          </div>
        {/if}

        <!-- 详情轻量弹层（非侧栏，宽 280，锚节点右侧） -->
        {#if detailOpen}
          <div class="detail" style="left:{detailLeft}px; top:{detailTop}px; width:{DETAIL_W}px">
            <div class="detail-head">详情 · 轻量弹层 <button onclick={() => { detailOpen = false; selectedId = null; }} aria-label="关闭">×</button></div>
            <strong>{detailNode ? detailNode.title : focusNode.title}</strong>
            {#if detailNode}
              <dl class="d-meta">
                <div><dt>来源</dt><dd>{detailNode.source}</dd></div>
                <div><dt>相似度</dt><dd>S {detailNode.similarity.toFixed(2)}</dd></div>
                <div><dt>半径档</dt><dd>r{detailNode.radius}</dd></div>
                <div><dt>时长</dt><dd>{detailSrc ? `${detailSrc.duration_min} min` : '—'}</dd></div>
              </dl>
            {/if}
            <p>相似内容详情入栈 overlayGroup，不改图谱视口/缩放/平移/选中；返回键先出栈。</p>
            <div class="detail-actions">
              {#each DETAIL_ACTIONS as a}<button onclick={() => act(a, detailNode)}>{a}</button>{/each}
            </div>
          </div>
        {/if}
      </div>
    </div>
  {/if}

  <div class="legend">
    <!-- 图例圆点与节点角标共用 SOURCE_HUE：同一来源只有一个色值，图例不会和画布对不上。 -->
    {#each LEGEND_SOURCES as s (s)}
      <span><i class="dot" style="background:{sourceHue(s)}"></i>{s}</span>
    {/each}
    <span class="dim">来源角标文字承担语义 · 色相仅快速判别</span>
  </div>
</section>

<style>
  /* 图谱画布与节点色是 §7B.2 给定值（#111B27 / #4B8DFF / 外发光 60px），
     只在画布作用域内固定——它代表「画面」不随主题变浅；页头、工具条、提示条
     以及无 GPU 回退列表全部走 shell.css 语义令牌（不再覆盖 --accent 等主题变量）。 */
  .field {
    --fx-bg: #111b27;
    --fx-deep: #0b0f15;
    --fx-border: #23304a;
    --fx-line: #2a435c;
    --fx-ink: #e8edf4;
    --fx-ink-2: #8b98a7;
    --fx-accent: #4b8dff;
    /* 画布内其余取色统一走下面四个派生变量，同一语义不再各写各的 hex：
       --fx-hi        强调色提亮（eyebrow / detail 标题；原先 #8fb6ff 写了三处）
       --fx-btn       画布内按钮底色（#1e2734）
       --fx-btn-edge  画布内按钮描边（#2a3542）
       --fx-btn-ink   画布内按钮文字（#c9d4e0） */
    --fx-hi: #8fb6ff;
    --fx-btn: #1e2734;
    --fx-btn-edge: #2a3542;
    --fx-btn-ink: #c9d4e0;
    margin-top: 4px;
    color: var(--text-1);
  }
  .controls { gap: 8px; }
  .nav-group { display: inline-flex; gap: 4px; padding: 3px; border: 1px solid var(--card-border); border-radius: 10px; background: var(--card-bg); }
  .nav-group .v-btn { border-color: transparent; background: transparent; }
  .nav-group .v-btn:hover { background: var(--chip-bg); border-color: transparent; }
  .degrade { display: inline-flex; align-items: center; gap: 6px; font-size: var(--fs-11); color: var(--text-2); }
  .degrade .v-select {
    min-height: 30px; padding: 0 26px 0 9px; font-size: var(--fs-11);
    background-position: calc(100% - 13px) 12px, calc(100% - 8px) 12px;
  }
  .hint { color: var(--text-2); font-size: var(--fs-11); margin-left: auto; }
  .v-pill.clip { display: inline-block; max-width: 170px; overflow: hidden; text-overflow: ellipsis; line-height: 22px; }
  .pager { display: inline-flex; align-items: center; gap: 4px; padding: 2px; border: 1px solid var(--card-border); border-radius: 10px; background: var(--card-bg); }
  .pager .v-btn { border-color: transparent; background: transparent; }
  .pager .v-btn:hover:not(:disabled) { background: var(--chip-bg); border-color: transparent; }
  .pager .v-btn:disabled { opacity: .45; }
  .dots { display: inline-flex; align-items: center; gap: 4px; padding: 0 4px; }
  .dots i { width: 6px; height: 6px; border-radius: 999px; background: var(--surface-3); }
  .dots i.on { background: var(--accent); width: 14px; }

  /* 画布高度跟窗口走：定高 620 在 760 高的窗口里会被页头挤出屏幕，
     底部的节点直接看不见。上限 680 防止大屏上卡片被拉得过散。 */
  .canvas {
    position: relative;
    /* 不用 clamp()：QtWebKit 5.212 不支持 CSS 数学函数，整条 height 会失效回 auto。
       min-height/max-height 组合等价于 clamp(240px, 100vh - 294px, 680px)。 */
    height: calc(100vh - 294px);
    min-height: 240px;
    max-height: 680px;
    overflow: hidden;
    border: 1px solid var(--fx-border);
    border-radius: 12px;
    background: radial-gradient(circle at 50% 50%, var(--fx-bg) 0%, var(--fx-deep) 72%);
  }
  /* 零尺寸原点：left/top 50% 把原点钉在画布中心，子元素用负坐标向左上延伸。 */
  .graph { position: absolute; left: 50%; top: 50%; width: 0; height: 0; transform-origin: 0 0; }
  .links { position: absolute; pointer-events: none; overflow: visible; }
  .main-card {
    position: absolute; display: flex; flex-direction: column; gap: 6px; padding: 16px;
    background: var(--fx-bg); border: 1px solid var(--fx-accent);
    box-shadow: 0 0 60px rgba(75, 141, 255, .35); color: var(--fx-ink);
  }
  .mc-eyebrow { color: var(--fx-hi); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; letter-spacing: 1px; }
  .main-card strong { font-size: var(--fs-17); }
  .mc-sub { color: var(--fx-ink-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; }
  .mc-actions { display: flex; gap: 6px; margin-top: auto; }
  .main-card button, .detail-actions button {
    min-height: 30px; border: 1px solid var(--fx-btn-edge); background: var(--fx-btn); color: var(--fx-btn-ink);
    border-radius: 8px; padding: 0 10px; font: inherit; font-size: var(--fs-11); cursor: pointer;
  }
  .main-card button:hover, .detail-actions button:hover { border-color: var(--fx-accent); }

  .node {
    position: absolute; display: flex; flex-direction: column; justify-content: center; gap: 4px; padding: 8px 10px;
    /* 52 是标准字号下「标题 + 相似度」两行的定高。写死 height 时，150% 的
       标题行盒（18px × 1.55）会把字顶出下边框半行——图谱整体是 transform:scale
       缩放的，量出来不越界、画出来却缺一截。改成下限后两档都不裁字。 */
    min-height: 52px; text-align: left; background: rgba(17, 27, 39, .92);
    border: 1px solid var(--hue); color: var(--fx-ink);
    /* 不写 overflow:hidden：来源角标骑在卡片上边框上（top:-8px），裁切会把它削掉一半；
       标题自己已有 ellipsis，其他两行都是短文本。 */
  }
  .node:hover { border-color: var(--fx-accent); }
  .node.folded:hover { border-color: var(--fx-ink-2); }
  .src-tag { position: absolute; top: -9px; left: 8px; z-index: 1; background: var(--hue); color: var(--fx-deep); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; line-height: 1.35; padding: 0 5px; border-radius: 4px; }
  .node-title { font-size: var(--fs-12); font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .node-sim { font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; color: var(--fx-ink-2); }
  .node.folded { border-style: dashed; color: var(--fx-ink-2); }
  /* 节点坐标是极坐标算出来的（top = y − NODE_H/2），盒子不能跟着字号长，
     长下去会压到相邻节点和焦点岛。所以放大字号时退的是内容不是盒子：
     丢掉相似度那行（次要信息），标题独占整块。 */
  :global(:root[data-text-scale="120"]) .node-sim,
  :global(:root[data-text-scale="150"]) .node-sim { display: none; }
  .focus-island { position: absolute; border: 2px solid var(--fx-accent); box-shadow: 0 0 0 3px rgba(11, 15, 21, .9); pointer-events: none; }
  .focus-island .corner { position: absolute; right: -2px; top: -2px; background: var(--fx-accent); }

  .canvas.nofx .node { background: var(--fx-bg); border-width: 2px; border-style: solid; }
  .canvas.nofx .main-card { box-shadow: none; }

  .detail { position: absolute; z-index: 5; background: var(--fx-bg); border: 1px solid var(--fx-accent); border-radius: 12px; padding: 14px; color: var(--fx-ink); box-shadow: 0 12px 32px rgba(0, 0, 0, .45); }
  .detail-head { display: flex; justify-content: space-between; align-items: center; color: var(--fx-hi); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; margin-bottom: 8px; }
  .detail-head button { background: transparent; border: 0; color: var(--fx-ink-2); font-size: var(--fs-16); padding: 0 4px; min-height: 24px; cursor: pointer; }
  .detail > strong { font-size: var(--fs-15); }
  .d-meta { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 6px; margin: 10px 0 2px; }
  .d-meta div { display: flex; align-items: baseline; justify-content: space-between; gap: 6px; padding: 4px 7px; border-radius: 6px; background: rgba(255, 255, 255, .04); }
  .d-meta dt { color: var(--fx-ink-2); font-size: var(--fs-11); }
  .d-meta dd { margin: 0; color: var(--fx-ink); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; }
  .detail p { color: var(--fx-ink-2); font-size: var(--fs-11); line-height: 1.6; margin: 8px 0; }
  .detail-actions { display: flex; gap: 6px; }

  /* 档 2：无 GPU 两列环形列表——属壳体界面，走语义令牌，浅色主题也可读。 */
  .list2 {
    display: grid; grid-template-columns: repeat(auto-fill, minmax(260px, 1fr)); gap: 10px;
    min-height: 320px; align-content: start; padding: 14px;
    border: 1px solid var(--card-border); border-radius: 12px; background: var(--bg-base);
  }
  .list-card {
    display: flex; align-items: center; gap: 10px; padding: 12px 14px;
    background: var(--card-bg); border: 1px solid var(--hue, var(--card-border)); border-radius: 10px;
    color: var(--text-1); font: inherit; text-align: left; cursor: pointer;
  }
  .list-card:hover { border-color: var(--accent); }
  .list-card.focused { box-shadow: 0 0 0 2px var(--accent), 0 0 0 5px var(--bg-base); }
  .list-card .src { color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; }
  .list-card .t { font-size: var(--fs-13); }
  .list-card .sim { margin-left: auto; color: var(--text-2); font: var(--fs-11) ui-monospace, SFMono-Regular, Menlo, monospace; }
  .list-card.fold { border-style: dashed; }

  .legend { display: flex; gap: 6px 14px; flex-wrap: wrap; margin-top: 8px; font-size: var(--fs-11); line-height: 1.3; color: var(--text-2); align-items: center; }
  .legend .dot { display: inline-block; width: 8px; height: 8px; border-radius: 50%; margin-right: 5px; }
  .legend .dim { color: var(--text-2); }

  @media (max-width: 860px) {
    .hint { margin-left: 0; flex-basis: 100%; }
  }

  /* ── 视觉打磨层：画布层次、节点悬停与无 GPU 列表反馈 ── */
  .canvas { box-shadow: 0 10px 30px rgba(0, 0, 0, .32); }
  .node, .list-card, .main-card button, .detail-actions button, .nav-group, .pager {
    transition: border-color 140ms var(--ease), background-color 140ms var(--ease), color 140ms var(--ease), box-shadow 140ms var(--ease);
  }
  .node:hover { box-shadow: 0 0 0 3px rgba(75, 141, 255, .18); }
  .node.folded:hover { box-shadow: none; }
  .main-card button:hover, .detail-actions button:hover {
    background: var(--fx-btn-edge);
  }
  .list-card { box-shadow: 0 1px 2px rgba(0, 0, 0, .14); }
  :global([data-theme="C"]) .list-card { box-shadow: 0 1px 2px rgba(11, 18, 32, .05); }
  .list-card:hover { box-shadow: 0 4px 12px rgba(0, 0, 0, .18); }
  :global([data-theme="C"]) .list-card:hover { box-shadow: 0 4px 12px rgba(11, 18, 32, .08); }
  .list-card.focused,
  .list-card.focused:hover { box-shadow: 0 0 0 2px var(--accent), 0 0 0 5px var(--bg-base); }
</style>
