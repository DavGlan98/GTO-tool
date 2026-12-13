import { svelte } from '@sveltejs/vite-plugin-svelte'
import { defineConfig } from 'vite'

export default defineConfig({
  plugins: [svelte()],
  // Relative paths, so the built app works from any folder or GitHub Pages.
  base: './',
  worker: { format: 'es' },
})
