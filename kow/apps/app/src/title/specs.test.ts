import { expect, test } from 'vitest'
import { specLine, subtitleChoices } from './specs'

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
  expect(en).toMatchObject({ number: 3, code: 'EN', label: 'English' })
})
