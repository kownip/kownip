import { expect, test } from 'vitest'
import { streamTrackIndex } from './streamTrack'

const sub = (language: string, kind = 'subtitles') => ({ kind, language })
const text = (...langs: (string | undefined)[]) => langs.map((language, i) => ({ number: i + 3, language }))

test('the same count and languages: the position decides, whatever the tag spelling', () => {
  const tracks = [sub('en'), sub('es-ES'), sub('jpn', 'forced')]
  const file = text('eng', 'spa', 'ja')
  expect(streamTrackIndex(tracks, file, 3)).toBe(0)
  expect(streamTrackIndex(tracks, file, 4)).toBe(1)
  expect(streamTrackIndex(tracks, file, 5)).toBe(2)
})

test('the file order is by track number, not by the order the list comes in', () => {
  const file = [{ number: 7, language: 'fre' }, { number: 4, language: 'eng' }]
  expect(streamTrackIndex([sub('eng'), sub('fre')], file, 7)).toBe(1)
})

test('two tracks in one language keep their order', () => {
  const tracks = [sub('spa'), sub('chi'), sub('spa'), sub('chi')]
  const file = text('spa', 'chi', 'spa', 'chi')
  expect(streamTrackIndex(tracks, file, 5)).toBe(2)
  expect(streamTrackIndex(tracks, file, 6)).toBe(3)
})

test("a track of the player's own and other kinds do not move the match", () => {
  const tracks = [{ kind: 'metadata', language: '' }, sub('en', 'captions'), sub('eng'), sub('spa'), sub('spa')]
  const file = text('eng', 'spa', 'spa')
  // Four candidates for three tracks: the occurrence within the language decides.
  expect(streamTrackIndex(tracks, file, 3)).toBe(1)
  expect(streamTrackIndex(tracks, file, 5)).toBe(4)
})

test('a track the server left out does not shift the others', () => {
  const tracks = [sub('eng'), sub('ger')]
  const file = text('eng', 'fre', 'ger')
  expect(streamTrackIndex(tracks, file, 5)).toBe(1)
  expect(streamTrackIndex(tracks, file, 4)).toBe(-1)
})

test('languages that disagree at the same count fall back to the language', () => {
  expect(streamTrackIndex([sub('spa'), sub('eng')], text('eng', 'spa'), 3)).toBe(1)
})

test('an unknown language does not count against the position', () => {
  expect(streamTrackIndex([sub(''), sub('eng')], text(undefined, 'eng'), 3)).toBe(0)
  expect(streamTrackIndex([sub('und'), sub('eng')], text('und', 'eng'), 4)).toBe(1)
})

test('no pick, a picture track or no stream track shows none', () => {
  const tracks = [sub('eng')]
  expect(streamTrackIndex(tracks, text('eng'), 0)).toBe(-1)
  expect(streamTrackIndex(tracks, text('eng'), 9)).toBe(-1)
  expect(streamTrackIndex([], text('eng'), 3)).toBe(-1)
})
