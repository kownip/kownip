import { useRef } from 'react'
import { cleanup, fireEvent, render } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { useHeroSwipe } from './heroSwipe'

const onStep = vi.fn()
const open = vi.fn()
let duration = '0.38s'
beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  onStep.mockClear()
  open.mockClear()
  duration = '0.38s'
  vi.spyOn(window, 'getComputedStyle').mockImplementation(() => ({ transitionProperty: 'translate', transitionDuration: duration, transitionDelay: '0s' }) as CSSStyleDeclaration)
})
afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.useRealTimers() })

function Track({ page }: { page: string }) {
  const hero = useRef<HTMLElement>(null)
  useHeroSwipe(hero, { enabled: true, hasPrevious: true, hasNext: true, pageKey: page, onStep })
  return <section ref={hero}><div className="ph-track"><button type="button" onClick={open}>Title</button></div></section>
}

function setup() {
  const view = render(<Track page="1" />)
  const hero = view.container.querySelector('section')!
  Object.defineProperty(hero, 'offsetWidth', { value: 400 })
  const button = view.getByRole('button', { hidden: true })
  const swipe = () => {
    const at = (clientX: number) => ({ pointerId: 1, isPrimary: true, pointerType: 'touch', clientX, clientY: 100 })
    fireEvent.pointerDown(button, at(300))
    fireEvent.pointerMove(button, at(250))
    fireEvent.pointerMove(button, at(100))
    fireEvent.pointerUp(button, at(100))
  }
  return { ...view, hero, button, swipe }
}

test('a swipe turns the page once the track has slid, and does not press what is under the finger', () => {
  const { button, swipe } = setup()
  swipe()
  fireEvent.click(button)
  expect(open).not.toHaveBeenCalled()
  vi.advanceTimersByTime(380)
  expect(onStep).not.toHaveBeenCalled()
  vi.advanceTimersByTime(50)
  expect(onStep).toHaveBeenCalledTimes(1)
  expect(onStep).toHaveBeenCalledWith(1)
  fireEvent.click(button)
  expect(open).toHaveBeenCalledTimes(1)
})

test('a hero removed while its page slides does not step', () => {
  const { swipe, unmount } = setup()
  swipe()
  unmount()
  vi.advanceTimersByTime(2000)
  expect(onStep).not.toHaveBeenCalled()
  expect(vi.getTimerCount()).toBe(0)
})

test('a page that changes another way ends the turn, and the next swipe works', () => {
  const { swipe, rerender } = setup()
  swipe()
  rerender(<Track page="2" />)
  vi.advanceTimersByTime(2000)
  expect(onStep).not.toHaveBeenCalled()
  swipe()
  vi.advanceTimersByTime(2000)
  expect(onStep).toHaveBeenCalledTimes(1)
})

test('with no slide the page changes at once, and the click that ends the drag still presses nothing', async () => {
  duration = '0s'
  const { button, swipe, rerender } = setup()
  swipe()
  await Promise.resolve()
  expect(onStep).toHaveBeenCalledTimes(1)
  rerender(<Track page="2" />)
  fireEvent.click(button)
  expect(open).not.toHaveBeenCalled()
})
