import { expect, test } from 'vitest'
import { bucketNames, customRange, dayAndTime, directPeak, filtersOf, formatDuration, formatShare, parseDay, rangeShort, rangeStart, sinceHistory, startsBeforeHistory } from './insightsModel'

test('durations read as hours and minutes', () => {
  expect(formatDuration(0)).toBe('0 min')
  expect(formatDuration(20_000)).toBe('20 s')
  expect(formatDuration(400)).toBe('1 s')
  expect(formatDuration(45 * 60_000)).toBe('45 min')
  expect(formatDuration(3 * 3_600_000)).toBe('3 h')
  expect(formatDuration(3 * 3_600_000 + 20 * 60_000)).toBe('3 h 20 min')
  expect(formatDuration(1204 * 3_600_000 + 5 * 60_000)).toBe('1,204 h')
})

test('shares read as percentages', () => {
  expect(formatShare(0)).toBe('0%')
  expect(formatShare(0.004)).toBe('Under 1%')
  expect(formatShare(0.045)).toBe('4.5%')
  expect(formatShare(0.756)).toBe('76%')
})

test('a range starts at local midnight of its first day, today counted', () => {
  const start = new Date(rangeStart('7d', new Date(2026, 11, 14, 15, 30)))
  expect([start.getFullYear(), start.getMonth(), start.getDate(), start.getHours()]).toEqual([2026, 11, 8, 0])
})

test('"All time" drops the buckets that end before the history begins; other ranges keep them', () => {
  const range = { from: '2026-01-01T00:00:00Z', to: '2026-12-14T00:00:00Z', tz: 'UTC', bucket: 'month' as const, history_since: '2026-10-15T00:00:00Z' }
  const months = ['2026-08-01T00:00:00Z', '2026-09-01T00:00:00Z', '2026-10-01T00:00:00Z', '2026-11-01T00:00:00Z']
  expect(startsBeforeHistory(range)).toBe(true)
  expect(sinceHistory(months, (m) => m, range, true)).toEqual(['2026-10-01T00:00:00Z', '2026-11-01T00:00:00Z'])
  expect(sinceHistory(months, (m) => m, range, false)).toEqual(months)
  expect(sinceHistory(months, (m) => m, { ...range, history_since: null }, true)).toEqual(months)
})

test('a range starts at midnight of its first day in the chosen time zone', () => {
  const now = new Date('2026-12-14T15:30:00Z')
  expect(rangeStart('7d', now, 'UTC')).toBe('2026-12-08T00:00:00.000Z')
  // 15:30 UTC is already Dec 15 in Tokyo (UTC+9)
  expect(rangeStart('7d', now, 'Asia/Tokyo')).toBe('2026-12-08T15:00:00.000Z')
  // New York is on standard time (UTC-5) in December
  expect(rangeStart('30d', now, 'America/New_York')).toBe('2026-11-15T05:00:00.000Z')
})

test('a Custom range runs from its first midnight to the end of its last day, and leaves an unfinished day to moss', () => {
  const now = new Date('2026-12-14T15:30:00Z')
  expect(customRange('2026-11-01', '2026-11-30', now, 'UTC')).toEqual({ from: '2026-11-01T00:00:00.000Z', to: '2026-12-01T00:00:00.000Z' })
  // the days are swapped when they come in the wrong order
  expect(customRange('2026-11-30', '2026-11-01', now, 'UTC')).toEqual({ from: '2026-11-01T00:00:00.000Z', to: '2026-12-01T00:00:00.000Z' })
  // Berlin moves its clock back on Oct 25: that day has 25 hours
  expect(customRange('2026-10-25', '2026-10-25', now, 'Europe/Berlin')).toEqual({ from: '2026-10-24T22:00:00.000Z', to: '2026-10-25T23:00:00.000Z' })
  // today has not ended, so the range ends now
  expect(customRange('2026-12-01', '2026-12-14', now, 'UTC')).toEqual({ from: '2026-12-01T00:00:00.000Z' })
  expect(filtersOf({ range: 'custom', from: '2026-11-01', to: '2026-11-30' }, now, 'l1', null, 'UTC'))
    .toEqual({ from: '2026-11-01T00:00:00.000Z', to: '2026-12-01T00:00:00.000Z', tz: 'UTC', library_id: 'l1' })
})

test('only a real calendar day is read from the address', () => {
  expect(parseDay('2026-02-28')).toEqual({ y: 2026, m: 1, d: 28 })
  expect(parseDay('2026-02-30')).toBeNull()
  expect(parseDay('12/01/2026')).toBeNull()
  expect(parseDay(null)).toBeNull()
})

test('the direct part of a peak is its streams minus its transcodes, never below zero', () => {
  expect(directPeak({ day: '2026-12-01', peak_streams: 5, peak_transcodes: 2 })).toBe(3)
  expect(directPeak({ day: '2026-12-01', peak_streams: 1, peak_transcodes: 2 })).toBe(0)
})

test('an hour bucket is named by its clock time in the range time zone', () => {
  const names = bucketNames({ bucket: 'hour', tz: 'America/New_York' })
  expect(names.short('2026-12-01T19:00:00Z')).toBe('14:00')
  expect(names.long('2026-12-01T19:00:00Z')).toMatch(/Dec 1, 2026, 14:00–15:00$/)
})

test('a moment in a table cell is its day (Today, Yesterday or the date) over its time, in the zone', () => {
  const now = new Date('2026-12-16T22:30:00Z')
  expect(dayAndTime('2026-12-16T20:51:00Z', 'UTC', now)).toEqual({ day: 'Today', time: '20:51' })
  expect(dayAndTime('2026-12-15T08:05:00Z', 'UTC', now)).toEqual({ day: 'Yesterday', time: '08:05' })
  expect(dayAndTime('2026-12-13T20:00:00Z', 'UTC', now).day).toMatch(/Dec 13.*2026/)
  // 22:30 UTC is already the 17th in Tokyo, so the 16th there is Yesterday
  expect(dayAndTime('2026-12-16T05:00:00Z', 'Asia/Tokyo', now)).toEqual({ day: 'Yesterday', time: '14:00' })
})


test('the short form of a range: the preset, or the days of a Custom range', () => {
  expect((['24h', '7d', '30d', '90d', '1y', 'all'] as const).map((r) => rangeShort(r, '2026-11-01', '2026-11-30'))).toEqual(['24h', '7d', '30d', '90d', '1y', 'All'])
  expect(rangeShort('custom', '2026-11-01', '2026-11-01')).toBe('1d')
  expect(rangeShort('custom', '2026-11-01', '2026-11-12')).toBe('12d')
  // the last day before the first one: the range is read the right way round
  expect(rangeShort('custom', '2026-11-12', '2026-11-01')).toBe('12d')
  expect(rangeShort('custom', '2024-01-01', '2026-12-30')).toBe('3y')
})
