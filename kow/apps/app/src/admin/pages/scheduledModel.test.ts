import { expect, test } from 'vitest'
import { howOften, lastRunText, nextRunText, runSummary } from './scheduledModel'

const now = new Date('2026-12-09T12:00:00')

test('how often: a preset, a whole number of units, a cron text, manual', () => {
  expect(howOften({ schedule: '6h0m0s', cadence_s: 21600 })).toBe('Every 6 hours')
  expect(howOften({ schedule: '30m0s', cadence_s: 1800 })).toBe('Every 30 minutes')
  expect(howOften({ schedule: '1m0s', cadence_s: 60 })).toBe('Every minute')
  expect(howOften({ schedule: '45s', cadence_s: 45 })).toBe('Every 45 seconds')
  expect(howOften({ schedule: '0 3 * * *', cadence_s: null })).toBe('Every day at 03:00')
  expect(howOften({ schedule: '15 4 * * 2', cadence_s: null })).toBe('15 4 * * 2')
  expect(howOften({ schedule: 'manual', cadence_s: null })).toBe('Manual only')
})

test('last run says so when the pass has not run since start', () => {
  expect(lastRunText({ last_run: null }, now)).toBe('Not run since kownip started')
  expect(lastRunText({ last_run: new Date('2026-12-09T09:04:00').toISOString() }, now)).toBe('Today 09:04')
})

test('next run says none is planned, with the reason when moss gives one', () => {
  expect(nextRunText({ next_run: null }, now)).toBe('None planned')
  expect(nextRunText({ next_run: null, next_run_reason: 'manual only' }, now)).toBe('None planned (manual only)')
  expect(nextRunText({ next_run: new Date('2026-12-09T18:30:00').toISOString() }, now)).toBe('Today 18:30')
})

test('a run is told in words: started, raised, or nothing', () => {
  expect(runSummary({ jobs: [] })).toBe('Nothing to run right now.')
  expect(runSummary({ jobs: [{ job_id: 'a', promoted: false }] })).toBe('Started.')
  expect(runSummary({ jobs: [{ job_id: 'a', promoted: true }] })).toBe('Already running, moved to the front.')
  expect(runSummary({ jobs: [{ job_id: 'a', promoted: false }, { job_id: 'b', promoted: false }] })).toBe('Started 2 jobs.')
})
