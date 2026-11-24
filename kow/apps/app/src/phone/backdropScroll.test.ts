import { expect, test } from 'vitest'
import { DIM_TO, PARALLAX, backdropStyle } from './backdropScroll'

test('at the top the backdrop is in place and fully lit', () => {
  expect(backdropStyle(0, 600, false)).toEqual({ y: 0, opacity: 1 })
})

test('half the hero scrolled away dims it to half; further on it stays at half', () => {
  expect(backdropStyle(300, 600, false).opacity).toBeCloseTo(DIM_TO)
  expect(backdropStyle(150, 600, false).opacity).toBeCloseTo(0.75)
  expect(backdropStyle(2000, 600, false).opacity).toBeCloseTo(DIM_TO)
})

test('it lags the page by a share of the scroll, and does not move under reduced motion', () => {
  expect(backdropStyle(200, 600, false).y).toBeCloseTo(200 * PARALLAX)
  expect(backdropStyle(200, 600, true).y).toBe(0)
  expect(backdropStyle(200, 600, true).opacity).toBeCloseTo(1 - (1 - DIM_TO) * (200 / 300))
  expect(backdropStyle(-50, 600, false)).toEqual({ y: 0, opacity: 1 }) // rubber band at the top
})
