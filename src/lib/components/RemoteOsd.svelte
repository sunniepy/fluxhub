<script lang="ts">
  import { fade } from 'svelte/transition';
  import { osd, osdExpired, osdHold, osdCapsuleHost, type OsdLevel } from '../stores/remote';

  /**
   * 遥控 OSD：遥控器是「按了看不见」的设备，音量/静音/频道必须给回显。
   *
   * 只做展示：动作与文案由 `stores/remote.ts` 决定（它才拿得到宿主回的
   * 动作 id 与原因）。这里不判断对错，避免同一件事两处口径。
   *
   * 设计 `docs/design-osd-2026-12-20.md` D10/D11/D17：
   * 时长按 level 分档、限高随 `--fs-ks` 伸缩（不再写死 52px，120%/150% 放大不裁字）、
   * 底色走语义令牌、z-index 19 低于模态遮罩、播放页相对 `.banner-slot` 定位（与控制条零重叠）。
   * D18：左侧色条 + critical 倒计时细条区分等级（sticky 不设倒计时条）。
   * D20：悬停可读——pointer-events 只放在可见 OSD 盒上，让截断文案的 title 提示可弹出；
     悬停期间暂停倒计时，移出后按剩余时长继续（读取完整提示时不被收走）。
   * D21：被抢占恢复的 transient 用 store 冻结的剩余时长（cur.ttlMs）作为本次展示时长，
     倒计时细条也按它重跑；悬停暂停/恢复同步通知 store，保证抢占冻结时剩余时长口径一致。
   * D22：sticky 为常驻底图——transient 盖在它上面正常计时，到期后 store 自动回显 sticky（seq 变化重建节点）。
   */
  let { overPlayer = false }: { overPlayer?: boolean } = $props();

  let visible = $state(false);
  /** 当前条目语义 key：`voice` 在本机由顶部胶囊显示时，主窗内不再重复画（计时仍照跑）。 */
  let osdKey = $state('');
  let text = $state('');
  let detail = $state('');
  let level = $state<OsdLevel>('transient');
  let seqNo = $state(0);
  let durMs = $state(2200);
  let hovered = $state(false);
  let reduceMotion = $state(false);
  let timer: ReturnType<typeof setTimeout> | null = null;
  let startedAt = 0;
  let timeLeft = 0;

  // Svelte 的 JS transition 不受 shell.css 的 prefers-reduced-motion CSS 规则约束，
  // 所以显式读取媒体查询；应用内「强制减动效」（设置 → 动效，落在 <html data-motion="reduce">）
  // 同样算 reduce：reduce 时 duration=0，即无过渡。
  $effect(() => {
    const mq = typeof window !== 'undefined' && window.matchMedia
      ? window.matchMedia('(prefers-reduced-motion: reduce)')
      : null;
    const sync = () => {
      reduceMotion = !!mq?.matches || document.documentElement.dataset.motion === 'reduce';
    };
    sync();
    if (mq?.addEventListener) mq.addEventListener('change', sync);
    else mq?.addListener?.(sync);
    // 设置页切「动效」档时不用重挂组件：盯住根元素属性即可。
    const mo = typeof MutationObserver !== 'undefined' ? new MutationObserver(sync) : null;
    mo?.observe(document.documentElement, { attributes: true, attributeFilter: ['data-motion'] });
    return () => {
      mo?.disconnect();
      if (mq?.removeEventListener) mq.removeEventListener('change', sync);
      else mq?.removeListener?.(sync);
    };
  });

  // 跟随 store：每条提示都重新计时；sticky 不设过期（由 clearOsd 关闭），
  // 定时器到点回调 osdExpired(seq) 让 store 出队，避免两处各自管过期。
  $effect(() => {
    const cur = $osd;
    if (!cur) {
      visible = false;
      hovered = false;
      if (timer) clearTimeout(timer);
      timer = null;
      return;
    }
    text = cur.text;
    detail = cur.detail ?? '';
    level = cur.level;
    osdKey = cur.key;
    seqNo = cur.seq;
    // D21：ttlMs 对 critical=4000、sticky=0、transient=本次展示时长（恢复时=冻结的剩余时长）
    durMs = cur.ttlMs || (cur.level === 'critical' ? 4000 : 2200);
    visible = true;
    hovered = false;
    if (timer) clearTimeout(timer);
    timer = null;
    if (cur.level === 'sticky') return;
    const seq = cur.seq;
    timeLeft = durMs;
    startedAt = Date.now();
    timer = setTimeout(() => {
      visible = false;
      timer = null;
      osdExpired(seq);
    }, durMs);
  });

  /** D20：悬停暂停倒计时（sticky 本就没定时器；淡出期间 timer 已空，不重复扣）。 */
  function pauseForHover(): void {
    hovered = true;
    osdHold(true); // D21：同步暂停时间预算，抢占冻结的剩余时长不含悬停时间
    if (!timer) return;
    timeLeft = Math.max(0, timeLeft - (Date.now() - startedAt));
    clearTimeout(timer);
    timer = null;
  }

  /** D20：移出后按剩余时长续跑；若在新的 OSD 到达后才触发（timer 已重排）则不重复排。 */
  function resumeAfterHover(): void {
    if (!hovered) return;
    hovered = false;
    osdHold(false);
    if (level === 'sticky' || timer || !visible) return;
    const seq = seqNo;
    startedAt = Date.now();
    timer = setTimeout(() => {
      visible = false;
      timer = null;
      osdExpired(seq);
    }, timeLeft);
  }

  $effect(() => () => { if (timer) clearTimeout(timer); });
</script>

{#if visible && !(osdKey === 'voice' && $osdCapsuleHost)}
  <!-- D18：按 seq 重建节点，倒计时细条与新文案一起重新起跑（同一槽连发/合并/恢复 sticky 都重计） -->
  {#key seqNo}
    <aside
      class="osd"
      class:over-player={overPlayer}
      class:critical={level === 'critical'}
      class:sticky={level === 'sticky'}
      class:hovered
      style="--osd-ms: {durMs}ms"
      role={level === 'critical' ? 'alert' : 'status'}
      aria-live={level === 'critical' ? 'assertive' : 'polite'}
      aria-atomic="true"
      onmouseenter={pauseForHover}
      onmouseleave={resumeAfterHover}
      transition:fade={{ duration: reduceMotion ? 0 : 120 }}
    >
      <strong title={text}>{text}</strong>
      {#if detail}<span title={detail}>{detail}</span>{/if}
    </aside>
  {/key}
{/if}

<style>
  /* 右下角浮层：不占布局、不抢焦点、不进入 Tab 序。
     D20：可见盒本身 pointer-events: auto，让截断文案的 title 原生提示可悬停弹出
     （此前 none 让 title 永远弹不出来）；盒子本身即视觉可见区，点击它不会误触底层控件。
     不选中文本（user-select: none）避免误拖选，光标保持 default 不带文本 I-beam。 */
  .osd {
    position: fixed;
    right: 20px;
    bottom: 92px;           /* 常规视图：浮在底栏上方，不压底栏的快捷键提示 */
    z-index: 19;            /* D11：低于 .vscrim:20 / .vsheet:21，模态期间不倒挂 */
    pointer-events: auto;
    cursor: default;
    user-select: none;
    -webkit-user-select: none;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: 2px;
    /* D17：宽度随 --fs-k 放大（320 → 360/480），右外边距 16 由 banner 槽预留；移动端另有断点收窄 */
    max-width: calc(320px * var(--fs-k));
    /* D17：限高随字号伸缩：内边距 12 + 描边 2 + 行距 2 + 主行 1.5×fs-14 + 副行 1.5×fs-11。
       基准（100%）53.5px，120% 61px，150% 72.25px；不再写死 52px 把 120%/150% 的副行裁掉。 */
    max-height: calc(16px + 1.5 * var(--fs-14) + 1.5 * var(--fs-11));
    overflow: hidden;
    padding: 6px 12px;
    border: 1px solid var(--card-border-strong);
    border-left-width: 3px;      /* D18：左侧等级色条（transient 中性 / sticky 强调 / critical 危险） */
    border-radius: 12px;
    background: var(--surface-2);
    color: var(--text-1);
    box-shadow: 0 10px 28px rgba(0, 0, 0, .38);
    font-size: var(--fs-12);
    line-height: 1.5;
  }
  .osd.sticky { border-left-color: var(--accent); }
  .osd.critical { border-left-color: var(--danger); }
  /* 播放页（D11）：相对 `.banner-slot` 绝对定位，垂直上与控制条零重叠，
     水平上 banner 在左、OSD 在右；不再用视口 bottom，全屏/断点自动适配。 */
  .osd.over-player { position: absolute; right: 14px; bottom: 6px; }
  /* D18：底部倒计时细条，宽 2px，按 --osd-ms 线性走完；sticky 无倒计时不显示。
     纯装饰，不接收事件。D20：悬停暂停期间同步冻结，移出继续。 */
  .osd::after {
    content: '';
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    height: 2px;
    background: var(--accent-weak);
    transform-origin: left center;
    animation: osd-countdown var(--osd-ms, 2200ms) linear forwards;
    pointer-events: none;
  }
  .osd.critical::after { background: var(--danger); }
  .osd.sticky::after { display: none; }
  .osd.hovered::after { animation-play-state: paused; }
  @keyframes osd-countdown {
    from { transform: scaleX(1); }
    to { transform: scaleX(0); }
  }
  @media (prefers-reduced-motion: reduce) {
    .osd::after { display: none; }
  }
  /* 单行截断：完整文案放 title（D20 起可悬停触发：可见盒 pointer-events:auto），长 detail 不会把高度顶出限高。 */
  .osd strong,
  .osd span {
    display: block;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .osd strong { font-size: var(--fs-14); font-weight: 600; }
  .osd span { color: var(--text-2); font-size: var(--fs-11); }
  /* D15：移动端 <767px 也贴 banner-slot，但收窄宽度，给左侧 banner / 主键留位。 */
  @media (max-width: 767px) {
    .osd.over-player { max-width: min(320px, 56vw); }
  }

  /* ── 视觉打磨层：悬停抬升浮层（保留左侧等级色条） ── */
  .osd { transition: box-shadow 140ms var(--ease); }
  .osd:hover { box-shadow: 0 14px 34px rgba(0, 0, 0, .46); }
  .osd.critical { box-shadow: 0 10px 28px rgba(0, 0, 0, .38), 0 0 0 1px rgba(255, 92, 92, .18); }
  .osd.critical:hover { box-shadow: 0 14px 34px rgba(0, 0, 0, .46), 0 0 0 1px rgba(255, 92, 92, .22); }
  :global([data-theme="C"]) .osd { box-shadow: 0 10px 26px rgba(11, 18, 32, .16); }
  :global([data-theme="C"]) .osd:hover { box-shadow: 0 14px 32px rgba(11, 18, 32, .20); }
  :global([data-theme="C"]) .osd.critical { box-shadow: 0 10px 26px rgba(217, 58, 58, .16), 0 0 0 1px rgba(217, 58, 58, .20); }
  :global([data-theme="C"]) .osd.critical:hover { box-shadow: 0 14px 32px rgba(217, 58, 58, .20), 0 0 0 1px rgba(217, 58, 58, .24); }
  .osd strong { letter-spacing: .01em; }
</style>
