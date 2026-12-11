import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, render } from '@testing-library/react'
import { ProgressBar } from './ProgressBar'

/** A deterministic animation frame queue: nothing paints until the test runs a frame. */
function frames() {
  let pending: FrameRequestCallback[] = []
  let clock = 0
  vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => {
    pending.push(cb)
    return pending.length
  })
  vi.stubGlobal('cancelAnimationFrame', () => {})
  return {
    step(ms: number) {
      clock += ms
      const run = pending
      pending = []
      act(() => {
        for (const cb of run) cb(clock)
      })
    },
  }
}

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

test('the fill eases toward the true value while text and aria stay true', () => {
  const frame = frames()
  const { container } = render(<ProgressBar done={4} total={10} label="Films scan progress" />)
  const fill = container.querySelector('.bar i') as HTMLElement
  const track = container.querySelector('[role="progressbar"]') as HTMLElement

  expect(track).toHaveAttribute('aria-valuenow', '40')
  expect(track).toHaveAttribute('aria-valuemin', '0')
  expect(track).toHaveAttribute('aria-valuemax', '100')
  expect(container).toHaveTextContent('4 of 10')
  expect(container).toHaveTextContent('40%')
  // Nothing is painted before the first frame, so a new job visibly grows from zero.
  expect(fill.style.width).toBe('0%')

  frame.step(1_000)
  const painted = Number.parseFloat(fill.style.width)
  expect(painted).toBeGreaterThan(0)
  expect(painted).toBeLessThan(40)
  expect(track).toHaveAttribute('aria-valuenow', '40')

  for (let i = 0; i < 200; i += 1) frame.step(64)
  expect(fill.style.width).toBe('40%')
})

test('reduced motion snaps the fill to the target on the first render', () => {
  vi.stubGlobal('matchMedia', (query: string) => ({
    matches: query.includes('prefers-reduced-motion'),
    media: query,
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => false,
  }))
  const { container } = render(<ProgressBar done={4} total={10} label="Films scan progress" />)
  const fill = container.querySelector('.bar i') as HTMLElement
  const track = container.querySelector('[role="progressbar"]') as HTMLElement
  expect(fill.style.width).toBe('40%')
  expect(track).toHaveAttribute('aria-valuenow', '40')
})

test('a zero target is an empty bar, not NaN', () => {
  frames()
  const { container } = render(<ProgressBar done={0} total={0} label="Starting" />)
  const track = container.querySelector('[role="progressbar"]') as HTMLElement
  expect(track).toHaveAttribute('aria-valuenow', '0')
  expect(container).toHaveTextContent('0%')
  expect((container.querySelector('.bar i') as HTMLElement).style.width).toBe('0%')
})
