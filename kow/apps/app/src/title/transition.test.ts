import { afterEach, expect, test, vi } from 'vitest'
import type { NavigateFunction } from 'react-router'
import { TITLE_ART, arrivedByCard, closeTitle, openTitle, restoreCardFocus, toggleTitleHero } from './transition'

afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); document.documentElement.removeAttribute('data-opening') })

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

test('keeps the opening sequence active until the view transition finishes', async () => {
  let finish!: () => void
  const finished = new Promise<void>((resolve) => { finish = resolve })
  const transition = vi.fn((update: () => void) => { update(); return { finished } })
  Object.defineProperty(document, 'startViewTransition', { configurable: true, value: transition })
  try {
    openTitle(vi.fn() as unknown as NavigateFunction, card(), '/title/t1', { shelf: 'Just added', id: 't1' })
    expect(document.documentElement).toHaveAttribute('data-opening')
    finish()
    await finished
    expect(document.documentElement).not.toHaveAttribute('data-opening')
  } finally {
    Reflect.deleteProperty(document, 'startViewTransition')
  }
})

test('reduced motion opens immediately without a view transition', () => {
  vi.stubGlobal('matchMedia', vi.fn(() => ({ matches: true })))
  const transition = vi.fn()
  Object.defineProperty(document, 'startViewTransition', { configurable: true, value: transition })
  try {
    const navigate = vi.fn() as unknown as NavigateFunction
    openTitle(navigate, card(), '/title/t1', { shelf: 'Just added', id: 't1' })
    expect(navigate).toHaveBeenCalledWith('/title/t1')
    expect(transition).not.toHaveBeenCalled()
    expect(arrivedByCard()).toBe(false)
    expect(document.documentElement).not.toHaveAttribute('data-opening')
    const toggle = vi.fn()
    toggleTitleHero(toggle, true)
    expect(toggle).toHaveBeenCalledOnce()
    expect(transition).not.toHaveBeenCalled()
    expect(document.documentElement).not.toHaveAttribute('data-title-folding')
  } finally {
    Reflect.deleteProperty(document, 'startViewTransition')
  }
})

test('a hero fold scopes the view transition until it finishes', async () => {
  let finish!: () => void
  const finished = new Promise<void>((resolve) => { finish = resolve })
  const transition = vi.fn((update: () => void) => { update(); return { finished } })
  Object.defineProperty(document, 'startViewTransition', { configurable: true, value: transition })
  try {
    const toggle = vi.fn()
    toggleTitleHero(toggle, true)
    expect(toggle).toHaveBeenCalledOnce()
    expect(document.documentElement).toHaveAttribute('data-title-folding')
  } finally {
    finish()
    await finished
    Reflect.deleteProperty(document, 'startViewTransition')
  }
  expect(document.documentElement).not.toHaveAttribute('data-title-folding')
})

test('Back includes the hero in the page fade and preserves card focus', () => {
  const hero = document.createElement('section')
  hero.className = 'hero'
  hero.style.viewTransitionName = TITLE_ART
  document.body.append(hero)
  const seen: string[] = []
  const transition = vi.fn((update: () => void) => { seen.push(hero.style.viewTransitionName); update(); return { finished: Promise.resolve() } })
  Object.defineProperty(document, 'startViewTransition', { configurable: true, value: transition })
  try {
    openTitle(vi.fn() as unknown as NavigateFunction, card(), '/title/t1', { shelf: 'Just added', id: 't1' })
    vi.spyOn(history, 'length', 'get').mockReturnValue(3)
    const navigate = vi.fn() as unknown as NavigateFunction
    closeTitle(navigate)
    expect(navigate).toHaveBeenCalledWith(-1)
    expect(seen).toEqual([TITLE_ART, 'none'])
    expect(restoreCardFocus('Continue watching', 't1')).toBe(false)
    expect(restoreCardFocus('Just added', 't1')).toBe(true)
  } finally {
    hero.remove()
    Reflect.deleteProperty(document, 'startViewTransition')
  }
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
    expect(arrivedByCard()).toBe(false)
  } finally {
    Reflect.deleteProperty(document, 'startViewTransition')
  }
})
