import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { afterTransition } from './afterTransition'

let el: HTMLElement
let style: { transitionProperty: string; transitionDuration: string; transitionDelay: string }
beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  el = document.body.appendChild(document.createElement('div'))
  style = { transitionProperty: 'opacity, translate', transitionDuration: '0.15s, 380ms', transitionDelay: '0s' }
  vi.spyOn(window, 'getComputedStyle').mockImplementation(() => style as CSSStyleDeclaration)
})
afterEach(() => { el.remove(); vi.restoreAllMocks(); vi.unstubAllGlobals(); vi.useRealTimers() })

function end(target: HTMLElement, propertyName: string) {
  const event = new Event('transitionend', { bubbles: true })
  Object.defineProperty(event, 'propertyName', { value: propertyName })
  target.dispatchEvent(event)
}

test('calls done once when the property ends, and not again at the fallback', () => {
  const done = vi.fn()
  afterTransition(el, 'translate', done)
  end(el, 'translate')
  expect(done).toHaveBeenCalledTimes(1)
  end(el, 'translate')
  vi.advanceTimersByTime(5000)
  expect(done).toHaveBeenCalledTimes(1)
})

test('another property and a child do not end it', () => {
  const done = vi.fn()
  const child = el.appendChild(document.createElement('span'))
  afterTransition(el, 'translate', done)
  end(el, 'opacity')
  end(child, 'translate')
  expect(done).not.toHaveBeenCalled()
})

test('with no transitionend it is called after the property\'s own duration and the margin', () => {
  const done = vi.fn()
  afterTransition(el, 'translate', done)
  vi.advanceTimersByTime(429)
  expect(done).not.toHaveBeenCalled()
  vi.advanceTimersByTime(1)
  expect(done).toHaveBeenCalledTimes(1)
})

test('the delay counts, a short list of times repeats, and `all` covers the property', () => {
  const done = vi.fn()
  style = { transitionProperty: 'opacity, color, all', transitionDuration: '0.1s, 5s', transitionDelay: '0s, 0s, 0.2s' }
  afterTransition(el, 'transform', done)
  vi.advanceTimersByTime(349)
  expect(done).not.toHaveBeenCalled()
  vi.advanceTimersByTime(1)
  expect(done).toHaveBeenCalledTimes(1)
})

test('with no transition on the property it is called in a microtask', async () => {
  const done = vi.fn()
  style = { transitionProperty: 'none', transitionDuration: '0s', transitionDelay: '0s' }
  afterTransition(el, 'translate', done)
  expect(done).not.toHaveBeenCalled()
  await Promise.resolve()
  expect(done).toHaveBeenCalledTimes(1)
})

test('under reduced motion it is called in a microtask', async () => {
  const done = vi.fn()
  vi.stubGlobal('matchMedia', vi.fn(() => ({ matches: true })))
  afterTransition(el, 'translate', done)
  await Promise.resolve()
  expect(done).toHaveBeenCalledTimes(1)
})

test('cancel stops the event, the fallback and the microtask', async () => {
  const done = vi.fn()
  afterTransition(el, 'translate', done)()
  end(el, 'translate')
  vi.advanceTimersByTime(5000)
  style = { ...style, transitionProperty: 'none' }
  afterTransition(el, 'translate', done)()
  await Promise.resolve()
  expect(done).not.toHaveBeenCalled()
  expect(vi.getTimerCount()).toBe(0)
})
