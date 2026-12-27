#!/usr/bin/env node
// 版本号单一来源：仓库根 VERSION。
//
// 用法：
//   node scripts/sync-version.mjs          把所有派生清单写成 VERSION 的值
//   node scripts/sync-version.mjs --check  只校验，不写文件；有漂移则退出码 1
//
// 运行时版本不依赖这些清单：src-tauri / windows-shell / pet-shell 的 build.rs 直接读
// VERSION 注入 FLUXHUB_VERSION；qt6-shell 的 CMake 在配置时读 VERSION。
// 这里同步的是 Cargo / npm / Tauri 打包与市场兼容性检查需要的静态字段。
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const CHECK_ONLY = process.argv.includes('--check');
const SEMVER = /^\d+\.\d+\.\d+$/;

const versionFile = join(ROOT, 'VERSION');
if (!existsSync(versionFile)) {
  console.error('缺少版本单一来源文件 VERSION');
  process.exit(1);
}
const version = readFileSync(versionFile, 'utf8').trim();
if (!SEMVER.test(version)) {
  console.error(`VERSION 格式非法（应为 x.y.z）：${JSON.stringify(version)}`);
  process.exit(1);
}

function read(rel) {
  return readFileSync(join(ROOT, rel), 'utf8');
}

function escapeRegex(text) {
  return text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function replaceFirst(rel, text, regex, replacement) {
  if (!regex.test(text)) {
    throw new Error(`${rel}: 未找到需要同步的版本字段（${regex}）`);
  }
  return text.replace(regex, replacement);
}

function setJsonVersion(rel, text) {
  return replaceFirst(rel, text, /("version"\s*:\s*")[^"]*(")/, `$1${version}$2`);
}

function setPackageLockVersion(rel, text) {
  const rx = /("name"\s*:\s*"fluxhub-desktop",\s*"version"\s*:\s*")[^"]*(")/g;
  let count = 0;
  const out = text.replace(rx, (_m, a, b) => {
    count += 1;
    return `${a}${version}${b}`;
  });
  if (count === 0) {
    throw new Error(`${rel}: 未找到 fluxhub-desktop 的版本字段`);
  }
  return out;
}

function setCargoVersion(rel, text, section) {
  // 只改指定 section 内第一条 version = "..."，保留原文件的换行风格。
  const lines = text.split(/(?<=\n)/);
  let inSection = false;
  let replaced = false;
  for (let i = 0; i < lines.length; i += 1) {
    const raw = lines[i];
    const nl = raw.match(/\r?\n$/)?.[0] ?? '';
    const bare = nl ? raw.slice(0, -nl.length) : raw;
    if (/^\[.*\]\s*$/.test(bare)) {
      inSection = bare.trim() === section;
      continue;
    }
    if (inSection && !replaced && /^version\s*=\s*"[^"]*"/.test(bare)) {
      lines[i] = bare.replace(/^version\s*=\s*"[^"]*"/, `version = "${version}"`) + nl;
      replaced = true;
    }
  }
  if (!replaced) {
    throw new Error(`${rel}: 未在 ${section} 下找到 version = "..."`);
  }
  return lines.join('');
}

function setCargoLockVersion(rel, text, pkg) {
  const rx = new RegExp(
    `(^name = "${escapeRegex(pkg)}"\\r?\\nversion = ")[^"]*(")`,
    'm',
  );
  return replaceFirst(rel, text, rx, `$1${version}$2`);
}

const targets = [
  ['package.json', (t) => setJsonVersion('package.json', t)],
  ['package-lock.json', (t) => setPackageLockVersion('package-lock.json', t)],
  ['Cargo.toml', (t) => setCargoVersion('Cargo.toml', t, '[workspace.package]')],
  ['windows-shell/Cargo.toml', (t) => setCargoVersion('windows-shell/Cargo.toml', t, '[package]')],
  ['pet-shell/Cargo.toml', (t) => setCargoVersion('pet-shell/Cargo.toml', t, '[package]')],
  ['windows-shell/tauri.conf.json', (t) => setJsonVersion('windows-shell/tauri.conf.json', t)],
  ['pet-shell/tauri.conf.json', (t) => setJsonVersion('pet-shell/tauri.conf.json', t)],
  ['Cargo.lock', (t) => setCargoLockVersion('Cargo.lock', t, 'fluxhub')],
  [
    'windows-shell/Cargo.lock',
    (t) =>
      setCargoLockVersion(
        'windows-shell/Cargo.lock',
        setCargoLockVersion('windows-shell/Cargo.lock', t, 'fluxhub'),
        'fluxhub-windows',
      ),
  ],
  ['pet-shell/Cargo.lock', (t) => setCargoLockVersion('pet-shell/Cargo.lock', t, 'fluxhub-pet')],
];

// src-tauri 属于根 workspace，版本号继承 [workspace.package]，不再单独落一份。
if (!/^version\.workspace\s*=\s*true\s*$/m.test(read('src-tauri/Cargo.toml'))) {
  console.error('src-tauri/Cargo.toml 应使用 version.workspace = true，不再硬编码版本号');
  process.exit(1);
}

// qt6-shell 不落静态版本号：CMake 配置时直接读 VERSION 并注入 FLUXHUB_VERSION 宏。
// 这里守住它没有退回硬编码。
const qt6Checks = [
  ['qt6-shell/CMakeLists.txt', '../VERSION'],
  ['qt6-shell/src/main.cpp', 'QStringLiteral(FLUXHUB_VERSION)'],
];
for (const [rel, needle] of qt6Checks) {
  if (!read(rel).includes(needle)) {
    console.error(`${rel}: 未从 VERSION 注入版本（缺少 ${needle}）`);
    process.exit(1);
  }
}

const drift = [];
const updates = [];

for (const [rel, apply] of targets) {
  const before = read(rel);
  const after = apply(before);
  if (after !== before) {
    drift.push(rel);
    updates.push([rel, after]);
  }
}

if (CHECK_ONLY) {
  if (drift.length > 0) {
    console.error(`版本号与 VERSION (${version}) 不一致：${drift.join(', ')}`);
    console.error('运行 `node scripts/sync-version.mjs` 同步后重试。');
    process.exit(1);
  }
  console.log(`version check: all manifests match VERSION ${version}`);
} else {
  for (const [rel, content] of updates) {
    writeFileSync(join(ROOT, rel), content, 'utf8');
  }
  if (updates.length === 0) {
    console.log(`version sync: already at VERSION ${version}`);
  } else {
    console.log(`version sync: ${version} -> ${updates.map(([rel]) => rel).join(', ')}`);
  }
}