/**
 * 静态契约探针共用底座：按仓库根读源码 + 收集断言 + 统一 PASS/FAIL 汇总与退出码。
 *
 * 供 probe-windows-contract.mjs / probe-pet.mjs 复用；各脚本只保留自己的断言和列宽。
 */
import { readFileSync, existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, resolve } from 'node:path';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');

export function createStaticProbe(nameWidth) {
  const read = (rel) => readFileSync(resolve(root, rel), 'utf8');
  const has = (rel) => existsSync(resolve(root, rel));
  const checks = [];
  const check = (name, ok, detail) => checks.push({ name, ok: Boolean(ok), detail });

  function finish() {
    let failed = 0;
    for (const { name, ok, detail } of checks) {
      console.log(`[${ok ? 'PASS' : 'FAIL'}] ${name.padEnd(nameWidth)} ${detail}`);
      if (!ok) failed++;
    }
    console.log(`\n${checks.length - failed} passed / ${failed} failed`);
    if (failed) process.exit(1);
  }

  return { root, read, has, checks, check, finish };
}