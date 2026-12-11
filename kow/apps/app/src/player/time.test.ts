import { describe, expect, it } from 'vitest'
import { fraction, nextSpeed, seekTo, stamp } from './time'

describe('player time helpers', () => {
  it('formats a stamp', () => {
    expect(stamp(862)).toBe('14:22')
    expect(stamp(3849)).toBe('1:04:09')
    expect(stamp(NaN)).toBe('0:00')
  })
  it('keeps a seek inside the video', () => {
    expect(seekTo(5, -10, 100)).toBe(0)
    expect(seekTo(95, 10, 100)).toBe(100)
    expect(seekTo(50, 10, NaN)).toBe(60)
  })
  it('maps a pointer to a fraction', () => {
    expect(fraction(150, 100, 200)).toBe(0.25)
    expect(fraction(0, 100, 200)).toBe(0)
    expect(fraction(500, 100, 200)).toBe(1)
  })
  it('cycles the speed', () => {
    expect(nextSpeed(1)).toBe(1.25)
    expect(nextSpeed(2)).toBe(0.75)
  })
})
