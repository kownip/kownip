import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { MissingNextPrompt, UP_NEXT_SECS, UpNextPrompt } from './UpNextPrompt'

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

test('the card says which episodes are not in the library, and the countdown goes on', () => {
  const { onPlay } = show('S1 E4 is not in your library. Up next: S1 E5.')
  expect(screen.getByRole('alertdialog')).toHaveTextContent('S1 E4 is not in your library. Up next: S1 E5.Next episode in 10 s: Two')
  pass(UP_NEXT_SECS * 1000)
  expect(onPlay).toHaveBeenCalledTimes(1)
})

test('without a skipped episode the card is the same as before', () => {
  show()
  expect(screen.getByRole('alertdialog').querySelectorAll('p')).toHaveLength(1)
})

test('when no episode can play next, the card says so, has no countdown and starts nothing', () => {
  const onClose = vi.fn()
  render(<MissingNextPrompt episode={{ id: 'e4', season_number: 1, number: 4, title: 'Four' }} onClose={onClose} />)
  const card = screen.getByRole('alertdialog')
  expect(card).toHaveTextContent('The next episode, S1 E4, is not in your library.')
  expect(card).not.toHaveTextContent(/ s\b/)
  expect(screen.queryByRole('button', { name: 'Play now' })).toBeNull()
  pass(60_000)
  expect(onClose).not.toHaveBeenCalled()
  fireEvent.click(screen.getByRole('button', { name: 'Close' }))
  expect(onClose).toHaveBeenCalledTimes(1)
})
