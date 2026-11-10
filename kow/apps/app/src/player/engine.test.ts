import { afterEach, beforeEach, expect, test, vi } from 'vitest'

const mock = vi.hoisted(() => ({ supported: true, instances: [] as Array<{ attachMedia: ReturnType<typeof vi.fn>; loadSource: ReturnType<typeof vi.fn>; destroy: ReturnType<typeof vi.fn>; stopLoad: ReturnType<typeof vi.fn>; on: ReturnType<typeof vi.fn> }> }))
vi.mock('hls.js', () => ({ default: class {
  static isSupported = () => mock.supported
  static Events = { ERROR: 'error' }
  static ErrorTypes = { NETWORK_ERROR: 'networkError', MEDIA_ERROR: 'mediaError' }
  attachMedia = vi.fn()
  loadSource = vi.fn()
  destroy = vi.fn()
  stopLoad = vi.fn()
  on = vi.fn()
  constructor() { mock.instances.push(this) }
} }))

import { attachPlayback, playbackEngine } from './engine'

const chrome = 'Mozilla/5.0 AppleWebKit/537.36 Chrome/152.0.0.0 Safari/537.36'
const safari = 'Mozilla/5.0 AppleWebKit/605.1.15 Version/26.0 Safari/605.1.15'
beforeEach(() => { mock.supported = true; mock.instances.length = 0 })
afterEach(() => vi.restoreAllMocks())

test('supported non-Safari browsers use HLS.js; Safari and iOS keep native HLS', () => {
  expect(playbackEngine(chrome)).toBe('hlsjs')
  const firefox = 'Mozilla/5.0 Gecko/20100101 Firefox/145.0'
  expect(playbackEngine(firefox)).toBe('hlsjs')
  expect(playbackEngine(`${chrome} Edg/152.0`)).toBe('hlsjs')
  expect(playbackEngine(safari)).toBe('native')
  expect(playbackEngine(`iPhone ${chrome}`)).toBe('native')
  expect(playbackEngine(`iPhone ${firefox}`)).toBe('native')
  mock.supported = false
  expect(playbackEngine(chrome)).toBe('native')
  expect(playbackEngine(firefox)).toBe('native')
})

function video() {
  const el = document.createElement('video')
  vi.spyOn(el, 'pause').mockImplementation(() => {})
  vi.spyOn(el, 'load').mockImplementation(() => {})
  return el
}

test('HLS.js owns loading and is destroyed when the source changes or player closes', () => {
  vi.spyOn(navigator, 'userAgent', 'get').mockReturnValue(chrome)
  const el = video(), failed = vi.fn()
  const dispose = attachPlayback(el, '/stream.m3u8', true, failed)
  const hls = mock.instances[0]!
  expect(hls.attachMedia).toHaveBeenCalledWith(el)
  expect(hls.loadSource).toHaveBeenCalledWith('/stream.m3u8')
  const report = hls.on.mock.calls[0]![1]
  report('error', { fatal: false, type: 'networkError', details: 'fragLoadError' })
  expect(failed).not.toHaveBeenCalled()
  report('error', { fatal: true, type: 'networkError', details: 'fragLoadError', url: '/secret-token' })
  expect(failed).toHaveBeenCalledWith({ message: expect.stringContaining('network problem'), details: 'HLS.js: networkError (fragLoadError)' })
  expect(hls.stopLoad).toHaveBeenCalledOnce()
  dispose()
  expect(hls.destroy).toHaveBeenCalledOnce()
  expect(el.pause).toHaveBeenCalledOnce()
  expect(el.hasAttribute('src')).toBe(false)
  expect(el.load).toHaveBeenCalledOnce()
})

test('Safari attaches directly, as do non-HLS demo sources on Chromium', () => {
  vi.spyOn(navigator, 'userAgent', 'get').mockReturnValue(safari)
  const el = video()
  attachPlayback(el, '/stream.m3u8', true, vi.fn())()
  expect(mock.instances).toHaveLength(0)
  vi.spyOn(navigator, 'userAgent', 'get').mockReturnValue(chrome)
  const dispose = attachPlayback(el, '/demo.webm', false, vi.fn())
  expect(el.getAttribute('src')).toBe('/demo.webm')
  expect(mock.instances).toHaveLength(0)
  dispose()
})
