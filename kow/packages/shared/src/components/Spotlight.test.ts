import { expect, test } from 'vitest'
import { cardPlace } from './Spotlight'

/** The place after the page scrolled as far as `cardPlace` asked. */
function scrolled(box: { top: number; bottom: number }, height: number, view: number, bar: number) {
  const { scroll } = cardPlace(box, height, view, bar)
  const now = { top: box.top - scroll, bottom: box.bottom - scroll }
  return { box: now, ...cardPlace(now, height, view, bar) }
}

test('the card goes below the target, or above when only that side has the room', () => {
  expect(cardPlace({ top: 100, bottom: 200 }, 250, 700)).toEqual({ side: 'below', top: 222, scroll: 0, over: false })
  expect(cardPlace({ top: 400, bottom: 600 }, 250, 700)).toEqual({ side: 'above', top: 128, scroll: 0, over: false })
})

test('with room on neither side the page scrolls until the card is clear of the target', () => {
  // The Public URL setting on a phone.
  const target = { top: 282, bottom: 522 }
  expect(cardPlace(target, 284, 692, 52)).toMatchObject({ side: 'below', top: 396, scroll: 148, over: true })
  expect(scrolled(target, 284, 692, 52)).toMatchObject({ box: { top: 134, bottom: 374 }, top: 396, scroll: 0, over: false })
  expect(scrolled(target, 284, 692, 52).cap).toBeUndefined()
})

test('a part of a pixel is scrolled away too', () => {
  expect(scrolled({ top: 282.4, bottom: 522.4 }, 284, 692, 52)).toMatchObject({ scroll: 0, over: false })
})

test('in a window too small for both, the card gets lower and the target stops under the top bar', () => {
  const at = scrolled({ top: 180, bottom: 440 }, 300, 560, 52)
  expect(at).toMatchObject({ box: { top: 64, bottom: 324 }, top: 346, cap: 202, scroll: 0, over: false })
  expect(at.top + at.cap!).toBe(560 - 12)
})

test('with a target that fills the window, a low card lies over its end and stays in the window', () => {
  expect(scrolled({ top: 100, bottom: 700 }, 300, 692, 52)).toMatchObject({ box: { top: 64 }, top: 520, cap: 160, scroll: 0, over: true })
})
