import { expect, test, vi } from 'vitest'
import { installInputModality, isKeyboardFocus, isKeyboardInput } from './inputModality'

const move = (x: number, pointerType = 'mouse') => {
  const event = new MouseEvent('pointermove', { clientX: x, bubbles: true })
  Object.defineProperty(event, 'pointerType', { value: pointerType })
  document.dispatchEvent(event)
}

test('sustained mouse movement leaves keyboard mode, but brief or interrupted movement does not', () => {
  vi.useFakeTimers()
  const uninstall = installInputModality()
  try {
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown' }))
    move(0)
    vi.advanceTimersByTime(200)
    move(1)
    expect(isKeyboardInput()).toBe(true)
    vi.advanceTimersByTime(1100)
    move(2)
    for (let i = 3; i < 5; i++) {
      vi.advanceTimersByTime(200)
      move(i)
    }
    expect(isKeyboardInput()).toBe(false)
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown' }))
    for (let i = 8; i < 15; i++) {
      vi.advanceTimersByTime(200)
      move(i, 'touch')
    }
    expect(isKeyboardInput()).toBe(true)
  } finally {
    uninstall()
    vi.useRealTimers()
  }
})

test('sets data-input-mode on keydown, clears it on pointerdown and on uninstall', () => {
  const uninstall = installInputModality()
  const root = document.documentElement
  document.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown' }))
  expect(root.dataset.inputMode).toBe('keyboard')
  document.dispatchEvent(new MouseEvent('pointerdown', { bubbles: true }))
  expect(root.dataset.inputMode).toBeUndefined()
  document.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', ctrlKey: true }))
  expect(root.dataset.inputMode).toBeUndefined()
  document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Tab' }))
  uninstall()
  expect(root.dataset.inputMode).toBeUndefined()
})

test('keys that do not move focus never start keyboard mode', () => {
  const uninstall = installInputModality()
  try {
    for (const key of ['Escape', 'Enter', ' ', 'a', '/', 'Shift']) document.dispatchEvent(new KeyboardEvent('keydown', { key }))
    expect(isKeyboardInput()).toBe(false)
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Tab' }))
    expect(isKeyboardInput()).toBe(true)
  } finally {
    uninstall()
  }
})

test('isKeyboardFocus needs keyboard mode and a focus-visible match', () => {
  const button = document.createElement('button')
  const visible = vi.spyOn(button, 'matches').mockReturnValue(true)
  expect(isKeyboardFocus(button)).toBe(false)
  document.documentElement.dataset.inputMode = 'keyboard'
  expect(isKeyboardFocus(button)).toBe(true)
  visible.mockReturnValue(false)
  expect(isKeyboardFocus(button)).toBe(false)
  delete document.documentElement.dataset.inputMode
})
