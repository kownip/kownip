import { expect, test } from 'vitest'
import { withSubtitles } from './playbackDoc'

test('a change keeps the rest of the document', () => {
  const doc = { version: 1, audio: { language: 'ja' }, autoplay_next_episode: true, subtitles: { mode: 'off' as const, language: 'en' } }
  expect(withSubtitles(doc, { mode: 'always' })).toEqual({ ...doc, subtitles: { mode: 'always', language: 'en' } })
})

test('an empty document gets a version and the change', () => {
  expect(withSubtitles({ version: 0 }, { language: 'original' })).toEqual({ version: 1, subtitles: { language: 'original' } })
})
