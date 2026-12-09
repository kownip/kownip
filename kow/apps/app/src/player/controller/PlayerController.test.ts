import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { attachPlayback } from '../engine'
import { PlayerController, type PlayerOptions } from './PlayerController'

vi.mock('../engine', () => ({ attachPlayback: vi.fn() }))

/** Counts the listeners that are on a target now, also those that a signal removes. */
function count<T extends EventTarget>(target: T): T & { listeners: number } {
  const t = target as T & { listeners: number }
  t.listeners = 0
  const add = target.addEventListener.bind(target)
  const remove = target.removeEventListener.bind(target)
  t.addEventListener = (type: string, cb: EventListenerOrEventListenerObject | null, o?: boolean | AddEventListenerOptions) => {
    t.listeners++
    if (typeof o === 'object' && o.signal) o.signal.addEventListener('abort', () => { t.listeners-- })
    add(type, cb, o)
  }
  t.removeEventListener = (type: string, cb: EventListenerOrEventListenerObject | null, o?: boolean | EventListenerOptions) => { t.listeners--; remove(type, cb, o) }
  return t
}

/** The video element, as far as the controller reads it. */
class FakeVideo extends EventTarget {
  paused = true
  currentTime = 0
  duration = 600
  readyState = 4
  seeking = false
  muted = false
  volume = 1
  playbackRate = 1
  error: MediaError | null = null
  buffered = { length: 1, start: () => 0, end: () => 30 }
  playRejects = 0
  play = vi.fn((): Promise<void> => {
    if (this.playRejects > 0) { this.playRejects--; return Promise.reject(new DOMException('', 'NotAllowedError')) }
    if (this.paused) { this.paused = false; this.fire('play'); this.fire('playing') }
    return Promise.resolve()
  })
  pause = vi.fn(() => { if (!this.paused) { this.paused = true; this.fire('pause') } })
  fire(type: string) { this.dispatchEvent(new Event(type)) }
  /** Plays on by `seconds`, a timeupdate every 250 ms. */
  advance(seconds: number) {
    for (let t = 0; t < seconds; t += 0.25) { this.currentTime += 0.25; vi.advanceTimersByTime(250); this.fire('timeupdate') }
  }
  seekTo(t: number) { this.seeking = true; this.currentTime = t; this.fire('seeking'); this.seeking = false; this.fire('timeupdate'); this.fire('seeked') }
}

let vid: FakeVideo & { listeners: number }
let saves: [number, number][]
let controller: PlayerController
let detaches: number
const make = (o: Partial<PlayerOptions> = {}) => {
  controller = new PlayerController({ startMs: 0, save: (p, d) => saves.push([p, d]), ...o })
  controller.start(vid as unknown as HTMLVideoElement)
  return controller
}
const playing = () => { make(); void controller.play('user') }

beforeEach(() => {
  vi.useFakeTimers()
  vid = count(new FakeVideo())
  saves = []
  detaches = 0
  vi.mocked(attachPlayback).mockReset().mockImplementation(() => () => { detaches++ })
})
afterEach(() => {
  controller?.dispose()
  vi.useRealTimers()
  vi.restoreAllMocks()
})

describe('progress', () => {
  it('saves after every 10 s of played time, not of wall time', () => {
    playing()
    vid.advance(9.75)
    expect(saves).toEqual([])
    vid.advance(0.25)
    expect(saves).toEqual([[10_000, 600_000]])
    vid.advance(10)
    expect(saves).toEqual([[10_000, 600_000], [20_000, 600_000]])
  })

  it('a stall or a pause is not played time', () => {
    playing()
    vid.advance(5)
    vid.fire('waiting')
    for (let i = 0; i < 240; i++) { vi.advanceTimersByTime(250); vid.fire('timeupdate') } // a minute with no move
    expect(saves).toEqual([])
    vid.pause()
    expect(saves).toEqual([[5_000, 600_000]])
    vi.advanceTimersByTime(60_000)
    expect(saves).toHaveLength(1)
  })

  it('a seek is not played time, and the count starts again after each save', () => {
    playing()
    vid.advance(6)
    vid.seekTo(200) // the jump does not count
    vi.advanceTimersByTime(400)
    expect(saves).toEqual([[200_000, 600_000]])
    vid.advance(9.75)
    expect(saves).toHaveLength(1)
    vid.advance(0.25)
    expect(saves).toEqual([[200_000, 600_000], [210_000, 600_000]])
  })

  it('saves on pause, once after a burst of seeks, on hide and on pagehide', () => {
    playing()
    vid.currentTime = 30
    vid.pause()
    expect(saves).toEqual([[30_000, 600_000]])
    vid.seekTo(40)
    vi.advanceTimersByTime(200)
    vid.seekTo(50)
    vi.advanceTimersByTime(399)
    expect(saves).toHaveLength(1)
    vi.advanceTimersByTime(1)
    expect(saves).toEqual([[30_000, 600_000], [50_000, 600_000]])
    const visibility = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('visible')
    document.dispatchEvent(new Event('visibilitychange'))
    expect(saves).toHaveLength(2)
    visibility.mockReturnValue('hidden')
    document.dispatchEvent(new Event('visibilitychange'))
    expect(saves).toHaveLength(3)
    window.dispatchEvent(new Event('pagehide'))
    expect(saves).toHaveLength(4)
  })

  it('saves position 0 only after a seek to it, nothing without a duration, and nothing on a room pass', () => {
    make()
    controller.save()
    vid.seekTo(0)
    vi.advanceTimersByTime(400)
    expect(saves).toEqual([[0, 600_000]])
    vid.duration = NaN
    vid.currentTime = 20
    controller.save()
    vid.duration = 600
    controller.setSaving(false)
    controller.save()
    vid.pause()
    expect(saves).toHaveLength(1)
  })
})

describe('snapshot', () => {
  it('is the same object until a value changes, and a timeupdate changes only the timeline', () => {
    make()
    const listener = vi.fn()
    controller.subscribe(listener)
    const first = controller.snapshot()
    vid.fire('canplay'); vid.fire('canplay')
    const second = controller.snapshot()
    expect(second).not.toBe(first)
    expect(second.waiting).toBe(false)
    vid.fire('canplay')
    expect(controller.snapshot()).toBe(second)
    expect(listener).toHaveBeenCalledTimes(1)
    vid.currentTime = 3
    vid.fire('timeupdate')
    expect(controller.snapshot()).toBe(second)
    expect(controller.timeline()).toEqual({ time: 3, length: 0, buffered: 30 })
    const line = controller.timeline()
    vid.fire('timeupdate')
    expect(controller.timeline()).toBe(line)
  })

  it('walks the phases: idle, loading, playing, paused, ended', () => {
    make()
    expect(controller.snapshot().phase).toBe('idle')
    controller.load('/a.m3u8', false)
    expect(controller.snapshot().phase).toBe('loading')
    vid.fire('loadeddata')
    expect(controller.snapshot().phase).toBe('paused')
    void controller.play('user')
    expect(controller.snapshot().phase).toBe('playing')
    vid.fire('ended')
    expect(controller.snapshot().phase).toBe('ended')
  })
})

describe('the stream', () => {
  it('starts at the start position', () => {
    make({ startMs: 95_000 })
    vid.fire('loadedmetadata')
    expect(vid.currentTime).toBe(95)
    expect(controller.timeline().length).toBe(600)
  })

  it('a new stream goes on where the old one was, and plays only if it played', () => {
    playing()
    controller.load('/a.m3u8', false)
    vid.currentTime = 42
    controller.load('/b.m3u8', true)
    vid.currentTime = 0
    vid.paused = true
    vid.fire('loadedmetadata')
    expect(vid.currentTime).toBe(42)
    expect(vid.play).toHaveBeenCalledTimes(2)
    controller.load('/c.m3u8', true)
    controller.pauseLoading()
    vid.fire('loadedmetadata')
    expect(vid.play).toHaveBeenCalledTimes(2)
  })

  it('a failure shows until a new stream or a retry', () => {
    make()
    controller.load('/a.m3u8', false)
    vid.error = { code: 4, message: '' } as MediaError
    vid.fire('error')
    expect(controller.snapshot().failed?.message).toMatch(/could not use this stream/)
    controller.retry()
    expect(controller.snapshot()).toMatchObject({ failed: undefined, waiting: true })
    controller.fail({ message: 'no' })
    controller.load('/b.m3u8', false)
    expect(controller.snapshot().failed).toBeUndefined()
  })

  it('the end of the hold plays only a picture that played before it, muted when the browser refuses the sound', async () => {
    make()
    controller.hold()
    expect(controller.resumes).toBe(false) // paused when the hold began
    playing()
    controller.hold()
    expect(vid.paused).toBe(true)
    expect(controller.resumes).toBe(true)
    vid.playRejects = 1
    controller.resume(() => {})
    await vi.advanceTimersByTimeAsync(0)
    expect(controller.snapshot().muted).toBe(true)
    expect(vid.muted).toBe(true)
    expect(vid.paused).toBe(false)
  })
})

describe('dispose', () => {
  it('ends every listener and timer, and drops the stream', () => {
    const doc = count(document)
    const win = count(window)
    const before = [doc.listeners, win.listeners]
    playing()
    controller.load('/a.m3u8', false)
    vid.seekTo(5) // a save waits
    expect(vid.listeners).toBeGreaterThan(0)
    expect(vi.getTimerCount()).toBe(1)
    controller.dispose()
    expect(vid.listeners).toBe(0)
    expect([doc.listeners, win.listeners]).toEqual(before)
    expect(vi.getTimerCount()).toBe(0)
    expect(detaches).toBe(1)
    vid.fire('pause')
    expect(saves).toEqual([])
  })

  it("strict mode's mount, unmount, mount leaves one engine and one set of listeners", () => {
    make()
    controller.load('/a.m3u8', false)
    const listeners = vid.listeners
    controller.dispose()
    controller.start(vid as unknown as HTMLVideoElement)
    expect(vi.mocked(attachPlayback)).toHaveBeenCalledTimes(2)
    expect(detaches).toBe(1)
    expect(vid.listeners).toBe(listeners)
  })
})
