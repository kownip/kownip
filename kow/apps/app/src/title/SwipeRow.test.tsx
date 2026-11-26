import { cleanup, fireEvent, render, within } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import { SwipeRow, swipeStage, type SwipeChoices } from './SwipeRow'

afterEach(cleanup)

const choice = (label: string) => ({ label, icon: <svg />, tone: 'accent' as const, run: vi.fn() })

function setup(choices: SwipeChoices) {
  const open = vi.fn()
  const { container } = render(<ul><SwipeRow choices={choices}><button type="button" onClick={open}>Episode</button></SwipeRow></ul>)
  const row = container.querySelector('li')!
  Object.defineProperty(row, 'offsetWidth', { value: 360 })
  const swipe = (path: Array<[number, number]>) => {
    const [x0, y0] = path[0]!
    fireEvent.touchStart(row, { touches: [{ clientX: x0, clientY: y0 }] })
    for (const [x, y] of path.slice(1)) fireEvent.touchMove(row, { touches: [{ clientX: x, clientY: y }] })
    const [x1, y1] = path.at(-1)!
    fireEvent.touchEnd(row, { changedTouches: [{ clientX: x1, clientY: y1 }] })
    fireEvent.click(within(row).getByText('Episode'))
  }
  return { open, swipe }
}

test('stages: short from 72px, long past 55% of the width, only where there is an action', () => {
  expect(swipeStage(50, 360, true, true)).toBe(0)
  expect(swipeStage(80, 360, true, true)).toBe(1)
  expect(swipeStage(200, 360, true, true)).toBe(2)
  expect(swipeStage(200, 360, true, false)).toBe(1)
  expect(swipeStage(80, 360, false, true)).toBe(0)
})

test('a short swipe left runs the short action and does not open the row', () => {
  const c = { leftShort: choice('Watched'), leftLong: choice('Search') }
  const { open, swipe } = setup(c)
  swipe([[300, 100], [285, 101], [210, 102]])
  expect(c.leftShort.run).toHaveBeenCalledOnce()
  expect(c.leftLong.run).not.toHaveBeenCalled()
  expect(open).not.toHaveBeenCalled()
})

test('a long swipe right runs the long action', () => {
  const c = { rightShort: choice('Play'), rightLong: choice('From start') }
  const { swipe } = setup(c)
  swipe([[20, 100], [35, 100], [120, 100], [260, 100]])
  expect(c.rightLong.run).toHaveBeenCalledOnce()
  expect(c.rightShort.run).not.toHaveBeenCalled()
})

test('a vertical move scrolls: nothing runs, and a plain tap still opens the row', () => {
  const c = { leftShort: choice('Watched') }
  const { open, swipe } = setup(c)
  swipe([[300, 100], [298, 130], [200, 140]])
  expect(c.leftShort.run).not.toHaveBeenCalled()
  expect(open).toHaveBeenCalledOnce()
})

test('a pull released short of the first stage runs nothing', () => {
  const c = { leftShort: choice('Watched') }
  const { swipe } = setup(c)
  swipe([[300, 100], [285, 100], [250, 100]])
  expect(c.leftShort.run).not.toHaveBeenCalled()
})
