import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import { ManifestSubtitles } from './ManifestSubtitles'
import type { SubtitleSegments } from './feed'

vi.mock('@kow/shared', () => ({
  useSubtitleStyle: () => ({ style: { font: 'viewer preference' } }),
  SubtitleCue: ({ text, style }: { text: string; style: { font: string } }) => <div data-testid="cue" data-style={style.font}>{text}</div>,
}))
afterEach(() => { cleanup(); vi.restoreAllMocks() })

let n = 0
/** A track with a fresh URL, so the feed's cache of the last track does not carry over from another test. */
function track(): SubtitleSegments {
  n++
  return { playlist_url: `/m${n}/subs.m3u8`, segment_url: `/m${n}/seg-{index}.vtt`, first_index: 0, lookback_ms: 30000 }
}
const PLAYLIST = '#EXTM3U\n#EXTINF:10,\nseg-0.vtt\n#EXT-X-ENDLIST\n'
const SEGMENT = 'WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:00:00:00.000\n\n00:01.000 --> 00:03.000 line:10%\n<i>Hello</i>\n'

/** A video element with stream text tracks the test can look at. */
function mount(at = 2) {
  const el = document.createElement('video')
  Object.defineProperty(el, 'currentTime', { value: at, writable: true })
  Object.defineProperty(el, 'readyState', { value: 1 })
  const own = { kind: 'subtitles', mode: 'showing' }
  Object.defineProperty(el, 'textTracks', { value: Object.assign([own], { addEventListener: vi.fn(), removeEventListener: vi.fn() }) })
  return { video: { current: el }, own }
}

test('draws a WebVTT segment\'s cue in the viewer style and keeps the stream\'s own track off', async () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation((input) => Promise.resolve(new Response(String(input).endsWith('.m3u8') ? PLAYLIST : SEGMENT)))
  const { video, own } = mount()
  const onFail = vi.fn()
  const view = render(<ManifestSubtitles video={video} segments={track()} onFail={onFail} />)
  expect(own.mode).toBe('disabled')
  await waitFor(() => expect(screen.getByTestId('cue').textContent).toBe('<i>Hello</i>'))
  expect(screen.getByTestId('cue').getAttribute('data-style')).toBe('viewer preference')
  view.rerender(<ManifestSubtitles video={video} onFail={onFail} />)
  expect(screen.queryByTestId('cue')).toBeNull()
  expect(onFail).not.toHaveBeenCalled()
})

test('leaves the stream\'s own track alone on a wireless screen', () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation(() => new Promise(() => {}))
  const { video, own } = mount()
  render(<ManifestSubtitles video={video} segments={track()} wireless onFail={vi.fn()} />)
  expect(own.mode).toBe('showing')
  expect(fetch).not.toHaveBeenCalled()
})

test('reports a segment that does not load', async () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation((input) => Promise.resolve(String(input).endsWith('.m3u8') ? new Response(PLAYLIST) : new Response('', { status: 404 })))
  const onFail = vi.fn()
  render(<ManifestSubtitles video={mount().video} segments={track()} onFail={onFail} />)
  await waitFor(() => expect(onFail).toHaveBeenCalledTimes(1))
})

test('turning the subtitles off stops the requests in flight and reports nothing', async () => {
  const signals: AbortSignal[] = []
  vi.spyOn(globalThis, 'fetch').mockImplementation((input, init) => {
    if (String(input).endsWith('.m3u8')) return Promise.resolve(new Response(PLAYLIST))
    const signal = init!.signal!
    signals.push(signal)
    return new Promise((_, reject) => signal.addEventListener('abort', () => reject(signal.reason)))
  })
  const { video } = mount()
  const onFail = vi.fn()
  const view = render(<ManifestSubtitles video={video} segments={track()} onFail={onFail} />)
  await waitFor(() => expect(signals).toHaveLength(1))
  view.rerender(<ManifestSubtitles video={video} onFail={onFail} />)
  await new Promise((r) => setTimeout(r, 0))
  expect(signals[0]!.aborted).toBe(true)
  expect(onFail).not.toHaveBeenCalled()
})
