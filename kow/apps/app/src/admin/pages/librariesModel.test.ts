import { expect, test } from 'vitest'
import { duration, timeSpan, when } from './librariesModel'

test('a moment near now is named by its day, a later or earlier one by its date', () => {
  const now = new Date(2026, 11, 18, 20, 5)
  const at = (day: number) => when(new Date(2026, 11, day, 5, 2).toISOString(), now)
  expect([16, 17, 18, 19, 20].map(at)).toEqual(['2026-12-16 05:02', 'Yesterday 05:02', 'Today 05:02', 'Tomorrow 05:02', '2026-12-20 05:02'])
})

test('a time span shows its two largest units', () => {
  expect([0, 48, 189, 3600, 11_100].map(timeSpan)).toEqual(['0 s', '48 s', '3 m 09 s', '1 h 00 m', '3 h 05 m'])
  expect(duration('2026-01-01T10:00:00Z', '2026-01-01T11:05:00Z')).toBe('1 h 05 m')
})
