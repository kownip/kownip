import { describe, expect, it } from 'vitest'
import { clampBox, clampWidth, heightOf, maxWidth, MIN } from './mini'

describe('mini player box', () => {
  it('is never wider than a third of the window, across or down', () => {
    expect(maxWidth(1500, 1200)).toBe(500)
    expect(maxWidth(3000, 600)).toBe(355) // height is the limit: 200 tall
    expect(heightOf(clampWidth(9999, 1280, 800))).toBeLessThanOrEqual(800 / 3)
  })
  it('never shrinks below the minimum, even in a small window', () => {
    expect(maxWidth(390, 844)).toBe(MIN)
    expect(clampWidth(10, 1280, 800)).toBe(MIN)
  })
  it('keeps the whole card on screen', () => {
    const b = clampBox({ x: 5000, y: -40, w: 340 }, 1280, 800)
    expect(b.x + b.w).toBe(1280)
    expect(b.y).toBe(0)
  })
})
