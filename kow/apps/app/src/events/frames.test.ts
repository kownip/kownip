import { expect, test } from 'vitest'
import { hearsKind, parseFrame } from './frames'

test('reads the frames of the spec', () => {
  expect(parseFrame('{"t":"reset","reason":"connected"}')).toEqual({ t: 'reset', reason: 'connected' })
  expect(parseFrame('{"t":"reset","reason":"overflow"}')).toEqual({ t: 'reset', reason: 'overflow' })
  expect(parseFrame('{"t":"change","kind":"job","ids":["1","2"]}')).toEqual({ t: 'change', kind: 'job', ids: ['1', '2'] })
  expect(parseFrame('{"t":"change","kind":"preference","ids":["appearance"]}')).toEqual({ t: 'change', kind: 'preference', ids: ['appearance'] })
  expect(parseFrame('{"t":"change","kind":"library","ids":["l1"]}')).toEqual({ t: 'change', kind: 'library', ids: ['l1'] })
  expect(parseFrame('{"t":"error","code":"unauthenticated"}')).toEqual({ t: 'error', code: 'unauthenticated' })
})

test('ignores what is not a frame of the spec', () => {
  for (const text of ['', 'nope', 'null', '[]', '{"t":"reset"}', '{"t":"reset","reason":"later"}',
    '{"t":"change","kind":"job","ids":[1]}', '{"t":"change","kind":"job"}', '{"t":"error","code":"other"}', '{"t":"pong"}']) {
    expect(parseFrame(text)).toBeNull()
  }
})

test('a preference reaches every signed-in user', () => {
  expect(hearsKind('preference', false) && hearsKind('preference', true)).toBe(true)
})

test('job and grab reach administrators only; request and library reach everyone', () => {
  expect(hearsKind('library', false) && hearsKind('library', true)).toBe(true)
  expect(hearsKind('job', false)).toBe(false)
  expect(hearsKind('grab', false)).toBe(false)
  expect(hearsKind('request', false)).toBe(true)
  expect(hearsKind('job', true) && hearsKind('grab', true) && hearsKind('request', true)).toBe(true)
})
