import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, render } from '@testing-library/react'
import { useRef, useEffect } from 'react'
import { enterFullscreen, useNativeFullscreen, useStreamSubtitles } from './PlayerHost'

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

test('full screen uses the element Fullscreen API where it exists, else the video player of an iPhone', () => {
  const root = document.createElement('div')
  const video = document.createElement('video') as HTMLVideoElement & { webkitEnterFullscreen?: () => void }
  const request = vi.fn(() => Promise.resolve())
  root.requestFullscreen = request
  video.webkitEnterFullscreen = vi.fn()
  Object.defineProperty(document, 'fullscreenEnabled', { configurable: true, value: true })
  enterFullscreen(root, video)
  expect(request).toHaveBeenCalledTimes(1)
  expect(video.webkitEnterFullscreen).not.toHaveBeenCalled()

  // iPhone Safari: no element Fullscreen API.
  Object.defineProperty(document, 'fullscreenEnabled', { configurable: true, value: false })
  enterFullscreen(root, video)
  expect(request).toHaveBeenCalledTimes(1)
  expect(video.webkitEnterFullscreen).toHaveBeenCalledTimes(1)
})

const TEXT = [{ number: 2, language: 'eng' }, { number: 3, language: 'spa' }]

function Probe({ video, active, report }: { video: HTMLVideoElement; active: number; report: (full: boolean) => void }) {
  const ref = useRef<HTMLVideoElement | null>(video)
  const full = useNativeFullscreen(ref)
  useStreamSubtitles(ref, full, TEXT, active)
  useEffect(() => report(full))
  // The page's own subtitle overlay is drawn only while the page's layers are on the screen.
  return full ? null : <div className="overlay" />
}

/** A video whose stream lists an English and a Spanish subtitle track. */
function twoTracks() {
  const video = document.createElement('video')
  const eng = { kind: 'subtitles', language: 'eng', mode: 'disabled' as TextTrackMode }
  const spa = { kind: 'subtitles', language: 'spa', mode: 'disabled' as TextTrackMode }
  const all = [eng, spa]
  const list = Object.assign(new EventTarget(), { length: 2, 0: eng, 1: spa, [Symbol.iterator]: () => all[Symbol.iterator]() })
  Object.defineProperty(video, 'textTracks', { configurable: true, get: () => list })
  return { video, eng, spa }
}

test("begin shows the picked stream track alone and hides the page's overlay; end restores both", () => {
  const { video, eng, spa } = twoTracks()
  const { container } = render(<Probe video={video} active={3} report={vi.fn()} />)
  expect(container.querySelector('.overlay')).not.toBeNull()
  act(() => { video.dispatchEvent(new Event('webkitbeginfullscreen')) })
  expect([eng.mode, spa.mode]).toEqual(['disabled', 'showing'])
  expect(container.querySelector('.overlay')).toBeNull()
  act(() => { video.dispatchEvent(new Event('webkitendfullscreen')) })
  expect([eng.mode, spa.mode]).toEqual(['disabled', 'disabled'])
  expect(container.querySelector('.overlay')).not.toBeNull()
})

test('a new pick in full screen moves the track that shows; none or a picture track shows none', () => {
  const { video, eng, spa } = twoTracks()
  const view = render(<Probe video={video} active={2} report={vi.fn()} />)
  act(() => { video.dispatchEvent(new Event('webkitbeginfullscreen')) })
  expect([eng.mode, spa.mode]).toEqual(['showing', 'disabled'])
  view.rerender(<Probe video={video} active={3} report={vi.fn()} />)
  expect([eng.mode, spa.mode]).toEqual(['disabled', 'showing'])
  view.rerender(<Probe video={video} active={0} report={vi.fn()} />)
  expect([eng.mode, spa.mode]).toEqual(['disabled', 'disabled'])
  view.rerender(<Probe video={video} active={5} report={vi.fn()} />) // a burned-in picture track: not among the text tracks
  expect([eng.mode, spa.mode]).toEqual(['disabled', 'disabled'])
})

test('a stream track that arrives in full screen is matched too', () => {
  const video = document.createElement('video')
  const all: { kind: string; language: string; mode: TextTrackMode }[] = []
  const list = Object.assign(new EventTarget(), { get length() { return all.length }, [Symbol.iterator]: () => all[Symbol.iterator]() })
  Object.defineProperty(video, 'textTracks', { configurable: true, get: () => list })
  render(<Probe video={video} active={3} report={vi.fn()} />)
  act(() => { video.dispatchEvent(new Event('webkitbeginfullscreen')) })
  const eng = { kind: 'subtitles', language: 'eng', mode: 'disabled' as TextTrackMode }
  const spa = { kind: 'subtitles', language: 'spa', mode: 'disabled' as TextTrackMode }
  all.push(eng, spa)
  act(() => { list.dispatchEvent(new Event('addtrack')) })
  expect([eng.mode, spa.mode]).toEqual(['disabled', 'showing'])
})
