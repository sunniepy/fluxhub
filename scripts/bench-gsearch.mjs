#!/usr/bin/env node
/**
 * 全局搜索（顶栏 Ctrl+K）大数据量基准：10000 条播放列表 + 19000 条节目单条目。
 *
 * 目的：R32 把「我的播放列表」与节目单并入全局索引后，顶栏每按一个键都要走一遍
 * 「拼接索引数组 → 统计各分类条数 → searchGlobal」。本基准把这三步分开计时，
 * 并用一份**冻结的旧实现**（WeakMap 取小写标题 + 每次按键重建数组）做对照，
 * 让「按键路径收敛」（R34）的收益可复现，而不是只靠感觉。
 *
 * 只测纯模型计算，不含 DOM 渲染与高亮。
 *
 * 用法：
 *   node scripts/bench-gsearch.mjs            # 默认 10000 播放列表 + 19000 节目单、7 轮
 *   node scripts/bench-gsearch.mjs --pl 20000 --epg 30000 --runs 10
 */
import { performance } from 'node:perf_hooks';
import { bundleTsModule } from './probe/bundle.mjs';

function argValue(name, fallback) {
  const i = process.argv.indexOf(name);
  if (i >= 0 && process.argv[i + 1]) return Number(process.argv[i + 1]);
  return fallback;
}
const plCount = argValue('--pl', 0) || 10000;
const epgCount = argValue('--epg', 0) || 19000;
const runs = Math.max(3, argValue('--runs', 7));

const { load, cleanup } = bundleTsModule(
  'fluxhub-bench-gsearch-',
  (src) => `export * from '${src}/lib/stores/globalSearchModel';\n`,
);
const { searchGlobal, KIND_ORDER } = load();

/** 播放列表条目：标题/分组/地址三段的检索串（与 globalSearch.ts 同口径）。 */
function playlistEntries(n) {
  const out = [];
  for (let i = 0; i < n; i++) {
    const group = `分组 ${String((i % 24) + 1).padStart(2, '0')}`;
    const title = i % 3 === 0 ? `CCTV-${i % 17} 综合 ${i}` : i % 3 === 1 ? `卫视 ${group} 剧场 ${i}` : `本地 ${group} 频道 ${i}`;
    const url = `http://bench.example/${i}.m3u8`;
    out.push({
      key: `pl:${i}`,
      kind: 'playlist',
      title,
      titleLower: title.toLowerCase(),
      subtitle: `${group} · ${url}`,
      search: `${title} ${group} ${url}`.toLowerCase(),
      action: { type: 'playlist', query: title },
    });
  }
  return out;
}

/** 节目单条目：频道名 + 节目名 + 频道 id + 时间串（与 epgSearchEntries 同口径）。 */
function epgEntries(n) {
  const out = [];
  const channelCount = 220;
  for (let i = 0; i < n; i++) {
    const channelId = `ch${(i % channelCount) + 1}`;
    const chName = `CCTV-${(i % channelCount) + 1} 频道`;
    const title = `节目 ${i % 900} 档 ${i}`;
    out.push({
      key: `epg:${i}`,
      kind: 'epg',
      title,
      titleLower: title.toLowerCase(),
      subtitle: `${chName} · 08:00–08:30`,
      search: `${title} ${chName} ${channelId}`.toLowerCase(),
      action: { type: 'epg', channelId, startMs: i },
    });
  }
  return out;
}

function scopeCounts(entries) {
  const counts = new Map();
  for (const e of entries) counts.set(e.kind, (counts.get(e.kind) ?? 0) + 1);
  return KIND_ORDER.map((kind) => [kind, counts.get(kind) ?? 0]);
}

/**
 * 冻结的旧实现（R34 之前的 `searchGlobal`）：每个条目先取小写标题（WeakMap 现取现算），
 * 再在同一个循环里做「检索串命中 + 标题计分」。只用于对照计时，不参与生产。
 */
const legacyTitleCache = new WeakMap();
function legacySearchGlobal(entries, rawQuery, limitPerKind = 8) {
  const terms = rawQuery.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (terms.length === 0) return { groups: [], total: 0, shown: 0, terms };
  const buckets = new Map();
  const phrase = terms.join(' ');
  for (let i = 0; i < entries.length; i++) {
    const entry = entries[i];
    const hay = entry.search;
    let matched = true;
    let score = 0;
    let title = legacyTitleCache.get(entry);
    if (title === undefined) {
      title = entry.title.toLowerCase();
      legacyTitleCache.set(entry, title);
    }
    for (const term of terms) {
      if (!hay.includes(term)) {
        matched = false;
        break;
      }
      if (title === term || title.startsWith(term)) score += 0;
      else if (title.includes(term)) score += 1;
      else score += 3;
    }
    if (!matched) continue;
    if (title === phrase) score -= 2;
    const list = buckets.get(entry.kind);
    const item = { entry, score, order: i };
    if (list) list.push(item);
    else buckets.set(entry.kind, [item]);
  }
  let total = 0;
  let shown = 0;
  for (const list of buckets.values()) {
    list.sort((a, b) => a.score - b.score || a.order - b.order);
    total += list.length;
    shown += Math.min(list.length, limitPerKind);
  }
  return { groups: buckets.size, total, shown, terms };
}

function timeIt(fn) {
  fn();
  const samples = [];
  for (let i = 0; i < runs; i++) {
    const t0 = performance.now();
    fn();
    samples.push(performance.now() - t0);
  }
  samples.sort((a, b) => a - b);
  return { min: samples[0], median: samples[Math.floor(samples.length / 2)], max: samples[samples.length - 1] };
}

const fmt = (t) => `median ${t.median.toFixed(3)}ms (min ${t.min.toFixed(3)} / max ${t.max.toFixed(3)})`;
const perKey = (t, keys) => ({ min: t.min / keys, median: t.median / keys, max: t.max / keys });

const base = playlistEntries(plCount);
const extra = epgEntries(epgCount);
const all = [...base, ...extra];

// 模拟连打：每多输入一个字符都重算一遍，覆盖 1/2/3 词（空格分词）三条路径。
const queries = ['c', 'cc', 'cct', 'cctv', 'cctv ', 'cctv 6', 'cctv 6 ', 'cctv 6 综', 'cctv 6 综合'];

console.log(`全局搜索模型基准：${plCount} 播放列表 + ${epgCount} 节目单 = ${all.length} 条，${runs} 轮/场景`);

const rebuild = timeIt(() => {
  const arr = [...base, ...extra];
  if (arr.length !== all.length) throw new Error('len');
});
const stats = timeIt(() => scopeCounts(all));
const searchNew = timeIt(() => {
  for (const q of queries) searchGlobal(all, q, 8);
});
const searchLegacy = timeIt(() => {
  for (const q of queries) legacySearchGlobal(all, q, 8);
});

console.log(`  按键重建索引数组：${fmt(rebuild)}`);
console.log(`  分类条数统计（每次按键）：${fmt(stats)}`);
console.log(`  检索（每次按键）：新版 ${fmt(perKey(searchNew, queries.length))} / 旧版 ${fmt(perKey(searchLegacy, queries.length))}`);

// 旧路径：每次按键都重建数组 + 统计 + legacy 检索；新路径：索引与统计按引用复用，只跑检索。
const oldPath = timeIt(() => {
  for (const q of queries) {
    const arr = [...base, ...extra];
    scopeCounts(arr);
    legacySearchGlobal(arr, q, 8);
  }
});
const newPath = timeIt(() => {
  for (const q of queries) searchGlobal(all, q, 8);
});
const oldPer = perKey(oldPath, queries.length);
const newPer = perKey(newPath, queries.length);
console.log(`  旧路径（重建 + 统计 + 旧检索）：${fmt(oldPer)}`);
console.log(`  新路径（复用索引 + 新检索）：${fmt(newPer)}`);
console.log(`  每个按键省下：${(oldPer.median - newPer.median).toFixed(3)}ms（${((1 - newPer.median / oldPer.median) * 100).toFixed(0)}%）`);

// 单查询复核：高频命中的词最容易暴露「省掉提前量反而变慢」。
for (const q of ['cctv', 'cctv 6', '综合']) {
  const now = timeIt(() => searchGlobal(all, q, 8), 11);
  const before = timeIt(() => legacySearchGlobal(all, q, 8), 11);
  console.log(`  查询 "${q}"：旧 ${before.median.toFixed(3)}ms → 新 ${now.median.toFixed(3)}ms`);
}
cleanup();
