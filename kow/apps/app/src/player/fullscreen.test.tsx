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

function Probe({ video, on, report }: { video: HTMLVideoElement; on: boolean; report: (full: boolean) => void }) {
  const ref = useRef<HTMLVideoElement | null>(video)
  const full = useNativeFullscreen(ref)
  useStreamSubtitles(ref, full, on)
  useEffect(() => report(full))
  // The page's own subtitle overlay is drawn only while the page's layers are on the screen.
  return full ? null : <div className="overlay" />
}

test("begin shows the stream's text track and hides the page's overlay; end restores both", () => {
  const video = document.createElement('video')
  const track = { kind: 'subtitles', mode: 'disabled' as TextTrackMode }
  const list = Object.assign(new EventTarget(), { length: 1, 0: track, [Symbol.iterator]: function* () { yield track } })
  Object.defineProperty(video, 'textTracks', { configurable: true, get: () => list })
  const report = vi.fn()
  const { container } = render(<Probe video={video} on report={report} />)
  expect(container.querySelector('.overlay')).not.toBeNull()
  act(() => { video.dispatchEvent(new Event('webkitbeginfullscreen')) })
  expect(track.mode).toBe('showing')
  expect(container.querySelector('.overlay')).toBeNull()
  act(() => { video.dispatchEvent(new Event('webkitendfullscreen')) })
  expect(track.mode).toBe('disabled')
  expect(container.querySelector('.overlay')).not.toBeNull()
})
