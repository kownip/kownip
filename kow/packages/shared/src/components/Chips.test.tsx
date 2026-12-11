import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { Chips, peekPad } from './Chips'

afterEach(cleanup)

const tabs = [{ id: 'a', label: 'Search' }, { id: 'b', label: 'History' }, { id: 'c', label: 'Blocklist' }]

test('peekPad keeps the padding when the chips fit or one is already cut about in half', () => {
  expect(peekPad([80, 80, 80], 300, 6, 14)).toBe(14)
  // 80 + 6 + 80 + 6 = 172; the third chip shows 40 of 80.
  expect(peekPad([80, 80, 80], 212, 6, 14)).toBe(14)
})

test('peekPad moves the padding so the edge falls in the middle of a chip', () => {
  // Chips start at 0, 86, 172, 258, 344: the fifth shows 16 of 80. With p = 34/3 the fifth chip's middle,
  // 4 * (52 + 2p + 6) + 26 + p, is at 360.
  const p = peekPad([80, 80, 80, 80, 80, 80], 360, 6, 14)
  expect(p).toBeCloseTo(34 / 3)
  expect(4 * (52 + 2 * p + 6) + 26 + p).toBeCloseTo(360)
  // No workable padding: keep the CSS value.
  expect(peekPad([80, 80, 80], 176, 6, 14)).toBe(14)
})

test('chips are a tablist: the current chip is selected and a click picks another', () => {
  const onChange = vi.fn()
  render(<Chips label="Pages" tabs={tabs} value="a" onChange={onChange} />)
  const list = screen.getByRole('tablist', { name: 'Pages' })
  expect(list).toHaveClass('kow-chips')
  expect(screen.getByRole('tab', { name: 'Search' })).toHaveAttribute('aria-selected', 'true')
  expect(screen.getByRole('tab', { name: 'Search' })).toHaveAttribute('aria-controls', 'tabpanel-a')
  fireEvent.click(screen.getByRole('tab', { name: 'Search' }))
  expect(onChange).not.toHaveBeenCalled()
  fireEvent.click(screen.getByRole('tab', { name: 'Blocklist' }))
  expect(onChange).toHaveBeenLastCalledWith('c')
})

test('the arrows, Home and End move the focus along the chips and do not pick; the ends do not wrap', () => {
  const onChange = vi.fn()
  render(<Chips label="Pages" tabs={tabs} value="a" onChange={onChange} />)
  const [search, history, blocklist] = screen.getAllByRole('tab')
  search!.focus()
  fireEvent.keyDown(search!, { key: 'ArrowRight' })
  expect(history).toHaveFocus()
  fireEvent.keyDown(history!, { key: 'End' })
  expect(blocklist).toHaveFocus()
  // At the last chip the arrow is left to a bar around the row (SettingsTabs).
  expect(fireEvent.keyDown(blocklist!, { key: 'ArrowRight' })).toBe(true)
  expect(blocklist).toHaveFocus()
  fireEvent.keyDown(blocklist!, { key: 'Home' })
  expect(search).toHaveFocus()
  expect(fireEvent.keyDown(search!, { key: 'ArrowLeft' })).toBe(true)
  expect(onChange).not.toHaveBeenCalled()
  expect(search).toHaveAttribute('aria-selected', 'true')
})

test('a sticky row sits in a bar with no fill; a plain row has no wrapper', () => {
  const { container, rerender } = render(<Chips sticky label="Pages" tabs={tabs} value="a" onChange={() => {}} />)
  const bar = container.querySelector('.kow-chips-bar')
  expect(bar).not.toHaveAttribute('data-material')
  expect(bar).toContainElement(screen.getByRole('tablist', { name: 'Pages' }))
  expect(screen.getByRole('tablist', { name: 'Pages' })).not.toHaveAttribute('data-material')
  rerender(<Chips label="Pages" tabs={tabs} value="a" onChange={() => {}} />)
  expect(container.querySelector('.kow-chips-bar')).toBeNull()
})

test('a sticky row is marked stuck while it sits lower than its resting place, and then moves out of the scroller', async () => {
  vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => setTimeout(() => cb(0), 0) as unknown as number)
  const rect = (top: number) => ({ top, bottom: top, left: 0, right: 0, width: 0, height: 0, x: 0, y: top, toJSON: () => ({}) }) as DOMRect
  let barTop = 10
  const spy = vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
    return rect(this.classList.contains('kow-chips-bar') ? barTop : 10)
  })
  const app = document.createElement('div')
  app.className = 'app'
  document.body.append(app)
  const { container } = render(<Chips sticky label="Pages" tabs={tabs} value="a" onChange={() => {}} />, { container: app.appendChild(document.createElement('main')) })
  const bar = container.querySelector('.kow-chips-bar')!
  expect(bar).not.toHaveAttribute('data-stuck')
  expect(app).not.toHaveAttribute('data-chips-stuck')
  barTop = 60
  await act(async () => { fireEvent.scroll(window); await new Promise((r) => setTimeout(r, 5)) })
  expect(bar).toHaveAttribute('data-stuck')
  expect(app).toHaveAttribute('data-chips-stuck')
  const float = app.querySelector(':scope > .kow-chips-float')
  expect(float).toContainElement(screen.getByRole('tablist', { name: 'Pages' }))
  expect(bar).toBeEmptyDOMElement()
  barTop = 10
  await act(async () => { fireEvent.scroll(window); await new Promise((r) => setTimeout(r, 5)) })
  expect(bar).not.toHaveAttribute('data-stuck')
  expect(app).not.toHaveAttribute('data-chips-stuck')
  expect(app.querySelector('.kow-chips-float')).toBeNull()
  expect(bar).toContainElement(screen.getByRole('tablist', { name: 'Pages' }))
  app.remove()
  spy.mockRestore()
  vi.unstubAllGlobals()
})
