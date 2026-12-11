import { expect, test } from 'vitest'
import { apiUrl } from '@kow/shared'
import { EMPTY_FILTER, logQuery } from './logs'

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
