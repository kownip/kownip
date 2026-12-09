import { expect, test } from 'vitest'
import { resumeAt } from './playback'

test('resumeAt continues from the saved position unless watched', () => {
  expect(resumeAt(null)).toBe(0)
  expect(resumeAt({ item_id: 'm', position_ms: 90_000, duration_ms: 1, watched: false, updated_at: '' })).toBe(90_000)
  expect(resumeAt({ item_id: 'm', position_ms: 90_000, duration_ms: 1, watched: true, updated_at: '' })).toBe(0)
})
