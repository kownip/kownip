import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { swallowNextClick } from './swallowNextClick'

let el: HTMLElement
let button: HTMLElement
const pressed = vi.fn()
beforeEach(() => {
  vi.useFakeTimers()
  pressed.mockClear()
  el = document.body.appendChild(document.createElement('div'))
  button = el.appendChild(document.createElement('button'))
  button.addEventListener('click', pressed)
})
afterEach(() => { el.remove(); vi.useRealTimers() })

const click = () => {
  const event = new MouseEvent('click', { bubbles: true, cancelable: true })
  button.dispatchEvent(event)
  return event
}

test('the next click does not reach what is under the finger; the one after does', () => {
  swallowNextClick(el)
  expect(click().defaultPrevented).toBe(true)
  expect(pressed).not.toHaveBeenCalled()
  expect(click().defaultPrevented).toBe(false)
  expect(pressed).toHaveBeenCalledTimes(1)
})

test('a drag with no click does not stop a later click', () => {
  swallowNextClick(el)
  vi.advanceTimersByTime(0)
  click()
  expect(pressed).toHaveBeenCalledTimes(1)
})

test('cancel lets the next click through and leaves no timer', () => {
  swallowNextClick(el)()
  click()
  expect(pressed).toHaveBeenCalledTimes(1)
  expect(vi.getTimerCount()).toBe(0)
})
