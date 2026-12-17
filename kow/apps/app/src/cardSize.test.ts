import { expect, test } from 'vitest'
import { heroScale, windowCardScale } from './cardSize'

test('the hero grows more slowly than the cards and stops at 1.2', () => {
  expect(heroScale(windowCardScale(1400, 876))).toBe(1)
  expect(heroScale(1.25)).toBeCloseTo(1.15)
  // A 3440x1440 window: the cards are at 1.6, the hero stops at its cap.
  expect(heroScale(windowCardScale(3440, 1440))).toBe(1.2)
  expect(heroScale(2)).toBe(1.2)
})
