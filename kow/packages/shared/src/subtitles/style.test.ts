import { expect, test } from 'vitest'
import { DEFAULT_SUBTITLE_STYLE as D, normalizeStyle, resolveStyle } from './style'

test('resolveStyle merges layers in order and keeps the preset intact', () => {
  const preset = { ...D, size: 6, preset: 'big' }
  const out = resolveStyle(preset, { size: 8, background: { opacity: 0.5 } }, null, { size: 9, color: '#ff0000' })
  expect(out.size).toBe(9)
  expect(out.color).toBe('#ff0000')
  expect(out.background).toEqual({ ...D.background, opacity: 0.5 })
  expect(out.preset).toBe('big')
  expect(preset.size).toBe(6)
  expect(preset.background).toEqual(D.background)
})

test('resolveStyle ignores invalid override values', () => {
  const out = resolveStyle(D, { size: Number.NaN, color: 'red', edge: 'glow' as never })
  expect(out).toEqual(D)
})

test('normalizeStyle falls back to defaults for garbage', () => {
  for (const raw of [undefined, null, 5, 'x', [], {}, { size: {} , background: 7 }]) expect(normalizeStyle(raw)).toEqual(D)
})

test('normalizeStyle clamps ranges and normalises colours', () => {
  const out = normalizeStyle({ size: 500, position: -3, color: '#ABC', background: { opacity: 4, padding: -1, color: 'url(x)' }, font: 'comic', edge: 'raised' })
  expect(out.size).toBe(12)
  expect(out.position).toBe(0)
  expect(out.color).toBe('#aabbcc')
  expect(out.background).toEqual({ ...D.background, opacity: 1, padding: 0 })
  expect(out.font).toBe(D.font)
  expect(out.edge).toBe('raised')
})

test('normalizeStyle accepts an old or partial stored style and always reports version 1', () => {
  const out = normalizeStyle({ version: 0, preset: 'cinema', size: '7', overrideEmbedded: false })
  expect(out).toEqual({ ...D, preset: 'cinema', size: 7, overrideEmbedded: false })
})
