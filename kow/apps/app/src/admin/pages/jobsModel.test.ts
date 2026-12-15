import { expect, test } from 'vitest'
import type { Job } from '../api/queries/jobs'
import { hadNothingToDo, jobDescription, jobTarget, KIND_ABOUT, KIND_SHORT, KIND_WORD, resultSummary } from './jobsModel'

const job = (over: Partial<Job>): Job => ({
  id: 'j1', kind: 'scan', key: 'lib', subject: null, state: 'completed', priority: 'normal',
  created_at: '2026-01-01T00:00:00Z', tasks: { total: 0, done: 0, failed: 0 },
  ...over,
} as Job)

test('a job whose key is not a library names what it works on, never "Removed library"', () => {
  expect(jobTarget(job({ kind: 'rss-sync', key: 'rss-sync' }), undefined)).toBe('Enabled indexers')
  expect(jobTarget(job({ kind: 'export_strm', key: 'export_strm' }), undefined)).toBe('Every library')
  expect(jobTarget(job({ kind: 'usenet-health', key: 'usenet-health' }), undefined)).toBe('Usenet streams')
  expect(jobTarget(job({ kind: 'segments.now', key: 'season:s1', subject: 'Lost · Season 2' }), undefined)).toBe('Lost · Season 2')
  expect(jobTarget(job({ kind: 'segments.now', key: 'file:f1' }), undefined)).toBe('A file')
  // a library job whose library is gone still says so
  expect(jobTarget(job({ kind: 'scan', key: 'gone' }), undefined)).toBe('Removed library')
})

test('every kind of result reads as what the job did', () => {
  expect(resultSummary(job({ kind: 'segments', result: { files: 12, with_segments: 9, segments: 21 } as Job['result'] })))
    .toBe('12 files checked · 9 with segments · 21 segments found')
  expect(resultSummary(job({ kind: 'reindex', result: { done: 40, total: 40 } as Job['result'] }))).toBe('40 of 40 titles indexed')
  expect(resultSummary(job({ kind: 'usenet-health', result: { checked: 10, healthy: 8, missing: 2, inconclusive: 0, left: 0 } as Job['result'] })))
    .toBe('10 files checked · 8 healthy · 2 missing articles')
  expect(resultSummary(job({ kind: 'fast-start', result: { outcome: 'filled', bytes: 2 * 1024 ** 2 } as Job['result'] })))
    .toBe('Stored the first 2.0 MB')
  expect(resultSummary(job({ kind: 'fast-start', result: { outcome: 'no_room' } as Job['result'] }))).toBe('No room left in the store')
  expect(resultSummary(job({ kind: 'export_strm', result: { state: 'ok', message: '', written: 5, removed: 1, errors: [] } as Job['result'] })))
    .toBe('5 files written · 1 old file removed')
  expect(resultSummary(job({ kind: 'download-client-redownload', result: { files: 4, removed: 4, failed: 0, searched: 2 } as Job['result'] })))
    .toBe('4 of 4 files removed · 2 titles searched again')
})

test('a job without a result still says something specific', () => {
  expect(jobDescription(job({ kind: 'segments', state: 'completed' })))
    .toBe(`Nothing to do. ${KIND_ABOUT.segments}.`)
  expect(jobDescription(job({ kind: 'segments', state: 'completed', tasks: { total: 9, done: 9, failed: 0 } })))
    .toBe(`9 tasks done. ${KIND_ABOUT.segments}.`)
  expect(jobDescription(job({ kind: 'rss-sync', state: 'queued' }))).toBe(`${KIND_ABOUT['rss-sync']}.`)
  expect(jobDescription(job({ kind: 'scan', state: 'failed', error: 'disk gone' }))).toBe('Failed: disk gone')
  expect(jobDescription(job({ kind: 'segments', state: 'running', tasks: { total: 3, done: 1, failed: 0 } })))
    .toBe('Detecting segments · 1 of 3 done')
  expect(jobDescription(job({
    kind: 'segments', state: 'running', tasks: { total: 3, done: 1, failed: 0 },
    result: { files: 1, with_segments: 1, segments: 2 } as Job['result'],
  }))).toBe('Detecting segments · 1 of 3 done · 1 file checked · 1 with segments · 2 segments found')
})

test('every kind has a short name that is no longer than its full name', () => {
  for (const kind of Object.keys(KIND_WORD) as (keyof typeof KIND_WORD)[]) {
    expect(KIND_SHORT[kind]).toBeTruthy()
    expect(KIND_SHORT[kind].length).toBeLessThanOrEqual(KIND_WORD[kind].length)
  }
  expect(KIND_SHORT.segments).toBe('Intro & credits')
  expect(KIND_SHORT['db.backup']).toBe('DB snapshot')
})

test('only a succeeded job with no result and at most its planning task had nothing to do', () => {
  expect(hadNothingToDo(job({ kind: 'db.backup', tasks: { total: 1, done: 1, failed: 0 } }))).toBe(true)
  expect(hadNothingToDo(job({ kind: 'db.backup', tasks: { total: 5, done: 5, failed: 0 } }))).toBe(false)
  expect(hadNothingToDo(job({ kind: 'db.backup', state: 'running' }))).toBe(false)
  expect(hadNothingToDo(job({ kind: 'db.backup', state: 'failed' }))).toBe(false)
  expect(hadNothingToDo(job({ kind: 'db.backup', state: 'queued' }))).toBe(false)
  expect(hadNothingToDo(job({ kind: 'reindex', result: { done: 40, total: 40 } as Job['result'] }))).toBe(false)
})
