import { expect, test } from 'vitest'
import { DEFAULT_SUBTITLE_STYLE, resolveStyle } from './style'
import { exportStyleCode, importStyleCode } from './styleCode'

const mine = resolveStyle(DEFAULT_SUBTITLE_STYLE, {
  size: 7, font: 'serif', color: '#ffeeaa', edge: 'shadow', position: 12,
  background: { color: '#112233', opacity: 0.6 },
})

test('a style survives export and import, with its name', () => {
  const result = importStyleCode(exportStyleCode(mine, 'Movie night'))
  expect(result).toEqual({ ok: true, name: 'Movie night', style: { ...mine, preset: 'custom' } })
})

test('a code without a name imports without one', () => {
  const result = importStyleCode(exportStyleCode(mine))
  expect(result.ok && result.name).toBeFalsy()
})

test('non-ASCII names round-trip', () => {
  const result = importStyleCode(exportStyleCode(mine, 'Phụ đề 字幕 ✨'))
  expect(result.ok && result.name).toBe('Phụ đề 字幕 ✨')
})

test('whitespace, line breaks and padding around a pasted code are ignored', () => {
  const code = exportStyleCode(mine)
  const wrapped = `  ${code.slice(0, 20)}\n${code.slice(20, 60)} \n${code.slice(60)}  `
  expect(importStyleCode(wrapped).ok).toBe(true)
})

test('empty, wrong, truncated and edited codes are refused with a reason', () => {
  const code = exportStyleCode(mine)
  expect(importStyleCode('   ')).toEqual({ ok: false, reason: 'empty' })
  expect(importStyleCode('hello')).toEqual({ ok: false, reason: 'format' })
  expect(importStyleCode(code.replace('KOWSUB1', 'KOWSUB9'))).toEqual({ ok: false, reason: 'format' })
  expect(importStyleCode(code.slice(0, -10))).toEqual({ ok: false, reason: 'format' })
  expect(importStyleCode(code.slice(0, -3))).toEqual({ ok: false, reason: 'checksum' })
  const [prefix, payload, sum] = code.split('.')
  const edited = payload!.slice(0, 5) + (payload![5] === 'A' ? 'B' : 'A') + payload!.slice(6)
  expect(importStyleCode(`${prefix}.${edited}.${sum}`)).toEqual({ ok: false, reason: 'checksum' })
  expect(importStyleCode('x'.repeat(5000))).toEqual({ ok: false, reason: 'format' })
})

test('exporting a damaged style still gives a valid, normalised code', () => {
  const result = importStyleCode(exportStyleCode({ ...mine, size: 9999, color: 'red' } as never))
  expect(result.ok && result.style.size).toBe(12)
  expect(result.ok && result.style.color).toBe(DEFAULT_SUBTITLE_STYLE.color)
})
