import { expect, test } from 'vitest'
import { formatBytes } from './librariesModel'

test('formatBytes uses binary units with one decimal and plain bytes below 1 KB', () => {
  expect(formatBytes(0)).toBe('0 B')
  expect(formatBytes(812)).toBe('812 B')
  expect(formatBytes(1536)).toBe('1.5 KB')
  expect(formatBytes(4831838208)).toBe('4.5 GB')
  expect(formatBytes(1649267441664)).toBe('1.5 TB')
})
