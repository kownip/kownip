import { afterEach, beforeEach, expect, test } from 'vitest'
import { installKeyboardInset } from './keyboard'

class FakeViewport extends EventTarget {
  height = 800
  offsetTop = 0
}

const root = document.documentElement
let vv: FakeViewport
let uninstall: () => void

function setViewport(value: unknown) {
  Object.defineProperty(window, 'visualViewport', { value, configurable: true })
}

beforeEach(() => {
  vv = new FakeViewport()
  Object.defineProperty(window, 'innerHeight', { value: 800, configurable: true })
  setViewport(vv)
  uninstall = installKeyboardInset()
})

afterEach(() => {
  uninstall()
  setViewport(undefined)
})

test('no keyboard: no attribute and no property', () => {
  expect(root.hasAttribute('data-keyboard')).toBe(false)
  expect(root.style.getPropertyValue('--keyboard-inset')).toBe('')
})

test('a resize with a 336px keyboard sets the inset and the attribute', () => {
  vv.height = 464
  vv.dispatchEvent(new Event('resize'))
  expect(root.style.getPropertyValue('--keyboard-inset')).toBe('336px')
  expect(root.hasAttribute('data-keyboard')).toBe(true)
})

test('offsetTop is subtracted on scroll', () => {
  vv.height = 464
  vv.offsetTop = 100
  vv.dispatchEvent(new Event('scroll'))
  expect(root.style.getPropertyValue('--keyboard-inset')).toBe('236px')
})

test('a small gap is not a keyboard', () => {
  vv.height = 760
  vv.dispatchEvent(new Event('resize'))
  expect(root.hasAttribute('data-keyboard')).toBe(false)
  expect(root.style.getPropertyValue('--keyboard-inset')).toBe('')
})

test('closing the keyboard clears both', () => {
  vv.height = 464
  vv.dispatchEvent(new Event('resize'))
  vv.height = 800
  vv.dispatchEvent(new Event('resize'))
  expect(root.hasAttribute('data-keyboard')).toBe(false)
  expect(root.style.getPropertyValue('--keyboard-inset')).toBe('')
})

test('uninstall removes the listeners and clears', () => {
  vv.height = 464
  vv.dispatchEvent(new Event('resize'))
  uninstall()
  expect(root.hasAttribute('data-keyboard')).toBe(false)
  vv.dispatchEvent(new Event('resize'))
  expect(root.hasAttribute('data-keyboard')).toBe(false)
})

test('without visualViewport it does nothing', () => {
  uninstall()
  setViewport(undefined)
  expect(() => installKeyboardInset()()).not.toThrow()
  expect(root.hasAttribute('data-keyboard')).toBe(false)
})
