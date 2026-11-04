import { expect, test } from 'vitest'
import { isPartial } from './playback'

const progress = (position_ms: number, watched = false) => ({ item_id: 'e', position_ms, duration_ms: 1000, watched, updated_at: '' })

test('only a position part way through counts as partial', () => {
  expect(isPartial(progress(400))).toBe(true)
  expect(isPartial(progress(0))).toBe(false)
  expect(isPartial(progress(1000))).toBe(false)
  expect(isPartial(progress(400, true))).toBe(false)
  expect(isPartial(null)).toBe(false)
})
