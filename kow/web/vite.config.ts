import { defineConfig } from 'vitest/config'
import react from '@vitejs/plugin-react'

// base "./" keeps asset URLs relative so dist/ works under any path (embedded in moss or in a
// static container). The router is a hash router for the same reason.
// Dev only: KOW_API_TARGET=http://127.0.0.1:8080 forwards API calls to a running moss, so the
// page and the API share an origin as they do in production (D2).
const target = process.env.KOW_API_TARGET

export default defineConfig({
  base: './',
  plugins: [react()],
  server: {
    // tokens/kow.css lives one level above web/
    fs: { allow: ['..'] },
    proxy: target
      ? { '/api': target, '/healthz': target, '/images': target }
      : undefined,
  },
  test: {
    environment: 'jsdom',
    setupFiles: ['./src/test-setup.ts'],
    globals: false,
  },
})
