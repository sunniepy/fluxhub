#!/usr/bin/env node
/**
 * 离线神经语音（VITS fanchen-C 16kHz + sherpa-onnx）资源预检。
 *
 * 为什么需要它：`tools/pet-tts/` 约 150MB 的模型与运行时被 `.gitignore` 排除，
 * 新环境克隆仓库后直接构建不会报错，只会让播报悄悄回退系统 SAPI。
 * 本脚本在打包前硬校验：
 *   1. 源码目录 `tools/pet-tts/` 的 10 个文件存在且大小符合预期（含数字/日期规则 FST）；
 *   2. `windows-shell/tauri.conf.json` 的 resources 映射覆盖全部 10 个文件；
 *   3. 可选 `--installed <dir>` 校验安装目录 `tools/pet-tts/` 是否齐全。
 *
 * 用法：
 *   node scripts/verify-pet-tts-assets.mjs
 *   node scripts/verify-pet-tts-assets.mjs --installed "C:\Users\...\Programs\FluxHub"
 * 退出码：0 通过；1 有缺失/异常（并列出补齐方式）。
 */
import { existsSync, readFileSync, statSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');

// 最小字节阈值：防 0 字节/截断文件混过检查；不锁死精确 SHA，避免合理的小版本更新被误判。
const REQUIRED = [
  { name: 'sherpa-onnx-offline-tts.exe', min: 1_000_000 },
  { name: 'onnxruntime.dll', min: 5_000_000 },
  { name: 'onnxruntime_providers_shared.dll', min: 4_000 },
  { name: 'model.onnx', min: 80_000_000 },
  { name: 'lexicon.txt', min: 500_000 },
  { name: 'tokens.txt', min: 200 },
  { name: 'date.fst', min: 20_000 },
  { name: 'number.fst', min: 20_000 },
  { name: 'phone.fst', min: 20_000 },
  { name: 'new_heteronym.fst', min: 10_000 },
];

const failures = [];

function checkDir(label, dir) {
  if (!existsSync(dir)) {
    failures.push(`${label} 目录不存在：${dir}`);
    return;
  }
  for (const f of REQUIRED) {
    const path = join(dir, f.name);
    if (!existsSync(path)) {
      failures.push(`${label} 缺少 ${f.name}`);
      continue;
    }
    let size = 0;
    try {
      size = statSync(path).size;
    } catch (e) {
      failures.push(`${label} 无法读取 ${f.name}：${e.message}`);
      continue;
    }
    if (size < f.min) {
      failures.push(`${label} ${f.name} 过小（${size} < ${f.min}），疑似截断或下载不完整`);
      continue;
    }
    console.log(`[OK] ${label}/${f.name} ${size} bytes`);
  }
}

function checkTauriResources() {
  const confPath = join(ROOT, 'windows-shell', 'tauri.conf.json');
  if (!existsSync(confPath)) {
    failures.push(`找不到 ${confPath}`);
    return;
  }
  let conf;
  try {
    conf = JSON.parse(readFileSync(confPath, 'utf8'));
  } catch (e) {
    failures.push(`windows-shell/tauri.conf.json 解析失败：${e.message}`);
    return;
  }
  const resources = conf?.bundle?.resources ?? {};
  for (const f of REQUIRED) {
    const key = `../tools/pet-tts/${f.name}`;
    const target = resources[key];
    if (target !== `tools/pet-tts/${f.name}`) {
      failures.push(`windows-shell/tauri.conf.json resources 未正确映射 ${key} → tools/pet-tts/${f.name}`);
    }
  }
  if (!failures.some((m) => m.includes('tauri.conf.json resources'))) {
    console.log(`[OK] windows-shell/tauri.conf.json resources 覆盖全部 ${REQUIRED.length} 个离线语音资源`);
  }
}

const args = process.argv.slice(2);
let installedDir = null;
for (let i = 0; i < args.length; i++) {
  if (args[i] === '--installed') {
    installedDir = args[++i];
    if (!installedDir) {
      console.error('--installed 需要一个安装目录参数');
      process.exit(2);
    }
  } else if (args[i] === '--help' || args[i] === '-h') {
    console.log('用法：node scripts/verify-pet-tts-assets.mjs [--installed <FluxHub 安装目录>]');
    process.exit(0);
  }
}

checkDir('tools/pet-tts', join(ROOT, 'tools', 'pet-tts'));
checkTauriResources();
if (installedDir) {
  checkDir('installed/tools/pet-tts', join(resolve(installedDir), 'tools', 'pet-tts'));
}

if (failures.length > 0) {
  console.error('\n离线神经语音资源预检失败：');
  for (const line of failures) console.error(` - ${line}`);
  console.error('\n补齐方式（二选一）：');
  console.error('  1. 从已安装的 FluxHub 复制：%LOCALAPPDATA%\\Programs\\FluxHub\\tools\\pet-tts\\ 下的 10 个文件 → 仓库 tools\\pet-tts\\');
  console.error('  2. 重新下载 sherpa-onnx Windows 运行时 + vits-zh-hf-fanchen-C 模型与 4 个规则 FST，按上述文件名放置');
  console.error('说明：缺少资源不会阻止前端构建，但离线神经语音会回退系统 SAPI。');
  process.exit(1);
}
console.log('\n离线神经语音资源预检通过。');
