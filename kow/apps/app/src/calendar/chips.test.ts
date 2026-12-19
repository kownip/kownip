import { expect, test } from 'vitest'
import { chipsShown } from './chips'

const room = (height: number) => ({ height, chip: 36, more: 20 })

test('a day shows what fits, and gives "+n more" its own line', () => {
  expect(chipsShown(0, room(92))).toBe(0)
  expect(chipsShown(2, room(92))).toBe(2)
  expect(chipsShown(3, room(92))).toBe(2)
  expect(chipsShown(3, room(108))).toBe(3)
  expect(chipsShown(4, room(108))).toBe(2)
  expect(chipsShown(9, room(128))).toBe(3)
  expect(chipsShown(9, room(900))).toBe(3)
})

test('a day that is too low still shows one, and a day with no measure shows three', () => {
  expect(chipsShown(5, room(10))).toBe(1)
  expect(chipsShown(5, undefined)).toBe(3)
  expect(chipsShown(3, undefined)).toBe(3)
})
