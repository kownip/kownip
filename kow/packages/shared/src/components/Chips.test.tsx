import { afterEach, expect, test } from 'vitest'
import { cleanup } from '@testing-library/react'
import { peekPad } from './Chips'

afterEach(cleanup)


test('peekPad moves the padding so the edge falls in the middle of a chip', () => {
  // Chips start at 0, 86, 172, 258, 344: the fifth shows 16 of 80. With p = 34/3 the fifth chip's middle,
  // 4 * (52 + 2p + 6) + 26 + p, is at 360.
  const p = peekPad([80, 80, 80, 80, 80, 80], 360, 6, 14)
  expect(p).toBeCloseTo(34 / 3)
  expect(4 * (52 + 2 * p + 6) + 26 + p).toBeCloseTo(360)
  // No workable padding: keep the CSS value.
  expect(peekPad([80, 80, 80], 176, 6, 14)).toBe(14)
})
