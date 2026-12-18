import { describe, expect, it } from 'vitest'
import { fitCount } from './useFitCount'

describe('fitCount', () => {
  it('shows every item when they all fit, with no room kept for the count', () => {
    expect(fitCount([40, 40, 40], 128, 4, 30)).toBe(3)
  })
  it('keeps room for the count when not all fit', () => {
    // 40 + 4 + 40 + 4 + 30 = 118 fits in 120; a third item would not.
    expect(fitCount([40, 40, 40, 40], 120, 4, 30)).toBe(2)
  })
  it('shows one item at least, even when it does not fit beside the count', () => {
    expect(fitCount([200, 40], 100, 4, 30)).toBe(1)
  })
  it('shows nothing for no items', () => {
    expect(fitCount([], 100, 4, 30)).toBe(0)
  })
})
