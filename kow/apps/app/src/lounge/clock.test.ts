import { describe, expect, it } from 'vitest'
import { Clock, FAST_PING_MS, SLOW_PING_MS, now } from './clock'

// Zero-delay sample with a given offset.
const feed = (c: Clock, offset: number, delay = 10) => {
  const c0 = 1000
  const s1 = c0 + offset + delay / 2
  c.sample(c0, s1, s1, c0 + delay)
}

describe('Clock', () => {
  it('computes offset and delay', () => {
    const c = new Clock()
    c.sample(100, 1050, 1060, 130)
    expect(c.offset).toBe(((1050 - 100) + (1060 - 130)) / 2)
    expect(c.delay).toBe(30 - 10)
  })

  it('uses the sample with the smallest delay among the last 8', () => {
    const c = new Clock()
    c.sample(0, 100, 100, 50) // delay 50, offset 75
    c.sample(0, 200, 200, 10) // delay 10, offset 195
    c.sample(0, 300, 300, 30)
    expect(c.delay).toBe(10)
    expect(c.offset).toBe(195)
    for (let i = 0; i < 8; i++) c.sample(0, 400, 400, 40)
    expect(c.delay).toBe(40)
  })

  it('serverNow adds the offset to the injected clock', () => {
    let t = 5000
    const c = new Clock(() => t)
    c.sample(0, 1000, 1000, 0)
    expect(c.serverNow()).toBe(6000)
    t = 5500
    expect(c.serverNow()).toBe(6500)
  })

  it('is ready at 5 samples', () => {
    const c = new Clock()
    for (let i = 0; i < 4; i++) feed(c, 100)
    expect(c.ready).toBe(false)
    feed(c, 100)
    expect(c.ready).toBe(true)
  })

  it('pings fast until 5 samples, then slow', () => {
    const c = new Clock()
    for (let i = 0; i < 4; i++) feed(c, 100)
    expect(c.wantsFastPings()).toBe(true)
    expect(c.pingIntervalMs()).toBe(FAST_PING_MS)
    feed(c, 100)
    expect(c.wantsFastPings()).toBe(false)
    expect(c.pingIntervalMs()).toBe(SLOW_PING_MS)
  })

  it('goes fast again when the best offset moves more than 50 ms', () => {
    const c = new Clock()
    for (let i = 0; i < 5; i++) feed(c, 100, 20)
    expect(c.wantsFastPings()).toBe(false)
    feed(c, 140, 10) // best moves by 40
    expect(c.wantsFastPings()).toBe(false)
    feed(c, 191, 5) // best moves by 51
    expect(c.wantsFastPings()).toBe(true)
  })

  it('reset clears samples and wants fast pings', () => {
    const c = new Clock()
    for (let i = 0; i < 5; i++) feed(c, 100)
    c.reset()
    expect(c.ready).toBe(false)
    expect(c.wantsFastPings()).toBe(true)
    expect(c.offset).toBe(0)
  })

  it('refresh keeps samples and wants fast pings', () => {
    const c = new Clock()
    for (let i = 0; i < 6; i++) feed(c, 100)
    expect(c.wantsFastPings()).toBe(false)
    c.refresh()
    expect(c.ready).toBe(true)
    expect(c.offset).not.toBe(0)
    expect(c.wantsFastPings()).toBe(true)
  })

  it('default now is timeOrigin based', () => {
    expect(Math.abs(now() - (performance.timeOrigin + performance.now()))).toBeLessThan(50)
  })
})
