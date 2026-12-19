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

let n = 0
/** A track with a fresh URL, so the feed's cache of the last track does not carry over from another test. */
function track(): SubtitleSegments {
  n++
  return { playlist_url: `/t${n}/subs.m3u8`, segment_url: `/t${n}/seg-{index}.ass`, lookback_ms: 30000, header_url: `/t${n}/header.ass` }
}
const PLAYLIST = '#EXTM3U\n#EXTINF:10,\nseg-0-t1.vtt\n#EXTINF:10,\nseg-1-t1.vtt\n#EXT-X-ENDLIST\n'

/** The server: the playlist, the header (`headerStatus`), and each segment (`segmentStatus`, with its lines). */
function serve(segments: string[], { headerStatus = 200, segmentStatus = 200, playlist = PLAYLIST } = {}) {
  return vi.spyOn(globalThis, 'fetch').mockImplementation((input) => {
    const url = String(input)
    if (url.endsWith('.m3u8')) return Promise.resolve(new Response(playlist))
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

test('AssLayer keeps a font that comes before libass is ready, and adds it once it is', async () => {
  serve([`${HELLO}\n`])
  render(<AssLayer video={video()} segments={track()} onFail={vi.fn()} onMissing={vi.fn()} />)
  const early = new Uint8Array([7])
  await waitFor(() => expect(jassub.onFont).toBeDefined())
  jassub.onFont!(early)
  await waitFor(() => expect(jassub.fonts).toEqual([early]))
  expect(jassub.made).toHaveLength(1)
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

// A key-frame interval longer than a segment takes several numbers, so the playlist skips some. Counting from the first one
// falls further behind the picture with each skip, until no line arrives in time.
test('the feed takes each segment number from the playlist, whose numbers can skip', async () => {
  const segments: string[] = []
  segments[9] = `${line('0:00:21.00', '0:00:24.00', 'Nine')}\n`
  const fetched = serve(segments, { playlist: '#EXTM3U\n#EXTINF:10,\nseg-1-t1.vtt\n#EXTINF:10.5,\nseg-4-t1.vtt\n#EXTINF:10,\nseg-9-t1.vtt\n#EXT-X-ENDLIST\n' })
  render(<CueLayer video={video(22)} segments={track()} style={{} as never} onFail={() => {}} />)
  await waitFor(() => expect(screen.getByTestId('cue').textContent).toBe('Nine'))
  const asked = fetched.mock.calls.flatMap(([url]) => /seg-(\d+)/.exec(String(url))?.[1] ?? [])
  expect(asked.sort()).toEqual(['1', '4', '9'])
})
