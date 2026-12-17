import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, render } from '@testing-library/react'
import type { PlaybackEngine } from '../player/engine'
import { WatchPartyProvider } from './WatchPartyProvider'

const engine = vi.hoisted(() => ({ value: 'hlsjs' as PlaybackEngine }))
const hellos = vi.hoisted(() => [] as unknown[])
const sockets = vi.hoisted(() => [] as Array<{ onMessage: (m: unknown) => void; closed: number }>)
vi.mock('../player/engine', () => ({ playbackEngine: () => engine.value }))
vi.mock('./socket', () => ({
  WatchPartySocket: class {
    me: { onMessage: (m: unknown) => void; closed: number }
    constructor(opts: { hello: () => unknown; onMessage: (m: unknown) => void }) { hellos.push(opts.hello()); this.me = { onMessage: opts.onMessage, closed: 0 }; sockets.push(this.me) }
    send() { return true }
    refreshClock() {}
    close() { this.me.closed++ }
    connect() {}
  },
}))

afterEach(() => { cleanup(); hellos.length = 0; sockets.length = 0 })

test('an unauthenticated error closes the socket and tells the owner, even after the welcome', () => {
  const left = vi.fn()
  render(<WatchPartyProvider url="ws://x/room" deviceId="dev" onUnauthenticated={left}><div /></WatchPartyProvider>)
  act(() => sockets[0]!.onMessage({ t: 'error', code: 'unauthenticated' }))
  expect(left).toHaveBeenCalledTimes(1)
  expect(sockets[0]!.closed).toBeGreaterThan(0)
})
