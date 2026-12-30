#!/usr/bin/env node
/**
 * EpgGrid 滚动基准（无头 Edge + CDP，真实组件 + 真实 DOM）。
 *
 * 目的：把「节目单极端 fling 卡不卡」变成可复现数字。注入 200 频道 × 96 节目
 * （15 分钟/档，19,200 条），直接驱动 `.grid-scroll` 的 scrollTop / scrollLeft，
 * 采 rAF 帧间隔、长任务、DOM 增删量与常驻节目块数量。
 *
 * 用法：
 *   node scripts/bench-epg-fling.mjs               # 默认 3 轮/场景
 *   node scripts/bench-epg-fling.mjs --runs 5
 *   node scripts/bench-epg-fling.mjs --profile     # 额外输出 CPU 自耗时前 15
 *
 * 退出码：0 = 跑完；1 = 环境/渲染失败。
 */
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');

function argValue(name, fallback) {
  const i = process.argv.indexOf(name);
  if (i >= 0 && process.argv[i + 1]) return Number(process.argv[i + 1]);
  return fallback;
}
const RUNS = Math.max(1, argValue('--runs', 3));
const PROFILE = process.argv.includes('--profile');
const TRACE = process.argv.includes('--trace');
/** 实验用：注入一段覆盖样式后再跑场景（例：--css "*,*::before{transition:none!important}"）。 */
const EXTRA_CSS = (() => {
  const i = process.argv.indexOf('--css');
  return i >= 0 ? process.argv[i + 1] ?? '' : '';
})();
/** 可选：注入数据后截一张图（核对样式/内容没被优化改坏）。 */
const SHOT = (() => {
  const i = process.argv.indexOf('--shot');
  return i >= 0 ? process.argv[i + 1] ?? '' : '';
})();
/** 只跑交互冒烟（不采性能），用于改完节目单结构后的回归确认。 */
const CHECK = process.argv.includes('--check');
const VITE_PORT = 5319;
const CDP_PORT = 9339;

const EDGE_CANDIDATES = [
  process.env.MSEDGE_PATH,
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
  join(process.env.LOCALAPPDATA ?? '', 'Microsoft/Edge/Application/msedge.exe'),
].filter(Boolean);
const EDGE = EDGE_CANDIDATES.find((p) => existsSync(p));
if (!EDGE) {
  console.error('[FAIL] 找不到 msedge.exe；设置 MSEDGE_PATH 后重试');
  process.exit(1);
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function waitHttp(url, timeoutMs = 40_000) {
  const t0 = Date.now();
  while (Date.now() - t0 < timeoutMs) {
    try {
      const r = await fetch(url);
      if (r.ok) return;
    } catch {
      /* 还没起来 */
    }
    await sleep(200);
  }
  throw new Error(`等待 ${url} 超时`);
}

/** 极简 CDP 客户端：直连 page target 的 WebSocket，只发不带 sessionId 的命令。 */
class Cdp {
  constructor(ws) {
    this.ws = ws;
    this.seq = 0;
    this.pending = new Map();
    this.listeners = new Map();
    ws.addEventListener('message', (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.method) {
        for (const cb of this.listeners.get(msg.method) ?? []) cb(msg.params);
        return;
      }
      const p = msg.id ? this.pending.get(msg.id) : null;
      if (!p) return;
      this.pending.delete(msg.id);
      if (msg.error) p.reject(new Error(`${msg.error.message} (${msg.error.code})`));
      else p.resolve(msg.result);
    });
  }

  static async connect(url) {
    const ws = new WebSocket(url);
    await new Promise((resolve, reject) => {
      ws.addEventListener('open', resolve, { once: true });
      ws.addEventListener('error', () => reject(new Error('CDP WebSocket 连接失败')), { once: true });
    });
    return new Cdp(ws);
  }

  send(method, params = {}) {
    const id = ++this.seq;
    this.ws.send(JSON.stringify({ id, method, params }));
    return new Promise((resolve, reject) => this.pending.set(id, { resolve, reject }));
  }

  /** 页面侧未捕获异常：rAF 回调里抛错会让等待中的 Promise 永远悬着，必须打出来。 */
  onException(cb) {
    this.on('Runtime.exceptionThrown', (p) => cb(p.exceptionDetails));
  }

  on(method, cb) {
    const list = this.listeners.get(method) ?? [];
    list.push(cb);
    this.listeners.set(method, list);
  }

  close() {
    this.ws.close();
  }
}

async function evaluate(cdp, expression, timeoutMs = 30_000) {
  const r = await Promise.race([
    cdp.send('Runtime.evaluate', {
      expression,
      awaitPromise: true,
      returnByValue: true,
      allowUnsafeEvalBlockedByCSP: true,
    }),
    new Promise((_, reject) => setTimeout(() => reject(new Error(`页面求值超时（${timeoutMs}ms）：${expression.slice(0, 60)}…`)), timeoutMs)),
  ]);
  if (r.exceptionDetails) {
    throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
  }
  return r.result?.value;
}

/** 页面侧的注入 + 驱动脚本：只跑一次，之后按 window.__bench* 调用。 */
const PAGE_SETUP = String.raw`
(async () => {
  const store = await import('/lib/stores/epgStore.ts');
  const CH = 200, PER = 96, SLOT = 15 * 60 * 1000;
  const day = store.localMidnight();
  window.__bench = { day };
  // 先切到节目单让组件挂载（onMount 的失败请求也不会清空随后注入的数据）。
  document.getElementById('nav-epg').click();
  await new Promise((r) => setTimeout(r, 400));
  const channels = [];
  const programmes = [];
  for (let c = 0; c < CH; c++) {
    const id = 'ch-' + c;
    channels.push({ id, name: '频道 ' + String(c + 1).padStart(3, '0') + ' 综合' });
    for (let i = 0; i < PER; i++) {
      const start = day + i * SLOT;
      programmes.push({
        channel_id: id,
        title: 'CH' + c + ' 节目 ' + i + ' 名称',
        start_ms: start,
        stop_ms: start + SLOT,
        continues_prev: false,
        continues_next: false,
      });
    }
  }
  store.epgDayStart.set(day);
  store.epgChannels.set(channels);
  store.epgProgrammes.set(programmes);
  store.epgError.set('');
  store.epgLoading.set(false);
  await new Promise((r) => setTimeout(r, 600));
  const el = document.querySelector('.grid-scroll');
  window.__bench.el = el;
  window.__bench.cells = document.querySelectorAll('.programme').length;
  return { channels: channels.length, programmes: programmes.length, cells: window.__bench.cells, view: !!el };
})()
`;

/** 驱动一个滚动场景并采样。axis: 'y' | 'x'。 */
const PAGE_RUN = (axis, durationMs, distancePx) => String.raw`
new Promise((resolve) => {
  const el = window.__bench.el;
  const grid = document.querySelector('.grid-inner');
  const AXIS = ${JSON.stringify(axis)};
  const DURATION = ${durationMs};
  const DISTANCE = ${distancePx};
  const startTop = AXIS === 'y' ? 0 : el.scrollTop;
  const startLeft = AXIS === 'x' ? 0 : el.scrollLeft;
  el.scrollTop = startTop;
  el.scrollLeft = startLeft;
  // 复位的整屏换行 + 随之而来的布局/GC 属于「跳转」，不算 fling：先让它跑完再开采样。
  requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(run, 300)));
  function run() {
  const deltas = [];
  const longtasks = [];
  let added = 0, removed = 0;
  const mo = new MutationObserver((list) => {
    for (const m of list) { added += m.addedNodes.length; removed += m.removedNodes.length; }
  });
  mo.observe(grid, { childList: true, subtree: true });
  let po = null;
  try {
    po = new PerformanceObserver((list) => { for (const e of list.getEntries()) longtasks.push(e.duration); });
    po.observe({ entryTypes: ['longtask'] });
  } catch {}
  const t0 = performance.now();
  let last = t0;
  let maxCells = 0;
  const cellsAt = [];
  const step = (t) => {
    deltas.push(t - last);
    last = t;
    const k = Math.min(1, (t - t0) / DURATION);
    if (AXIS === 'y') el.scrollTop = startTop + DISTANCE * k;
    else el.scrollLeft = startLeft + DISTANCE * k;
    const n = document.querySelectorAll('.programme').length;
    cellsAt.push(n);
    maxCells = Math.max(maxCells, n);
    if (t - t0 < DURATION) requestAnimationFrame(step);
    else {
      mo.disconnect();
      if (po) po.disconnect();
      // 只回传长帧附近的节目块数量变化，避免整段采样过大。
      const spikes = [];
      for (let i = 1; i < deltas.length; i++) {
        if (deltas[i] >= 30) spikes.push({ d: Math.round(deltas[i]), cells: cellsAt[i], delta: cellsAt[i] - cellsAt[i - 1] });
      }
      resolve({
        deltas,
        longtasks,
        spikes,
        added,
        removed,
        maxCells,
        cells: document.querySelectorAll('.programme').length,
        rows: document.querySelectorAll('.channel').length,
        scrollHeight: el.scrollHeight,
        scrollTop: el.scrollTop,
        scrollLeft: el.scrollLeft,
      });
    }
  };
  requestAnimationFrame(step);
  }
})
`;

/** 交互冒烟：确认性能优化没把节目单的点击/键盘/筛选/定位弄坏。 */
const PAGE_CHECK = String.raw`
(async () => {
  const out = [];
  const ok = (name, pass, extra) => out.push({ name, pass: !!pass, extra: extra ?? '' });
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const el = window.__bench.el;
  el.scrollTop = 0;
  el.scrollLeft = 0;
  await sleep(350);
  const cell = document.querySelector('.programme');
  ok('首屏渲染出节目块', !!cell, (document.querySelectorAll('.programme').length) + ' 块');
  cell?.click();
  await sleep(60);
  const detail = document.querySelector('.detail');
  ok('点击节目块打开详情', !!detail && !!detail.textContent?.includes('分钟'));
  const firstPid = document.querySelector('.programme.focused')?.dataset.pid;
  document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
  await sleep(80);
  const nextPid = document.querySelector('.programme.focused')?.dataset.pid;
  ok('→ 键切到同频道下一个节目', !!nextPid && nextPid !== firstPid, firstPid + ' -> ' + nextPid);
  document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
  await sleep(60);
  ok('Esc 收起详情', !document.querySelector('.detail'));
  const input = document.querySelector('.epg-bar input');
  input.value = '频道 001';
  input.dispatchEvent(new Event('input', { bubbles: true }));
  await sleep(120);
  const chCount = document.querySelectorAll('.channel').length;
  ok('频道筛选生效', chCount > 0 && chCount < 10, chCount + ' 行');
  input.value = '';
  input.dispatchEvent(new Event('input', { bubbles: true }));
  await sleep(120);
  const nowBtn = [...document.querySelectorAll('button')].find((b) => b.textContent?.trim() === '回到现在');
  nowBtn?.click();
  await sleep(300);
  ok('回到现在把视口移到当前时刻', el.scrollLeft > 0, 'scrollLeft=' + Math.round(el.scrollLeft));
  const line = document.querySelector('.now-line');
  ok('现在线只画可视窗口高度', !!line && parseFloat(line.style.height) < el.scrollHeight / 2);
  return out;
})()
`;

const pct = (sorted, p) => sorted[Math.min(sorted.length - 1, Math.max(0, Math.round((sorted.length - 1) * p)))] ?? 0;
const r2 = (v) => Math.round(v * 100) / 100;

function summarize(raw) {
  const sorted = [...raw.deltas].sort((a, b) => a - b);
  const p50 = pct(sorted, 0.5);
  const p95 = pct(sorted, 0.95);
  return {
    frames: raw.deltas.length,
    p50: r2(p50),
    p95: r2(p95),
    max: r2(sorted[sorted.length - 1] ?? 0),
    long: raw.deltas.filter((d) => d > Math.max(1, p50 * 2)).length,
    longtasks: raw.longtasks.map((d) => Math.round(d)),
    longtaskMs: Math.round(raw.longtasks.reduce((a, b) => a + b, 0)),
    added: raw.added,
    removed: raw.removed,
    spikes: raw.spikes ?? [],
    maxCells: raw.maxCells,
    cells: raw.cells,
    rows: raw.rows,
  };
}

const median = (xs) => {
  const s = [...xs].sort((a, b) => a - b);
  return s[Math.floor(s.length / 2)];
};

/** 主线程成本分解（Performance.getMetrics）：脚本 / 布局 / 样式重算。 */
async function metrics(cdp) {
  const { metrics: list } = await cdp.send('Performance.getMetrics');
  const out = {};
  for (const m of list) out[m.name] = m.value;
  return out;
}

async function main() {
  const tmp = await mkdtemp(join(tmpdir(), 'fluxhub-epg-bench-'));
  const vite = spawn(process.execPath, [join(ROOT, 'node_modules/vite/bin/vite.js'), '--host', '127.0.0.1', '--port', String(VITE_PORT), '--strictPort'], {
    cwd: ROOT,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let viteLog = '';
  vite.stdout.on('data', (d) => (viteLog += d));
  vite.stderr.on('data', (d) => (viteLog += d));

  const edge = spawn(
    EDGE,
    [
      `--remote-debugging-port=${CDP_PORT}`,
      `--user-data-dir=${join(tmp, 'profile')}`,
      '--headless=new',
      '--no-first-run',
      '--no-default-browser-check',
      '--disable-extensions',
      '--disable-sync',
      '--window-size=1536,960',
      '--force-device-scale-factor=1',
      '--disable-background-timer-throttling',
      '--disable-renderer-backgrounding',
      '--disable-backgrounding-occluded-windows',
      '--disable-frame-rate-limit',
      '--disable-gpu-vsync',
      'about:blank',
    ],
    { stdio: 'ignore' },
  );

  let cdp;
  try {
    await waitHttp(`http://127.0.0.1:${VITE_PORT}/`);
    await waitHttp(`http://127.0.0.1:${CDP_PORT}/json/version`);
    const targets = await (await fetch(`http://127.0.0.1:${CDP_PORT}/json/list`)).json();
    const page = targets.find((t) => t.type === 'page');
    if (!page) throw new Error('没有可用的 page target');
    cdp = await Cdp.connect(page.webSocketDebuggerUrl);
    cdp.onException((d) => console.error(`[page] ${d.exception?.description ?? d.text}`));
    await cdp.send('Page.enable');
    await cdp.send('Runtime.enable');
    await cdp.send('Performance.enable');
    await cdp.send('Page.navigate', { url: `http://127.0.0.1:${VITE_PORT}/` });
    // 等应用壳挂载（导航栏出现）再注入。
    const t0 = Date.now();
    while (Date.now() - t0 < 30_000) {
      const ok = await evaluate(cdp, `!!document.getElementById('nav-epg')`);
      if (ok) break;
      await sleep(200);
    }
    await sleep(800);
    const injected = await evaluate(cdp, PAGE_SETUP);
    if (!injected?.view || injected.cells === 0) throw new Error(`节目单未渲染：${JSON.stringify(injected)}`);
    if (EXTRA_CSS) {
      await evaluate(cdp, `(() => { const s = document.createElement('style'); s.textContent = ${JSON.stringify(EXTRA_CSS)}; document.head.append(s); return true; })()`);
      await sleep(300);
    }

    const gridHeight = await evaluate(cdp, `window.__bench.el.scrollHeight`);
    if (SHOT) {
      const { data } = await cdp.send('Page.captureScreenshot', { format: 'png' });
      await writeFile(SHOT, Buffer.from(data, 'base64'));
      console.log(`截图 ${SHOT}`);
    }
    const maxY = gridHeight - 960;
    const maxX = 24 * 120 - 1200;
    console.log(`注入 ${injected.channels} 频道 × ${injected.programmes / injected.channels} 节目（${injected.programmes} 条），首屏节目块 ${injected.cells} 个`);
    console.log(`网格 ${gridHeight}px 高 / 视口 1536×960 · 每场景 ${RUNS} 轮\n`);

    if (CHECK) {
      const results = await evaluate(cdp, PAGE_CHECK);
      let failed = 0;
      for (const r of results) {
        if (!r.pass) failed++;
        console.log(`  ${r.pass ? 'PASS' : 'FAIL'}  ${r.name}${r.extra ? `（${r.extra}）` : ''}`);
      }
      console.log(`\n交互冒烟 ${results.length - failed}/${results.length} 通过`);
      if (failed) process.exitCode = 1;
      return;
    }

    const scenarios = [
      { name: '空闲基线', axis: 'y', ms: 900, dist: 0 },
      { name: '常规纵向（200 行 / 5s ≈ 40 行/秒）', axis: 'y', ms: 5000, dist: maxY },
      { name: '极端纵向 fling（200 行 / 2.5s ≈ 80 行/秒）', axis: 'y', ms: 2500, dist: maxY },
      { name: '极端横向 fling（24h / 2.5s）', axis: 'x', ms: 2500, dist: maxX },
    ];

    const result = {};
    for (const s of scenarios) {
      const runs = [];
      for (let i = 0; i < RUNS; i++) {
        const before = await metrics(cdp);
        const raw = await evaluate(cdp, PAGE_RUN(s.axis, s.ms, s.dist));
        const after = await metrics(cdp);
        raw.cost = {
          script: r2((after.ScriptDuration - before.ScriptDuration) * 1000),
          layout: r2((after.LayoutDuration - before.LayoutDuration) * 1000),
          style: r2((after.RecalcStyleDuration - before.RecalcStyleDuration) * 1000),
          task: r2((after.TaskDuration - before.TaskDuration) * 1000),
          layouts: after.LayoutCount - before.LayoutCount,
          styles: after.RecalcStyleCount - before.RecalcStyleCount,
        };
        const summary = summarize(raw);
        summary.cost = raw.cost;
        runs.push(summary);
        await sleep(250);
      }
      result[s.name] = runs;
      const p50 = median(runs.map((r) => r.p50));
      const p95 = median(runs.map((r) => r.p95));
      const max = Math.max(...runs.map((r) => r.max));
      const long = runs.reduce((a, r) => a + r.long, 0);
      const lt = runs.flatMap((r) => r.longtasks);
      const added = Math.round(median(runs.map((r) => r.added)));
      const removed = Math.round(median(runs.map((r) => r.removed)));
      const cost = {
        script: Math.round(median(runs.map((r) => r.cost.script))),
        layout: Math.round(median(runs.map((r) => r.cost.layout))),
        style: Math.round(median(runs.map((r) => r.cost.style))),
        task: Math.round(median(runs.map((r) => r.cost.task))),
      };
      console.log(
        `- ${s.name}\n    p50 ${p50.toFixed(1)}ms · p95 ${p95.toFixed(1)}ms · max ${max.toFixed(1)}ms · 长帧 ${long} · 长任务 ${lt.length ? Lt(lt) : '0'}\n    DOM 增/删 ${added}/${removed} · 常驻节目块 ${runs[0].maxCells} · 行 ${runs[0].rows}\n    主线程 脚本 ${cost.script}ms / 样式 ${cost.style}ms / 布局 ${cost.layout}ms / 任务合计 ${cost.task}ms`,
      );
      const spikes = runs.flatMap((r) => r.spikes).sort((a, b) => b.d - a.d).slice(0, 5);
      if (spikes.length) console.log(`    长帧分布 ${spikes.map((x) => `${x.d}ms(块${x.cells}${x.delta >= 0 ? '+' : ''}${x.delta})`).join(' · ')}`);
    }

    if (TRACE) {
      const events = [];
      cdp.on('Tracing.dataCollected', (p) => events.push(...(p.value ?? [])));
      const finished = new Promise((r) => cdp.on('Tracing.tracingComplete', r));
      await cdp.send('Tracing.start', {
        categories: 'devtools.timeline,blink.user_timing',
        transferMode: 'ReportEvents',
      });
      await evaluate(cdp, PAGE_RUN('y', 2500, maxY));
      await cdp.send('Tracing.end');
      await finished;
      const agg = new Map();
      for (const e of events) {
        if (e.ph !== 'X' || !e.dur) continue;
        const cur = agg.get(e.name) ?? { ms: 0, count: 0, max: 0 };
        cur.ms += e.dur / 1000;
        cur.count++;
        cur.max = Math.max(cur.max, e.dur / 1000);
        agg.set(e.name, cur);
      }
      console.log('\nTracing Top 18（按累计耗时，含嵌套）');
      [...agg.entries()]
        .sort((a, b) => b[1].ms - a[1].ms)
        .slice(0, 18)
        .forEach(([name, v]) => console.log(`  ${v.ms.toFixed(0).padStart(5)}ms  次数 ${String(v.count).padStart(5)}  单次最长 ${v.max.toFixed(1)}ms  ${name}`));
      const longest = events
        .filter((e) => e.ph === 'X' && (e.dur ?? 0) > 12_000)
        .sort((a, b) => b.dur - a.dur)
        .slice(0, 8);
      if (longest.length) {
        console.log('  最长单事件：');
        for (const e of longest) {
          const detail = e.args?.data?.type ?? e.args?.data?.functionName ?? '';
          console.log(`    ${(e.dur / 1000).toFixed(1)}ms  ${e.name}${detail ? ` (${detail})` : ''}`);
        }
      }
    }

    if (PROFILE) {
      await cdp.send('Profiler.enable');
      await cdp.send('Profiler.start');
      await evaluate(cdp, PAGE_RUN('y', 2500, maxY));
      const { profile } = await cdp.send('Profiler.stop');
      const self = new Map();
      const total = profile.timeDeltas.reduce((a, b) => a + b, 0);
      const byId = new Map(profile.nodes.map((n) => [n.id, n]));
      profile.samples.forEach((id, i) => {
        const n = byId.get(id);
        if (!n) return;
        const name = `${n.callFrame.functionName || '(anonymous)'} @ ${n.callFrame.url.split('/').slice(-1)[0]}:${n.callFrame.lineNumber + 1}`;
        self.set(name, (self.get(name) ?? 0) + (profile.timeDeltas[i] ?? 0));
      });
      console.log(`\nCPU 自耗时 Top 15（总 ${(total / 1000).toFixed(0)}ms）`);
      [...self.entries()]
        .sort((a, b) => b[1] - a[1])
        .slice(0, 15)
        .forEach(([name, us]) => console.log(`  ${(us / 1000).toFixed(1)}ms  ${name}`));
    }

    console.log(`\nJSON ${JSON.stringify(result)}`);
  } finally {
    try { cdp?.close(); } catch {}
    edge.kill();
    vite.kill();
    await sleep(300);
    await rm(tmp, { recursive: true, force: true }).catch(() => {});
    if (viteLog.includes('error')) console.error(viteLog.slice(-2000));
  }
}

function Lt(list) {
  return `${list.length} 次（最长 ${Math.max(...list)}ms，合计 ${list.reduce((a, b) => a + b, 0)}ms）`;
}

main().catch((error) => {
  console.error(`[FAIL] ${error.message}`);
  process.exit(1);
});
