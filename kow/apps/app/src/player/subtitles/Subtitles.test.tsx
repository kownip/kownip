import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import CueLayer from './CueLayer'
import AssLayer from './AssLayer'
import type { SubtitleSegments } from './feed'

const jassub = vi.hoisted(() => ({
  made: [] as Array<{ subContent?: string; fonts?: unknown }>,
  processed: [] as string[],
  fonts: [] as Uint8Array[],
  redrawn: 0,
  destroyed: 0,
  // The file's fonts: the test hands each one over when it likes.
  onFont: undefined as ((font: Uint8Array) => void) | undefined,
}))
vi.mock('jassub', () => ({
  default: class {
    ready = Promise.resolve()
    renderer = {
      processData: (events: string) => { jassub.processed.push(events); return Promise.resolve() },
      addFonts: (fonts: Uint8Array[]) => { jassub.fonts.push(...fonts); return Promise.resolve(true) },
    }
    constructor(options: { subContent?: string }) { jassub.made.push(options) }
    resize() { jassub.redrawn++; return Promise.resolve() }
    destroy() { jassub.destroyed++; return Promise.resolve() }
  },
}))
vi.mock('./fonts', () => ({
  streamAttachmentFonts: (_: string, __: AbortSignal, onFont: (font: Uint8Array) => void) => {
    jassub.onFont = onFont
    return new Promise(() => {})
  },
  folderOf: () => '/v',
}))
vi.mock('@kow/shared', () => ({ SubtitleCue: ({ text }: { text: string }) => <div data-testid="cue">{text}</div> }))

const HEADER = `[Script Info]
ScriptType: v4.00+

[V4+ Styles]
Format: Name, Alignment
Style: Default,2

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
`
const line = (start: string, end: string, text: string) => `Dialogue: 0,${start},${end},Default,,0,0,0,,${text}`
const HELLO = line('0:00:01.00', '0:00:02.00', 'Hello')
const AGAIN = line('0:00:09.00', '0:00:12.00', 'Across the boundary')
const LATER = line('0:00:11.00', '0:00:13.00', 'Later')

let n = 0
/** A track with a fresh URL, so the feed's cache of the last track does not carry over from another test. */
function track(): SubtitleSegments {
  n++
  return { playlist_url: `/t${n}/subs.m3u8`, segment_url: `/t${n}/seg-{index}.ass`, first_index: 0, lookback_ms: 30000, header_url: `/t${n}/header.ass` }
}
const PLAYLIST = '#EXTM3U\n#EXTINF:10,\nseg-0.ass\n#EXTINF:10,\nseg-1.ass\n#EXT-X-ENDLIST\n'

/** The server: the playlist, the header (`headerStatus`), and each segment (`segmentStatus`, with its lines). */
function serve(segments: string[], { headerStatus = 200, segmentStatus = 200 } = {}) {
  return vi.spyOn(globalThis, 'fetch').mockImplementation((input) => {
    const url = String(input)
    if (url.endsWith('.m3u8')) return Promise.resolve(new Response(PLAYLIST))
    if (url.endsWith('header.ass')) return Promise.resolve(new Response(headerStatus === 200 ? HEADER : '', { status: headerStatus }))
    const index = Number(/seg-(\d+)/.exec(url)![1])
    return Promise.resolve(new Response(segments[index] ?? '', { status: segmentStatus }))
  })
}
function video(at = 0) {
  const el = document.createElement('video')
  Object.defineProperty(el, 'currentTime', { value: at, writable: true })
  Object.defineProperty(el, 'readyState', { value: 1 })
  return { current: el }
}

beforeEach(() => {
  jassub.made.length = 0
  jassub.processed.length = 0
  jassub.fonts.length = 0
  jassub.redrawn = 0
  jassub.destroyed = 0
  jassub.onFont = undefined
})
afterEach(() => { cleanup(); vi.restoreAllMocks() })

test('AssLayer starts libass with the header alone, then adds each segment\'s new lines once', async () => {
  // The cue across the boundary comes in both segments: libass gets it once.
  serve([`${HELLO}\n${AGAIN}\n`, `${AGAIN}\n${LATER}\n`])
  const onMissing = vi.fn()
  render(<AssLayer video={video()} segments={track()} onFail={vi.fn()} onMissing={onMissing} />)
  await waitFor(() => expect(jassub.processed).toHaveLength(2))
  expect(jassub.made).toHaveLength(1)
  expect(jassub.made[0]!.subContent).toBe(HEADER)
  expect(jassub.processed).toEqual([`${HELLO}\n${AGAIN}`, LATER])
  expect(onMissing).not.toHaveBeenCalled()
})

test('AssLayer does not wait for the fonts: each is added as it arrives and the picture redrawn', async () => {
  serve([`${HELLO}\n`])
  render(<AssLayer video={video()} segments={track()} onFail={vi.fn()} onMissing={vi.fn()} />)
  // No font has come: libass is drawing the first line with its default font.
  await waitFor(() => expect(jassub.processed).toEqual([HELLO]))
  expect(jassub.made[0]!.fonts).toBeUndefined()
  const first = new Uint8Array([1])
  const second = new Uint8Array([2])
  jassub.onFont!(first)
  await waitFor(() => expect(jassub.fonts).toEqual([first]))
  jassub.onFont!(second)
  await waitFor(() => expect(jassub.fonts).toEqual([first, second]))
  await waitFor(() => expect(jassub.redrawn).toBe(2))
})

test('AssLayer keeps a font that comes before libass is ready, and adds it once it is', async () => {
  serve([`${HELLO}\n`])
  render(<AssLayer video={video()} segments={track()} onFail={vi.fn()} onMissing={vi.fn()} />)
  const early = new Uint8Array([7])
  await waitFor(() => expect(jassub.onFont).toBeDefined())
  jassub.onFont!(early)
  await waitFor(() => expect(jassub.fonts).toEqual([early]))
  expect(jassub.made).toHaveLength(1)
})

test('AssLayer reports a header that does not load as missing, and starts no libass', async () => {
  serve([`${HELLO}\n`], { headerStatus: 404 })
  const onFail = vi.fn()
  const onMissing = vi.fn()
  render(<AssLayer video={video()} segments={track()} onFail={onFail} onMissing={onMissing} />)
  await waitFor(() => expect(onMissing).toHaveBeenCalledTimes(1))
  expect(onFail).not.toHaveBeenCalled()
  expect(jassub.made).toHaveLength(0)
})

test('AssLayer reports nothing and stops its requests when it is gone', async () => {
  const signals: AbortSignal[] = []
  vi.spyOn(globalThis, 'fetch').mockImplementation((_, init) => {
    const signal = init!.signal!
    signals.push(signal)
    return new Promise((_, reject) => signal.addEventListener('abort', () => reject(signal.reason)))
  })
  const onMissing = vi.fn()
  const view = render(<AssLayer video={video()} segments={track()} onFail={vi.fn()} onMissing={onMissing} />)
  await waitFor(() => expect(signals.length).toBeGreaterThan(0))
  view.unmount()
  await new Promise((r) => setTimeout(r, 0))
  expect(signals.every((s) => s.aborted)).toBe(true)
  expect(onMissing).not.toHaveBeenCalled()
})

test('AssLayer keeps libass and its feed when the player renders again', async () => {
  const fetched = serve([`${HELLO}\n`])
  const at = video()
  const segments = track()
  const layer = () => <AssLayer video={at} segments={segments} onFail={() => {}} onMissing={() => {}} />
  const view = render(layer())
  await waitFor(() => expect(jassub.processed).toEqual([HELLO]))
  const requests = fetched.mock.calls.length
  view.rerender(layer())
  await new Promise((r) => setTimeout(r, 0))
  expect(jassub.made).toHaveLength(1)
  expect(jassub.destroyed).toBe(0)
  expect(fetched).toHaveBeenCalledTimes(requests)
})

test('CueLayer shows a cue fed from a segment', async () => {
  serve([`${HELLO}\n`])
  const onFail = vi.fn()
  render(<CueLayer video={video(1.5)} segments={track()} style={{} as never} onFail={onFail} />)
  await waitFor(() => expect(screen.getByTestId('cue').textContent).toBe('Hello'))
  expect(onFail).not.toHaveBeenCalled()
})

test('CueLayer reports a segment that does not load', async () => {
  serve([], { segmentStatus: 500 })
  const onFail = vi.fn()
  render(<CueLayer video={video()} segments={track()} style={{} as never} onFail={onFail} />)
  await waitFor(() => expect(onFail).toHaveBeenCalledTimes(1))
})

test('CueLayer keeps its feed and its cues when the player renders again', async () => {
  const fetched = serve([`${HELLO}\n`])
  const at = video(1.5)
  const segments = track()
  const layer = () => <CueLayer video={at} segments={segments} style={{} as never} onFail={() => {}} />
  const view = render(layer())
  await waitFor(() => expect(screen.getByTestId('cue').textContent).toBe('Hello'))
  const requests = fetched.mock.calls.length
  const signals = fetched.mock.calls.map(([, init]) => init!.signal!)
  view.rerender(layer())
  expect(screen.getByTestId('cue').textContent).toBe('Hello')
  expect(signals.some((s) => s.aborted)).toBe(false)
  expect(fetched).toHaveBeenCalledTimes(requests)
})
