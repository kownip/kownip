import { expect, test, vi } from 'vitest'
import { lockScroll } from './useScrollLock'

test('the page is pinned while a lock is held, nested locks count, and the offset comes back', () => {
  Object.defineProperty(window, 'scrollY', { configurable: true, value: 240 })
  const scrollTo = vi.spyOn(window, 'scrollTo').mockImplementation(() => {})
  const first = lockScroll()
  expect(document.body.style.position).toBe('fixed')
  expect(document.body.style.top).toBe('-240px')
  const second = lockScroll()
  first()
  expect(document.body.style.position).toBe('fixed') // the inner sheet still holds it
  second()
  expect(document.body.style.position).toBe('')
  expect(scrollTo).toHaveBeenCalledWith(0, 240)
  expect(document.documentElement.hasAttribute('data-scroll-locked')).toBe(false)
  second() // a second release does nothing
  expect(scrollTo).toHaveBeenCalledTimes(1)
})
