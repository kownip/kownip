import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { Clock } from './clock'
import { Driver, type DriverSocket } from './driver'
import { HLSJS_PLAY_DELAY, NATIVE_PLAY_DELAY } from './driverTiming'
import { PlayerController } from '../player/controller/PlayerController'
import type { ClientMsg, Member, Room } from './protocol'
import { registerTimelineOffset } from '../player/timelineOffset'
import { expectWire } from './testing'
import { setLoungePrefs } from './prefs'

class FakeVideo extends EventTarget {
  paused = true
  currentTime = 0
  duration = 600
  readyState = 4
  seeking = false
  muted = false
  volume = 1
  fixedRate = false // a player that ignores playbackRate (some TV browsers)
  private rateValue = 1
  get playbackRate() { return this.rateValue }
  set playbackRate(v: number) { if (!this.fixedRate) this.rateValue = v }
  error: { code: number; message: string } | null = null
  buffered = { length: 1, start: () => 0, end: () => 600 }
  playRejects: ('NotAllowedError' | 'ok')[] = []
  playCalls: number[] = []
  pause = vi.fn(() => { this.paused = true; this.dispatchEvent(new Event('pause')) })
  play = vi.fn((): Promise<void> => {
    this.playCalls.push(Date.now())
    if (this.playRejects.shift() === 'NotAllowedError') return Promise.reject(new DOMException('', 'NotAllowedError'))
    this.paused = false
    this.dispatchEvent(new Event('play'))
    this.dispatchEvent(new Event('playing'))
    return Promise.resolve()
  })
}

class FakeSocket implements DriverSocket {
  sent: ClientMsg[] = []
  refreshes = 0
  send(m: ClientMsg) { expectWire(m); this.sent.push(m); return true }
  refreshClock() { this.refreshes++ }
  of(t: string) { return this.sent.filter((m) => m.t === t) }
}

const settings = { name: 'r', control: 'everyone', stall_policy: 'pause_once', auto_next: false, access: 'open', max_members: 8, gate_timeout_ms: 1000 } as const
const room = (o: Partial<Room> = {}): Room => ({
  rev: 3, name: 'r', item_id: 1, file_id: 1, phase: 'paused', position_ms: 10_000, anchor: 0,
  settings: { ...settings }, host: 7, waiting_on: [], ...o,
})
const member = (o: Partial<Member> = {}): Member => ({ id: 1, user_id: 7, name: 'a', connected: true, watching: true, gate: 'normal', stalled: false, own_access: true, ...o })

let vid: FakeVideo, sock: FakeSocket, clock: Clock, driver: Driver, player: PlayerController | undefined
/** The player of this element, driven by the room. */
const inRoom = () => {
  player = new PlayerController({ startMs: 0, fetch: () => new Promise(() => {}), kindOf: async () => undefined, save: () => {}, notify: () => {} })
  player.start(vid as unknown as HTMLVideoElement)
  player.attachSync(driver)
  return player
}

const readyClock = () => {
  const c = new Clock(() => Date.now())
  for (let i = 0; i < 5; i++) c.sample(1000, 1010, 1010, 1020) // offset 0
  return c
}
const setup = (members: Member[] = [member()]) => {
  vid = new FakeVideo()
  sock = new FakeSocket()
  clock = readyClock()
  driver = new Driver(sock, clock)
  driver.warmUp = false // the warm-up has its own tests
  driver.attach(() => vid as unknown as HTMLVideoElement)
  driver.handle({ t: 'members', members })
}
const welcome = (r: Room) => driver.handle({ t: 'welcome', member_id: 1, server_now: Date.now(), room: r })
const state = (r: Room) => driver.handle({ t: 'state', room: r })

beforeEach(() => {
  localStorage.clear()
  vi.useFakeTimers()
  vi.setSystemTime(1_000_000)
  vi.stubGlobal('requestAnimationFrame', (cb: () => void) => setTimeout(cb, 16) as unknown as number)
  vi.stubGlobal('cancelAnimationFrame', (id: number) => clearTimeout(id))
})
afterEach(() => {
  player?.dispose()
  player = undefined
  driver?.dispose()
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

describe('Driver with no title', () => {
  const idle = () => room({ item_id: null, file_id: null, phase: 'idle', position_ms: 0 })

  it('sends no ready and no command while the room has no title', async () => {
    setup()
    welcome(idle())
    vi.advanceTimersByTime(3000)
    await driver.userPlay()
    driver.userPause()
    driver.userSeek(5)
    expect(driver.userSkip(10)).toBe(0)
    expect(sock.sent.filter((m) => m.t !== 'ping' && m.t !== 'hello')).toEqual([])
  })

  it('a new title: the old element answers nothing, the new one sends ready on its own', () => {
    setup()
    vid.currentTime = 10
    welcome(room({ rev: 2, item_id: 1 }))
    vi.advanceTimersByTime(300)
    expect(sock.of('ready')).toHaveLength(1)
    const old = vid
    state(room({ rev: 3, item_id: 2, file_id: 2, phase: 'waiting', position_ms: 0 }))
    vi.advanceTimersByTime(600)
    expect(sock.of('ready')).toHaveLength(1) // the element of the old title says nothing for the new one
    const fresh = new FakeVideo()
    fresh.currentTime = 0
    driver.attach(() => fresh as unknown as HTMLVideoElement)
    vi.advanceTimersByTime(300)
    expect(sock.of('ready')).toHaveLength(2)
    expect(sock.of('ready')[1]).toMatchObject({ rev: 3, position_ms: 0 })
    expect(old).not.toBe(fresh)
  })
})

describe('Play in a waiting room', () => {
  it('sends play but does not start the element: the room starts it when every member is ready', async () => {
    setup()
    welcome(room({ rev: 4, phase: 'waiting', position_ms: 0 })) // a new title: the gate is open
    vid.currentTime = 0
    vi.advanceTimersByTime(300)
    await driver.userPlay()
    expect(sock.of('play')).toHaveLength(1)
    expect(vid.play).not.toHaveBeenCalled()
    expect(vid.paused).toBe(true)
  })
})

describe('Driver on a reused element', () => {
  it('a new title on the same element: silent until the new source loads, then ready for the new rev', () => {
    setup()
    vid.currentTime = 10
    welcome(room({ rev: 2, item_id: 1 }))
    vi.advanceTimersByTime(300)
    expect(sock.of('ready')).toHaveLength(1)
    state(room({ rev: 3, item_id: 2, file_id: 2, phase: 'waiting', position_ms: 0 }))
    vi.advanceTimersByTime(600)
    expect(sock.of('ready')).toHaveLength(1) // still the old title's picture
    // The player loads the new source on the same element.
    vid.currentTime = 0
    vid.dispatchEvent(new Event('emptied'))
    vid.dispatchEvent(new Event('loadstart'))
    vid.dispatchEvent(new Event('loadeddata'))
    vid.dispatchEvent(new Event('canplay'))
    vi.advanceTimersByTime(300)
    expect(sock.of('ready')).toHaveLength(2)
    expect(sock.of('ready')[1]).toMatchObject({ rev: 3, position_ms: 0 })
    expect(sock.of('restarting')).toHaveLength(0)
  })
})

describe('Driver effects', () => {
  it('pauses and seeks to the room position, and does not send the pause as a command', () => {
    setup()
    vid.paused = false
    vid.currentTime = 50
    welcome(room())
    expect(vid.pause).toHaveBeenCalled()
    expect(vid.currentTime).toBe(10)
    expect(driver.expected('pause')).toBe(true)
    expect(sock.of('pause')).toHaveLength(0)
    expect(sock.of('play')).toHaveLength(0)
    expect(sock.of('seek')).toHaveLength(0)
  })

  it('sends ready once the player has settled', () => {
    setup()
    vid.currentTime = 10
    welcome(room())
    expect(sock.of('ready')).toEqual([{ t: 'ready', rev: 3, position_ms: 10_000 }])
  })

  it('does not step before the clock is ready', () => {
    setup()
    driver.dispose()
    vid = new FakeVideo()
    driver = new Driver(sock, new Clock(() => Date.now()))
    driver.attach(() => vid as unknown as HTMLVideoElement)
    vid.currentTime = 50
    welcome(room())
    expect(vid.currentTime).toBe(50)
  })

  it('calls play within 20 ms of the start instant minus the play delay', () => {
    setup()
    vid.currentTime = 10
    const anchor = Date.now() + 2000
    welcome(room({ phase: 'playing', anchor }))
    expect(vid.play).not.toHaveBeenCalled()
    vi.advanceTimersByTime(2100)
    expect(vid.playCalls).toHaveLength(1)
    const target = anchor - driver.playDelayMs
    expect(vid.playCalls[0]! - target).toBeGreaterThanOrEqual(0)
    expect(vid.playCalls[0]! - target).toBeLessThanOrEqual(20)
  })

  it('cancels a scheduled play when it pauses', () => {
    setup()
    vid.currentTime = 10
    welcome(room({ phase: 'playing', anchor: Date.now() + 2000 }))
    state(room({ rev: 4, phase: 'paused' }))
    vi.advanceTimersByTime(3000)
    expect(vid.play).not.toHaveBeenCalled()
  })

  it('sends the drift prompt to the listener and takes the answer', () => {
    setup()
    const onPrompt = vi.fn()
    driver.listeners.onPrompt = onPrompt
    vid.paused = false
    vid.currentTime = 100
    const anchor = Date.now()
    welcome(room({ phase: 'playing', position_ms: 100_000 + 9000, anchor, rev: 9 }))
    vi.advanceTimersByTime(3600)
    expect(onPrompt).toHaveBeenCalledWith(expect.any(Number))
    driver.answerPrompt('stay')
    expect(onPrompt).toHaveBeenLastCalledWith(null)
  })

  it('refreshes the clock when the tab becomes visible', () => {
    setup()
    document.dispatchEvent(new Event('visibilitychange'))
    expect(sock.refreshes).toBe(1)
    window.dispatchEvent(new Event('pageshow'))
    expect(sock.refreshes).toBe(2)
  })
})

// A video whose play() takes a while to show the first frame, as a slow device does.
class SlowVideo extends FakeVideo {
  delays: number[] = [100]
  private base = 0
  private since: number | null = null
  private r = 1
  declare currentTime: number
  constructor() {
    super()
    Object.defineProperty(this, 'currentTime', {
      get: () => this.base + (this.since === null ? 0 : ((Date.now() - this.since) / 1000) * this.r),
      set: (v: number) => { this.base = v; if (this.since !== null) this.since = Date.now() },
    })
    Object.defineProperty(this, 'playbackRate', {
      get: () => this.r,
      set: (v: number) => {
        if (this.fixedRate) return
        this.base = this.currentTime
        if (this.since !== null) this.since = Date.now()
        this.r = v
      },
    })
    this.play = vi.fn((): Promise<void> => {
      this.playCalls.push(Date.now())
      const d = this.delays.length > 1 ? this.delays.shift()! : this.delays[0]!
      setTimeout(() => {
        this.paused = false
        this.since = Date.now()
        this.dispatchEvent(new Event('play'))
        this.dispatchEvent(new Event('playing'))
      }, d)
      return Promise.resolve()
    })
    this.pause = vi.fn(() => { this.base = this.currentTime; this.since = null; this.paused = true; this.dispatchEvent(new Event('pause')) })
  }
}

describe('Driver start error', () => {
  // These are the re-land rules of a player that cannot change its rate; nudging has its own tests.
  const start = (delays: number[], canRate = false) => {
    setup()
    const v = new SlowVideo()
    v.delays = delays
    v.fixedRate = !canRate
    vid = v
    driver.attach(() => vid as unknown as HTMLVideoElement)
    vid.currentTime = 10
    const anchor = Date.now() + 2000
    welcome(room({ phase: 'playing', anchor, rev: 4 }))
    return anchor
  }

  it('learns the real start error: the next playAt calls play() earlier', () => {
    const anchor = start([200])
    vi.advanceTimersByTime(2000 + 20_000) // the cold start, its re-land, and the warm start that is learned from
    expect(vid.playCalls[0]! - anchor).toBeGreaterThanOrEqual(-5)
    expect(vid.play).toHaveBeenCalledTimes(2)
    expect(driver.playDelayMs).toBeGreaterThan(150)
    expect(driver.playDelayMs).toBeLessThan(260)
    state(room({ rev: 5, phase: 'paused', position_ms: 10_000 }))
    vi.advanceTimersByTime(1500)
    const next = Date.now() + 2000
    state(room({ rev: 6, phase: 'playing', position_ms: 10_000, anchor: next }))
    vi.advanceTimersByTime(2500)
    const last = vid.playCalls[vid.playCalls.length - 1]!
    expect(next - last).toBeGreaterThan(150)
    expect(next - last).toBeLessThan(260)
  })

  it('re-lands once when the start was more than 100 ms off', () => {
    start([300])
    vi.advanceTimersByTime(2000 + 12_000)
    expect(vid.pause).toHaveBeenCalled()
    expect(vid.play).toHaveBeenCalledTimes(2)
  })

  it('does not re-land when the first start was under 30 ms off', () => {
    start([0])
    vi.advanceTimersByTime(2000 + 12_000)
    expect(vid.play).toHaveBeenCalledTimes(1)
    expect(vid.pause).not.toHaveBeenCalled()
  })

  it('re-lands a first start that was 30 to 100 ms off', () => {
    start([70])
    vi.advanceTimersByTime(2000 + 12_000)
    expect(vid.pause).toHaveBeenCalled()
    expect(vid.play).toHaveBeenCalledTimes(2)
  })

  it('does not re-land a later start that was 30 to 100 ms off', () => {
    start([0, 80])
    vi.advanceTimersByTime(2000 + 6000)
    expect(vid.play).toHaveBeenCalledTimes(1)
    state(room({ rev: 5, phase: 'paused', position_ms: 10_000 }))
    vi.advanceTimersByTime(1500)
    state(room({ rev: 6, phase: 'playing', position_ms: 10_000, anchor: Date.now() + 2000 }))
    vi.advanceTimersByTime(2500 + 8000)
    expect(vid.play).toHaveBeenCalledTimes(2)
    expect(driver.playDelayMs).toBeGreaterThan(40)
  })

  it('starts with the native play delay, which is negative: play() comes after the start instant', () => {
    const anchor = start([0])
    vi.advanceTimersByTime(2100)
    expect(driver.playDelayMs).toBeLessThan(0)
    expect(vid.playCalls[0]! - anchor).toBeGreaterThanOrEqual(-NATIVE_PLAY_DELAY)
  })

  it('starts with the hls.js play delay when the element has an engine offset', () => {
    setup()
    const v = new SlowVideo()
    v.delays = [HLSJS_PLAY_DELAY]
    vid = v
    registerTimelineOffset(vid, () => -80)
    driver.attach(() => vid as unknown as HTMLVideoElement)
    vid.currentTime = 10.08
    const anchor = Date.now() + 2000
    welcome(room({ phase: 'playing', anchor, rev: 4 }))
    vi.advanceTimersByTime(2000)
    expect(anchor - vid.playCalls[0]!).toBeGreaterThanOrEqual(HLSJS_PLAY_DELAY - 20)
    expect(anchor - vid.playCalls[0]!).toBeLessThanOrEqual(HLSJS_PLAY_DELAY + 25)
  })

  it('does not re-land a second time', () => {
    start([300, 700, 700, 700])
    vi.advanceTimersByTime(2000 + 40_000)
    expect(vid.play).toHaveBeenCalledTimes(2)
  })

  it('a player that can change its rate nudges a late start back, with no pause and no seek', () => {
    const anchor = start([300], true)
    vi.advanceTimersByTime(2000 + 1500)
    const rates: number[] = []
    for (let i = 0; i < 80; i++) {
      vi.advanceTimersByTime(250)
      rates.push(vid.playbackRate)
    }
    expect(Math.max(...rates)).toBeGreaterThan(1)
    expect(Math.max(...rates)).toBeLessThanOrEqual(1.05)
    expect(vid.pause).not.toHaveBeenCalled()
    expect(vid.play).toHaveBeenCalledTimes(1)
    expect(vid.playbackRate).toBe(1) // back at 1 once in sync
    const expected = 10_000 + (Date.now() - anchor)
    expect(Math.abs(expected - vid.currentTime * 1000)).toBeLessThan(25)
  })

  it('with the nudge turned off on this device, a player that can change its rate lands as before', () => {
    setLoungePrefs({ nudge: false })
    start([300], true)
    const rates: number[] = []
    for (let i = 0; i < 56; i++) {
      vi.advanceTimersByTime(250)
      rates.push(vid.playbackRate)
    }
    expect(rates.every((r) => r === 1)).toBe(true)
    expect(vid.pause).toHaveBeenCalled()
  })

  it('a player that ignores the rate is asked once, then lands as before', () => {
    start([300])
    vi.advanceTimersByTime(2000 + 12_000)
    expect(vid.playbackRate).toBe(1)
    expect(vid.pause).toHaveBeenCalled()
  })
})

describe('Driver tap start', () => {
  // A playing element 450 ms behind the room (iOS after "Tap to unmute"): the tap must check it again. The player
  // cannot change its rate (a nudge would close the gap before the tap).
  const playingBehind = (rev: number) => {
    setup()
    const v = new SlowVideo()
    v.delays = [0]
    v.fixedRate = true
    vid = v
    driver.attach(() => vid as unknown as HTMLVideoElement)
    vid.currentTime = 9.55
    void vid.play()
    vi.advanceTimersByTime(5)
    welcome(room({ phase: 'playing', position_ms: 10_000, anchor: Date.now(), rev }))
  }

  it('lands once more when the offset after the tap is over START_TOL', async () => {
    playingBehind(4)
    vi.advanceTimersByTime(4000)
    expect(vid.pause).not.toHaveBeenCalled() // 450 ms is no drift
    await driver.userGesture()
    vi.advanceTimersByTime(4000)
    expect(vid.pause).toHaveBeenCalled()
  })

  it('lets the controller re-land after the tap even when this room already re-landed', async () => {
    playingBehind(4)
    vi.advanceTimersByTime(1000)
    const d = driver as unknown as { state: { relanded: boolean } }
    d.state = { ...d.state, relanded: true }
    const tap = driver.userGesture()
    expect(d.state.relanded).toBe(false) // a tap is a new start: one more re-land is allowed
    await tap
  })

  it('leaves a tap start that is within START_TOL alone', async () => {
    playingBehind(4)
    vid.currentTime = 9.95
    const before = driver.playDelayMs
    await driver.userGesture()
    vi.advanceTimersByTime(4000)
    expect(vid.pause).not.toHaveBeenCalled()
    expect(driver.playDelayMs).toBe(before) // a tap is no timed start: nothing to learn
  })
})

describe('Driver cold start learning', () => {
  it('does not learn a cold start that was over 30 ms off: the re-land teaches', () => {
    setup()
    const v = new SlowVideo()
    v.delays = [60, 70]
    v.fixedRate = true
    vid = v
    driver.attach(() => vid as unknown as HTMLVideoElement)
    vid.currentTime = 10
    welcome(room({ phase: 'playing', anchor: Date.now() + 2000, rev: 4 }))
    vi.advanceTimersByTime(2000 + 3400) // the cold start has been read, the re-land has not played yet
    expect(vid.pause).toHaveBeenCalled()
    expect(driver.playDelayMs).toBeLessThan(0) // still the native seed
  })
})

describe('Driver warm-up probe', () => {
  const probeSetup = (v?: FakeVideo) => {
    setup()
    if (v) { vid = v; driver.attach(() => vid as unknown as HTMLVideoElement) }
    driver.warmUp = true
    vid.currentTime = 10
  }

  it('plays the element once, near-silent, then pauses and seeks back; ready waits for it', () => {
    probeSetup()
    welcome(room())
    expect(vid.play).toHaveBeenCalledTimes(1)
    expect(vid.volume).toBe(0.001)
    expect(sock.of('ready')).toHaveLength(0)
    vid.currentTime = 10.3 // the probe moved the element
    vi.advanceTimersByTime(600)
    expect(vid.pause).toHaveBeenCalled()
    expect(vid.currentTime).toBe(10)
    expect(sock.of('ready')).toEqual([{ t: 'ready', rev: 3, position_ms: 10_000 }])
    expect(driver.coldDelayMs).not.toBeNull()
  })

  it('runs once per element', () => {
    probeSetup()
    welcome(room())
    vi.advanceTimersByTime(600)
    state(room({ rev: 4, position_ms: 20_000 }))
    vi.advanceTimersByTime(5000)
    expect(vid.play).toHaveBeenCalledTimes(1)
  })

  it('does not run in the first place when the element is already playing', () => {
    probeSetup()
    vid.paused = false
    welcome(room({ phase: 'playing', anchor: Date.now() - 100, position_ms: 10_000 }))
    expect(vid.play).not.toHaveBeenCalled()
  })

  it('restores volume and muted', () => {
    probeSetup()
    vid.volume = 0.7
    welcome(room())
    expect(vid.volume).toBe(0.001)
    vi.advanceTimersByTime(600)
    expect(vid.volume).toBe(0.7)
    expect(vid.muted).toBe(false)
  })

  it('retries muted when the silent play is refused, and restores muted', async () => {
    probeSetup()
    vid.playRejects = ['NotAllowedError']
    welcome(room())
    await vi.advanceTimersByTimeAsync(0)
    expect(vid.muted).toBe(true)
    expect(vid.play).toHaveBeenCalledTimes(2)
    await vi.advanceTimersByTimeAsync(600)
    expect(vid.muted).toBe(false)
    expect(vid.pause).toHaveBeenCalled()
    expect(sock.of('ready')).toHaveLength(1)
  })

  it('skips the probe when play() is refused silent and muted', async () => {
    probeSetup()
    vid.playRejects = ['NotAllowedError', 'NotAllowedError']
    vid.muted = false
    vid.volume = 0.7
    welcome(room())
    await vi.advanceTimersByTimeAsync(0)
    expect(vid.pause).not.toHaveBeenCalled()
    expect(vid.muted).toBe(false)
    expect(vid.volume).toBe(0.7)
    expect(sock.of('ready')).toHaveLength(1)
    vi.advanceTimersByTime(3000)
    expect(vid.play).toHaveBeenCalledTimes(2)
  })

  it('gives up after the timeout and marks the element warm', () => {
    probeSetup()
    vid.play = vi.fn(() => new Promise<void>(() => {})) // never shows a frame
    welcome(room())
    vi.advanceTimersByTime(1900)
    expect(sock.of('ready')).toHaveLength(0)
    vi.advanceTimersByTime(200)
    expect(vid.pause).toHaveBeenCalled()
    expect(sock.of('ready')).toHaveLength(1)
    vi.advanceTimersByTime(5000)
    expect(vid.play).toHaveBeenCalledTimes(1)
  })

  it('a user play during the probe takes over: nothing pauses it afterwards', () => {
    probeSetup()
    welcome(room())
    void driver.userPlay()
    vi.advanceTimersByTime(600)
    expect(vid.pause).not.toHaveBeenCalled()
  })

  it('the first start after a probe does not re-land when the residual is under 30 ms', () => {
    const v = new SlowVideo()
    v.delays = [0]
    probeSetup(v)
    welcome(room({ rev: 2 }))
    vi.advanceTimersByTime(800) // probe done, ready sent
    vid.currentTime = 10
    const pauses = v.pause.mock.calls.length
    const anchor = Date.now() + 2000
    state(room({ rev: 4, phase: 'playing', position_ms: 10_000, anchor }))
    vi.advanceTimersByTime(2000 + 12_000)
    expect(v.play).toHaveBeenCalledTimes(2) // the probe and the start
    expect(v.pause.mock.calls.length).toBe(pauses)
  })
})

describe('Driver with an element that loads nothing until play()', () => {
  // Native HLS in iOS Safari: metadata only, no buffered range, no data until play().
  class LazyVideo extends FakeVideo {
    constructor() {
      super()
      this.readyState = 1
      this.buffered = { length: 0, start: () => 0, end: () => 0 }
      const play = this.play
      this.play = vi.fn((): Promise<void> => {
        const r = play()
        if (!this.paused) {
          this.readyState = 4
          this.buffered = { length: 1, start: () => 0, end: () => 600 }
        }
        return r
      })
    }
  }
  const lazySetup = (v: FakeVideo) => {
    setup()
    vid = v
    driver.attach(() => vid as unknown as HTMLVideoElement)
    driver.warmUp = true
    vid.currentTime = 10
  }

  it('probes it after a second, then sends ready', () => {
    lazySetup(new LazyVideo())
    welcome(room())
    vi.advanceTimersByTime(900)
    expect(vid.play).not.toHaveBeenCalled()
    expect(sock.of('ready')).toHaveLength(0)
    vi.advanceTimersByTime(1000)
    expect(vid.play).toHaveBeenCalledTimes(1)
    vi.advanceTimersByTime(1000)
    expect(vid.pause).toHaveBeenCalled()
    expect(vid.paused).toBe(true)
    expect(vid.currentTime).toBe(10)
    expect(sock.of('ready')).toEqual([{ t: 'ready', rev: 3, position_ms: 10_000 }])
  })

  it('keeps a muted loading probe muted and offers Tap to unmute', async () => {
    const v = new LazyVideo()
    v.playRejects = ['NotAllowedError']
    lazySetup(v)
    const onMutedFallback = vi.fn()
    driver.listeners.onMutedFallback = onMutedFallback
    welcome(room())
    await vi.advanceTimersByTimeAsync(3000)
    expect(v.muted).toBe(true)
    expect(onMutedFallback).toHaveBeenCalledTimes(1)
    expect(driver.mutedFallback).toBe(true)
    expect(sock.of('ready')).toHaveLength(1)
    await driver.userGesture()
    expect(v.muted).toBe(false)
  })

  it('shows Tap to sync when even the muted probe is refused', async () => {
    const v = new LazyVideo()
    v.playRejects = ['NotAllowedError', 'NotAllowedError']
    lazySetup(v)
    const onCannotSync = vi.fn()
    driver.listeners.onCannotSync = onCannotSync
    welcome(room())
    await vi.advanceTimersByTimeAsync(2000)
    expect(v.play).toHaveBeenCalledTimes(2)
    expect(driver.cannotSync).toBe(true)
    expect(onCannotSync).toHaveBeenCalledTimes(1)
    expect(sock.of('ready')).toHaveLength(0)
  })

  it('shows Tap to sync when the probe times out with no data', () => {
    const v = new LazyVideo()
    lazySetup(v)
    v.play = vi.fn(() => new Promise<void>(() => {})) // accepted, but nothing loads
    welcome(room())
    vi.advanceTimersByTime(10_500)
    expect(driver.cannotSync).toBe(true)
    expect(sock.of('ready')).toHaveLength(0)
  })

  it('shows Tap to sync when an element that should play has no data', () => {
    setup()
    vid.paused = false
    vid.readyState = 0
    vid.currentTime = 10
    const onCannotSync = vi.fn()
    driver.listeners.onCannotSync = onCannotSync
    welcome(room({ phase: 'playing', anchor: Date.now() - 100 }))
    vi.advanceTimersByTime(3000)
    expect(onCannotSync).not.toHaveBeenCalled()
    vi.advanceTimersByTime(2500)
    expect(driver.cannotSync).toBe(true)
    expect(onCannotSync).toHaveBeenCalledTimes(1)
  })

  it('does not show the prompt while a play is in flight', () => {
    setup()
    vid.readyState = 0
    vid.play = vi.fn(() => new Promise<void>(() => {}))
    vid.currentTime = 10
    welcome(room({ phase: 'playing', anchor: Date.now() - 100 }))
    void driver.userPlay() // the play() never settles
    vi.advanceTimersByTime(10_000)
    expect(vid.play).toHaveBeenCalled()
    expect(driver.cannotSync).toBe(false)
  })

  it('leaves an element that loads by itself alone', () => {
    const v = new FakeVideo()
    v.readyState = 1
    v.buffered = { length: 0, start: () => 0, end: () => 0 }
    lazySetup(v)
    welcome(room())
    vi.advanceTimersByTime(800)
    v.readyState = 4 // it loads, as hls.js does
    v.buffered = { length: 1, start: () => 0, end: () => 600 }
    vi.advanceTimersByTime(600) // the regular probe runs once
    vi.advanceTimersByTime(600)
    expect(v.play).toHaveBeenCalledTimes(1)
    expect(driver.cannotSync).toBe(false)
    expect(sock.of('ready')).toHaveLength(1)
  })
})

describe('Driver in a hidden tab', () => {
  it('uses a timer, not requestAnimationFrame, and calls play()', () => {
    setup()
    const raf = vi.fn(() => 0)
    vi.stubGlobal('requestAnimationFrame', raf)
    vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden')
    vid.currentTime = 10
    const anchor = Date.now() + 2000
    welcome(room({ phase: 'playing', anchor }))
    vi.advanceTimersByTime(2100)
    expect(raf).not.toHaveBeenCalled()
    expect(vid.play).toHaveBeenCalledTimes(1)
    // the native seed: play() comes a little after the start instant
    expect(vid.playCalls[0]! - anchor).toBeLessThanOrEqual(-NATIVE_PLAY_DELAY + 5)
  })
})

describe('Driver autoplay', () => {
  it('falls back to muted play and tells the listener', async () => {
    setup()
    const onMuted = vi.fn()
    driver.listeners.onMutedFallback = onMuted
    vid.playRejects = ['NotAllowedError', 'ok']
    await driver.startPlay()
    expect(vid.muted).toBe(true)
    expect(onMuted).toHaveBeenCalled()
    expect(driver.mutedFallback).toBe(true)
  })

  it('reports cannot-sync, holds ready, and retries inside a gesture', async () => {
    setup()
    const onCannot = vi.fn()
    driver.listeners.onCannotSync = onCannot
    vid.playRejects = ['NotAllowedError', 'NotAllowedError']
    await driver.startPlay()
    expect(onCannot).toHaveBeenCalled()
    vid.currentTime = 10
    vid.paused = true
    welcome(room())
    expect(sock.of('ready')).toHaveLength(0)
    await driver.userGesture() // room is paused: plays, then pauses
    expect(driver.cannotSync).toBe(false)
    expect(vid.pause).toHaveBeenCalled()
    vi.advanceTimersByTime(600)
    expect(sock.of('ready')).toHaveLength(1)
  })
})

describe('Driver stalls and failures', () => {
  const playing = () => {
    setup()
    vid.paused = false
    vid.currentTime = 100
    vid.dispatchEvent(new Event('loadeddata'))
    welcome(room({ phase: 'playing', position_ms: 100_000, anchor: Date.now() }))
  }

  it('sends buffering after 500 ms and buffered on recovery', () => {
    playing()
    vid.readyState = 1
    vid.dispatchEvent(new Event('waiting'))
    vi.advanceTimersByTime(499)
    expect(sock.of('buffering')).toHaveLength(0)
    vi.advanceTimersByTime(3)
    expect(sock.of('buffering')).toHaveLength(1)
    vid.readyState = 4
    vid.dispatchEvent(new Event('canplay'))
    vi.advanceTimersByTime(600)
    expect(sock.of('buffered')).toHaveLength(1)
  })

  it('ignores a short wait', () => {
    playing()
    vid.readyState = 1
    vid.dispatchEvent(new Event('waiting'))
    vi.advanceTimersByTime(300)
    vid.readyState = 4
    vid.dispatchEvent(new Event('playing'))
    vi.advanceTimersByTime(2000)
    expect(sock.of('buffering')).toHaveLength(0)
    expect(sock.of('buffered')).toHaveLength(0)
  })

  it('sends restarting once when the stream reloads after the first load', () => {
    setup()
    vid.dispatchEvent(new Event('loadstart'))
    expect(sock.of('restarting')).toHaveLength(0)
    vid.dispatchEvent(new Event('loadeddata'))
    vid.dispatchEvent(new Event('emptied'))
    vid.dispatchEvent(new Event('loadstart'))
    expect(sock.of('restarting')).toHaveLength(1)
  })

  it('sends cant_play on an element error and on reportFailure', () => {
    setup()
    vid.error = { code: 4, message: '' }
    vid.dispatchEvent(new Event('error'))
    expect(sock.of('cant_play')).toHaveLength(1)
    driver.reportFailure('nope')
    expect(sock.of('cant_play')[1]).toEqual({ t: 'cant_play', reason: 'nope' })
  })

  it('reports every 5 s while playing', () => {
    playing()
    vi.advanceTimersByTime(5000)
    expect(sock.of('report')).toHaveLength(1)
    vi.advanceTimersByTime(5000)
    expect(sock.of('report')).toHaveLength(2)
    vid.paused = true
    vid.play.mockImplementation(() => Promise.resolve()) // stays paused: the re-landing does not start it again
    vi.advanceTimersByTime(5000)
    expect(sock.of('report')).toHaveLength(2)
  })

  it('averages seek times per stream kind', () => {
    setup()
    expect(driver.seekEstimateMs).toBe(3000)
    driver.setStreamKind('transcode')
    expect(driver.seekEstimateMs).toBe(8000)
  })

  it('learns the seek estimate up to enough buffer for a landing, and keeps it for the next driver', () => {
    setup()
    welcome(room({ phase: 'paused', position_ms: 10_000 }))
    vid.currentTime = 0
    vid.buffered = { length: 1, start: () => 0, end: () => 0.5 } // canplay, but under LAND_BUFFER ahead
    driver.userSeek(100)
    vi.advanceTimersByTime(400)
    vid.dispatchEvent(new Event('canplay'))
    expect(driver.seekEstimateMs).toBe(3000) // not enough buffer yet
    vid.buffered = { length: 1, start: () => 0, end: () => 600 }
    vid.dispatchEvent(new Event('progress'))
    expect(driver.seekEstimateMs).toBe(400) // the first measure replaces the seed
    driver.dispose()
    setup()
    expect(driver.seekEstimateMs).toBe(400)
  })
})

describe('Driver in place', () => {
  it('a joiner is in place only once it plays at the room position and its start error is read', async () => {
    setup([member({ gate: 'joining' })])
    const told: boolean[] = []
    driver.listeners.onInPlace = (p) => told.push(p)
    vid.currentTime = 0
    welcome(room({ phase: 'playing', position_ms: 10_000, anchor: Date.now() - 1000 }))
    expect(told).toEqual([false])
    for (let i = 0; i < 40 && told.length < 2; i++) {
      await vi.advanceTimersByTimeAsync(250)
      if (!vid.paused) vid.currentTime = (11_000 + Date.now() - 1_000_000) / 1000 // plays in step with the room
    }
    expect(told).toEqual([false, true])
  })

  it('a paused room: in place once the element is paused at its position', () => {
    setup()
    const told: boolean[] = []
    driver.listeners.onInPlace = (p) => told.push(p)
    vid.currentTime = 0
    welcome(room({ phase: 'paused', position_ms: 10_000 }))
    expect(told.at(-1)).toBe(true) // the welcome step sought the element to 10 s
  })
})

describe('Driver timeline offset', () => {
  // hls.js shows each frame 80 ms later than the stream timeline (B-frame delay): offset -80.
  const offset = (ms: number) => registerTimelineOffset(vid, () => ms)

  it('seeks the element to the room position plus the offset', () => {
    setup()
    offset(-80)
    vid.currentTime = 50
    welcome(room())
    expect(vid.currentTime).toBeCloseTo(10.08)
  })

  it('reads the room position as the element time plus the offset', () => {
    setup()
    offset(-80)
    vid.currentTime = 10.08
    welcome(room())
    expect(sock.of('ready')).toEqual([{ t: 'ready', rev: 3, position_ms: 10_000 }])
    expect(driver.position(vid as unknown as HTMLVideoElement)).toBeCloseTo(10_000)
  })

  it('sends a user seek in room time and seeks the element in its own', () => {
    setup()
    offset(-21)
    const t = inRoom()
    welcome(room())
    t.seek(30.021, 'user')
    expect(sock.of('seek')).toEqual([{ t: 'seek', position_ms: 30_000 }])
    expect(vid.currentTime).toBeCloseTo(30.021)
  })

  it('is the identity without an offset (native HLS)', () => {
    setup()
    vid.currentTime = 50
    welcome(room())
    expect(vid.currentTime).toBe(10)
  })
})

describe('Driver frame samples', () => {
  type Meta = { mediaTime: number; expectedDisplayTime?: number }
  class FrameVideo extends FakeVideo {
    callback: ((now: number, meta: Meta) => void) | null = null
    requestVideoFrameCallback = (cb: (now: number, meta: Meta) => void) => { this.callback = cb; return 1 }
    cancelVideoFrameCallback = () => { this.callback = null }
    /** One frame: the callback runs at `now`, and the frame shows at `shown` (both on the page's timer). */
    frame(now: number, mediaTime: number, shown?: number) {
      const cb = this.callback!
      this.callback = null
      cb(now, { mediaTime, expectedDisplayTime: shown })
    }
  }
  const playing = () => {
    const v = new FrameVideo()
    vid = v
    sock = new FakeSocket()
    clock = readyClock()
    driver = new Driver(sock, clock)
    driver.warmUp = false
    driver.attach(() => v as unknown as HTMLVideoElement)
    v.paused = false
    return v
  }
  const position = () => driver.position(vid as unknown as HTMLVideoElement)

  it('puts a frame at the time it is shown when the callback comes after it (Safari)', () => {
    const v = playing()
    for (let i = 0; i < 3; i++) v.frame(500, 10, 476) // shown 24 ms before the callback
    expect(position()).toBeCloseTo(10_024)
  })

  it('puts a frame at the time it is shown when the callback comes before it (Chrome)', () => {
    const v = playing()
    for (let i = 0; i < 3; i++) v.frame(500, 10, 516.6)
    expect(position()).toBeCloseTo(9_983.4)
  })

  it('pairs the frame with the callback time when the display time is missing or far off', () => {
    const v = playing()
    v.frame(500, 10)
    v.frame(500, 10, 500 + 5000)
    v.frame(500, 10, Number.NaN)
    expect(position()).toBeCloseTo(10_000)
  })

  it('ignores a frame shown while paused (a seek preview)', () => {
    const v = playing()
    v.paused = true
    for (let i = 0; i < 3; i++) v.frame(500, 4, 500) // previews of the seek target, 6 s behind the play
    v.paused = false
    for (let i = 0; i < 2; i++) v.frame(500, 10, 500) // too few to outvote three stale samples
    expect(position()).toBeCloseTo(10_000)
  })

  it('drops frames of the old position that arrive after the driver\'s own seek', () => {
    const v = playing()
    welcome(room({ phase: 'playing', anchor: Date.now() - 1, position_ms: 10_000 }))
    driver.handle({ t: 'members', members: [member()] })
    for (let i = 0; i < 3; i++) v.frame(500, 10, 500)
    driver.userSeek(50) // the room's own seek: it clears the samples
    for (let i = 0; i < 3; i++) v.frame(500, 10, 500) // frames shown before the jump, delivered after it
    v.dispatchEvent(new Event('seeking'))
    v.dispatchEvent(new Event('seeked'))
    for (let i = 0; i < 2; i++) v.frame(500, 50, 500)
    expect(position()).toBeCloseTo(50_000)
  })

  it('keeps the element offset on top of the frame time', () => {
    const v = playing()
    registerTimelineOffset(v, () => -84)
    for (let i = 0; i < 3; i++) v.frame(500, 10.084, 500)
    expect(position()).toBeCloseTo(10_000)
  })
})

describe('the player in a room', () => {
  const make = (members?: Member[]) => {
    setup(members)
    return inRoom()
  }

  it("gives the room the element of a player that is already open, and the end takes it away", () => {
    vid = new FakeVideo()
    sock = new FakeSocket()
    clock = readyClock()
    driver = new Driver(sock, clock)
    driver.warmUp = false
    driver.handle({ t: 'members', members: [member()] })
    welcome(room())
    expect(driver.syncSample()).toBeNull()
    player = new PlayerController({ startMs: 0, fetch: () => new Promise(() => {}), kindOf: async () => undefined, save: () => {}, notify: () => {} })
    player.start(vid as unknown as HTMLVideoElement)
    const detach = player.attachSync(driver)
    expect(driver.syncSample()).not.toBeNull()
    detach()
    vi.advanceTimersByTime(600)
    expect(driver.syncSample()).toBeNull()
    player.attachSync(driver)
    player.dispose() // a player that closes takes it away too
    vi.advanceTimersByTime(600)
    expect(driver.syncSample()).toBeNull()
  })

  it('user play sends play with seen_rev and plays locally', async () => {
    const t = make()
    welcome(room())
    await t.play('user')
    expect(sock.of('play')).toEqual([{ t: 'play', seen_rev: 3 }])
    expect(vid.play).toHaveBeenCalled()
  })

  it('user pause, seek and skip send and apply', () => {
    const t = make()
    welcome(room({ phase: 'playing', anchor: Date.now() - 1 }))
    vid.paused = false
    vid.currentTime = 10
    t.pause('user')
    expect(sock.of('pause')).toEqual([{ t: 'pause', seen_rev: 3 }])
    expect(vid.pause).toHaveBeenCalled()
    t.seek(30, 'user')
    expect(sock.of('seek')).toEqual([{ t: 'seek', position_ms: 30_000 }])
    expect(vid.currentTime).toBe(30)
    t.skip(10)
    expect(t.timeline().time).toBe(40)
    vid.currentTime = 595
    t.skip(10)
    expect(t.timeline().time).toBe(600)
    expect(sock.of('seek')).toHaveLength(3)
  })

  it('auto calls do nothing', async () => {
    const t = make()
    welcome(room())
    const calls = vid.play.mock.calls.length
    await expect(t.play('auto')).resolves.toBeUndefined()
    t.pause('auto')
    t.seek(5, 'auto')
    expect(sock.sent.filter((m) => ['play', 'pause', 'seek'].includes(m.t))).toHaveLength(0)
    expect(vid.play.mock.calls.length).toBe(calls)
    expect(vid.currentTime).not.toBe(5)
  })

  it('host-only control blocks a member who is not the host', async () => {
    const t = make([member({ id: 1, user_id: 8 })])
    welcome(room({ settings: { ...settings, control: 'host' } }))
    await t.play('user')
    t.pause('user')
    t.seek(5, 'user')
    expect(sock.sent.filter((m) => ['play', 'pause', 'seek'].includes(m.t))).toHaveLength(0)
    expect(vid.play).not.toHaveBeenCalled()
  })

  it('host-only control allows the host and the acting host', async () => {
    const t = make([member({ id: 1, user_id: 7 })])
    welcome(room({ settings: { ...settings, control: 'host' } }))
    await t.play('user')
    expect(sock.of('play')).toHaveLength(1)
    state(room({ rev: 4, host: 99, acting_host: 1, settings: { ...settings, control: 'host' } }))
    t.pause('user')
    expect(sock.of('pause')).toHaveLength(1)
  })
})
