// Lounge Rooms browser suite. Run it with `npm run e2e` (see README.md, "Browser tests").
import { existsSync } from 'node:fs'
import { chromium, defineConfig } from '@playwright/test'

// Bundled Chromium when it is installed, else the system Chrome. E2E_CHROMIUM_CHANNEL forces a channel.
const channel = process.env.E2E_CHROMIUM_CHANNEL ?? (existsSync(chromium.executablePath()) ? undefined : 'chrome')

export default defineConfig({
  testDir: './e2e',
  testMatch: '**/*.spec.ts',
  outputDir: './e2e/.state/test-results',
  globalSetup: './e2e/global-setup.ts',
  globalTeardown: './e2e/global-teardown.ts',
  // Two browsers in one room measure sync: one test at a time keeps the machine quiet.
  workers: 1,
  fullyParallel: false,
  retries: 0,
  timeout: 150_000,
  expect: { timeout: 15_000 },
  reporter: [['list']],
  use: { trace: 'retain-on-failure', screenshot: 'only-on-failure' },
  projects: [
    { name: 'chromium', use: { browserName: 'chromium', channel } },
    { name: 'firefox', use: { browserName: 'firefox' }, testMatch: /(sync|control)\.spec\.ts/ },
  ],
})
