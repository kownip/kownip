import { defineConfig } from 'vitest/config'

export default defineConfig({
  test: {
    environment: 'jsdom',
    setupFiles: ['./src/test-setup.ts', './src/test-dialog.ts', './src/test-settle.ts'],
    globals: false,
  },
})
