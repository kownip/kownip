import { describe, expect, it } from 'vitest'
import { luminance, scrimFor } from './scrim'

describe('adaptive scrim', () => {
  it('measures luminance', () => {
    expect(luminance(0, 0, 0)).toBe(0)
    expect(luminance(255, 255, 255)).toBeCloseTo(1)
    expect(luminance(255, 255, 0)).toBeGreaterThan(0.9)
    expect(luminance(0, 0, 255)).toBeLessThan(0.1)
  })
  it('keeps a floor on dark pictures', () => {
    expect(scrimFor(0)).toBe(0.1)
    expect(scrimFor(0.3)).toBe(0.1)
  })
  it('grows with brightness and is capped', () => {
    expect(scrimFor(0.5)).toBeGreaterThan(scrimFor(0.4))
    expect(scrimFor(0.93)).toBeGreaterThan(0.3)
    expect(scrimFor(1)).toBeLessThanOrEqual(0.62)
  })
})
