import { expect, it } from 'vitest'
import { trackNote } from './trackNote'

it('labels each track by its processing, including audio-only transcodes', () => {
  const stream = { mode: 'transcode' as const, processing: { video: 'remux' as const, audio: 'transcode' as const } }
  expect(trackNote(stream, 'video')).toBe('Direct play')
  expect(trackNote(stream, 'audio', "EAC3 isn't supported")).toBe("Transcoding audio · EAC3 isn't supported")
  expect(trackNote({ mode: 'transcode', processing: { video: 'transcode' } }, 'video', 'lower quality chosen')).toBe('Transcoding video · lower quality chosen')
  expect(trackNote({ mode: 'remux' }, 'video')).toBe('Direct play')
  expect(trackNote({ mode: 'transcode' }, 'video')).toBe('Transcoding')
})
