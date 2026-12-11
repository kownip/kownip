import { expect, test } from 'vitest'
import type { Job } from '../api/queries/jobs'
import type { Library } from '../api/queries/libraries'
import { formatBytes, statusOf } from './librariesModel'

test('formatBytes uses binary units with one decimal and plain bytes below 1 KB', () => {
  expect(formatBytes(0)).toBe('0 B')
  expect(formatBytes(812)).toBe('812 B')
  expect(formatBytes(1536)).toBe('1.5 KB')
  expect(formatBytes(4831838208)).toBe('4.5 GB')
  expect(formatBytes(1649267441664)).toBe('1.5 TB')
})

const lib = (patch: Partial<Library> = {}) => ({ id: 'a', last_scan_at: '2026-11-20T10:00:00Z', ...patch }) as Library
const job = (patch: Partial<Job>) => ({ id: 'j', key: 'a', kind: 'scan', state: 'succeeded', ...patch }) as Job
const clean = { unmatched: 0, unprobed: 0 }

test('statusOf is healthy only when a scanned library has known, clean counts and nothing waiting', () => {
  expect(statusOf(lib(), [], undefined, clean)).toBe('healthy')
  expect(statusOf(lib(), [], undefined)).toBe('ok')
  expect(statusOf(lib(), [], undefined, { unmatched: 1, unprobed: 0 })).toBe('ok')
  expect(statusOf(lib(), [], undefined, { unmatched: 0, unprobed: 2 })).toBe('ok')
})

test('statusOf keeps running, new and failed ahead of healthy', () => {
  expect(statusOf(lib(), [job({ state: 'running' })], undefined, clean)).toBe('running')
  expect(statusOf(lib({ last_scan_at: undefined }), [], undefined, clean)).toBe('new')
  const failedScan = job({ result: { added: 0, failed: [{ path: '/x', error: 'bad' }] } as unknown as Job['result'] })
  expect(statusOf(lib(), [], failedScan, clean)).toBe('failed')
})

test('statusOf is not healthy while a job for the library is queued or paused, but ignores reindex and other libraries', () => {
  expect(statusOf(lib(), [job({ state: 'queued' })], undefined, clean)).toBe('ok')
  expect(statusOf(lib(), [job({ state: 'paused', kind: 'metadata' })], undefined, clean)).toBe('ok')
  expect(statusOf(lib(), [job({ state: 'queued', kind: 'reindex' })], undefined, clean)).toBe('healthy')
  expect(statusOf(lib(), [job({ state: 'queued', key: 'b' })], undefined, clean)).toBe('healthy')
})
