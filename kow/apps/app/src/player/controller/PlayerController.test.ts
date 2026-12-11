import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ApiError } from '@kow/shared'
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
let notes: string[]
let controller: PlayerController
let detaches: number
let fetch: ReturnType<typeof vi.fn<PlayerOptions['fetch']>>
const answer = (url: string, o: object = {}) => ({ url, mode: 'remux', tracks: { audio: 1 }, next_episode: null, next_missing: null, segments: [], ...o }) as unknown as Awaited<ReturnType<PlayerOptions['fetch']>>
const make = (o: Partial<PlayerOptions> = {}) => {
  controller = new PlayerController({ startMs: 0, fetch, kindOf: async () => 'episode', notify: (t) => notes.push(t), save: (p, d) => saves.push([p, d]), ...o })
  controller.start(vid as unknown as HTMLVideoElement)
  return controller
}
const playing = () => { make(); void controller.play('user') }
const flush = () => vi.advanceTimersByTimeAsync(0)
/** The first stream is in. */
const loaded = async (o: Partial<PlayerOptions> = {}) => { make(o); controller.begin({}); await flush() }
const NEXT = { id: 'e5', series_id: 's1', season_id: 'z1', season_number: 1, number: 5, title: 'Five' }
const MISSING = { id: 'e4', season_number: 1, number: 4, title: 'Four' }
const streams = () => vi.mocked(attachPlayback).mock.calls.map(([, src]) => src)

beforeEach(() => {
  vi.useFakeTimers()
  vid = count(new FakeVideo())
  saves = []
  notes = []
  detaches = 0
  fetch = vi.fn(async () => answer('/a.m3u8'))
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
    controller.configure({ saving: false, reportFailure: undefined, upNext: false })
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

  it('walks the phases: idle, loading, playing, paused, ended, up next', async () => {
    fetch.mockResolvedValue(answer('/a.m3u8', { next_episode: NEXT }))
    make()
    expect(controller.snapshot().phase).toBe('idle')
    controller.begin({})
    await flush()
    expect(controller.snapshot().phase).toBe('loading')
    vid.fire('loadeddata')
    expect(controller.snapshot().phase).toBe('paused')
    void controller.play('user')
    expect(controller.snapshot().phase).toBe('playing')
    vid.fire('ended')
    expect(controller.snapshot().phase).toBe('ended')
    controller.configure({ saving: true, reportFailure: undefined, upNext: true })
    expect(controller.snapshot().phase).toBe('upnext')
    controller.declineNext()
    expect(controller.snapshot().phase).toBe('ended')
    vid.paused = true
    void controller.play('user') // played again: the next end offers it again
    vid.fire('ended')
    expect(controller.snapshot().phase).toBe('upnext')
  })
})

describe('the end of the file', () => {
  const ended = async (res: object, upNext = true) => {
    fetch.mockResolvedValue(answer('/a.m3u8', res))
    make()
    controller.configure({ saving: true, reportFailure: undefined, upNext })
    controller.begin({})
    await flush()
    vid.fire('loadeddata')
    void controller.play('user')
    vid.fire('ended')
    return controller.snapshot()
  }

  it('offers the next episode that moss names, with the episodes it skipped', async () => {
    expect(await ended({ next_episode: { ...NEXT, skipped: [MISSING] } })).toMatchObject({ phase: 'upnext', next: { id: 'e5', skipped: [MISSING] } })
  })

  it('says that the next episode is not in the library when moss names none to play', async () => {
    expect(await ended({ next_missing: MISSING })).toMatchObject({ phase: 'missing', nextMissing: MISSING })
    controller.declineNext()
    expect(controller.snapshot().phase).toBe('ended')
  })

  it('offers nothing after the last episode, or in a room', async () => {
    expect((await ended({})).phase).toBe('ended')
    controller.dispose()
    expect((await ended({ next_episode: NEXT, next_missing: MISSING }, false)).phase).toBe('ended')
    controller.dispose()
    expect((await ended({ next_missing: MISSING }, false)).phase).toBe('ended')
  })
})

describe('skip segments', () => {
  const seg = (kind: string, start_ms: number, end_ms: number | null, final = false) => ({ kind, start_ms, end_ms, final })
  /** A file of 600 s with these segments, playing outside a room. */
  const playingWith = async (segments: object[], o: object = {}) => {
    fetch.mockResolvedValue(answer('/a.m3u8', { segments, ...o }))
    make()
    controller.configure({ saving: true, reportFailure: undefined, upNext: true })
    controller.begin({})
    await flush()
    vid.fire('loadedmetadata')
    vid.fire('loadeddata')
    void controller.play('user')
  }
  const at = (seconds: number) => { vid.seekTo(seconds) }

  it.each([['intro', 30, 90], ['recap', 0, 45], ['credits', 1200, 1300], ['preview', 1300, 1350]] as const)('offers the %s while it plays and skips to its end', async (kind, from, to) => {
    vid.duration = 1400
    await playingWith([seg(kind, from * 1000, to * 1000)])
    at(from + 1)
    expect(controller.snapshot().segment).toMatchObject({ kind })
    controller.skipSegment()
    expect(vid.currentTime).toBe(to)
    expect(controller.snapshot().segment).toBeNull()
  })

  it('offers nothing outside a segment, at its end, or in a post-credits scene', async () => {
    await playingWith([seg('intro', 30_000, 90_000), seg('post_credits', 500_000, 520_000)])
    at(10)
    expect(controller.snapshot().segment).toBeNull()
    at(90)
    expect(controller.snapshot().segment).toBeNull()
    at(510)
    expect(controller.snapshot().segment).toBeNull()
    controller.skipSegment()
    expect(vid.currentTime).toBe(510)
  })

  it('skips a credits block to the scene after it, not to the end of the file', async () => {
    await playingWith([seg('credits', 400_000, 450_000), seg('post_credits', 450_000, 480_000), seg('credits', 480_000, null, true)])
    at(410)
    controller.skipSegment()
    expect(vid.currentTime).toBe(450)
    expect(controller.snapshot().segment).toBeNull()
  })

  it('runs a segment with no end to the end of the file', async () => {
    await playingWith([seg('credits', 560_000, null)])
    at(599)
    expect(controller.snapshot().segment).toMatchObject({ kind: 'credits', end_ms: null })
    controller.skipSegment()
    expect(vid.currentTime).toBe(600)
  })

  it('offers the next episode from the start of the final credits block, not at a credits block before it', async () => {
    await playingWith([seg('credits', 400_000, 450_000), seg('credits', 560_000, null, true)], { next_episode: NEXT })
    at(410)
    expect(controller.snapshot().phase).toBe('playing')
    at(570)
    expect(controller.snapshot().phase).toBe('upnext')
    controller.declineNext() // the viewer watches the credits: the end does not offer it again
    expect(controller.snapshot().phase).toBe('playing')
    vid.fire('ended')
    expect(controller.snapshot().phase).toBe('ended')
  })

  it('keeps a declined Up Next through pause and play in the final credits, and offers it again after leaving the block', async () => {
    await playingWith([seg('credits', 560_000, null, true)], { next_episode: NEXT })
    at(570)
    controller.declineNext()
    vid.pause()
    void controller.play('user')
    expect(controller.snapshot().phase).toBe('playing')
    at(580)
    expect(controller.snapshot().phase).toBe('playing')
    at(300) // back into the episode
    expect(controller.snapshot().phase).toBe('playing')
    at(565)
    expect(controller.snapshot().phase).toBe('upnext')
  })

  it('keeps the no when the credits run out at the end, and offers again after playing from the end', async () => {
    await playingWith([seg('credits', 560_000, null, true)], { next_episode: NEXT })
    at(570)
    controller.declineNext()
    vid.currentTime = 600
    vid.fire('timeupdate')
    vid.fire('ended')
    expect(controller.snapshot().phase).toBe('ended')
    vid.pause()
    vid.currentTime = 0
    void controller.play('user')
    at(570)
    expect(controller.snapshot().phase).toBe('upnext')
  })

  it('leaves the next episode to the room in a room', async () => {
    await playingWith([seg('credits', 560_000, null, true)], { next_episode: NEXT })
    controller.configure({ saving: true, reportFailure: undefined, upNext: false })
    at(570)
    expect(controller.snapshot()).toMatchObject({ phase: 'playing', segment: { kind: 'credits' } })
  })

  it('keeps the "not in your library" note for the end', async () => {
    await playingWith([seg('credits', 560_000, null, true)], { next_missing: MISSING })
    at(570)
    expect(controller.snapshot().phase).toBe('playing')
    vid.fire('ended')
    expect(controller.snapshot().phase).toBe('missing')
  })
})

describe('the stream', () => {
  it('starts at the start position', () => {
    make({ startMs: 95_000 })
    vid.fire('loadedmetadata')
    expect(vid.currentTime).toBe(95)
    expect(controller.timeline().length).toBe(600)
  })

  it('a new quality is a new stream that goes on where the old one was, and plays only if it played', async () => {
    await loaded()
    void controller.play('user')
    vid.fire('loadedmetadata')
    vid.currentTime = 42
    fetch.mockResolvedValue(answer('/b.m3u8', { mode: 'transcode' }))
    controller.setQuality('720p')
    await flush()
    expect(fetch).toHaveBeenLastCalledWith({ quality: '720p', subtitle: undefined, audio: undefined })
    expect(streams()).toEqual(['/a.m3u8', '/b.m3u8'])
    vid.currentTime = 0
    vid.paused = true
    vid.fire('loadedmetadata')
    expect(vid.currentTime).toBe(42)
    expect(vid.play).toHaveBeenCalledTimes(2)
    fetch.mockResolvedValue(answer('/c.m3u8', { mode: 'transcode' }))
    controller.setQuality('480p')
    await flush()
    controller.pauseLoading()
    vid.fire('loadedmetadata')
    expect(vid.play).toHaveBeenCalledTimes(2)
  })

  it('waits for the saved choices, which replace the choice where given', async () => {
    make({ subtitle: { track: 1 } })
    controller.setQuality('720p')
    await flush()
    expect(fetch).not.toHaveBeenCalled()
    controller.begin({ audio: 'de' })
    controller.begin({ audio: 'fr' }) // once
    await flush()
    expect(fetch.mock.calls).toEqual([[{ quality: '720p', subtitle: { track: 1 }, audio: 'de' }]])
  })

  it('a text subtitle swaps the subtitle and keeps the stream; a burned-in one is a new stream', async () => {
    await loaded()
    fetch.mockResolvedValue(answer('/a2.m3u8', { tracks: { audio: 1, subtitle: 3 }, subtitle: { format: 'vtt', segments: { playlist_url: '/s.m3u8', segment_url: '/s/{index}.vtt', first_index: 0, lookback_ms: 0 } } }))
    controller.setSubtitle({ track: 2 }, 2)
    await flush()
    expect(streams()).toEqual(['/a.m3u8'])
    expect(controller.snapshot()).toMatchObject({ activeSub: 3, subtitle: { format: 'vtt' } })
    expect(notes).toEqual(['The server chose another subtitle track'])
    fetch.mockResolvedValue(answer('/burn.m3u8', { mode: 'transcode', tracks: { audio: 1 } }))
    controller.setSubtitle({ burn: 4 })
    await flush()
    expect(streams()).toEqual(['/a.m3u8', '/burn.m3u8'])
    expect(controller.snapshot()).toMatchObject({ activeSub: 4, subtitle: null })
  })

  it('a change that fails or that the server cannot make keeps the stream and the old choice', async () => {
    await loaded()
    controller.setQuality('720p') // the server plays only the file as it is
    await flush()
    expect(controller.snapshot().choice.quality).toBe('original')
    fetch.mockRejectedValue(new Error('down'))
    controller.setAudio('de', 2)
    await flush()
    expect(controller.snapshot().choice.audio).toBeUndefined()
    expect(streams()).toEqual(['/a.m3u8'])
    expect(notes).toEqual(["This server can't change the quality", "Couldn't change the audio"])
  })

  it('a file moss declines as it is plays converted, and Original is no longer offered', async () => {
    fetch.mockRejectedValueOnce(new ApiError(400, 'cannot_play', 'no'))
    await loaded()
    expect(fetch.mock.calls.map(([c]) => c.quality)).toEqual(['original', '1080p'])
    expect(controller.snapshot()).toMatchObject({ noOriginal: true, choice: { quality: '1080p' } })
    expect(streams()).toEqual(['/a.m3u8'])
  })

  it('a failure to start says why, tells the room, and Retry asks again', async () => {
    const report = vi.fn()
    fetch.mockRejectedValueOnce(new ApiError(503, 'source_unavailable', 'gone', { reason: 'engine_stopped' }))
    make()
    controller.configure({ saving: true, reportFailure: report, upNext: false })
    controller.begin({})
    await flush()
    const text = "The download engine that streams this episode isn't running. Try again after kownip restarts."
    expect(controller.snapshot().failed).toEqual({ message: text })
    expect(report).toHaveBeenCalledWith(text)
    controller.retry()
    expect(controller.snapshot()).toMatchObject({ failed: undefined, waiting: true })
    await flush()
    expect(streams()).toEqual(['/a.m3u8'])
    vid.error = { code: 4, message: '' } as MediaError
    vid.fire('error')
    expect(controller.snapshot().failed?.message).toMatch(/could not use this stream/)
  })

  it('an answer that cannot be used is a failure to start', async () => {
    fetch.mockResolvedValueOnce({ id: 'u2' } as never)
    make()
    controller.begin({})
    await flush()
    expect(controller.snapshot().failed).toEqual({ message: "The server didn't start the stream. Check that it is reachable." })
  })

  it('a file that moss prepares: asked again after Retry-After, and nothing more once disposed', async () => {
    fetch.mockRejectedValue(new ApiError(503, 'preparing', 'Preparing', undefined, 5))
    make()
    controller.begin({})
    await flush()
    expect(controller.snapshot().preparing).toBe(true)
    await vi.advanceTimersByTimeAsync(5000)
    expect(fetch).toHaveBeenCalledTimes(2)
    controller.dispose()
    expect(controller.snapshot().preparing).toBe(false)
    expect(vi.getTimerCount()).toBe(0)
    await vi.advanceTimersByTimeAsync(10_000)
    expect(fetch).toHaveBeenCalledTimes(2)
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

describe('commands without a room', () => {
  it('play resolves with the element play() promise unchanged', () => {
    make()
    const promise = Promise.resolve()
    vid.play.mockReturnValueOnce(promise)
    expect(controller.play('user')).toBe(promise)
  })

  it('pause, seek and skip act on the element; skip stays inside the video', () => {
    playing()
    controller.pause('user')
    expect(vid.pause).toHaveBeenCalled()
    controller.seek(30, 'auto')
    expect(vid.currentTime).toBe(30)
    controller.skip(10)
    expect([vid.currentTime, controller.timeline().time]).toEqual([40, 40])
    vid.currentTime = 595
    controller.skip(10)
    expect(vid.currentTime).toBe(600)
    controller.skip(-700)
    expect(vid.currentTime).toBe(0)
  })
})

describe('a room', () => {
  const room = () => ({ attach: vi.fn(), userPlay: vi.fn(async () => {}), userPause: vi.fn(), userSeek: vi.fn(), userSkip: vi.fn(() => 70) })

  it("sends the viewer's commands to the room first, and drops the player's own", async () => {
    make()
    const sync = room()
    controller.attachSync(sync)
    expect(sync.attach.mock.calls[0]![0]()).toBe(vid)
    await controller.play('user')
    controller.pause('user')
    controller.seek(30, 'user')
    controller.skip(10)
    expect([sync.userPlay, sync.userPause, sync.userSeek, sync.userSkip].map((f) => f.mock.calls)).toEqual([[[]], [[]], [[30]], [[10]]])
    expect(controller.timeline().time).toBe(70)
    await expect(controller.play('auto')).resolves.toBeUndefined()
    controller.pause('auto')
    controller.seek(5, 'auto')
    expect(vid.play).not.toHaveBeenCalled()
    expect(vid.pause).not.toHaveBeenCalled()
    expect(vid.currentTime).toBe(0)
  })

  it('a quality change in a room leaves the place and the play to the room', async () => {
    await loaded()
    const sync = room()
    controller.attachSync(sync)
    vid.currentTime = 42
    fetch.mockResolvedValue(answer('/b.m3u8', { mode: 'transcode' }))
    controller.setQuality('720p')
    await flush()
    vid.currentTime = 0
    vid.fire('loadedmetadata')
    expect(vid.currentTime).toBe(0)
    expect(vid.play).not.toHaveBeenCalled()
  })

  it('the end gives the element back, once; a second room replaces the first', () => {
    make()
    const a = room(), b = room()
    const end = controller.attachSync(a)
    controller.attachSync(b)
    expect(a.attach.mock.calls.map(([get]) => get())).toEqual([vid, null])
    end() // the end of the first room does not take the element from the second
    expect(b.attach.mock.calls.map(([get]) => get())).toEqual([vid])
    controller.dispose()
    expect(b.attach.mock.calls.map(([get]) => get())).toEqual([null, null])
  })
})

describe('dispose', () => {
  it('ends every listener and timer, and drops the stream', async () => {
    const doc = count(document)
    const win = count(window)
    const before = [doc.listeners, win.listeners]
    await loaded()
    void controller.play('user')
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

  it("strict mode's mount, unmount, mount leaves one engine and one set of listeners", async () => {
    await loaded()
    const listeners = vid.listeners
    controller.dispose()
    controller.start(vid as unknown as HTMLVideoElement)
    expect(vi.mocked(attachPlayback)).toHaveBeenCalledTimes(2)
    expect(detaches).toBe(1)
    expect(vid.listeners).toBe(listeners)
    expect(fetch).toHaveBeenCalledTimes(1)
  })

  it('a request cut short by the unmount is asked again by the mount', async () => {
    make()
    controller.begin({})
    controller.dispose()
    controller.start(vid as unknown as HTMLVideoElement)
    await flush()
    expect(fetch).toHaveBeenCalledTimes(2)
    expect(streams()).toEqual(['/a.m3u8'])
  })
})
