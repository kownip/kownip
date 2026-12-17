import { useRef } from 'react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { useListAfterPage } from './hooks'

function List() {
  const ref = useRef<HTMLUListElement>(null)
  useListAfterPage(ref, true, 1)
  return <ul ref={ref} data-testid="list" />
}

/** A window whose media queries match `ultrawide` or not. */
function windowIs(ultrawide: boolean) {
  vi.stubGlobal('matchMedia', (query: string) => ({ matches: ultrawide && query.includes('21 / 9'), addEventListener() {}, removeEventListener() {} }))
}

const page = document.documentElement
beforeEach(() => {
  // A page with 500px left to scroll.
  Object.defineProperty(page, 'scrollHeight', { configurable: true, value: 1500 })
  Object.defineProperty(page, 'clientHeight', { configurable: true, value: 1000 })
  page.scrollTop = 0
  page.scrollBy = vi.fn()
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const wheelDown = (el: Element) => {
  const event = new WheelEvent('wheel', { deltaY: 100, cancelable: true, bubbles: true })
  el.dispatchEvent(event)
  return event
}

test('a wheel over the list moves the page first while the page has room', () => {
  windowIs(false)
  const { getByTestId } = render(<List />)
  const event = wheelDown(getByTestId('list'))
  expect(event.defaultPrevented).toBe(true)
  expect(page.scrollBy).toHaveBeenCalledWith({ top: 100, behavior: 'instant' })
})

test('on an ultrawide window the list scrolls first: the browser scrolls it, the page stays', () => {
  windowIs(true)
  const { getByTestId } = render(<List />)
  const event = wheelDown(getByTestId('list'))
  expect(event.defaultPrevented).toBe(false)
  expect(page.scrollBy).not.toHaveBeenCalled()
})
