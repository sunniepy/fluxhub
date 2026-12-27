import pkg from './package.json';
import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { viteSingleFile } from 'vite-plugin-singlefile';

export default defineConfig({
  root: 'src',
  plugins: [svelte(), viteSingleFile()],
  // 版本号唯一来源是仓库根 VERSION；package.json 由 scripts/sync-version.mjs 派生，
  // 这里注入进 bundle，浏览器预览/旧日志等回退路径就不再残留上一次的版本号。
  define: { __APP_VERSION__: JSON.stringify(pkg.version) },
  // emptyOutDir 必须为 false：outDir 里除了插件产出的 index.html，还有手写的
  // splash.html（include_str! 内嵌，s9_gate 守着）。开着它，任何人跑一次
  // `npm run build` 都会静默删掉启动屏，随后 cargo 构建报
  // `couldn't read assets/splash.html` —— 2026-12-10 就这样踩过一次。
  build: { target: 'es2022', outDir: '../src-tauri/assets', emptyOutDir: false },
});
