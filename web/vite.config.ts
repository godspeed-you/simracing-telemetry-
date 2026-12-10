import type { Plugin } from 'vite';
import { defineConfig } from 'vitest/config';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { createHash } from 'node:crypto';
import { readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

/** Deterministic build ID: hash of the frontend sources and lockfile. */
function sourceHash(): string {
  const h = createHash('sha256');
  const walk = (dir: string) => {
    for (const name of readdirSync(dir).sort()) {
      const p = join(dir, name);
      if (statSync(p).isDirectory()) walk(p);
      else {
        h.update(p.replace(/\\/g, '/'));
        h.update(readFileSync(p));
      }
    }
  };
  walk('src');
  for (const f of ['index.html', 'package-lock.json', 'vite.config.ts']) h.update(readFileSync(f));
  return h.digest('hex').slice(0, 16);
}

const BUILD_ID = sourceHash();

/** Writes dist/build-id.txt, read by crates/telemetry-server/build.rs. */
function buildId(): Plugin {
  return {
    name: 'simtel-build-id',
    generateBundle() {
      this.emitFile({ type: 'asset', fileName: 'build-id.txt', source: BUILD_ID + '\n' });
    },
  };
}

/**
 * Records which npm packages end up in the shipped bundle (their notices
 * must ship with the binary): web/bundled-packages.json, consumed by
 * scripts/licenses.mjs. Not part of dist (never served).
 */
function bundledPackages(): Plugin {
  return {
    name: 'simtel-bundled-packages',
    generateBundle(_opts, bundle) {
      const names = new Set<string>();
      for (const chunk of Object.values(bundle)) {
        if (chunk.type !== 'chunk') continue;
        for (const id of Object.keys(chunk.modules)) {
          const m = id.replace(/\\/g, '/').match(/node_modules\/((?:@[^/]+\/)?[^/]+)\//);
          if (m) names.add(m[1]!);
        }
      }
      writeFileSync('bundled-packages.json', JSON.stringify([...names].sort(), null, 2) + '\n');
    },
  };
}

export default defineConfig({
  plugins: [svelte(), buildId(), bundledPackages()],
  define: { __SIMTEL_BUILD_ID__: JSON.stringify(BUILD_ID) },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    sourcemap: false,
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
    target: 'es2022',
  },
  server: {
    // Development only: proxy the API to a locally running `simtel serve`.
    proxy: { '/api': { target: 'http://127.0.0.1:8080', ws: true, changeOrigin: true } },
  },
  test: {
    include: ['src/**/*.test.ts'],
    environment: 'node',
  },
});
