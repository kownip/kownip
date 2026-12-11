import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, useLocation } from 'react-router'
import { PlayerProvider } from './PlayerHost'
import { attachPlayback } from './engine'
import { loadItemAudio, loadSubtitle, requestPlayback } from '../title/playback'
import { useLoadingId } from './context'
import { loadFiles } from '../queries/titleCalls'
import { ApiError } from '@kow/shared'
import { SyncContext, type RoomSync } from './transport'
import { LoungeContext, type Lounge } from '../lounge/useLounge'
import { makeLounge, makeMember, makeRoom } from '../lounge/testing'
import type { PlaybackSegment } from './segments'

const NO_SEGMENTS: PlaybackSegment[] = []

const farewellState = vi.hoisted(() => ({ text: null as string | null }))
vi.mock('../lounge/session', async (importOriginal) => {
  const real = await importOriginal<typeof import('../lounge/session')>()
  return { ...real, useLoungeSession: () => ({ ...real.useLoungeSession(), farewell: farewellState.text }) }
})
vi.mock('./engine', async (importOriginal) => ({ ...(await importOriginal<typeof import('./engine')>()), attachPlayback: vi.fn(() => () => {}) }))
vi.mock('../queries/titleCalls', () => ({ loadFiles: vi.fn(async () => ({ files: [] })), loadSeries: vi.fn(async () => ({ title: 'Show' })) }))
vi.mock('../title/playback', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../title/playback')>()),
  requestPlayback: vi.fn(async () => ({ url: '/stream/a.m3u8', mode: 'remux', segments: NO_SEGMENTS, tracks: { audio: 1 }, next_episode: null, next_missing: null })),
  loadSubtitle: vi.fn(async () => null),
  loadItemAudio: vi.fn(async () => null),
  saveProgress: vi.fn(async () => ({})),
}))

const NEXT = { id: 'e2', series_id: 's1', season_id: 'z1', season_number: 1, number: 2, title: 'Two', skipped: [] }
const MISSING = { id: 'e4', season_number: 1, number: 4, title: 'Four' }
/** What moss says with the stream of every item this test plays. */
const answerWith = (more: object) => vi.mocked(requestPlayback).mockImplementation(async () => ({ url: '/stream/a.m3u8', mode: 'remux', segments: NO_SEGMENTS, tracks: { audio: 1 }, next_episode: null, next_missing: null, ...more }) as never)

// The timings of PlayerHost.tsx: TURN_MS 1100, then CLOSE_MS + 300 (220 + 300), then FADE_MS 220.
const TURN_MS = 1100, CLOSE_MS = 220, FADE_MS = 220
const HOLD_MS = 300, POP_MS = 380

interface Fake { paused: boolean; currentTime: number; duration: number; readyState: number; volume: number; muted: boolean }
const state = new WeakMap<HTMLMediaElement, Fake>()
const fake = (el: HTMLMediaElement) => {
  let s = state.get(el)
  if (!s) { s = { paused: true, currentTime: 0, duration: NaN, readyState: 0, volume: 1, muted: false }; state.set(el, s) }
  return s
}
let playResults: ('ok' | 'reject')[] = []
let playMock: ReturnType<typeof vi.fn>
let pauseMock: ReturnType<typeof vi.fn>
const saved: Record<string, PropertyDescriptor | undefined> = {}
const proto = HTMLMediaElement.prototype
const patch = (name: string, desc: PropertyDescriptor) => { saved[name] = Object.getOwnPropertyDescriptor(proto, name); Object.defineProperty(proto, name, { configurable: true, ...desc }) }

function installMedia() {
  for (const k of ['paused', 'readyState']) patch(k, { get(this: HTMLMediaElement) { return fake(this)[k as 'paused' | 'readyState'] } })
  patch('textTracks', { get() { return Object.assign(new EventTarget(), { length: 0 }) } })
  patch('buffered', { get() { return { length: 0, start: () => 0, end: () => 0 } } })
  for (const k of ['currentTime', 'duration', 'volume', 'muted'] as const) {
    patch(k, { get(this: HTMLMediaElement) { return fake(this)[k] }, set(this: HTMLMediaElement, v: never) { if (k !== 'duration') (fake(this)[k] as unknown) = v } })
  }
  playMock = vi.fn(function (this: HTMLMediaElement) {
    const next = playResults.shift() ?? 'ok'
    if (next === 'reject') return Promise.reject(new DOMException('', 'NotAllowedError'))
    fake(this).paused = false
    this.dispatchEvent(new Event('play')); this.dispatchEvent(new Event('playing'))
    return Promise.resolve()
  })
  pauseMock = vi.fn(function (this: HTMLMediaElement) { fake(this).paused = true; this.dispatchEvent(new Event('pause')) })
  patch('play', { value: playMock, writable: true })
  patch('pause', { value: pauseMock, writable: true })
}
function restoreMedia() {
  for (const [k, d] of Object.entries(saved)) { if (d) Object.defineProperty(proto, k, d); else delete (proto as unknown as Record<string, unknown>)[k] }
}

const reduce = (on: boolean) => vi.stubGlobal('matchMedia', (query: string) => ({ matches: on, media: query, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {}, onchange: null, dispatchEvent: () => false }))
/**
 * Runs the clock `ms` ms forward, from timer to timer, and stops at exactly `ms`. React must render between two timers,
 * or a timer that an effect sets would start late. So each timer runs in an act of its own, and an act at the current
 * time comes first, for the work that a promise started. The cost is a few acts per timer, not one act per ms: a test
 * that costs one act per ms is too slow on a busy machine, and then hits the test timeout.
 */
const advance = async (ms: number) => {
  const end = Date.now() + ms
  // A timer at `end`, so that the next timer is never after `end`.
  const stop = setTimeout(() => {}, ms)
  try {
    await act(() => vi.advanceTimersByTimeAsync(0))
    while (Date.now() < end) {
      await act(() => vi.advanceTimersToNextTimerAsync())
      await act(() => vi.advanceTimersByTimeAsync(0))
    }
  } finally {
    clearTimeout(stop)
  }
}
/**
 * Runs the clock from timer to timer until `done` holds, and fails after `limit` ms of fake time. One act per timer,
 * so React renders between two timers as with `advance`. Setup only: a test of a timing uses `advance`, which stops
 * at an exact time.
 */
const advanceUntil = async (done: () => boolean, limit: number) => {
  const end = Date.now() + limit
  while (!done()) {
    if (vi.getTimerCount() === 0) throw new Error('not done, and no timer is left to run')
    await act(() => vi.advanceTimersToNextTimerAsync())
    if (!done() && Date.now() > end) throw new Error(`not done after ${limit} ms of fake time`)
  }
}
const video = () => document.querySelector('video')!
/** Longer than the controls' idle time, so they hide while the picture plays. */
const IDLE_WAIT = 4000
const fire = (el: Element, type: string) => act(() => { el.dispatchEvent(new Event(type)) })
const setTime = (el: HTMLMediaElement, t: number, duration = 600) => { fake(el).duration = duration; el.currentTime = t }
const root = () => screen.getByLabelText('Player')
const key = (k: string) => fireEvent.keyDown(root(), { key: k })

/** Shows the route, so a test can see where the player went. */
function Where() { const l = useLocation(); return <><output data-testid="where">{l.pathname}</output><output data-testid="loading">{useLoadingId()}</output></> }
async function open(path = '/watch/m1?title=Movie', sync: RoomSync | null = null, lounge: Lounge | null = null, before: string[] = []) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(
    <QueryClientProvider client={client}>
      <LoungeContext.Provider value={lounge}>
        <SyncContext.Provider value={sync}>
          <MemoryRouter initialEntries={[...before, path]} initialIndex={before.length}><PlayerProvider><Where /></PlayerProvider></MemoryRouter>
        </SyncContext.Provider>
      </LoungeContext.Provider>
    </QueryClientProvider>,
  )
  await advance(0)
  return client
}
/** The whole opening, in the slow (not reduced) timings, and a little more. */
const OPENING_MS = TURN_MS + CLOSE_MS + 300 + FADE_MS + HOLD_MS + POP_MS + 100 + 20
/** Open and run the whole intro until the picture plays and the opening button is gone. */
async function opened(path?: string, lounge: Lounge | null = null, before: string[] = []) {
  await open(path, null, lounge, before)
  await fire(video(), 'loadeddata')
  // A cheap query: this runs once per fake millisecond.
  await advanceUntil(() => !document.querySelector('.pl')!.hasAttribute('data-opening'), OPENING_MS)
}

beforeEach(() => {
  vi.useFakeTimers()
  playResults = []
  installMedia()
  reduce(true)
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null)
  vi.mocked(attachPlayback).mockClear()
  vi.mocked(requestPlayback).mockClear()
  answerWith({})
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  restoreMedia()
})

describe('PlayerHost', () => {
  it('resumes at the position in the URL, and leaves a zero start alone', async () => {
    await open('/watch/m1?t=95000&title=Movie')
    fake(video()).duration = 600
    await fire(video(), 'loadedmetadata')
    expect(video().currentTime).toBe(95)
    expect(screen.getByText('Resuming at 1:35')).toBeInTheDocument()
    cleanup()
    await open('/watch/m2?t=0&title=Movie')
    fake(video()).duration = 600
    await fire(video(), 'loadedmetadata')
    expect(video().currentTime).toBe(0)
    expect(screen.queryByText(/Resuming/)).toBeNull()
  })

  it('while it loads, the controls that choose the stream are on and the ones that need it loaded are off', async () => {
    await open()
    const seek = () => screen.getByRole('slider', { name: 'Seek' })
    const off = ['Playback speed', 'Mute'], on = ['Video quality', 'Fullscreen', 'Minimise to a small window']
    for (const name of off) expect(screen.getByRole('button', { name })).toBeDisabled()
    for (const name of on) expect(screen.getByRole('button', { name })).toBeEnabled()
    expect(document.querySelector('.pl-vol input')).toBeDisabled()
    expect(seek()).toHaveAttribute('aria-disabled', 'true')
    key('m'); key('ArrowDown'); key('l')
    expect([video().muted, video().volume, video().currentTime]).toEqual([false, 1, 0])
    await fire(video(), 'loadeddata')
    await advanceUntil(() => !root().hasAttribute('data-opening'), OPENING_MS)
    for (const name of off) expect(screen.getByRole('button', { name })).toBeEnabled()
    expect(seek()).not.toHaveAttribute('aria-disabled')
  })

  it('a quality picked while it loads is asked for, and the stream still resumes at its position', async () => {
    await open('/watch/m1?t=95000&title=Movie')
    fireEvent.click(screen.getByRole('button', { name: 'Video quality' }))
    answerWith({ url: '/stream/b.m3u8', mode: 'transcode' })
    await act(async () => { screen.getByRole('menuitemradio', { name: /720p/ }).click() })
    await advance(0)
    expect(vi.mocked(requestPlayback).mock.lastCall![1]).toMatchObject({ quality: '720p' })
    expect(vi.mocked(attachPlayback).mock.lastCall![1]).toBe('/stream/b.m3u8')
    fake(video()).duration = 600
    await fire(video(), 'loadedmetadata')
    expect(video().currentTime).toBe(95)
  })

  it('holds the picture behind the loading animation, then plays', async () => {
    reduce(false)
    await open()
    expect(pauseMock).toHaveBeenCalled()
    await fire(video(), 'loadeddata')
    // The ring turns (TURN_MS), closes (CLOSE_MS + 300), then the picture fades in (FADE_MS) before it plays.
    const wait = TURN_MS + CLOSE_MS + 300 + FADE_MS
    await advance(wait - 1)
    expect(playMock).toHaveBeenCalledTimes(0)
    await advance(1)
    expect(playMock).toHaveBeenCalledTimes(1) // the fake play also fires `playing`
    expect(root()).toHaveAttribute('data-opening')
    await advance(HOLD_MS + POP_MS + 100 - 1)
    expect(root()).toHaveAttribute('data-opening')
    await advance(1)
    expect(root()).not.toHaveAttribute('data-opening')
  })

  it('hands over the controls when a room resolves the play without starting the picture', async () => {
    // A paused Lounge Room: the room decides, so the automatic play after the loading screen does nothing.
    const held: RoomSync = { attach: () => {}, userPlay: () => video().play(), userPause: () => video().pause(), userSeek: () => {}, userSkip: () => 0 }
    await open(undefined, held)
    await fire(video(), 'loadeddata')
    await advance(TURN_MS + CLOSE_MS + 300 + FADE_MS + 10)
    expect(playMock).not.toHaveBeenCalled()
    expect(root()).not.toHaveAttribute('data-opening')
    expect(root()).toHaveAttribute('data-up')
  })

  it('says which title loads, until its first picture', async () => {
    await open()
    expect(screen.getByTestId('loading')).toHaveTextContent('m1')
    await fire(video(), 'loadeddata')
    expect(screen.getByTestId('loading')).toBeEmptyDOMElement()
  })

  it('a player that closes while it loads says that nothing loads', async () => {
    await open()
    await act(async () => { screen.getByRole('button', { name: 'Back' }).click() })
    expect(document.querySelector('video')).toBeNull()
    expect(screen.getByTestId('loading')).toBeEmptyDOMElement()
  })

  it.each([true, false])('the end of the opening brings the controls up only after a move (moved: %s)', async (moved) => {
    reduce(false)
    await open()
    await advance(IDLE_WAIT) // the menus report "closed" when they mount, and that counts as a move
    await fire(video(), 'loadeddata')
    await advanceUntil(() => root().getAttribute('data-opening') === 'out', OPENING_MS)
    if (moved) fireEvent(root(), Object.assign(new MouseEvent('pointermove', { bubbles: true }), { pointerType: 'mouse' }))
    expect(root()).toHaveAttribute('data-opening') // the play button still has the screen to itself
    await advanceUntil(() => !root().hasAttribute('data-opening'), OPENING_MS)
    expect(root().hasAttribute('data-up')).toBe(moved)
    await advance(IDLE_WAIT)
    expect(root()).not.toHaveAttribute('data-up')
  })

  it('the menus that mount with the player do not count as a move', async () => {
    reduce(false)
    await open()
    await fire(video(), 'loadeddata')
    await advanceUntil(() => !root().hasAttribute('data-opening'), OPENING_MS)
    expect(root()).not.toHaveAttribute('data-up')
  })

  describe('the saved tracks', () => {
    const track = (type: string, number: number, language: string, codec = 'webvtt') => ({ type, number, language, codec, default: false, forced: false })
    const file = { id: 'f1', playable: true, tracks: [track('audio', 1, 'en', 'aac'), track('audio', 2, 'de', 'aac'), track('subtitle', 1, 'en'), track('subtitle', 2, 'de')] }
    const asked = () => vi.mocked(requestPlayback).mock.calls.map(([, choice]) => ({ subtitle: choice?.subtitle, audio: choice?.audio }))
    beforeEach(() => { vi.mocked(loadFiles).mockResolvedValue({ kind: 'movie', files: [file] } as never) })
    afterEach(() => {
      vi.mocked(loadFiles).mockResolvedValue({ files: [] } as never)
      vi.mocked(loadSubtitle).mockResolvedValue(null)
      vi.mocked(loadItemAudio).mockResolvedValue(null)
    })

    it('the stream waits for both choices and the file, then starts once with them', async () => {
      let answer: (v: string) => void = () => {}
      vi.mocked(loadSubtitle).mockResolvedValue({ pick: { track: 2 }, fileId: 'f1' })
      vi.mocked(loadItemAudio).mockReturnValue(new Promise((r) => { answer = r }))
      await open()
      await advance(50)
      expect(asked()).toEqual([])
      answer('de')
      await advance(50)
      expect(asked()).toEqual([{ subtitle: { track: 2 }, audio: 'de' }])
    })

    it.each([
      ['a track of another file', { pick: { track: 2 }, fileId: 'f0' }, undefined],
      ['a track that the file does not have', { pick: { track: 7 }, fileId: 'f1' }, undefined],
      ['Off, whatever the file', { pick: { off: true as const } }, { off: true }],
    ])('%s', async (_, saved, want) => {
      vi.mocked(loadSubtitle).mockResolvedValue(saved)
      await open()
      await advance(50)
      expect(asked()).toEqual([{ subtitle: want, audio: undefined }])
    })

    it('the track in the address wins over the saved one', async () => {
      vi.mocked(loadSubtitle).mockResolvedValue({ pick: { track: 2 }, fileId: 'f1' })
      await open('/watch/m1?title=Movie&subtitle=track:1')
      await advance(50)
      expect(asked()).toEqual([{ subtitle: { track: 1 }, audio: undefined }])
    })

    it('a choice that fails to load does not hold the stream', async () => {
      vi.mocked(loadSubtitle).mockRejectedValue(new Error('no'))
      vi.mocked(loadItemAudio).mockResolvedValue('de')
      await open()
      await advance(50)
      expect(asked()).toEqual([{ subtitle: undefined, audio: 'de' }])
    })

    it('a choice that is read again later does not change the track', async () => {
      vi.mocked(loadItemAudio).mockResolvedValue('de')
      const client = await open()
      await advance(50)
      await act(async () => { client.setQueryData(['item-audio', 'm1'], 'en'); client.setQueryData(['item-subtitle', 'm1'], { pick: { track: 2 }, fileId: 'f1' }) })
      await advance(50)
      expect(asked()).toEqual([{ subtitle: undefined, audio: 'de' }])
    })
  })

  it('shows the room farewell in the player', async () => {
    try {
      await opened()
      expect(screen.queryByText('The room ended.')).toBeNull()
      farewellState.text = 'The room ended.' // the host ends the room while this viewer watches
      await fire(video(), 'pause') // any render of the player picks it up (a timeupdate draws only the seek bar)
      expect(screen.getByText('The room ended.')).toBeInTheDocument()
    } finally { farewellState.text = null }
  })

  describe('quality change', () => {
    const change = async () => {
      vi.mocked(requestPlayback).mockResolvedValue({ url: '/stream/b.m3u8', mode: 'transcode', segments: NO_SEGMENTS, tracks: { audio: 1 } } as never)
      await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Video quality' })) })
      await advance(0)
      const items = screen.getAllByRole('menuitemradio')
      await act(async () => { fireEvent.click(items.find((i) => /720/.test(i.textContent ?? '')) ?? items[1]!) })
      await advance(0)
    }
    it('keeps the position and plays on if it was playing', async () => {
      await opened()
      await fire(video(), 'loadedmetadata')
      setTime(video(), 42)
      expect(vi.mocked(attachPlayback)).toHaveBeenCalledTimes(1)
      playMock.mockClear()
      await change()
      expect(vi.mocked(requestPlayback)).toHaveBeenLastCalledWith('m1', expect.objectContaining({ quality: expect.not.stringMatching(/^original$/) }))
      expect(vi.mocked(attachPlayback)).toHaveBeenCalledTimes(2)
      setTime(video(), 0) // the new stream starts from nothing
      await fire(video(), 'loadedmetadata')
      expect(video().currentTime).toBe(42)
      expect(playMock).toHaveBeenCalledTimes(1)
    })
    it('stays paused if it was paused', async () => {
      await opened()
      video().pause()
      await fire(video(), 'loadedmetadata')
      setTime(video(), 42)
      playMock.mockClear()
      await change()
      expect(vi.mocked(attachPlayback)).toHaveBeenCalledTimes(2)
      setTime(video(), 0)
      await fire(video(), 'loadedmetadata')
      expect(video().currentTime).toBe(42)
      expect(playMock).not.toHaveBeenCalled()
    })
  })

  it('toggles with Space and K once the opening is gone, and not before', async () => {
    reduce(false) // with reduced motion the opening ends at once
    await open()
    await fire(video(), 'loadeddata')
    key(' '); key('k') // the loading screen is up
    expect(playMock).not.toHaveBeenCalled()
    expect(pauseMock).toHaveBeenCalledTimes(1) // only the intro's own hold
    await advance(TURN_MS + CLOSE_MS + 300 + FADE_MS + 10)
    expect(playMock).toHaveBeenCalledTimes(1)
    key(' ') // the opening button is still up
    expect(pauseMock).toHaveBeenCalledTimes(1)
    await advance(HOLD_MS + POP_MS + 100 + 10)
    key(' ')
    expect(pauseMock).toHaveBeenCalledTimes(2)
    expect(video().paused).toBe(true)
    key('k')
    expect(playMock).toHaveBeenCalledTimes(2)
    expect(video().paused).toBe(false)
  })

  it('a text field in the player keeps its keys: typing is not a shortcut', async () => {
    await opened()
    setTime(video(), 5)
    const field = document.createElement('input')
    root().appendChild(field)
    for (const k of ['l', 'j', 'k', ' ', 'ArrowRight']) fireEvent.keyDown(field, { key: k })
    expect(video().currentTime).toBe(5)
    expect(pauseMock).toHaveBeenCalledTimes(1) // only the intro's own hold
    field.remove()
  })

  it('an episode that ends offers the next one: Play now opens it in place, and Esc then leaves the player in one step', async () => {
    answerWith({ next_episode: NEXT })
    await opened('/watch/e1?title=One', null, ['/title/s1'])
    await fire(video(), 'ended')
    const prompt = screen.getByRole('alertdialog', { name: 'Up next' })
    expect(prompt).toHaveTextContent('Next episode in 10 s: Two')
    fireEvent.click(within(prompt).getByRole('button', { name: 'Play now' }))
    await advance(0)
    expect(screen.getByTestId('where')).toHaveTextContent('/watch/e2')
    vi.spyOn(window.history, 'length', 'get').mockReturnValue(2) // the player goes Back only when there is a page to go back to
    key('Escape')
    await advance(0)
    expect(screen.getByTestId('where')).toHaveTextContent('/title/s1')
  })

  it('the next episode starts by itself after the countdown; Cancel keeps the player where it is', async () => {
    answerWith({ next_episode: NEXT })
    await opened('/watch/e1?title=One')
    await fire(video(), 'ended')
    fireEvent.click(within(screen.getByRole('alertdialog', { name: 'Up next' })).getByRole('button', { name: 'Cancel' }))
    expect(screen.queryByRole('alertdialog', { name: 'Up next' })).toBeNull()
    await act(() => vi.advanceTimersByTimeAsync(11_000))
    expect(screen.getByTestId('where')).toHaveTextContent('/watch/e1')
    // Played again to the end: the prompt is back, and at zero the next episode opens.
    await act(() => video().play())
    await fire(video(), 'ended')
    expect(screen.getByRole('alertdialog', { name: 'Up next' })).toBeInTheDocument()
    // The countdown is a 1 s interval: step in seconds (1 ms steps over 10 s are slow enough to time out in the full run).
    for (let i = 0; i < 10; i++) await act(() => vi.advanceTimersByTimeAsync(1000))
    expect(screen.getByTestId('where')).toHaveTextContent('/watch/e2')
  })

  it('the card says which episodes are not in the library, then counts down to the next one', async () => {
    answerWith({ next_episode: { ...NEXT, number: 5, skipped: [MISSING] } })
    await opened('/watch/e1?title=One')
    await fire(video(), 'ended')
    expect(screen.getByRole('alertdialog', { name: 'Up next' })).toHaveTextContent('S1 E4 is not in your library. Up next: S1 E5.Next episode in 10 s: Two')
  })

  it('with no episode to play, a missing one is said, and nothing counts down or starts', async () => {
    answerWith({ next_missing: MISSING })
    await opened('/watch/e1?title=One')
    await fire(video(), 'ended')
    const card = screen.getByRole('alertdialog', { name: 'Next episode' })
    expect(card).toHaveTextContent('The next episode, S1 E4, is not in your library.')
    await act(() => vi.advanceTimersByTimeAsync(30_000))
    expect(screen.getByTestId('where')).toHaveTextContent('/watch/e1')
    expect(screen.getByRole('alertdialog', { name: 'Next episode' })).toBe(card)
    fireEvent.click(within(card).getByRole('button', { name: 'Close' }))
    expect(screen.queryByRole('alertdialog')).toBeNull()
  })

  it('a skip button shows only inside a segment, is reachable by keys and name, and jumps to the end of the block', async () => {
    answerWith({ segments: [{ kind: 'intro', start_ms: 30_000, end_ms: 90_000, final: false }, { kind: 'credits', start_ms: 500_000, end_ms: 540_000, final: false }] })
    await opened('/watch/e1?title=One')
    const at = (t: number) => { setTime(video(), t); return fire(video(), 'timeupdate') }
    await at(10)
    expect(screen.queryByRole('button', { name: /^Skip / })).toBeNull()
    await at(40)
    const intro = screen.getByRole('button', { name: 'Skip intro' })
    intro.focus()
    expect(intro).toHaveFocus()
    fireEvent.click(intro)
    expect(video().currentTime).toBe(90)
    expect(screen.queryByRole('button', { name: /^Skip / })).toBeNull()
    await at(510)
    fireEvent.click(screen.getByRole('button', { name: 'Skip credits' }))
    expect(video().currentTime).toBe(540) // the scene after the block, not the end of the file
  })

  it('the final credits bring the Up Next prompt in place of the skip button', async () => {
    answerWith({ next_episode: NEXT, segments: [{ kind: 'credits', start_ms: 570_000, end_ms: null, final: true }] })
    await opened('/watch/e1?title=One')
    setTime(video(), 580)
    await fire(video(), 'timeupdate')
    expect(screen.getByRole('alertdialog', { name: 'Up next' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Skip credits' })).toBeNull()
    fireEvent.click(within(screen.getByRole('alertdialog', { name: 'Up next' })).getByRole('button', { name: 'Cancel' }))
    // Turned down: the credits play on, and their button runs to the end of the file (`end_ms` null).
    fireEvent.click(screen.getByRole('button', { name: 'Skip credits' }))
    expect(video().currentTime).toBe(600)
  })

  it('a movie, or the last episode, shows no prompt at the end', async () => {
    await opened('/watch/m1?title=Movie')
    await fire(video(), 'ended')
    expect(screen.queryByRole('alertdialog', { name: 'Up next' })).toBeNull()
  })

  it('skips with J, L and the arrows, clamped to the video', async () => {
    await opened()
    setTime(video(), 5)
    key('l'); expect(video().currentTime).toBe(15)
    key('j'); expect(video().currentTime).toBe(5)
    key('j'); expect(video().currentTime).toBe(0)
    key('ArrowRight'); expect(video().currentTime).toBe(5)
    setTime(video(), 598)
    key('ArrowRight'); expect(video().currentTime).toBe(600)
  })

  it('seeks only when the pointer is released on the bar', async () => {
    await opened()
    fake(video()).duration = 600
    await fire(video(), 'loadedmetadata')
    const track = document.querySelector('.pl-track') as HTMLElement
    track.getBoundingClientRect = () => ({ left: 0, width: 200, top: 0, right: 200, bottom: 10, height: 10, x: 0, y: 0, toJSON() {} })
    track.setPointerCapture = vi.fn()
    fireEvent.pointerDown(track, { clientX: 50, pointerId: 1 })
    fireEvent.pointerMove(track, { clientX: 80, pointerId: 1 })
    expect(video().currentTime).toBe(0)
    fireEvent.pointerUp(track, { clientX: 100, pointerId: 1 })
    expect(video().currentTime).toBe(300)
  })

  it('a touch tap on the picture shows or hides the controls and never plays or pauses; a mouse click still pauses', async () => {
    await opened()
    await advanceUntil(() => !document.querySelector('.pl')!.hasAttribute('data-up'), IDLE_WAIT)
    expect(root()).not.toHaveAttribute('data-up') // playing, the controls have gone
    playMock.mockClear(); pauseMock.mockClear()
    const touchTap = () => { fireEvent.pointerDown(video(), { pointerType: 'touch', pointerId: 2 }); fireEvent.click(video()) }
    touchTap()
    expect(root()).toHaveAttribute('data-up')
    touchTap()
    expect(root()).not.toHaveAttribute('data-up')
    expect(pauseMock).not.toHaveBeenCalled()
    expect(playMock).not.toHaveBeenCalled()
    // A tap on a control acts on it and leaves the controls up.
    touchTap()
    fireEvent.click(screen.getByRole('button', { name: 'Back 10 seconds' }))
    expect(root()).toHaveAttribute('data-up')
    // A mouse click on the picture pauses, as before.
    fireEvent.pointerDown(video(), { pointerType: 'mouse', pointerId: 1 })
    fireEvent.click(video())
    expect(pauseMock).toHaveBeenCalledTimes(1)
  })

  /** A file with an English and a Spanish text subtitle, moss answering each pick with that track, and a video whose
      stream lists both as text tracks. Returns the two tracks. */
  async function withTwoSubtitles() {
    vi.mocked(loadFiles).mockImplementation(async () => ({ kind: 'episode', files: [{
      id: 'f1', container: 'mkv', duration_ms: 600_000, size: 1, playable: true,
      tracks: [
        { type: 'video', number: 0, codec: 'h264', default: true, forced: false },
        { type: 'audio', number: 1, codec: 'aac', language: 'eng', default: true, forced: false },
        { type: 'subtitle', number: 2, codec: 'subrip', language: 'eng', default: true, forced: false },
        { type: 'subtitle', number: 3, codec: 'subrip', language: 'spa', default: false, forced: false },
      ],
    }] }))
    vi.mocked(requestPlayback).mockImplementation(async (_id, choice) => {
      const pick = choice?.subtitle
      if (pick && 'off' in pick) return { url: '/stream/a.m3u8', mode: 'remux', segments: NO_SEGMENTS, tracks: { audio: 1 } } as Awaited<ReturnType<typeof requestPlayback>>
      const n = pick && 'track' in pick ? pick.track : 2
      return { url: '/stream/a.m3u8', mode: 'remux', segments: NO_SEGMENTS, tracks: { audio: 1, subtitle: n }, subtitle: { format: 'vtt', segments: { playlist_url: `/s${n}.m3u8`, segment_url: `/s${n}-{index}.vtt`, first_index: 0, lookback_ms: 30000 } } } as Awaited<ReturnType<typeof requestPlayback>>
    })
    vi.spyOn(globalThis, 'fetch').mockImplementation(() => new Promise(() => {})) // the page's WebVTT layer never gets its segments
    await opened()
    const eng = { kind: 'subtitles', language: 'eng', mode: 'disabled' as TextTrackMode }
    const spa = { kind: 'subtitles', language: 'spa', mode: 'disabled' as TextTrackMode }
    const tracks = [eng, spa]
    const list = Object.assign(new EventTarget(), { length: 2, 0: eng, 1: spa, [Symbol.iterator]: () => tracks[Symbol.iterator]() })
    Object.defineProperty(video(), 'textTracks', { configurable: true, get: () => list })
    return { eng, spa }
  }
  afterEach(() => { vi.mocked(loadFiles).mockImplementation(async () => ({ kind: 'movie', files: [] })); vi.mocked(requestPlayback).mockReset().mockImplementation(async () => ({ url: '/stream/a.m3u8', mode: 'remux', segments: NO_SEGMENTS, tracks: { audio: 1 } }) as Awaited<ReturnType<typeof requestPlayback>>) })

  it("Safari's own full-screen player (iPhone): only the picked track shows while in it, all go back on leaving, and the stream is not reloaded", async () => {
    const { eng, spa } = await withTwoSubtitles()
    const loads = vi.mocked(requestPlayback).mock.calls.length
    const streams = vi.mocked(attachPlayback).mock.calls.length
    await fire(video(), 'webkitbeginfullscreen')
    expect([eng.mode, spa.mode]).toEqual(['showing', 'disabled'])
    await fire(video(), 'webkitendfullscreen')
    expect([eng.mode, spa.mode]).toEqual(['disabled', 'disabled'])
    expect(vi.mocked(requestPlayback).mock.calls.length).toBe(loads)
    expect(vi.mocked(attachPlayback).mock.calls.length).toBe(streams)
  })

  it('on an AirPlay screen a new subtitle pick shows the other stream track and does not reload the stream; Off shows none', async () => {
    let wireless = false
    patch('webkitShowPlaybackTargetPicker', { value: vi.fn(), writable: true })
    patch('webkitCurrentPlaybackTargetIsWireless', { get: () => wireless })
    const { eng, spa } = await withTwoSubtitles()
    const streams = vi.mocked(attachPlayback).mock.calls.length
    wireless = true
    await fire(video(), 'webkitcurrentplaybacktargetiswirelesschanged')
    expect([eng.mode, spa.mode]).toEqual(['showing', 'disabled'])
    const loads = vi.mocked(requestPlayback).mock.calls.length
    fireEvent.click(screen.getByRole('button', { name: 'Subtitles' }))
    fireEvent.click(screen.getByRole('menuitemradio', { name: /^Spanish/ }))
    await advance(0)
    expect(vi.mocked(requestPlayback).mock.calls.length).toBe(loads + 1)
    expect(vi.mocked(requestPlayback).mock.calls.at(-1)?.[1]?.subtitle).toEqual({ track: 3 })
    expect([eng.mode, spa.mode]).toEqual(['disabled', 'showing'])
    fireEvent.click(screen.getByRole('button', { name: 'Subtitles' }))
    fireEvent.click(screen.getByRole('menuitemradio', { name: 'Off' }))
    await advance(0)
    expect([eng.mode, spa.mode]).toEqual(['disabled', 'disabled'])
    expect(vi.mocked(attachPlayback).mock.calls.length).toBe(streams)
  })

  it('names what plays to the system (the AirPlay screen shows it), and takes the name back when it closes', async () => {
    document.title = 'kownip'
    const session: { metadata: unknown } = { metadata: null }
    Object.defineProperty(navigator, 'mediaSession', { configurable: true, value: session })
    vi.stubGlobal('MediaMetadata', class { constructor(init: object) { Object.assign(this, init) } })
    try {
      await open('/watch/e1?title=Pilot&sub=Show%20%C2%B7%20S1%20E1')
      expect(session.metadata).toMatchObject({ title: 'Pilot', artist: 'Show · S1 E1' })
      expect(document.title).toBe('Pilot · Show · S1 E1')
      cleanup()
      expect(session.metadata).toBeNull()
      expect(document.title).toBe('kownip')
    } finally { delete (navigator as unknown as { mediaSession?: unknown }).mediaSession }
  })

  describe('the cast button', () => {
    const remote = { watchAvailability: vi.fn(), cancelWatchAvailability: vi.fn(() => Promise.resolve()), prompt: vi.fn(() => Promise.resolve()) }
    const screens = (found: boolean) => remote.watchAvailability.mockImplementation((cb: (a: boolean) => void) => { cb(found); return Promise.resolve(1) })
    beforeEach(() => { screens(true); Object.defineProperty(HTMLMediaElement.prototype, 'remote', { configurable: true, get: () => remote }) })
    afterEach(() => { delete (HTMLMediaElement.prototype as unknown as { remote?: unknown }).remote })

    it('at phone width is in the top row, not in the bottom row', async () => {
      await open() // every media query matches here: a phone
      expect(screen.getByRole('button', { name: 'Cast' })).toBeDisabled() // nothing to cast yet
      cleanup()
      await opened()
      expect(within(root().querySelector<HTMLElement>('.pl-head')!).getByRole('button', { name: 'Cast' })).toBeInTheDocument()
      expect(within(root().querySelector<HTMLElement>('.pl-foot')!).queryByRole('button', { name: /^Cast/ })).toBeNull()
    })

    it('on a wide screen is in the bottom row', async () => {
      vi.stubGlobal('matchMedia', (query: string) => ({ matches: query.includes('reduce'), media: query, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {}, onchange: null, dispatchEvent: () => false }))
      await opened()
      expect(within(root().querySelector<HTMLElement>('.pl-foot')!).getByRole('button', { name: 'Cast to a screen' })).toBeInTheDocument()
      expect(within(root().querySelector<HTMLElement>('.pl-head')!).queryByRole('button', { name: 'Cast' })).toBeNull()
    })

    it('is not there when no screen is found', async () => {
      screens(false)
      await opened()
      expect(screen.queryByRole('button', { name: /^(Cast|AirPlay)/ })).toBeNull()
    })
  })

  it('pauses on a click while the picture is loading', async () => {
    await opened()
    await fire(video(), 'waiting')
    playMock.mockClear(); pauseMock.mockClear()
    fireEvent.click(video())
    expect(pauseMock).toHaveBeenCalledTimes(1)
    expect(playMock).not.toHaveBeenCalled()
  })

  describe('a browser that blocks sound', () => {
    it('plays muted when the first play is refused', async () => {
      playResults = ['reject', 'ok']
      await opened()
      expect(playMock).toHaveBeenCalledTimes(2)
      expect(video().muted).toBe(true)
      expect(screen.getByRole('button', { name: 'Unmute' })).toBeInTheDocument()
    })
    it('does not throw when both plays are refused', async () => {
      playResults = ['reject', 'reject']
      // The opening stays on: the picture never plays.
      await open()
      await fire(video(), 'loadeddata')
      await advanceUntil(() => playMock.mock.calls.length === 2, OPENING_MS)
      await advance(0)
      expect(playMock).toHaveBeenCalledTimes(2)
      expect(video().paused).toBe(true)
    })
  })
})

describe('a file that moss is still preparing', () => {
  const preparing = () => new ApiError(503, 'preparing', 'Preparing', undefined, 5)
  const ok = { url: '/stream/a.m3u8', mode: 'remux', segments: NO_SEGMENTS, tracks: { audio: 1 } } as Awaited<ReturnType<typeof requestPlayback>>
  const run = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms))
  afterEach(() => { vi.mocked(requestPlayback).mockReset().mockImplementation(async () => ok) })

  it('shows that it prepares, sends the same request after Retry-After, then plays', async () => {
    vi.mocked(requestPlayback).mockRejectedValueOnce(preparing()).mockResolvedValueOnce(ok)
    await open()
    expect(screen.getByText('Preparing this file for its first play…')).toBeInTheDocument()
    expect(requestPlayback).toHaveBeenCalledTimes(1)
    await run(5000)
    expect(requestPlayback).toHaveBeenCalledTimes(2)
    expect(vi.mocked(requestPlayback).mock.calls[1]).toEqual(vi.mocked(requestPlayback).mock.calls[0])
    expect(attachPlayback).toHaveBeenCalledWith(video(), '/stream/a.m3u8', expect.any(Function))
    expect(screen.queryByText('Preparing this file for its first play…')).toBeNull()
  })

  it('sends no more requests after the player closes', async () => {
    vi.mocked(requestPlayback).mockRejectedValue(preparing())
    await open()
    expect(requestPlayback).toHaveBeenCalledTimes(1)
    cleanup()
    await run(60_000)
    expect(requestPlayback).toHaveBeenCalledTimes(1)
  })

  it('fails after 5 minutes of preparing', async () => {
    vi.mocked(requestPlayback).mockRejectedValue(preparing())
    await open()
    for (let i = 0; i < 60; i++) await run(5000)
    expect(screen.getByText('This file is taking too long to prepare. Try again later.')).toBeInTheDocument()
    const calls = vi.mocked(requestPlayback).mock.calls.length
    await run(60_000)
    expect(requestPlayback).toHaveBeenCalledTimes(calls)
  })
})

describe('a file whose source is not available', () => {
  const unavailable = (reason: string, message = 'The source is gone') => new ApiError(503, 'source_unavailable', message, { reason })
  const ok = { url: '/stream/a.m3u8', mode: 'remux', segments: NO_SEGMENTS, tracks: { audio: 1 } } as Awaited<ReturnType<typeof requestPlayback>>
  afterEach(() => {
    vi.mocked(requestPlayback).mockReset().mockImplementation(async () => ok)
    vi.mocked(loadFiles).mockReset().mockImplementation(async () => ({ kind: 'movie', files: [] }))
  })

  it.each([
    ['provider_removed', 'episode', "This episode streams from a Usenet provider that's no longer set up. An admin can add it back under Download clients, or download it again."],
    ['provider_removed', 'movie', "This film streams from a Usenet provider that's no longer set up. An admin can add it back under Download clients, or download it again."],
    ['torrent_removed', 'movie', "This film streamed from a torrent that's no longer in kownip's torrent client. Download it again to play it."],
    ['engine_stopped', 'episode', "The download engine that streams this episode isn't running. Try again after kownip restarts."],
    ['provider_unreachable', 'episode', "The provider for this episode can't be reached right now. Try again in a few minutes."],
  ] as const)('says why for %s (%s)', async (reason, kind, text) => {
    vi.mocked(loadFiles).mockResolvedValue({ kind, files: [] })
    vi.mocked(requestPlayback).mockRejectedValue(unavailable(reason))
    await open()
    expect(screen.getByText(text)).toBeInTheDocument()
    expect(screen.queryByText(/Failed to probe/)).toBeNull()
  })

  it('says "file" when the kind is not known', async () => {
    vi.mocked(loadFiles).mockRejectedValue(new ApiError(500, 'internal', 'boom'))
    vi.mocked(requestPlayback).mockRejectedValue(unavailable('engine_stopped'))
    await open()
    expect(screen.getByText("The download engine that streams this file isn't running. Try again after kownip restarts.")).toBeInTheDocument()
  })

  it("shows moss's message for a reason it does not know", async () => {
    vi.mocked(requestPlayback).mockRejectedValue(unavailable('disk_on_fire', 'The source disk is on fire.'))
    await open()
    expect(screen.getByText('The source disk is on fire.')).toBeInTheDocument()
  })

  it('does not retry by itself; Retry asks again', async () => {
    vi.mocked(requestPlayback).mockRejectedValue(unavailable('provider_unreachable'))
    await open()
    expect(requestPlayback).toHaveBeenCalledTimes(1)
    await act(() => vi.advanceTimersByTimeAsync(10 * 60_000))
    expect(requestPlayback).toHaveBeenCalledTimes(1)
    vi.mocked(requestPlayback).mockResolvedValue(ok)
    fireEvent.click(screen.getByRole('button', { name: 'Retry' }))
    await advance(0)
    expect(requestPlayback).toHaveBeenCalledTimes(2)
    expect(attachPlayback).toHaveBeenCalledWith(video(), '/stream/a.m3u8', expect.any(Function))
  })
})

describe('a room that only the host controls', () => {
  const inRoom = (me: string, o: Partial<Lounge['room'] & object> = {}) => makeLounge({
    room: makeRoom({ settings: { ...makeRoom().settings, control: 'host' }, host: 'u1', ...o }),
    memberId: me,
    members: [makeMember(), makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam' })],
  })

  it('turns play, skip and seek off for a member', async () => {
    await opened('/watch/m1?title=Movie', inRoom('u2:d2'))
    for (const name of ['Back 10 seconds', 'Forward 10 seconds']) expect(screen.getByRole('button', { name })).toBeDisabled()
    expect(screen.getByRole('button', { name: /^(Play|Pause)$/ })).toBeDisabled()
    const seekBar = screen.getByRole('slider', { name: 'Seek' })
    expect(seekBar).toHaveAttribute('aria-disabled', 'true')
    expect(seekBar).toHaveAttribute('title', expect.stringMatching(/host/))
    // The keys are blocked in the lounge transport (driver.test.ts).
    // Volume stays the member's own.
    expect(screen.getByRole('button', { name: /mute/i })).toBeEnabled()
  })

  it('leaves them on for the host', async () => {
    await opened('/watch/m1?title=Movie', inRoom('u1:d1'))
    expect(screen.getByRole('button', { name: 'Forward 10 seconds' })).toBeEnabled()
    expect(screen.getByRole('slider', { name: 'Seek' })).not.toHaveAttribute('aria-disabled')
  })

  it('leaves them on for the acting host', async () => {
    await opened('/watch/m1?title=Movie', inRoom('u2:d2', { acting_host: 'u2:d2' }))
    expect(screen.getByRole('button', { name: 'Forward 10 seconds' })).toBeEnabled()
  })
})
