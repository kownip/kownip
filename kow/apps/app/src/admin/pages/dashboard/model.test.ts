import { expect, test } from 'vitest'
import { ago } from './model'

test('the age of a time is short, and past two weeks it is the day', () => {
  const now = new Date(2026, 11, 18, 12)
  const back = (minutes: number) => ago(new Date(now.getTime() - minutes * 60_000).toISOString(), now)
  expect([0, 0.9, 1, 59, 60, 47 * 60, 48 * 60, 14 * 1440].map(back)).toEqual(['just now', 'just now', '1 min ago', '59 min ago', '1 h ago', '47 h ago', '2 d ago', '14 d ago'])
  const day = (date: Date, year?: 'numeric') => date.toLocaleDateString(undefined, { month: 'short', day: 'numeric', year })
  expect(ago(new Date(2026, 11, 1).toISOString(), now)).toBe(day(new Date(2026, 11, 1)))
  expect(ago(new Date(2025, 11, 1).toISOString(), now)).toBe(day(new Date(2025, 11, 1), 'numeric'))
  // a clock that is a little ahead, and a text that is no time
  expect(back(-5)).toBe('just now')
  expect(ago('soon', now)).toBe('soon')
})
