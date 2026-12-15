import { expect, test } from 'vitest'
import { sessionOf } from './sessionClaim'

test('the session is read from the signed link', () => {
  const token = (payload: string) => btoa(payload + 'x'.repeat(32)).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')
  expect(sessionOf(`/video/${token('6:file-1:1999999999:0123abcd')}/hls/file-1/master.m3u8`)).toBe('0123abcd')
  expect(sessionOf(`/video/${token('6:file-1:1999999999:')}/hls/file-1/master.m3u8`)).toBeUndefined()
  expect(sessionOf('/video/!!!/hls/x')).toBeUndefined()
  expect(sessionOf('/other/stream.m3u8')).toBeUndefined()
})
