#!/usr/bin/env node
/**
 * P0-7 语音键手势抓包核对：解析 boot.log 里的 `[remote-keys] voice_gesture` 行，
 * 汇总真机按压的按住时长 / 是否自动重复 / LWin→H 延迟，核对 hold/tap 阈值。
 *
 * 钩子每次松开语音键会写一行（见 windows-shell/src/remote_keys.rs）：
 *   [remote-keys] voice_gesture mode=hold heldMs=812 repeats=0 lwinToHMs=3
 *
 * 用法：node scripts/voice-gesture-report.mjs [boot.log 路径] [--threshold=150]
 * 默认路径：%LOCALAPPDATA%/FluxHub/boot.log（Windows）。
 */
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';

const args = process.argv.slice(2);
const thresholdArg = args.find((a) => a.startsWith('--threshold='));
const HOLD_MIN_MS = thresholdArg ? Number(thresholdArg.split('=')[1]) : 150;
const fileArg = args.find((a) => !a.startsWith('--'));
const logPath =
  fileArg ||
  (process.env.LOCALAPPDATA ? path.join(process.env.LOCALAPPDATA, 'FluxHub', 'boot.log') : '');

const RE = /\[remote-keys\] voice_gesture mode=(hold|tap) heldMs=(\d+) repeats=(\d+) lwinToHMs=(\d+)/;

function parseGestures(text) {
  const rows = [];
  for (const line of text.split(/\r?\n/)) {
    const m = RE.exec(line);
    if (!m) continue;
    rows.push({
      mode: m[1],
      heldMs: Number(m[2]),
      repeats: Number(m[3]),
      lwinToHMs: Number(m[4]),
    });
  }
  return rows;
}

function stats(nums) {
  if (!nums.length) return null;
  const s = [...nums].sort((a, b) => a - b);
  const q = (p) => s[Math.min(s.length - 1, Math.floor((s.length - 1) * p))];
  return { min: s[0], median: q(0.5), p90: q(0.9), max: s[s.length - 1] };
}

function report(rows) {
  if (!rows.length) {
    console.log('未找到 voice_gesture 记录：先在 FluxHub 前台按几次遥控器语音键（短按 + 按住各 5 次）再重跑。');
    return 1;
  }
  const holds = rows.filter((r) => r.mode === 'hold');
  const taps = rows.filter((r) => r.mode === 'tap');
  const fmt = (st) => (st ? `min=${st.min}ms median=${st.median}ms p90=${st.p90}ms max=${st.max}ms` : '（无）');
  console.log(`共 ${rows.length} 次语音键手势（阈值 VOICE_HOLD_MIN_MS=${HOLD_MIN_MS}ms）：`);
  console.log(`  hold${holds.length} 次：${fmt(stats(holds.map((r) => r.heldMs)))}`);
  console.log(`  tap ${taps.length} 次：${fmt(stats(taps.map((r) => r.heldMs)))}`);
  const repeats = rows.map((r) => r.repeats);
  const withRepeats = repeats.filter((n) => n > 0).length;
  console.log(
    `  H 自动重复：${withRepeats}/${rows.length} 次出现 repeats>0（max=${Math.max(...repeats)}）` +
      (withRepeats === 0 ? ' → 固件按住时也不发 H 重复（看 heldMs 是否随按住变长）' : ''),
  );
  const lat = stats(rows.map((r) => r.lwinToHMs));
  console.log(`  LWin down → H down 延迟：min=${lat.min}ms max=${lat.max}ms（需 < WIN_TAP_GRACE_MS=140ms）`);

  let verdict = 0;
  if (taps.length && holds.length) {
    const tapMax = Math.max(...taps.map((r) => r.heldMs));
    const holdMin = Math.min(...holds.map((r) => r.heldMs));
    const gap = holdMin - tapMax;
    console.log(`  分离度：tap 最大 ${tapMax}ms → hold 最小 ${holdMin}ms（间隔 ${gap}ms）`);
    if (gap >= 50) {
      console.log('  结论：阈值 150ms 可用（两类样本间隔 ≥50ms）。');
    } else {
      console.log(`  结论：两类样本贴得太近，建议把阈值调到 ${Math.round((tapMax + holdMin) / 2)}ms 后复测。`);
      verdict = 1;
    }
  } else if (holds.length === 0 && taps.length > 0) {
    console.log(
      '  结论：全部落进 tap —— 固件不报「按住时长」时属预期，按住说话由 tap 的 VAD 自动收尾兜底，无需调阈值。',
    );
  } else if (taps.length === 0 && holds.length > 0) {
    console.log('  结论：全部落进 hold —— 真机轻点也 ≥ 阈值，若想要 tap 自动收尾需下调阈值并复测。');
  }
  if (lat.max >= 140) {
    console.log('  注意：LWin→H 延迟逼近/超过 140ms 宽限窗口，需按 P0-4 调大 WIN_TAP_GRACE_MS。');
    verdict = 1;
  }
  return verdict;
}

if (!logPath || !existsSync(logPath)) {
  console.log(`找不到 boot.log：${logPath || '（未设置 LOCALAPPDATA，请显式传路径）'}`);
  process.exit(1);
}
process.exit(report(parseGestures(readFileSync(logPath, 'utf8'))));
