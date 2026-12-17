// Watch Together browser suite. Run it with `npm run e2e` (see README.md, "Browser tests").
import { existsSync } from 'node:fs'
import { chromium, defineConfig } from '@playwright/test'

// The system Chrome when it is installed: the bundled Chromium has no H.264 or HEVC, so moss cannot serve it the
// test movie (it answers "cannot_play"). Without Chrome, the bundled Chromium. E2E_CHROMIUM_CHANNEL forces a channel.
const CHROME_PATHS = ['/Applications/Google Chrome.app', '/opt/google/chrome/chrome', 'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe']
const channel = process.env.E2E_CHROMIUM_CHANNEL ?? (CHROME_PATHS.some((p) => existsSync(p)) || !existsSync(chromium.executablePath()) ? 'chrome' : undefined)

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
    // Safari's engine, for the phone layout's motion and scroll lock (phone-webkit.spec.ts). Install it with
    // `npx playwright install webkit`.
    { name: 'webkit', use: { browserName: 'webkit' }, testMatch: /phone-webkit\.spec\.ts/ },
    { name: 'firefox', use: { browserName: 'firefox' }, testMatch: /(sync|control)\.spec\.ts/ },
  ],
})
