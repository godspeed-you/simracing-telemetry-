import { vitePreprocess } from '@sveltejs/vite-plugin-svelte';

export default {
  preprocess: vitePreprocess(),
  compilerOptions: {
    // Styles go to external CSS files (strict CSP: style-src 'self').
    css: 'external',
  },
};
