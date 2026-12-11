import { afterEach, expect, test, vi } from 'vitest'
import type { NavigateFunction } from 'react-router'
import { TITLE_ART, closeTitle, openTitle, restoreCardFocus } from './transition'

afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); document.documentElement.removeAttribute('data-opening') })

const card = () => {
  const el = document.createElement('button')
  el.innerHTML = '<span class="hm-art"></span>'
  return el
}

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

test('phone: Back shrinks the title header into the card it was opened from, and the name lasts only for the transition', async () => {
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: query.includes('max-width: 760px'), media: query })))
  let finish!: () => void
  const finished = new Promise<void>((resolve) => { finish = resolve })
  Object.defineProperty(document, 'startViewTransition', { configurable: true, value: vi.fn((update: () => void) => { update(); return { finished } }) })
  const { shrinkName } = await import('./transition')
  const navigate = vi.fn() as unknown as NavigateFunction
  const el = card()
  document.body.append(el)
  openTitle(navigate, el, '/title/t1', { shelf: 'Just added', id: 't1' })
  const top = Object.assign(document.createElement('div'), { className: 'td-ph-top' })
  document.body.append(top)
  closeTitle(navigate)
  expect(top.style.viewTransitionName).toBe(TITLE_ART)
  expect(shrinkName('Just added', 't1')).toBe(true)
  expect(shrinkName('Just added', 't2')).toBe(false)
  el.querySelector<HTMLElement>('.hm-art')!.style.viewTransitionName = TITLE_ART // the card took it back
  finish()
  await finished
  await Promise.resolve()
  expect(shrinkName('Just added', 't1')).toBe(false)
  expect(el.querySelector<HTMLElement>('.hm-art')!.style.viewTransitionName).toBe('')
  el.remove(); top.remove()
  delete (document as { startViewTransition?: unknown }).startViewTransition
})

test('closing the title sheet photographs only the sheet: the root is marked until the transition ends, and the sheet drops its name in the new state', async () => {
  let finish!: () => void
  const finished = new Promise<void>((resolve) => { finish = resolve })
  const layer = Object.assign(document.createElement('dialog'), { className: 'modal-layer drawer-layer' })
  layer.append(Object.assign(document.createElement('div'), { className: 'drawer td-sheet-page' }))
  document.body.append(layer)
  const seen: { marked: boolean; name: string }[] = []
  const root = document.documentElement
  Object.defineProperty(document, 'startViewTransition', { configurable: true, value: vi.fn((update: () => void) => {
    seen.push({ marked: root.hasAttribute('data-closing-sheet'), name: layer.style.viewTransitionName })
    update()
    seen.push({ marked: root.hasAttribute('data-closing-sheet'), name: layer.style.viewTransitionName })
    return { finished }
  }) })
  try {
    const back = vi.fn()
    closeTitle(vi.fn() as unknown as NavigateFunction, back)
    expect(back).toHaveBeenCalledOnce()
    expect(seen).toEqual([{ marked: true, name: '' }, { marked: true, name: 'none' }])
    finish()
    await finished
    await Promise.resolve()
    expect(root).not.toHaveAttribute('data-closing-sheet')
  } finally {
    layer.remove()
    Reflect.deleteProperty(document, 'startViewTransition')
  }
})
