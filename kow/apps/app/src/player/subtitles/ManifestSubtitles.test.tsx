import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'
import { ManifestSubtitles } from './ManifestSubtitles'

vi.mock('@kow/shared', () => ({
  useSubtitleStyle: () => ({ style: { font: 'viewer preference' } }),
  SubtitleCue: ({ text, style }: { text: string; style: { font: string } }) => <div data-testid="cue" data-style={style.font}>{text}</div>,
}))
afterEach(() => { cleanup(); vi.restoreAllMocks() })

test('renders WebVTT cues in the viewer style and clears them when turned off', () => {
  const track = Object.assign(new EventTarget(), { mode: 'disabled', activeCues: [] as object[] })
  const create = document.createElement.bind(document)
  vi.spyOn(document, 'createElement').mockImplementation(((tag: string) => {
    const el = create(tag)
    if (tag === 'track') Object.defineProperty(el, 'track', { value: track })
    return el
  }) as typeof document.createElement)
  const el = create('video')
  const tracks = Object.assign([], { addEventListener: vi.fn(), removeEventListener: vi.fn() })
  Object.defineProperty(el, 'textTracks', { value: tracks })
  const video = { current: el }
  const view = render(<ManifestSubtitles video={video} url="/sub.vtt" />)
  expect(track.mode).toBe('hidden')
  expect(el.querySelector('track')?.getAttribute('src')).toBe('/sub.vtt')
  const fragment = document.createDocumentFragment()
  const italic = create('i')
  italic.textContent = 'Hello'
  fragment.append(italic)
  track.activeCues = [{ getCueAsHTML: () => fragment }]
  act(() => { track.dispatchEvent(new Event('cuechange')) })
  expect(screen.getByTestId('cue').textContent).toBe('<i>Hello</i>')
  expect(screen.getByTestId('cue').getAttribute('data-style')).toBe('viewer preference')
  view.rerender(<ManifestSubtitles video={video} />)
  expect(track.mode).toBe('disabled')
  expect(screen.queryByTestId('cue')).toBeNull()
})
