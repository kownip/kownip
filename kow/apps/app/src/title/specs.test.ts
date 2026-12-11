import { expect, test } from 'vitest'
import { needsTranscode, specLine, subtitleChoices } from './specs'

const file = (tracks: object[]) => ({ id: 'f', playable: true, tracks }) as Parameters<typeof specLine>[0]

test('the spec line names resolution, video codec and the default audio track', () => {
  expect(specLine(file([
    { type: 'video', number: 0, codec: 'h264', width: 1920, height: 1080, default: true, forced: false },
    { type: 'audio', number: 1, codec: 'aac', channels: 2, default: false, forced: false },
    { type: 'audio', number: 2, codec: 'ac3', channels: 6, default: true, forced: false },
  ]))).toBe('1080p · H.264 · AC-3 5.1')
})

test('4K is named, and missing pieces are left out', () => {
  expect(specLine(file([{ type: 'video', number: 0, codec: 'hevc', width: 3840, height: 2160, default: true, forced: false }]))).toBe('4K · HEVC')
  expect(specLine(undefined)).toBe('')
})

test('subtitle tracks become choices with a short code', () => {
  const [en] = subtitleChoices(file([{ type: 'subtitle', number: 3, codec: 'subrip', language: 'en', default: false, forced: false }]))
  expect(en).toMatchObject({ number: 3, code: 'EN', label: 'English [SRT]', language: 'en', picture: false })
})

test('the label is language and format in brackets, without the track title', () => {
  const t = (number: number, title: string, extra = {}) => ({ type: 'subtitle', number, codec: 'ass', language: 'en', title, default: false, forced: false, ...extra })
  expect(subtitleChoices(file([t(1, '[ToonsHub]')])).map((c) => c.label)).toEqual(['English [ASS]'])
  expect(subtitleChoices(file([t(1, 'Signs', { forced: true })])).map((c) => c.label)).toEqual(['English [ASS] · forced'])
})

test('tracks that would read the same get their titles if those differ, and a count if not', () => {
  const t = (number: number, title: string) => ({ type: 'subtitle', number, codec: 'ass', language: 'en', title, default: false, forced: false })
  expect(subtitleChoices(file([t(1, 'Full'), t(2, 'Signs')])).map((c) => c.label)).toEqual(['English [ASS] · Full', 'English [ASS] · Signs'])
  expect(subtitleChoices(file([t(1, '[ToonsHub]'), t(2, '[ToonsHub]')])).map((c) => c.label)).toEqual(['English [ASS] · 1', 'English [ASS] · 2'])
  expect(subtitleChoices(file([t(1, ''), t(2, 'Signs')])).map((c) => c.label)).toEqual(['English [ASS] · 1', 'English [ASS] · 2'])
})

test('picture subtitle codecs are marked, since only they need burning in', () => {
  const [pgs] = subtitleChoices(file([{ type: 'subtitle', number: 5, codec: 'hdmv_pgs_subtitle', language: 'ja', default: false, forced: false }]))
  expect(pgs).toMatchObject({ picture: true, language: 'ja' })
})

test('a file needs transcoding when its video or default audio is outside what the browser plays', () => {
  const v = (codec: string) => ({ type: 'video', number: 0, codec, default: true, forced: false })
  const a = (codec: string, def = true) => ({ type: 'audio', number: 1, codec, default: def, forced: false })
  expect(needsTranscode(file([v('h264'), a('aac')]))).toBe(false)
  expect(needsTranscode(file([v('hevc'), a('aac')]))).toBe(true)
  expect(needsTranscode(file([v('h264'), a('opus')]))).toBe(true)
  // Only the default audio track counts: an extra Opus track does not matter.
  expect(needsTranscode(file([v('h264'), a('aac'), { ...a('opus', false), number: 2 }]))).toBe(false)
  expect(needsTranscode(undefined)).toBe(false)
})
