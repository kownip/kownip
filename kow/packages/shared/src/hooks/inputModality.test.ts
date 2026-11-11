import { expect, test, vi } from 'vitest'
import { installInputModality, isKeyboardInput } from './inputModality'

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
