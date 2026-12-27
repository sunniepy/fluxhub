# 探针脚本护栏 P0 清零说明

日期：2026-12-23｜性质：**仅开发脚本重构，未打包、未安装、未升版本**
目标：清零 `arch_guard.mjs src scripts` 的既有 P0（`scripts/playlist-probe.mjs` 上帝文件），不改变发布门禁行为。

## 变更
- `scripts/playlist-probe.mjs` 由 446 行/51 定义拆为 **28 行薄入口**：建 harness → 按显式数组顺序调用 5 个用例模块 → finish()。
- 新增 `scripts/probe/playlist-harness.mjs`：root 上溯两层、`srcImport` POSIX 化、esbuild bundle、`createRequire`、check/section/finish、异常清理。
- 新增 `scripts/probe/fixtures.mjs` 与 `scripts/probe/cases/{model-query,model-view,session,liveRecovery,recent-path}.mjs`：按被测对象切分，用例间零 import，仅共享 fixtures 与 harness 上下文。
- `MIN_CHECKS=137` 最小用例数保护：漏挂用例（如空数组或漏一个 7 条用例）输出明确 `FAILED（用例数不足…）` 并 exit 1，不再静默 `ALL PASS`。
- 入口 try/catch 后统一 `finish(boom)`：用例同步抛异常时也执行 `rmSync`、打栈、输出失败汇总并 exit 1。
- `package.json:11` 的 `probe:playlist` 与 `windows-shell/release.ps1:374-396` 的入口/失败 throw 未改；业务源码未改。

## 验证（质量官独立复验 ship）
- 正常路径：`node scripts/playlist-probe.mjs` exit 0；stdout/stderr 与拆分前 `.tmp-verify/baseline-stdout.txt` **逐字节一致**（154 行、137 PASS/0 FAIL/15 小节、末行 ALL PASS）。
- 失败路径：副本清空入口数组 → exit 1、用例数不足、ALL PASS 0 次；漏挂 recentPath（实跑 130<137）同样被拦；副本注入同步 throw → exit 1、有栈与失败汇总、`os.tmpdir()` 下 `fluxhub-playlist-*` 残留 0。
- `npm run probe:playlist` exit 0；`npm run check` exit 0（tsc + vite build）。
- 护栏：`arch_guard.mjs src scripts` **91/100 → 95/100**，P0 **1 → 0**，P1 0，P2 20（均为既有疑似死代码，无新增）；规模 45 文件/8052 行 → **52 文件/8112 行**。
- 质量官首轮指出的两个本轮 P1（漏挂静默全绿、`live-recovery.mjs` 被护栏 BUILT 正则跳过）与一个 P2（异常不清理）均已修复并独立复验关闭。
- 机检：`.tmp-verify/baseline-stdout.txt`、`.tmp-verify/after-stdout.txt`、`.tmp-verify/arch-guard-yan-probe2.txt`。

## 遗留与约定
- `MIN_CHECKS=137` 是硬编码基线：新增用例需同步上调；只防少跑，不防多跑。
- 护栏 BUILT 正则仍会跳过 `scripts/probe-windows-contract.mjs`（历史遗留，非本轮引入）。
- 本轮未运行 `release.ps1`（会产 MSI），仅静态核对入口与 throw 分支并实测两类失败 exit 1；发布门禁可捕获。
- 安装版 0.6.68 不含本脚本改动（脚本不在发布产物运行路径），下一次构建自动使用新门禁。
