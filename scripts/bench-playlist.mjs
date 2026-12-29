#!/usr/bin/env node
/**
 * 播放列表纯模型大数据量基准（5000 / 10000 条）。
 *
 * 目的：给 `buildPlaylistView` 的导入后首屏、搜索、分组、收藏筛选提供可复现耗时基线，
 * 再决定是否需要输入防抖/虚拟滚动（避免无数据支撑的过度优化）。
 * 只测纯模型计算，不包含 DOM 渲染与字体布局。
 *
 * 用法：
 *   node scripts/bench-playlist.mjs            # 默认 5000 与 10000 条、每组 7 轮
 *   node scripts/bench-playlist.mjs --n 20000 --runs 10
 */
import { performance } from 'node:perf_hooks';
import { bundleTsModule } from './probe/bundle.mjs';

function argValue(name, fallback) {
  const i = process.argv.indexOf(name);
  if (i >= 0 && process.argv[i + 1]) return Number(process.argv[i + 1]);
  return fallback;
}
const sizes = [argValue('--n', 0) || 5000, argValue('--n2', 0) || 10000].filter((n, i, a) => n > 0 && a.indexOf(n) === i);
const runs = Math.max(3, argValue('--runs', 7));

const { load, cleanup } = bundleTsModule(
  'fluxhub-bench-playlist-',
  (src) => `export * from '${src}/lib/stores/playlistModel';\n`,
);
const M = load();

function fixture(n) {
  const groupCount = 24;
  const groups = Array.from({ length: groupCount }, (_, i) => ({
    name: `分组 ${String(i + 1).padStart(2, '0')}`,
    count: 0,
  }));
  const items = [];
  for (let i = 0; i < n; i++) {
    const gi = i % groupCount;
    const name = i % 3 === 0 ? `CCTV-${i % 17} 综合 ${i}` : i % 3 === 1 ? `卫视 ${gi + 1} 剧场 ${i}` : `本地 ${gi + 1} 频道 ${i}`;
    const item = {
      index: i,
      id: String(i),
      title: name,
      url: `http://bench.example/${gi}/${i}.m3u8`,
      group: groups[gi].name,
      logo: null,
    };
    groups[gi].count++;
    items.push(item);
  }
  return { items, groups };
}

function timeIt(fn) {
  // 预热一次，避免首次 JIT/GC 噪声。
  fn();
  const samples = [];
  for (let i = 0; i < runs; i++) {
    const t0 = performance.now();
    fn();
    samples.push(performance.now() - t0);
  }
  samples.sort((a, b) => a - b);
  return {
    min: samples[0],
    median: samples[Math.floor(samples.length / 2)],
    max: samples[samples.length - 1],
  };
}

function fmt(t) {
  return `median ${t.median.toFixed(2)}ms (min ${t.min.toFixed(2)} / max ${t.max.toFixed(2)})`;
}

console.log(`播放列表模型基准：${runs} 轮/场景（仅纯计算，不含 DOM）`);
for (const n of sizes) {
  const { items, groups } = fixture(n);
  const favorites = new Set(items.slice(0, Math.min(300, n)).map((it) => it.url));
  const scenarios = [
    {
      name: '首屏（无搜索/无分组/original）',
      run: () => M.buildPlaylistView(items, groups, null, '', 'original'),
      expect: n,
    },
    {
      name: '搜索（多词，跨组）',
      run: () => M.buildPlaylistView(items, groups, null, 'cctv 综合', 'name'),
      expect: null,
    },
    {
      name: '分组 + 搜索 + 排序',
      run: () => M.buildPlaylistView(items, groups, '分组 02', '卫视 剧场', 'name'),
      expect: null,
    },
    {
      name: '收藏筛选（300 条收藏）',
      run: () => M.buildPlaylistView(items, groups, null, '', 'original', favorites),
      expect: Math.min(300, n),
    },
    {
      name: '收藏 + 搜索 + 分组',
      run: () => M.buildPlaylistView(items, groups, '分组 01', 'cctv 综合', 'original', favorites),
      expect: null,
    },
  ];
  console.log(`\n== ${n} 条 / ${groups.length} 个分组 ==`);
  for (const s of scenarios) {
    const first = s.run();
    if (s.expect !== null && first.visible.length !== s.expect) {
      console.error(`[FAIL] ${s.name} 结果数 ${first.visible.length} ≠ 预期 ${s.expect}`);
      cleanup();
      process.exit(1);
    }
    const t = timeIt(s.run);
    console.log(`- ${s.name}: ${fmt(t)} · 命中 ${first.visible.length} 条`);
  }
}
cleanup();
