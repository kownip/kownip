import { expect, test } from 'vitest'
import type { LibraryImportCandidate } from '../api/client'
import { DEFAULT_OPTIONS, confidenceLabel, foundText, finalName, importRequest, rowFor } from './importModel'

const cand = (extra: Partial<LibraryImportCandidate> = {}): LibraryImportCandidate => ({
  name: 'tv', root_path: '/mnt/media/tv', kind: 'shows', confidence: 'high', reason: 'x',
  existing_library: null, recommended: true, ...extra,
})

test('a row takes what moss guessed, and its recommendation', () => {
  const row = rowFor(cand(), undefined, DEFAULT_OPTIONS)
  expect(row).toMatchObject({ kind: 'shows', selected: true, name: 'tv' })
})

test('with detection off every row takes the default kind', () => {
  const row = rowFor(cand(), undefined, { ...DEFAULT_OPTIONS, detect: false, defaultKind: 'movies' })
  expect(row.kind).toBe('movies')
})

test('a folder moss cannot guess falls back to the default kind and is not recommended', () => {
  const row = rowFor(cand({ kind: null, recommended: false }), undefined, { ...DEFAULT_OPTIONS, defaultKind: 'shows' })
  expect(row).toMatchObject({ kind: 'shows', selected: false })
})

test('edits win over the guess and the options', () => {
  const row = rowFor(cand(), { kind: 'movies', name: 'Series', selected: false }, DEFAULT_OPTIONS)
  expect(row).toMatchObject({ kind: 'movies', name: 'Series', selected: false })
})

test('the request holds only selected rows, named with the prefix and suffix', () => {
  const options = { ...DEFAULT_OPTIONS, prefix: 'Starr ', suffix: ' (4K)' }
  const rows = [
    rowFor(cand(), undefined, options),
    rowFor(cand({ name: 'skip', root_path: '/mnt/media/skip' }), { selected: false }, options),
  ]
  expect(finalName(rows[0]!, options)).toBe('Starr tv (4K)')
  expect(importRequest(rows, options, 3600)).toEqual({
    scan_interval_s: 3600,
    items: [{ name: 'Starr tv (4K)', kind: 'shows', root_path: '/mnt/media/tv' }],
  })
})

test('confidence reads as words, and nothing without a guess', () => {
  expect(confidenceLabel(cand())).toBe('Sure')
  expect(confidenceLabel(cand({ confidence: 'low' }))).toBe('Unsure')
  expect(confidenceLabel(cand({ kind: null, confidence: undefined }))).toBeUndefined()
})

test('foundText says in a few words what a folder looks like', () => {
  expect(foundText(cand({ kind: 'movies' }))).toBe('Folder matches Movies structure.')
  expect(foundText(cand({ kind: 'shows', confidence: 'medium' }))).toBe('Probably Series structure.')
  expect(foundText(cand({ confidence: 'low' }))).toBe('Mixed structure, so check the type.')
  expect(foundText(cand({ kind: null, confidence: undefined, note: 'no video files found' }))).toBe('No video files found.')
})
