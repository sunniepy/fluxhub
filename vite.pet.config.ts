import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { viteSingleFile } from 'vite-plugin-singlefile';

export default defineConfig({
  root: 'src/pet',
  plugins: [svelte(), viteSingleFile()],
  build: { target: 'es2022', outDir: '../../pet-shell/dist', emptyOutDir: true },
});
