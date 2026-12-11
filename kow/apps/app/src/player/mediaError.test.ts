import { expect, test } from 'vitest'
import { mediaFailure } from './mediaError'

test('distinguishes the browser error categories without inventing a cause', () => {
  expect(mediaFailure({ code: 1, message: '' }).message).toMatch(/interrupted/i)
  expect(mediaFailure({ code: 2, message: '' }).message).toMatch(/network/i)
  expect(mediaFailure({ code: 3, message: '' }).message).toMatch(/decode/i)
  expect(mediaFailure({ code: 4, message: '' }).message).toMatch(/format or a required codec/i)
  expect(mediaFailure(null).message).toMatch(/without explaining/i)
})

test('keeps the browser diagnostic and code for troubleshooting', () => {
  expect(mediaFailure({ code: 3, message: '  Media decode failed  ' }).details).toBe('Media error 3: Media decode failed')
  expect(mediaFailure({ code: 4, message: '' }).details).toBe('Media error 4')
  expect(mediaFailure({ code: 17, message: 'Other error' }).details).toBe('Media error 17: Other error')
})
