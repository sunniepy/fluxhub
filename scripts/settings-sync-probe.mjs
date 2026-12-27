#!/usr/bin/env node
/**
 * L1 设置同步（`settingsSync`）的对账矩阵 —— node 侧回归，不需要 GUI/真机。
 *
 * 为什么需要它：这段逻辑是「两份数据谁新听谁的」，分支全在异步回调里，
 * `tsc` 一条都验不到；真机验一次也只能覆盖当时那条路径（库空/库新/ephemeral/
 * 命令缺失，四种组合要重启四次并手工清 localStorage）。所以把宿主桥换成假的，
 * 把四种组合一次跑完。
 *
 * 用法：`npm run probe:sync`（失败退出码非 0，可直接进 CI）
 */
import { bundleTsModule } from './probe/bundle.mjs';

/* ---- 1. 打包出可注入的模块（用仓库里的 esbuild，不联网） ---- */
const { load, cleanup } = bundleTsModule(
  'fluxhub-sync-',
  (srcImport) => [
    `export { initSettingsSync, __resetSettingsSync } from '${srcImport}/lib/stores/settingsSync';`,
    `export { bridge } from '${srcImport}/lib/bridge';`,
    `export { getSettings, setSettings } from '${srcImport}/lib/stores/settingsStore';`,
  ].join('\n'),
);

/* ---- 2. 最小 DOM/存储替身：必须在 require 之前就位 ---- */
const mem = new Map();
globalThis.window = {};
globalThis.localStorage = {
  getItem: (k) => (mem.has(k) ? mem.get(k) : null),
  setItem: (k, v) => mem.set(k, String(v)),
  removeItem: (k) => mem.delete(k),
  clear: () => mem.clear(),
};
globalThis.document = { documentElement: { dataset: {} } };

const { bridge, getSettings, setSettings, initSettingsSync, __resetSettingsSync } = load();

/* ---- 3. 假宿主桥 ---- */
let calls = [];
let reply = null;
bridge.sendCommand = async (name, args) => {
  calls.push({ name, args });
  if (name === 'settings_get') {
    if (reply instanceof Error) throw reply;
    return reply;
  }
  return { saved: true, storage: 'persistent' };
};

const wait = (ms) => new Promise((r) => setTimeout(r, ms));

let failed = 0;
function check(name, actual, expected) {
  const ok = JSON.stringify(actual) === JSON.stringify(expected);
  if (!ok) failed++;
  console.log(`${ok ? 'PASS' : 'FAIL'} ${name}: ${JSON.stringify(actual)}${ok ? '' : ` ≠ ${JSON.stringify(expected)}`}`);
}
const setCalls = () => calls.filter((c) => c.name === 'settings_set');

async function scenario(hostReply, before, asserts) {
  calls = [];
  __resetSettingsSync();
  await before();
  reply = hostReply;
  initSettingsSync();
  await wait(80);
  await asserts();
}

const persistent = (settings) => ({ settings, storage: 'persistent', path: '/tmp/fluxhub.db' });

/* ---- 4. 五种组合 ---- */
await scenario(persistent(null), async () => setSettings({ appearance: { theme: 'B', density: 'compact' } }), async () => {
  console.log('--- S1 库里为空 → 本地当种子写入');
  check('写了一次', setCalls().length, 1);
  check('种子是本地主题', setCalls()[0]?.args.settings.appearance.theme, 'B');
});

await scenario(
  persistent({ v: 1, rev: Date.now() + 60_000, appearance: { theme: 'C' }, reader: { theme: 'night' } }),
  async () => {},
  async () => {
    console.log('--- S2 库更新 → 采纳且不回写');
    check('主题采纳库里', getSettings().appearance.theme, 'C');
    check('阅读主题采纳库里', getSettings().reader.theme, 'night');
    check('DOM 已同步', globalThis.document.documentElement.dataset.theme, 'C');
    check('未反写', setCalls().length, 0);
  },
);

await scenario(
  { settings: { v: 1, rev: Date.now() + 999_999, appearance: { theme: 'A' } }, storage: 'ephemeral', path: null },
  async () => {},
  async () => {
    console.log('--- S3 ephemeral → 整体停用');
    check('没被降级值盖掉', getSettings().appearance.theme, 'C');
    check('未写库', setCalls().length, 0);
  },
);

await scenario(new Error('unsupported in browser preview: settings_get'), async () => {}, async () => {
  console.log('--- S4 命令缺失 → 停用且不刷错误');
  setSettings({ appearance: { density: 'compact' } });
  await wait(700);
  check('仍未写库', setCalls().length, 0);
  check('本地仍生效', getSettings().appearance.density, 'compact');
});

await scenario(persistent({ v: 1, rev: 1, appearance: { theme: 'A' } }), async () => {
  setSettings({ appearance: { theme: 'A' } });
}, async () => {
  console.log('--- S5 本地更新 → 推送');
  check('对账时先推一次', setCalls().length, 1);
  setSettings({ appearance: { theme: 'B' } });
  await wait(700);
  check('改设置后再推一次', setCalls().length, 2);
  check('推的是本地新值', setCalls().at(-1)?.args.settings.appearance.theme, 'B');
});

cleanup();
console.log(failed === 0 ? '\nALL PASS' : `\n${failed} FAILED`);
process.exit(failed === 0 ? 0 : 1);
