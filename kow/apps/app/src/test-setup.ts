import '@testing-library/jest-dom/vitest'
import { afterEach } from 'vitest'

// Reduced motion is an attribute on <html>, which outlives a test.
afterEach(() => { if (typeof document !== 'undefined') document.documentElement.removeAttribute('data-reduced-motion') })

// jsdom has no `HTMLImageElement.decode`; the title prefetch waits for it.
if (typeof HTMLImageElement !== 'undefined') HTMLImageElement.prototype.decode ??= () => Promise.resolve()

// jsdom's WebSocket dials a real address. A test that renders the whole app (and so the event stream) gets a socket that
// never opens; a test of a socket passes its own fake.
class SilentWebSocket {
  readyState = 0
  onopen = null
  onmessage = null
  onclose = null
  onerror = null
  send() {}
  close() { this.readyState = 3 }
}
globalThis.WebSocket = SilentWebSocket as unknown as typeof WebSocket
