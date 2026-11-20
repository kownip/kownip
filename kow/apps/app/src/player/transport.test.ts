import { describe, expect, it, vi } from 'vitest'
import { createLocalTransport } from './transport'

function setup(currentTime = 0, duration = 100) {
  const promise = Promise.resolve()
  const el = { currentTime, duration, play: vi.fn(() => promise), pause: vi.fn() } as unknown as HTMLVideoElement
  return { el, promise, transport: createLocalTransport(() => el) }
}

describe('createLocalTransport', () => {
  it('returns the element play() promise unchanged', () => {
    const { transport, promise, el } = setup()
    expect(transport.play('user')).toBe(promise)
    expect(el.play).toHaveBeenCalledTimes(1)
  })
  it('pauses the element', () => {
    const { transport, el } = setup()
    transport.pause('auto')
    expect(el.pause).toHaveBeenCalledTimes(1)
  })
  it('seeks by setting currentTime', () => {
    const { transport, el } = setup()
    transport.seek(42, 'user')
    expect(el.currentTime).toBe(42)
  })
  it('skips, clamps to the video and returns the position', () => {
    const { transport, el } = setup(5)
    expect(transport.skip(10, 'user')).toBe(15)
    expect(el.currentTime).toBe(15)
    expect(transport.skip(-20, 'user')).toBe(0)
    expect(transport.skip(500, 'user')).toBe(100)
    expect(el.currentTime).toBe(100)
  })
})
