import { describe, expect, it } from 'vitest'
import { controlsScale } from './hooks'

describe('controlsScale', () => {
  it('is 1 up to a 1440x900 window, and in a smaller one', () => {
    expect(controlsScale(1440, 900)).toBe(1)
    expect(controlsScale(1280, 800)).toBe(1)
    expect(controlsScale(390, 844)).toBe(1)
  })

  it('grows by the smaller of width / 1440 and height / 900', () => {
    expect(controlsScale(1920, 1080)).toBeCloseTo(1.2)
    expect(controlsScale(2560, 1080)).toBeCloseTo(1.2) // a short ultrawide grows by its height
    expect(controlsScale(2560, 1440)).toBeCloseTo(1.6)
    expect(controlsScale(3440, 1440)).toBeCloseTo(1.6)
  })

  it('stops at 1.9', () => {
    expect(controlsScale(3840, 2160)).toBe(1.9)
    expect(controlsScale(7680, 4320)).toBe(1.9)
  })
})
