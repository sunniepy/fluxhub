/**
 * 探针共用：用仓库内 esbuild 把指定 TS 入口打成临时 CJS 包供 Node require。
 *
 * 调用方只提供 entry.ts 内容生成函数（拿到 POSIX 化的 src 路径），
 * 统一负责临时目录、离线 esbuild、createRequire 与清理。
 */
import { execFileSync } from 'node:child_process';
import { createRequire } from 'node:module';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');

export function bundleTsModule(prefix, buildEntry) {
  // esbuild 把 Windows 反斜杠当转义符：import 说明符统一用 POSIX 斜杠。
  const srcImport = path.join(root, 'src').replaceAll('\\', '/');
  const work = mkdtempSync(path.join(tmpdir(), prefix));
  const entry = path.join(work, 'entry.ts');
  writeFileSync(entry, buildEntry(srcImport));
  const bundle = path.join(work, 'bundle.cjs');
  // Windows 上 .cmd 不能直接给 execFileSync（EINVAL）；走 esbuild 包自带 JS 入口，三平台同一条命令。
  const esbuild = path.join(root, 'node_modules', 'esbuild', 'bin', 'esbuild');
  execFileSync(
    process.execPath,
    [esbuild, entry, '--bundle', '--format=cjs', '--platform=node', `--outfile=${bundle}`, '--log-level=error'],
    { stdio: 'inherit' },
  );
  // load 延迟到调用方准备好全局替身（window/localStorage 等）之后再 require。
  let loaded = null;
  const load = () => (loaded ??= createRequire(import.meta.url)(bundle));
  const cleanup = () => rmSync(work, { recursive: true, force: true });
  return { load, cleanup };
}