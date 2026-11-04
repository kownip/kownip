import { expect, test } from 'vitest'
import { SUBTITLE_PRESETS, SUBTITLE_PRESET_TABLE } from './presets'
import { normalizeStyle } from './style'

test('every preset is already a valid, normalised style that names itself', () => {
  for (const p of SUBTITLE_PRESETS) {
    expect(normalizeStyle(p.style)).toEqual(p.style)
    expect(p.style.preset).toBe(p.id)
    expect(SUBTITLE_PRESET_TABLE[p.id]).toBe(p.style)
  }
})

test('fansub is the Crunchyroll look: white, outline and shadow, no box, at the bottom edge margin', () => {
  const s = SUBTITLE_PRESET_TABLE.fansub!
  expect(s).toMatchObject({ color: '#ffffff', edge: 'outline-shadow', position: 0, size: 5.75 })
  expect(s.background.opacity).toBe(0)
})
