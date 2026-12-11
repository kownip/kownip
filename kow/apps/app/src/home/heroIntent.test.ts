import { expect, test } from 'vitest'
import { headsFor } from './heroIntent'

const hero = { left: 100, right: 900, bottom: 400 }

test('rising toward the hero counts as heading for it', () => {
  expect(headsFor({ x: 500, y: 700 }, { x: 520, y: 600 }, hero)).toBe(true)
})
test('sideways along the row does not', () => {
  expect(headsFor({ x: 500, y: 700 }, { x: 700, y: 700 }, hero)).toBe(false)
})
test('falling away from the hero does not', () => {
  expect(headsFor({ x: 500, y: 700 }, { x: 500, y: 760 }, hero)).toBe(false)
})
test('rising but aimed far outside the hero does not', () => {
  expect(headsFor({ x: 500, y: 700 }, { x: 1400, y: 690 }, hero)).toBe(false)
})
