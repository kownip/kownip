import { afterEach, describe, expect, it, test, vi } from 'vitest'
import { parsePlaylist, segmentAt, startFeed, wanted, type SegmentRange, type SubtitleSegments } from './feed'

const playlist = (lengths: number[]) =>
  `#EXTM3U\n#EXT-X-TARGETDURATION:60\n${lengths.map((l, i) => `#EXTINF:${l},\nseg-${i}.vtt`).join('\n')}\n#EXT-X-ENDLIST\n`
const even = (count: number, length: number): SegmentRange[] => Array.from({ length: count }, (_, i) => ({ start: i * length, end: (i + 1) * length }))

describe('parsePlaylist', () => {
  it('turns EXTINF durations into ranges on the media clock', () => {
    expect(parsePlaylist(playlist([6, 4.5, 6]))).toEqual([{ start: 0, end: 6 }, { start: 6, end: 10.5 }, { start: 10.5, end: 16.5 }])
  })
  it('reads a playlist with no segments as empty', () => {
    expect(parsePlaylist('#EXTM3U\n#EXT-X-ENDLIST\n')).toEqual([])
  })
})

describe('segmentAt', () => {
  const r = even(3, 10)
  it('finds the segment under the playhead, a boundary in the later one', () => {
    expect(segmentAt(r, 0)).toBe(0)
    expect(segmentAt(r, 9.99)).toBe(0)
    expect(segmentAt(r, 10)).toBe(1)
  })
  it('keeps to the first and the last segment outside the playlist', () => {
    expect(segmentAt(r, -1)).toBe(0)
    expect(segmentAt(r, 99)).toBe(2)
    expect(segmentAt([], 5)).toBe(-1)
  })
})

describe('wanted', () => {
  const r = even(10, 10)
  it('is the target, then two ahead, then the lookback nearest first', () => {
    expect(wanted(r, 55, 30)).toEqual([5, 6, 7, 4, 3, 2])
  })
  it('has no lookback at the start and no ahead past the end', () => {
    expect(wanted(r, 0, 30)).toEqual([0, 1, 2])
    expect(wanted(r, 95, 30)).toEqual([9, 8, 7, 6])
  })
})

// The feed --------------------------------------------------------------------------------------------------------------

let n = 0
/** A track with a fresh URL, so the feed's cache of the last track does not carry over from another test. */
function track(): SubtitleSegments {
  n++
  return { playlist_url: `/s${n}/subs.m3u8`, segment_url: `/s${n}/seg-{index}.vtt`, first_index: 0, lookback_ms: 30000 }
}

/** A video element whose playhead and ready state the test sets. */
function video(at = 0, ready = 1) {
  const el = document.createElement('video')
  Object.defineProperty(el, 'currentTime', { value: at, writable: true })
  Object.defineProperty(el, 'readyState', { value: ready, writable: true })
  return el
}
function seek(el: HTMLVideoElement, at: number) {
  el.currentTime = at
  el.dispatchEvent(new Event('seeking'))
}

type Answer = Response | Promise<Response> | 'hold'
interface Call { url: string; signal: AbortSignal; release: (res: Response) => void }

/** A fetch that answers the playlist with `list` and each segment with what `answer` gives for its number. `hold` keeps the
    request open until the test releases it (or the feed aborts it). */
function serve(list: string, answer: (index: number, attempt: number) => Answer = () => new Response('WEBVTT\n')) {
  const calls: Call[] = []
  const attempts = new Map<number, number>()
  vi.spyOn(globalThis, 'fetch').mockImplementation((input, init) => {
    const url = String(input)
    const signal = init!.signal!
    if (url.endsWith('.m3u8')) return Promise.resolve(new Response(list))
    const index = Number(/seg-(\d+)/.exec(url)![1])
    const attempt = attempts.get(index) ?? 0
    attempts.set(index, attempt + 1)
    return new Promise<Response>((resolve, reject) => {
      calls.push({ url, signal, release: resolve })
      signal.addEventListener('abort', () => reject(signal.reason))
      const a = answer(index, attempt)
      if (a !== 'hold') void Promise.resolve(a).then(resolve)
    })
  })
  const segmentsAsked = () => calls.map((c) => Number(/seg-(\d+)/.exec(c.url)![1]))
  return { calls, segmentsAsked }
}

const settle = () => new Promise((r) => setTimeout(r, 0))

afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks() })

function feed(el: HTMLVideoElement, segments: SubtitleSegments, onSegment: (text: string) => number = () => 0) {
  const abort = new AbortController()
  const onFail = vi.fn()
  const texts: string[] = []
  startFeed({ video: el, segments, signal: abort.signal, onFail, onSegment: (t) => { texts.push(t); return onSegment(t) } })
  return { abort, onFail, texts }
}

test('at the start it fetches the segment under the playhead and two ahead, two at a time', async () => {
  const net = serve(playlist(Array(10).fill(10)), () => 'hold')
  feed(video(0), track())
  await settle()
  expect(net.segmentsAsked()).toEqual([0, 1])
  net.calls[0]!.release(new Response('WEBVTT\n'))
  await settle()
  expect(net.segmentsAsked()).toEqual([0, 1, 2])
})

test('a resume waits for the playhead and then fetches like a seek: target, ahead, then lookback', async () => {
  const net = serve(playlist(Array(10).fill(10)))
  const el = video(0, 0) // no metadata yet: the player has not moved to the resume point
  feed(el, track())
  await settle()
  expect(net.segmentsAsked()).toEqual([])
  seek(el, 55)
  await vi.waitFor(() => expect(net.segmentsAsked()).toEqual([5, 6, 7, 4, 3, 2]))
})

test('after a seek it fetches target, ahead and lookback, and never a segment it has', async () => {
  const net = serve(playlist(Array(10).fill(10)))
  const el = video(0)
  const { texts } = feed(el, track())
  await vi.waitFor(() => expect(net.segmentsAsked()).toEqual([0, 1, 2]))
  seek(el, 55)
  await vi.waitFor(() => expect(net.segmentsAsked()).toEqual([0, 1, 2, 5, 6, 7, 4, 3]))
  seek(el, 5)
  el.dispatchEvent(new Event('timeupdate'))
  await settle()
  expect(net.segmentsAsked()).toEqual([0, 1, 2, 5, 6, 7, 4, 3])
  expect(texts).toHaveLength(8)
})

test('a new feed of the same track uses the segments already fetched', async () => {
  const net = serve(playlist(Array(10).fill(10)))
  const segments = track()
  const one = feed(video(0), segments)
  await vi.waitFor(() => expect(one.texts).toHaveLength(3))
  one.abort.abort()
  const fetches = vi.mocked(fetch).mock.calls.length
  const two = feed(video(0), segments)
  await vi.waitFor(() => expect(two.texts).toHaveLength(3))
  expect(vi.mocked(fetch).mock.calls.length).toBe(fetches)
  expect(net.segmentsAsked()).toEqual([0, 1, 2])
})

test('a 503 is tried again after a wait, and the segment then arrives', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const net = serve(playlist([10]), (_, attempt) => (attempt < 2 ? new Response('', { status: 503 }) : new Response('WEBVTT\n')))
  const { onFail, texts } = feed(video(0), track())
  await vi.advanceTimersByTimeAsync(0)
  expect(net.calls).toHaveLength(1)
  await vi.advanceTimersByTimeAsync(1000)
  expect(net.calls).toHaveLength(2)
  await vi.advanceTimersByTimeAsync(2000)
  expect(net.calls).toHaveLength(3)
  expect(texts).toEqual(['WEBVTT\n'])
  expect(onFail).not.toHaveBeenCalled()
})

test('a 503 after the last try is one failure', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const net = serve(playlist([10]), () => new Response('', { status: 503 }))
  const { onFail, texts } = feed(video(0), track())
  await vi.advanceTimersByTimeAsync(5000)
  expect(net.calls).toHaveLength(3)
  expect(onFail).toHaveBeenCalledTimes(1)
  expect(texts).toEqual([])
})

test('a 404 is one failure, not tried again', async () => {
  const net = serve(playlist([10, 10]), () => new Response('', { status: 404 }))
  const { onFail } = feed(video(0), track())
  await vi.waitFor(() => expect(net.calls).toHaveLength(2))
  await settle()
  expect(onFail).toHaveBeenCalledTimes(1)
})

test('a playlist that does not load is one failure', async () => {
  vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response('', { status: 500 }))
  const { onFail } = feed(video(0), track())
  await vi.waitFor(() => expect(onFail).toHaveBeenCalledTimes(1))
})

test('an abort stops the requests and reports no failure', async () => {
  const net = serve(playlist(Array(10).fill(10)), () => 'hold')
  const el = video(0)
  const { abort, onFail } = feed(el, track())
  await vi.waitFor(() => expect(net.calls).toHaveLength(2))
  abort.abort()
  await settle()
  expect(net.calls.every((c) => c.signal.aborted)).toBe(true)
  seek(el, 55)
  await settle()
  expect(net.calls).toHaveLength(2)
  expect(onFail).not.toHaveBeenCalled()
})

describe('the empty rule', () => {
  // Minute-long segments over 20 minutes; every segment is empty.
  const list = playlist(Array(20).fill(60))

  test('no notice for empty segments that cover less than 10 minutes, a notice once they cover 10', async () => {
    const net = serve(list)
    const el = video(0)
    const { onFail } = feed(el, track())
    await vi.waitFor(() => expect(net.segmentsAsked()).toEqual([0, 1, 2])) // 3 minutes
    seek(el, 300)
    await vi.waitFor(() => expect(net.calls).toHaveLength(7)) // 5, 6, 7 and the lookback 4: 7 minutes
    await settle()
    expect(onFail).not.toHaveBeenCalled()
    seek(el, 600)
    await vi.waitFor(() => expect(net.calls).toHaveLength(11)) // 10, 11, 12 and 9: 11 minutes
    await vi.waitFor(() => expect(onFail).toHaveBeenCalledTimes(1))
    seek(el, 900)
    await vi.waitFor(() => expect(net.calls).toHaveLength(15))
    await settle()
    expect(onFail).toHaveBeenCalledTimes(1)
  })

  test('no notice when a fetched segment holds a cue', async () => {
    const net = serve(list, (i) => new Response(i === 1 ? 'cue' : ''))
    const el = video(0)
    const { onFail } = feed(el, track(), (text) => (text ? 1 : 0))
    seek(el, 600) // before the playlist arrives: the first fetch is at 10 minutes
    await vi.waitFor(() => expect(net.calls).toHaveLength(4))
    seek(el, 120)
    await vi.waitFor(() => expect(net.calls).toHaveLength(8)) // 2, 3, 4 and the lookback 1
    seek(el, 900)
    await vi.waitFor(() => expect(net.calls).toHaveLength(12)) // 12 minutes, one cue in them
    await settle()
    expect(onFail).not.toHaveBeenCalled()
  })
})
