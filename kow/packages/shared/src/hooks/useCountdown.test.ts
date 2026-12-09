import { StrictMode } from 'react'
import { act, renderHook } from '@testing-library/react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { useCountdown } from './useCountdown'

beforeEach(() => { vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'performance'] }) })
afterEach(() => { vi.restoreAllMocks(); vi.useRealTimers() })

const pass = (ms: number) => act(() => { vi.advanceTimersByTime(ms) })

/** Moves the clock without running a timer, as a browser does to a hidden page. */
function sleep(ms: number) {
  const later = performance.now() + ms
  vi.spyOn(performance, 'now').mockImplementation(() => later)
}

it('counts the seconds down and calls onZero once, at the end', () => {
  const onZero = vi.fn()
  const { result } = renderHook(() => useCountdown(3, onZero))
  expect(result.current).toBe(3)
  pass(1000)
  expect(result.current).toBe(2)
  pass(1750)
  expect(result.current).toBe(1)
  expect(onZero).not.toHaveBeenCalled()
  pass(250)
  expect(result.current).toBe(0)
  pass(10_000)
  expect(onZero).toHaveBeenCalledTimes(1)
})

it('a page that comes back after the end calls onZero once, on the first tick', () => {
  const onZero = vi.fn()
  const { result } = renderHook(() => useCountdown(10, onZero))
  pass(1000)
  sleep(30_000)
  expect(onZero).not.toHaveBeenCalled()
  pass(250)
  expect(result.current).toBe(0)
  expect(onZero).toHaveBeenCalledTimes(1)
  pass(1000)
  expect(onZero).toHaveBeenCalledTimes(1)
})

it('a page that comes back before the end goes on from the real time left', () => {
  const onZero = vi.fn()
  const { result } = renderHook(() => useCountdown(10, onZero))
  sleep(6000)
  pass(250)
  expect(result.current).toBe(4)
  expect(onZero).not.toHaveBeenCalled()
})

it('calls the newest onZero', () => {
  const first = vi.fn()
  const last = vi.fn()
  const { rerender } = renderHook(({ fn }) => useCountdown(1, fn), { initialProps: { fn: first } })
  rerender({ fn: last })
  pass(1000)
  expect(first).not.toHaveBeenCalled()
  expect(last).toHaveBeenCalledTimes(1)
})

it('an answer, or an unmount, stops it', () => {
  const answered = vi.fn()
  const one = renderHook(({ running }) => useCountdown(2, answered, running), { initialProps: { running: true } })
  one.rerender({ running: false })
  const gone = vi.fn()
  renderHook(() => useCountdown(2, gone)).unmount()
  pass(10_000)
  expect(answered).not.toHaveBeenCalled()
  expect(gone).not.toHaveBeenCalled()
  expect(vi.getTimerCount()).toBe(0)
})

it('calls onZero once in strict mode, which runs effects twice', () => {
  const onZero = vi.fn()
  renderHook(() => useCountdown(1, onZero), { wrapper: StrictMode })
  pass(5000)
  expect(onZero).toHaveBeenCalledTimes(1)
})
