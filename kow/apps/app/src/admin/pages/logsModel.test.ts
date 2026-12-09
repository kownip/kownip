import { expect, test } from 'vitest'
import { apiUrl } from '@kow/shared'
import { EMPTY_FILTER, logQuery, type LogStatus } from '../api/queries/logs'
import { age, bytes, statusLines } from './logsModel'

const now = new Date('2026-11-20T12:00:00Z')
const url = (query: ReturnType<typeof logQuery>) => apiUrl('/api/v1/admin/logs', { query })

test('the filter becomes the query string', () => {
  expect(url(logQuery(EMPTY_FILTER, undefined, 100, now))).toBe('/api/v1/admin/logs?limit=100')
  expect(url(logQuery({ ...EMPTY_FILTER, level: 'warn', since: '1h', requestId: ' abc ', job: 'j1' }, 'c9', 50, now))).toBe(
    '/api/v1/admin/logs?level=warn&from=2026-11-20T11%3A00%3A00.000Z&request_id=abc&job=j1&cursor=c9&limit=50',
  )
})

test('a text search with no range looks at the last 24 hours', () => {
  const query = logQuery({ ...EMPTY_FILTER, q: 'boom' }, undefined, 100, now)
  expect(query.q).toBe('boom')
  expect(query.from).toBe('2026-11-19T12:00:00.000Z')
})

test('sizes, ages and the status lines', () => {
  expect(bytes(512)).toBe('512 B')
  expect(bytes(3 * 1024 * 1024 + 400 * 1024)).toBe('3.4 MB')
  expect(age(48 * 3600)).toBe('2 days')
  expect(age(3600)).toBe('1 hour')
  expect(age(7200)).toBe('2 hours')
  const lines = statusLines({
    stored: true, file: false, used_bytes: 1024 * 1024, max_bytes: 256 * 1024 * 1024,
    max_age_seconds: { low: 172800, normal: 1209600, high: 7776000 }, dropped: 3, purged: 10,
    last_purge: null, debug_until: null,
  })
  expect(lines[0]).toEqual(['Disk use', '1.0 MB of 256.0 MB'])
  expect(lines.map(([name]) => name)).toEqual(['Disk use', 'Kept for', 'Not stored', 'Log file'])
  expect(statusLines({ stored: false } as LogStatus)).toEqual([['Stored log', 'Off. The server could not open logs.db.']])
})
