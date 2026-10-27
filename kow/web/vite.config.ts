import { defineConfig } from 'vitest/config'
import react from '@vitejs/plugin-react'

// base "./" keeps asset URLs relative so dist/ works under any path (embedded in moss or in a
// static container). The router is a hash router for the same reason.
export default defineConfig({
  base: './',
  plugins: [react()],
  server: {
    // tokens/kow.css lives one level above web/
    fs: { allow: ['..'] },
  },
  test: {
    environment: 'jsdom',
    setupFiles: ['./src/test-setup.ts'],
    globals: false,
  },
})
