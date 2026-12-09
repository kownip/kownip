import { expect, test } from 'vitest'
import type { LogStatus } from '../api/queries/logs'
import { age, bytes, statusLines } from './logsModel'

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
