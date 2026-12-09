import '@testing-library/jest-dom/vitest'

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
