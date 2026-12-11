import { describe, expect, it } from 'vitest'
import { fromTrack, moveThumb, SLIDER_TOP, toTrack } from './SizeSlider'

const limits = { min: 10, preferred: 100, max: 300 }

describe('moveThumb', () => {
  it('keeps the thumbs in order', () => {
    expect(moveThumb(limits, 'min', 250).min).toBe(100)
    expect(moveThumb(limits, 'preferred', 5).preferred).toBe(10)
    expect(moveThumb(limits, 'preferred', 350).preferred).toBe(300)
    expect(moveThumb(limits, 'max', 50).max).toBe(100)
  })

  it('reads the end of the track as no limit', () => {
    expect(moveThumb(limits, 'max', SLIDER_TOP + 50).max).toBeNull()
    expect(moveThumb({ ...limits, max: null }, 'preferred', SLIDER_TOP).preferred).toBeNull()
  })

  it('never sets a preferred size or maximum of 0', () => {
    expect(moveThumb({ min: 0, preferred: 5, max: 9 }, 'preferred', 0).preferred).toBe(1)
    expect(moveThumb({ min: 0, preferred: null, max: 9 }, 'max', 0).max).toBe(1)
  })
})

describe('the track scale', () => {
  it('puts a size at its value to the power 1/1.1 and reads it back', () => {
    expect(toTrack(0)).toBe(0)
    expect(toTrack(100)).toBeCloseTo(100 ** (1 / 1.1), 6)
    for (const mb of [0.5, 3, 25, 100, 399.9]) expect(fromTrack(toTrack(mb))).toBeCloseTo(mb, 1)
  })

  it('gives small sizes more room than a straight line', () => {
    expect(toTrack(20) / toTrack(SLIDER_TOP)).toBeGreaterThan(20 / SLIDER_TOP)
  })

  it('rounds a size to 0.1 MB per minute', () => {
    expect(moveThumb(limits, 'preferred', 123.456).preferred).toBe(123.5)
    expect(fromTrack(33.333)).toBe(Math.round(33.333 ** 1.1 * 10) / 10)
  })
})
