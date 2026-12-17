import { expect, test } from 'vitest'
import { segmentSummary } from './segmentSummary'

const span = (kind: 'intro' | 'credits', start_ms: number, end_ms: number | null) => ({ kind, start_ms, end_ms, final: true, source: 'fingerprint' as const, confidence: 0.9, locked: false })

test('both found: complete, with the times in the parts', () => {
  const s = segmentSummary({ segments: [span('intro', 92_000, 182_000), span('credits', 1_318_000, null)], locked_kinds: [] })
  expect(s.label).toBe('Both')
  expect(s.complete).toBe(true)
  expect(s.parts.map((p) => p.text)).toEqual(['Intro: 1:32 to 3:02', 'Credits: 21:58 to the end'])
})

test('credits set by hand to none count as done; credits not found do not', () => {
  const none = segmentSummary({ segments: [span('intro', 0, 90_000)], locked_kinds: ['credits'] })
  expect([none.label, none.complete, none.parts[1].state]).toEqual(['Intro', true, 'none'])
  const missing = segmentSummary({ segments: [span('intro', 0, 90_000)], locked_kinds: [] })
  expect([missing.label, missing.complete, missing.parts[1].state]).toEqual(['Intro', false, 'missing'])
})

test('the credits alone are Outro', () => {
  expect(segmentSummary({ segments: [span('credits', 1_300_000, null)], locked_kinds: [] }).label).toBe('Outro')
})

test('nothing found, and nothing at all by hand', () => {
  expect(segmentSummary({ segments: [], locked_kinds: [] }).label).toBe('None')
  expect(segmentSummary({ segments: [], locked_kinds: ['intro', 'credits'] })).toMatchObject({ label: 'None', complete: true })
  expect(segmentSummary({ segments: [], locked_kinds: ['credits'] })).toMatchObject({ label: 'None', complete: false })
})
