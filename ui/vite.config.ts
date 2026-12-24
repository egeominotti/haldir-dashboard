import { svelte } from '@sveltejs/vite-plugin-svelte';
import { defineConfig } from 'vite';

export default defineConfig({
  plugins: [svelte()],
  build: { target: 'es2023', assetsInlineLimit: 0, modulePreload: { polyfill: false } },
  // `pnpm dev` talks to a dashboard already running on the default port.
  server: { proxy: { '/api': { target: 'http://127.0.0.1:7420', changeOrigin: true, headers: { origin: 'http://127.0.0.1:7420' } } } },
});
