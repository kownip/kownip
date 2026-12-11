import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { UP_NEXT_SECS, UpNextPrompt } from './UpNextPrompt'

beforeEach(() => { vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'performance'] }) })
afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.useRealTimers() })

function show(note?: string) {
  const onPlay = vi.fn()
  const onCancel = vi.fn()
  render(<UpNextPrompt next={{ id: 'e2', title: 'Two', sub: '', note }} onPlay={onPlay} onCancel={onCancel} />)
  return { onPlay, onCancel }
}
const pass = (ms: number) => act(() => { vi.advanceTimersByTime(ms) })

test('the next episode starts once when the countdown ends', () => {
  const { onPlay } = show()
  expect(screen.getByRole('alertdialog')).toHaveTextContent('Next episode in 10 s: Two')
  pass((UP_NEXT_SECS - 1) * 1000)
  expect(screen.getByRole('alertdialog')).toHaveTextContent('Next episode in 1 s: Two')
  expect(onPlay).not.toHaveBeenCalled()
  pass(5000)
  expect(onPlay).toHaveBeenCalledTimes(1)
  fireEvent.click(screen.getByRole('button', { name: 'Play now' }))
  expect(onPlay).toHaveBeenCalledTimes(1)
})

test('a page that was hidden past the end starts it once when it comes back', () => {
  const { onPlay } = show()
  const later = performance.now() + 60_000
  vi.spyOn(performance, 'now').mockImplementation(() => later)
  pass(1000)
  expect(onPlay).toHaveBeenCalledTimes(1)
})

test('Play now answers at once and stops the countdown', () => {
  const { onPlay } = show()
  fireEvent.click(screen.getByRole('button', { name: 'Play now' }))
  expect(onPlay).toHaveBeenCalledTimes(1)
  pass(20_000)
  expect(onPlay).toHaveBeenCalledTimes(1)
})

test('Cancel answers at once and stops the countdown', () => {
  const { onPlay, onCancel } = show()
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  pass(20_000)
  expect(onCancel).toHaveBeenCalledTimes(1)
  expect(onPlay).not.toHaveBeenCalled()
})
