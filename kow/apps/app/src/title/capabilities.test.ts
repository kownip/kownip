import Hls from 'hls.js'
import { afterEach, expect, test, vi } from 'vitest'
import { codecsFor, playbackProbe } from './capabilities'

test('a browser that answers no to everything still gets H.264 and AAC', () => {
  expect(codecsFor(() => false)).toEqual({ video: ['h264'], audio: ['aac'] })
})

test('each codec the browser accepts is added by moss’s name for it', () => {
  const safari = (c: string) => c.startsWith('hvc1') || c === 'ec-3' || c === 'ac-3'
  expect(codecsFor(safari)).toEqual({ video: ['h264', 'hevc'], audio: ['aac', 'ac3', 'eac3'] })
})

afterEach(() => vi.restoreAllMocks())

test.each(['Chrome/152.0 Safari/537.36', 'Gecko/20100101 Firefox/145.0'])('%s probes MSE codecs instead of native HLS', (userAgent) => {
  vi.spyOn(navigator, 'userAgent', 'get').mockReturnValue(userAgent)
  vi.spyOn(Hls, 'isSupported').mockReturnValue(true)
  const supported = vi.fn((type: string) => type.includes('hvc1') || type.includes('opus'))
  vi.spyOn(Hls, 'getMediaSource').mockReturnValue({ isTypeSupported: supported } as unknown as typeof MediaSource)
  expect(codecsFor(playbackProbe())).toEqual({ video: ['h264', 'hevc'], audio: ['aac', 'opus'] })
  expect(supported).toHaveBeenCalledWith('video/mp4; codecs="hvc1.1.6.L93.B0"')
  expect(supported).toHaveBeenCalledWith('audio/mp4; codecs="ec-3"')
})

test('Safari probes native HLS codecs instead of MSE', () => {
  vi.spyOn(navigator, 'userAgent', 'get').mockReturnValue('Version/26.0 Safari/605.1.15')
  vi.spyOn(HTMLMediaElement.prototype, 'canPlayType').mockImplementation((type) => type.includes('ec-3') ? 'probably' : '')
  const mse = vi.spyOn(Hls, 'getMediaSource')
  expect(codecsFor(playbackProbe())).toEqual({ video: ['h264'], audio: ['aac', 'eac3'] })
  expect(mse).not.toHaveBeenCalled()
})
