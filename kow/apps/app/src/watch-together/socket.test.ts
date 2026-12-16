import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { Clock } from './clock'
import { helloFrame, type ServerMsg } from './protocol'
import { WatchTogetherSocket, type WebSocketLike } from './socket'
import { expectWire } from './testing'

class Fake implements WebSocketLike {
  readyState = 0
  onopen: WebSocketLike['onopen'] = null
  onmessage: WebSocketLike['onmessage'] = null
  onclose: WebSocketLike['onclose'] = null
  onerror: WebSocketLike['onerror'] = null
  sent: Record<string, unknown>[] = []
  closed = false
  send(d: string) {
    const frame = JSON.parse(d)
    expectWire(frame)
    this.sent.push(frame)
  }
  close() {
    this.closed = true
  }
  open() {
    this.readyState = 1
    this.onopen?.()
  }
  drop() {
    this.readyState = 3
    this.onclose?.()
  }
  recv(o: unknown) {
    this.onmessage?.({ data: JSON.stringify(o) })
  }
}

const room = {
  rev: 1, name: 'r', item_id: 1, file_id: 1, phase: 'paused', position_ms: 0, anchor: 0,
  settings: {}, host: 1, waiting_on: [], queue: [], requests: [], suggested: [],
}

let socks: Fake[]
const at = (i: number): Fake => {
  const f = socks[i]
  if (!f) throw new Error('no socket ' + i)
  return f
}
let msgs: ServerMsg[]
let clock: Clock
let sock: WatchTogetherSocket

beforeEach(() => {
  vi.useFakeTimers()
  socks = []
  msgs = []
  clock = new Clock(() => 1000)
  sock = new WatchTogetherSocket({
    url: 'ws://x',
    clock,
    hello: () => helloFrame('d', 'hlsjs'),
    onMessage: (m) => msgs.push(m),
    createSocket: () => {
      const f = new Fake()
      socks.push(f)
      return f
    },
  })
})
afterEach(() => vi.useRealTimers())

describe('WatchTogetherSocket', () => {

  it('resets backoff after a welcome and resets the clock on reconnect', () => {
    sock.connect()
    at(0).open()
    for (let i = 0; i < 5; i++) at(0).recv({ t: 'pong', c0: 0, s1: 0, s2: 0 })
    expect(clock.ready).toBe(true)
    at(0).drop()
    vi.advanceTimersByTime(500)
    at(1).drop()
    vi.advanceTimersByTime(1000)
    at(2).open()
    expect(clock.ready).toBe(false)
    expect(at(2).sent.map((m) => m.t)).toEqual(['hello', 'ping'])
    at(2).recv({ t: 'welcome', member_id: 1, server_now: 1, room })
    at(2).drop()
    vi.advanceTimersByTime(500)
    expect(socks.length).toBe(4)
  })

  it('close stops reconnecting and pings', () => {
    sock.connect()
    at(0).open()
    sock.close()
    expect(at(0).closed).toBe(true)
    const n = at(0).sent.length
    vi.advanceTimersByTime(60_000)
    expect(at(0).sent.length).toBe(n)
    expect(socks.length).toBe(1)

    sock = new WatchTogetherSocket({ url: 'x', clock, hello: () => ({ t: 'leave' }), onMessage: () => {}, createSocket: () => (socks[socks.length] = new Fake()) })
    sock.connect()
    at(1).drop()
    sock.close()
    vi.advanceTimersByTime(60_000)
    expect(socks.length).toBe(2)
  })
})
