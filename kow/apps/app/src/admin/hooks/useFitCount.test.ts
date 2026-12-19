import { describe, expect, it } from 'vitest'
import { renderHook } from '@testing-library/react'
import { fitCount, useFitCount } from './useFitCount'

describe('fitCount', () => {
  it('shows every item when they all fit, with no room kept for the count', () => {
    expect(fitCount([40, 40, 40], 128, 4, 30)).toBe(3)
  })
  it('keeps room for the count when not all fit', () => {
    // 40 + 4 + 40 + 4 + 30 = 118 fits in 120; a third item would not.
    expect(fitCount([40, 40, 40, 40], 120, 4, 30)).toBe(2)
  })
  it('shows one item at least, even when it does not fit beside the count', () => {
    expect(fitCount([200, 40], 100, 4, 30)).toBe(1)
  })
  it('shows nothing for no items', () => {
    expect(fitCount([], 100, 4, 30)).toBe(0)
  })
})

it('measures an item that may shrink at its full width', () => {
  const row = document.createElement('span')
  Object.defineProperty(row, 'clientWidth', { value: 100 })
  const add = (mark: 'fitItem' | 'fitMore', full: number, cut = full) => {
    const item = row.appendChild(document.createElement('span'))
    item.dataset[mark] = ''
    item.getBoundingClientRect = () => ({ width: row.dataset.fitMeasure === undefined ? cut : full }) as DOMRect
  }
  // The first item is cut to the 56px that the second leaves: side by side they fill the row.
  add('fitItem', 80, 56)
  add('fitItem', 40)
  add('fitMore', 20)
  const { result } = renderHook(() => useFitCount({ current: row }, 2, 'a|b'))
  expect(result.current).toBe(1)
  expect(row.dataset.fitMeasure).toBeUndefined()
})
