import { beforeEach, expect, test } from 'vitest'
import { DEFAULT_SWIPES, readSwipes, saveSwipe } from './swipeActions'

beforeEach(() => localStorage.clear())

test('defaults: right plays (long from the start), left marks watched (long searches)', () => {
  expect(readSwipes()).toEqual(DEFAULT_SWIPES)
  expect(DEFAULT_SWIPES).toEqual({ 'right-short': 'play', 'right-long': 'restart', 'left-short': 'watched', 'left-long': 'search' })
})

test('a saved slot is kept and the others keep their defaults', () => {
  saveSwipe('left-short', 'none')
  expect(readSwipes()).toEqual({ ...DEFAULT_SWIPES, 'left-short': 'none' })
})

test('broken or unknown stored values fall back to the defaults', () => {
  localStorage.setItem('kow-swipe-actions', '{"left-short":"explode","right-long":"watched"')
  expect(readSwipes()).toEqual(DEFAULT_SWIPES)
  localStorage.setItem('kow-swipe-actions', '{"left-short":"explode","right-long":"watched"}')
  expect(readSwipes()).toEqual({ ...DEFAULT_SWIPES, 'right-long': 'watched' })
})
