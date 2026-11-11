import { afterEach, expect, test, vi } from 'vitest'
import type { NavigateFunction } from 'react-router'
import { TITLE_ART, arrivedByCard, closeTitle, openTitle, returnName } from './transition'

afterEach(() => vi.restoreAllMocks())

const card = () => {
  const el = document.createElement('button')
  el.innerHTML = '<span class="hm-art"></span>'
  return el
}

test('without view transitions it just navigates, and names nothing', () => {
  const navigate = vi.fn() as unknown as NavigateFunction
  const el = card()
  openTitle(navigate, el, '/title/t1', { shelf: 'Just added', id: 't1' })
  expect(navigate).toHaveBeenCalledWith('/title/t1')
  expect(el.querySelector<HTMLElement>('.hm-art')!.style.viewTransitionName).toBe('')
})

test('Back names the card it was opened from, in that shelf only, while it navigates', () => {
  const seen: (string | undefined)[] = []
  const navigate = vi.fn(() => seen.push(returnName('Just added', 't1'), returnName('Continue watching', 't1'))) as unknown as NavigateFunction
  openTitle(vi.fn() as unknown as NavigateFunction, card(), '/title/t1', { shelf: 'Just added', id: 't1' })
  vi.spyOn(history, 'length', 'get').mockReturnValue(3)
  closeTitle(navigate)
  expect(navigate).toHaveBeenLastCalledWith(-1)
  expect(seen).toEqual([TITLE_ART, undefined])
  expect(returnName('Just added', 't1')).toBeUndefined()
})

test('Back from a page that was not opened from a card is a plain navigation', () => {
  const navigate = vi.fn() as unknown as NavigateFunction
  vi.spyOn(history, 'length', 'get').mockReturnValue(1)
  closeTitle(navigate)
  expect(navigate).toHaveBeenCalledWith('/')
})

test('Continue watching uses a page fade both ways without naming the card or hero', () => {
  const transition = vi.fn((update: () => void) => { update(); return { finished: Promise.resolve() } })
  Object.defineProperty(document, 'startViewTransition', { configurable: true, value: transition })
  try {
    const el = card()
    const navigate = vi.fn() as unknown as NavigateFunction
    openTitle(navigate, el, '/title/t1', { shelf: 'Continue watching', id: 't1' }, undefined, 'fade')
    expect(el.querySelector<HTMLElement>('.hm-art')!.style.viewTransitionName).toBe('')
    expect(arrivedByCard()).toBe(false)
    expect(document.documentElement.hasAttribute('data-opening')).toBe(false)
    closeTitle(navigate)
    expect(transition).toHaveBeenCalledTimes(2)
    expect(returnName('Continue watching', 't1')).toBeUndefined()
  } finally {
    Reflect.deleteProperty(document, 'startViewTransition')
  }
})
