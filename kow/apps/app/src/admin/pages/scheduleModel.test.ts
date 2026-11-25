import { expect, test } from 'vitest'
import { describeSchedule, presetFor } from './scheduleModel'

test('a stored schedule maps to its preset, or to custom', () => {
  expect(presetFor('6h', false)).toBe('6h')
  expect(presetFor(' 0 3 * * * ', false)).toBe('0 3 * * *')
  expect(presetFor('*/5 * * * *', false)).toBe('custom')
  expect(presetFor('manual', true)).toBe('manual')
  expect(presetFor('manual', false)).toBe('custom')
})

test('a schedule reads as its label, else as stored', () => {
  expect(describeSchedule('1h')).toBe('Every hour')
  expect(describeSchedule('manual')).toBe('Manual only')
  expect(describeSchedule('*/5 * * * *')).toBe('*/5 * * * *')
})

test('reads whole hours written as 6h0m0s as the same preset', () => {
  expect(presetFor('1h0m0s', false)).toBe('1h')
  expect(presetFor('6h0m0s', false)).toBe('6h')
  expect(describeSchedule('12h0m0s')).toBe('Every 12 hours')
})

test('keeps a time that is not whole hours as custom', () => {
  expect(presetFor('1h30m0s', false)).toBe('custom')
})
