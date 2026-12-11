import { expect, test } from 'vitest'
import { ApiError } from '@kow/shared'
import type { NamingConfig, RenamePreview } from '../api/queries/naming'
import { fromSettings, insertToken, previewSummary, problemsFrom, sameDraft, sortItems, splitPath, toConfig } from './namingModel'

const config: NamingConfig = {
  replace_illegal: true,
  colon: 'smart',
  multi_episode: 'prefixed_range',
  movie_file: '{Movie Title} ({Release Year}) {Quality Full}',
  movie_folder: '{Movie Title} ({Release Year})',
  standard_episode: '{Series Title} - S{season:00}E{episode:00} - {Episode Title} {Quality Full}',
  daily_episode: '{Series Title} - {Air-Date} - {Episode Title} {Quality Full}',
  anime_episode: '{Series Title} - S{season:00}E{episode:00} - {Episode Title} {Quality Full}',
  series_folder: '{Series Title}',
  season_folder: 'Season {season}',
  specials_folder: 'Specials',
  movie_default_group: 'Radarr',
  episode_default_group: 'Sonarr',
}

test('saved settings round-trip through the form state', () => {
  expect(toConfig(fromSettings(config))).toEqual(config)
})

test('a custom colon is a kind and a text, and goes back as an object', () => {
  const draft = fromSettings({ ...config, colon: { custom: ' ~ ' } })
  expect(draft.colon).toBe('custom')
  expect(draft.colonCustom).toBe(' ~ ')
  expect(toConfig(draft).colon).toEqual({ custom: ' ~ ' })
  expect(toConfig({ ...draft, colon: 'dash' }).colon).toBe('dash')
})

test('a field moss leaves out is empty, and the options fall back to the apps’ defaults', () => {
  const draft = fromSettings({ movie_file: '{Movie Title}' })
  expect(draft.formats.movie_file).toBe('{Movie Title}')
  expect(draft.formats.season_folder).toBe('')
  expect(draft.replaceIllegal).toBe(true)
  expect(draft.colon).toBe('smart')
  expect(draft.multiEpisode).toBe('prefixed_range')
})

test('sameDraft compares what would be sent', () => {
  const a = fromSettings(config)
  expect(sameDraft(a, fromSettings(config))).toBe(true)
  expect(sameDraft(a, { ...a, formats: { ...a.formats, movie_file: 'x' } })).toBe(false)
})

test('invalid_naming puts each message under its field; an unknown field goes to the form', () => {
  const error = new ApiError(400, 'invalid_naming', 'invalid naming', {
    violations: [
      { field: 'standard_episode', message: 'Must contain season and episode numbers OR Original Title' },
      { field: 'standard_episode', message: 'Second.' },
      { field: 'colon', message: 'Bad colon.' },
      { field: 'something_new', message: 'Odd.' },
    ],
  })
  const p = problemsFrom(error)
  expect(p.fields.standard_episode).toBe('Must contain season and episode numbers OR Original Title Second.')
  expect(p.fields.colon).toBe('Bad colon.')
  expect(p.form).toBe('Odd.')
})

test('invalid_naming with no list shows its message on the form; another error is described', () => {
  expect(problemsFrom(new ApiError(400, 'invalid_naming', 'Unknown token.')).form).toBe('Unknown token.')
  const other = problemsFrom(new ApiError(500, 'internal', 'boom'))
  expect(other.fields).toEqual({})
  expect(other.form).toBeTruthy()
})

test('a token goes in at the caret, with a space after a word and none after a bracket', () => {
  expect(insertToken('{Movie Title}', 'Release Year')).toEqual({ text: '{Movie Title} {Release Year}', caret: 28 })
  expect(insertToken('{Movie Title} (', 'Release Year')).toEqual({ text: '{Movie Title} ({Release Year}', caret: 29 })
  expect(insertToken('', 'Movie Title')).toEqual({ text: '{Movie Title}', caret: 13 })
  expect(insertToken('A B', 'X', 1, 2).text).toBe('A {X}B')
})

const item = (from: string, status: RenamePreview['items'][number]['status']) => ({ file_id: from, from, to: `new/${from}`, status, extras: [] })

test('the preview line counts renames and what is kept, with the reasons', () => {
  const counts = { move: 3, unchanged: 0, collision: 1, too_long: 0, missing_metadata: 2, unsafe: 0 }
  expect(previewSummary({ plan_id: 'p', library_id: 'l', folders: false, counts, items: [] })).toBe('3 files to rename, 3 kept (1 name taken, 2 no name)')
  const none = { move: 0, unchanged: 4, collision: 0, too_long: 0, missing_metadata: 0, unsafe: 0 }
  expect(previewSummary({ plan_id: 'p', library_id: 'l', folders: false, counts: none, items: [] })).toBe('Every file already has the right name.')
  expect(previewSummary({ plan_id: 'p', library_id: 'l', folders: false, counts: { ...none, move: 1 }, items: [] })).toBe('1 file to rename')
})

test('renames come first, then the problems, each by path', () => {
  const sorted = sortItems([item('b', 'collision'), item('z', 'move'), item('a', 'too_long'), item('c', 'move')])
  expect(sorted.map((i) => i.from)).toEqual(['c', 'z', 'a', 'b'])
})

test('a path splits into its folder and its file name', () => {
  expect(splitPath('Heat (1995)/Heat (1995).mkv')).toEqual({ folder: 'Heat (1995)/', name: 'Heat (1995).mkv' })
  expect(splitPath('Heat.mkv')).toEqual({ folder: '', name: 'Heat.mkv' })
})
