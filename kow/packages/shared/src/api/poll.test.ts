import { expect, test } from 'vitest'
import { POLL, pollWhile } from './poll'

const at = <T>(poll: ReturnType<typeof pollWhile<T>>, data: T | undefined) => poll({ state: { data } })

test('a list is read fast while it is busy and slowly otherwise', () => {
  const poll = pollWhile<number[]>((d) => !!d?.length)
  expect(at(poll, [1])).toBe(POLL.active)
  expect(at(poll, [])).toBe(POLL.idle)
  expect(at(poll, undefined)).toBe(POLL.idle)
})

test('the rates can be chosen, and the slow one can be never', () => {
  const poll = pollWhile<boolean>((d) => !!d, POLL.live, false)
  expect(at(poll, true)).toBe(POLL.live)
  expect(at(poll, false)).toBe(false)
})
