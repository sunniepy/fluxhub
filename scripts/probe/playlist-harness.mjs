/**
 * playlist 探针基础设施：同一份 esbuild bundle 实例 + check / section / finish。
 * 用例模块只拿 ctx（M / check / section），不互相 import，顺序由入口数组显式决定。
 */
import { bundleTsModule } from './bundle.mjs';

// 基线用例数（拆分前固定 137 条）。少跑一条都不许绿，见下方 finish()。
const MIN_CHECKS = 137;

export function createProbe() {
  /* 打包出可 require 的模块（用仓库里的 esbuild，不联网） */
  const { load, cleanup } = bundleTsModule(
    'fluxhub-playlist-',
    (srcImport) => [
      `export * from '${srcImport}/lib/stores/playlistModel';`,
      `export * from '${srcImport}/lib/stores/liveRecovery';`,
      `export * from '${srcImport}/lib/stores/lineHealth';`,
      `export { lastPlayed, setLastPlayed, clearLastPlayed, playlistSession, rememberPlaylist, clearPlaylistSession } from '${srcImport}/lib/stores/playlistSession';`,
    ].join('\n'),
  );
  const M = load();

  let failed = 0;
  let checks = 0;
  function check(name, actual, expected) {
    checks++;
    const ok = JSON.stringify(actual) === JSON.stringify(expected);
    if (!ok) failed++;
    console.log(
      `${ok ? 'PASS' : 'FAIL'} ${name}: ${JSON.stringify(actual)}${ok ? '' : ` ≠ ${JSON.stringify(expected)}`}`,
    );
  }
  function section(title) {
    console.log(`--- ${title}`);
  }
  // err 非空 = 有用例抛异常，入口捕获后交回这里收尾（照样清临时目录、照样给出汇总）。
  function finish(err) {
    cleanup();
    if (err) {
      console.error(err?.stack ?? err);
      console.log(`\n${failed + 1} FAILED（用例抛出异常，未跑完）`);
      process.exit(1);
    }
    // 入口数组是唯一用例清单：漏挂用例会静默少跑，必须挡住。
    if (checks < MIN_CHECKS) {
      console.log(`\n${failed + 1} FAILED（用例数不足：实跑 ${checks} 条 < 基线 ${MIN_CHECKS} 条）`);
      process.exit(1);
    }
    console.log(failed === 0 ? '\nALL PASS' : `\n${failed} FAILED`);
    process.exit(failed === 0 ? 0 : 1);
  }

  return { M, check, section, finish };
}
