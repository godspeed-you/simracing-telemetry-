import { defineConfig, devices } from '@playwright/test';

// SPEC-002 S03/S07/S08 browser tests. Each spec starts its own `simtel serve`
// on an ephemeral port against a SYNTHETIC store built in global setup.
// SIMTEL_BIN selects the binary (default: ../target/debug/simtel[.exe]).
export default defineConfig({
  testDir: 'tests/e2e',
  globalSetup: './tests/e2e/global-setup.ts',
  timeout: 60_000,
  expect: { timeout: 10_000 },
  fullyParallel: false,
  workers: process.env.CI ? 2 : 2,
  retries: 0,
  reporter: [['list'], ['json', { outputFile: 'test-results/results.json' }]],
  use: {
    trace: 'off',
    screenshot: 'off',
    video: 'off',
  },
  projects: [
    {
      name: 'chromium',
      use: { ...devices['Desktop Chrome'], viewport: { width: 1280, height: 800 } },
      testIgnore: /webkit\.spec\.ts/,
    },
    {
      name: 'webkit-smoke',
      use: { ...devices['Desktop Safari'], viewport: { width: 1280, height: 800 } },
      testMatch: /webkit\.spec\.ts/,
    },
  ],
});
