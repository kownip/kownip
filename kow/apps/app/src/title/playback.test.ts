import { expect, test } from 'vitest'
import { isPartial, preferencesOf } from './playback'

const progress = (position_ms: number, watched = false) => ({ item_id: 'e', position_ms, duration_ms: 1000, watched, updated_at: '' })

test('only a position part way through counts as partial', () => {
  expect(isPartial(progress(400))).toBe(true)
  expect(isPartial(progress(0))).toBe(false)
  expect(isPartial(progress(1000))).toBe(false)
  expect(isPartial(progress(400, true))).toBe(false)
  expect(isPartial(null)).toBe(false)
})

test('no pick sends no preferences, so the viewer\u2019s saved ones decide', () => {
  expect(preferencesOf({})).toEqual({})
})

test('a subtitle pick can select a specific track, a language, off, or a burned-in track', () => {
  expect(preferencesOf({ subtitle: { off: true } })).toMatchObject({ preferences: { subtitle_mode: 'off' } })
  expect(preferencesOf({ subtitle: { track: 4 } })).toEqual({ subtitle_track: 4 })
  expect(preferencesOf({ subtitle: { language: 'ja' } })).toMatchObject({ preferences: { subtitle_mode: 'on', subtitle_languages: ['ja'] } })
  expect(preferencesOf({ subtitle: { burn: 4 } })).toMatchObject({ burn_subtitle: 4 })
})
