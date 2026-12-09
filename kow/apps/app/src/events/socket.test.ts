import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { BACKOFF_MS, type WebSocketLike } from '../lounge/socket'
import type { EventFrame } from './frames'
import { EventSocket } from './socket'

class Fake implements WebSocketLike {
  readyState = 0
  onopen: WebSocketLike['onopen'] = null
  onmessage: WebSocketLike['onmessage'] = null
  onclose: WebSocketLike['onclose'] = null
  onerror: WebSocketLike['onerror'] = null
  closed = false
  send() { throw new Error('the client sends nothing') }
  close() { this.closed = true }
  recv(frame: unknown) { this.onmessage?.({ data: JSON.stringify(frame) }) }
  drop() { this.onclose?.() }
}

let socks: Fake[]
let log: string[]
let frames: EventFrame[]
let sock: EventSocket
const last = () => socks[socks.length - 1]!

beforeEach(() => {
  vi.useFakeTimers()
  socks = []
  log = []
  frames = []
  sock = new EventSocket({
    url: 'ws://x/api/v1/events',
    onConnecting: () => log.push('connecting'),
    onFrame: (f) => frames.push(f),
    onLive: (live) => log.push(live ? 'live' : 'down'),
    onUnauthenticated: () => log.push('unauthenticated'),
    createSocket: () => {
      const f = new Fake()
      socks.push(f)
      return f
    },
  })
})

afterEach(() => {
  sock.stop()
  vi.useRealTimers()
})

test('live from the first reset until the socket closes; frames are passed on', () => {
  sock.connect()
  expect(log).toEqual(['connecting'])
  last().recv({ t: 'reset', reason: 'connected' })
  last().recv({ t: 'change', kind: 'grab', ids: ['g1'] })
  last().recv({ t: 'nonsense' })
  expect(frames).toEqual([{ t: 'reset', reason: 'connected' }, { t: 'change', kind: 'grab', ids: ['g1'] }])
  last().drop()
  expect(log).toEqual(['connecting', 'live', 'down'])
})

test('reconnects with backoff, and a reset starts the backoff again', () => {
  sock.connect()
  for (const wait of BACKOFF_MS.slice(0, 3)) {
    last().drop()
    vi.advanceTimersByTime(wait - 1)
    const before = socks.length
    vi.advanceTimersByTime(1)
    expect(socks.length).toBe(before + 1)
  }
  last().recv({ t: 'reset', reason: 'connected' })
  last().drop()
  vi.advanceTimersByTime(BACKOFF_MS[0]!)
  expect(socks).toHaveLength(5)
  expect(log.filter((l) => l === 'connecting')).toHaveLength(5)
})

test('the backoff stops growing at its last step', () => {
  sock.connect()
  for (let i = 0; i < BACKOFF_MS.length + 3; i += 1) {
    last().drop()
    vi.advanceTimersByTime(BACKOFF_MS[BACKOFF_MS.length - 1]!)
  }
  expect(socks).toHaveLength(BACKOFF_MS.length + 4)
})

test('unauthenticated closes the socket for good', () => {
  sock.connect()
  last().recv({ t: 'reset', reason: 'connected' })
  last().recv({ t: 'error', code: 'unauthenticated' })
  expect(last().closed).toBe(true)
  expect(log).toEqual(['connecting', 'live', 'down', 'unauthenticated'])
  last().drop()
  vi.advanceTimersByTime(60_000)
  expect(socks).toHaveLength(1)
})

test('stop closes the socket and cancels a pending reconnect', () => {
  sock.connect()
  last().drop()
  sock.stop()
  vi.advanceTimersByTime(60_000)
  expect(socks).toHaveLength(1)
  sock.connect()
  expect(socks).toHaveLength(1)
})

test('a frame from a socket that was replaced is ignored', () => {
  sock.connect()
  const old = last()
  old.drop()
  vi.advanceTimersByTime(BACKOFF_MS[0]!)
  old.recv({ t: 'change', kind: 'job', ids: ['1'] })
  old.drop()
  expect(frames).toEqual([])
  expect(socks).toHaveLength(2)
})
