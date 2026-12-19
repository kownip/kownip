import { useLayoutEffect, useRef } from 'react'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import type { WidgetId, WidgetSize } from './catalog'
import { arrange, spanOf, type Shown } from './layout'
import { PAUSE_MS, useWidgetDrag } from './useWidgetDrag'

/* A grid of two columns with cells of 100 by 100 and no gap. */
const item = (id: WidgetId, size: WidgetSize = 'small'): Shown => ({ key: id, id, size, option: undefined })
const ITEMS = [item('issues'), item('users'), item('movies'), item('shows')]

const onHold = vi.fn()
const onMove = vi.fn<(key: string, order: string[]) => void>()
const onSize = vi.fn<(key: string, size: WidgetSize, order: string[]) => void>()
/** What the grid shows now: the order, the held widget and the size it has. */
let now: ReturnType<typeof useWidgetDrag>

function Grid({ editing = true }: { editing?: boolean }) {
  const grid = useRef<HTMLUListElement>(null)
  const state = useWidgetDrag(grid, ITEMS, { editing, onHold, onMove, onSize })
  useLayoutEffect(() => { now = state })
  return (
    <ul ref={grid} style={{ gridTemplateColumns: '100px 100px', gridAutoRows: '100px', columnGap: '0px', rowGap: '0px' }}>
      {state.shown.map((w) => (
        <li key={w.key} data-key={w.key} data-size={w.size} style={{ order: state.order.indexOf(w.key) }}>
          <div className="dash-lift">
            <div className="dash-cell-body" />
            <div className="dash-edit-cover"><span className="dash-edit-corner" data-testid={`corner ${w.key}`} /></div>
            <div className="dash-edit-tools"><button type="button" className="dash-edit-grip">{w.key}</button><button type="button">other {w.key}</button></div>
          </div>
        </li>
      ))}
    </ul>
  )
}

/** Where CSS puts the cells, from their `order` and size in the DOM. */
function onScreen() {
  const cells = [...document.querySelectorAll<HTMLElement>('[data-key]')].sort((a, b) => Number(a.style.order) - Number(b.style.order))
  const spans = new Map(cells.map((el) => [el.dataset.key!, spanOf({ id: el.dataset.key as WidgetId, size: el.dataset.size as WidgetSize }, 2)]))
  return arrange([...spans.keys()], spans, 2)
}

/** Lays the cells out as CSS does, drawn at `zoom`: the rectangles are in pixels of the window, the offsets in pixels of the page. */
function layOut(zoom: number) {
  const place = (el: HTMLElement) => {
    const cells = onScreen()
    return cells.get(el.closest<HTMLElement>('[data-key]')?.dataset.key ?? '') ?? { x: 0, y: 0, w: 2, h: 4 }
  }
  Object.defineProperty(HTMLElement.prototype, 'currentCSSZoom', { configurable: true, get: () => zoom })
  for (const [name, side] of [['offsetLeft', 'x'], ['offsetTop', 'y'], ['offsetWidth', 'w'], ['offsetHeight', 'h']] as const) {
    vi.spyOn(HTMLElement.prototype, name, 'get').mockImplementation(function (this: HTMLElement) { return place(this)[side] * 100 })
  }
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    const c = place(this)
    const [x = 0, y = 0] = this.style.translate.split(' ').map((v) => Number.parseFloat(v) || 0)
    return new DOMRect((c.x * 100 + x) * zoom, (c.y * 100 + y) * zoom, c.w * 100 * zoom, c.h * 100 * zoom)
  })
}

const lift = (key: string) => document.querySelector<HTMLElement>(`[data-key="${key}"] .dash-lift`)!
const grip = (key: string) => screen.getByRole('button', { name: key })
/** A pointer at a place of the page. */
const at = (x: number, y: number, zoom = 1, pointerType = 'mouse') => ({ pointerId: 1, isPrimary: true, button: 0, pointerType, clientX: x * zoom, clientY: y * zoom })
const wait = (ms: number) => act(() => { vi.advanceTimersByTime(ms) })
const orderNow = () => now.order.join(' ')

beforeEach(() => {
  vi.useFakeTimers()
  // jsdom does not scroll.
  Object.defineProperty(HTMLElement.prototype, 'scrollBy', { configurable: true, value: vi.fn() })
  // Two frames fit in the pause, so a frame never ends it by itself.
  vi.stubGlobal('requestAnimationFrame', (tick: FrameRequestCallback) => window.setTimeout(() => tick(performance.now()), 16))
  vi.stubGlobal('cancelAnimationFrame', (id: number) => window.clearTimeout(id))
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
  for (const spy of [onHold, onMove, onSize]) spy.mockReset()
  Reflect.deleteProperty(HTMLElement.prototype, 'currentCSSZoom')
  Reflect.deleteProperty(HTMLElement.prototype, 'scrollBy')
})

it.each([1, 1.2])('keeps the held widget under the pointer and drops it there at zoom %s', (zoom) => {
  render(<Grid />)
  layOut(zoom)
  fireEvent.pointerDown(grip('issues'), at(10, 10, zoom))
  expect(now.drag?.key).toBe('issues')
  fireEvent.pointerMove(window, at(50, 10, zoom))
  // 40px of the page from where it was taken, at every zoom.
  expect(Number.parseFloat(lift('issues').style.translate)).toBeCloseTo(40)
  fireEvent.pointerMove(window, at(110, 10, zoom))
  fireEvent.pointerUp(window, at(110, 10, zoom))
  expect(onMove).toHaveBeenCalledExactlyOnceWith('issues', ['users', 'issues', 'movies', 'shows'])
  expect(lift('issues').style.translate).toBe('')
  expect(now.drag).toBeNull()
})

it('the others make room only after the widget rests over a place', () => {
  render(<Grid />)
  layOut(1)
  fireEvent.pointerDown(grip('issues'), at(10, 10))
  fireEvent.pointerMove(window, at(110, 10))
  wait(PAUSE_MS - 20)
  expect(orderNow()).toBe('issues users movies shows')
  wait(60)
  expect(orderNow()).toBe('users issues movies shows')
  // It stays there, and follows the pointer although its cell has moved.
  expect(Number.parseFloat(lift('issues').style.translate)).toBeCloseTo(0)
  expect(onMove).not.toHaveBeenCalled()
})

it('a widget that only passes over a place moves nothing there', () => {
  render(<Grid />)
  layOut(1)
  fireEvent.pointerDown(grip('issues'), at(10, 10))
  const seen = new Set<string>()
  // over users, then on to shows, with less than the pause over each
  for (const [x, y] of [[110, 10], [110, 110]] as const) {
    fireEvent.pointerMove(window, at(x, y))
    for (let n = 0; n < 4; n++) {
      wait(20)
      seen.add(orderNow())
    }
  }
  wait(100)
  expect([...seen]).toEqual(['issues users movies shows'])
  expect(onScreen().get('issues')).toMatchObject({ x: 1, y: 1 })
})

it('Escape puts the widget back and reports nothing', () => {
  render(<Grid />)
  layOut(1)
  const outside = vi.fn()
  window.addEventListener('keydown', outside)
  fireEvent.pointerDown(grip('issues'), at(10, 10))
  fireEvent.pointerMove(window, at(110, 10))
  wait(PAUSE_MS + 40)
  expect(orderNow()).toBe('users issues movies shows')
  fireEvent.keyDown(document.body, { key: 'Escape' })
  window.removeEventListener('keydown', outside)
  expect(now.drag).toBeNull()
  expect(orderNow()).toBe('issues users movies shows')
  expect(lift('issues').style.translate).toBe('')
  fireEvent.pointerUp(window, at(110, 10))
  expect(onMove).not.toHaveBeenCalled()
  // Escape ended the drag only: edit mode does not hear it.
  expect(outside).not.toHaveBeenCalled()
})

it.each([1, 1.2])('the corner shows the new size at once and reports it at the drop at zoom %s', (zoom) => {
  render(<Grid />)
  layOut(zoom)
  fireEvent.pointerDown(screen.getByTestId('corner issues'), at(98, 98, zoom))
  expect(now.drag?.mode).toBe('size')
  fireEvent.pointerMove(window, at(100, 180, zoom))
  wait(20)
  expect(now.drag?.size).toBe('tall')
  fireEvent.pointerMove(window, at(190, 185, zoom))
  wait(20)
  expect(now.drag?.size).toBe('large')
  expect(onSize).not.toHaveBeenCalled()
  fireEvent.pointerUp(window, at(190, 185, zoom))
  expect(onSize).toHaveBeenCalledExactlyOnceWith('issues', 'large', expect.arrayContaining(['issues', 'users', 'movies', 'shows']))
  expect(onMove).not.toHaveBeenCalled()
})

it('Escape while the corner is held gives the old size back', () => {
  render(<Grid />)
  layOut(1)
  fireEvent.pointerDown(screen.getByTestId('corner issues'), at(98, 98))
  fireEvent.pointerMove(window, at(190, 185))
  wait(20)
  expect(now.shown[0]!.size).toBe('large')
  fireEvent.keyDown(document.body, { key: 'Escape' })
  expect(now.shown[0]!.size).toBe('small')
  expect(onSize).not.toHaveBeenCalled()
})

it('a finger holds a widget first; one that moves before that scrolls the page', () => {
  render(<Grid />)
  layOut(1)
  const body = lift('issues')
  fireEvent.pointerDown(body, at(10, 10, 1, 'touch'))
  expect(now.drag).toBeNull()
  fireEvent.pointerMove(window, at(10, 40, 1, 'touch'))
  wait(1000)
  expect(now.drag).toBeNull()
  expect(fireEvent.touchMove(body)).toBe(true)
  fireEvent.pointerUp(window, at(10, 40, 1, 'touch'))
  // held still, it is picked up, and from then on the page does not scroll
  fireEvent.pointerDown(body, at(10, 10, 1, 'touch'))
  wait(200)
  expect(now.drag?.key).toBe('issues')
  expect(fireEvent.touchMove(body)).toBe(false)
})

it('press and hold outside edit mode opens it with the widget already in the hand', () => {
  const { rerender } = render(<Grid editing={false} />)
  layOut(1)
  onHold.mockImplementation(() => rerender(<Grid />))
  // A mouse on a wide page has the Edit button for this.
  fireEvent.pointerDown(lift('issues'), at(10, 10))
  wait(1000)
  expect(onHold).not.toHaveBeenCalled()
  fireEvent.pointerUp(window, at(10, 10))
  fireEvent.pointerDown(lift('issues'), at(10, 10, 1, 'touch'))
  wait(500)
  expect(onHold).toHaveBeenCalledOnce()
  fireEvent.pointerMove(window, at(110, 10, 1, 'touch'))
  fireEvent.pointerUp(window, at(110, 10, 1, 'touch'))
  expect(onMove).toHaveBeenCalledExactlyOnceWith('issues', ['users', 'issues', 'movies', 'shows'])
})

it('the other buttons of a widget do not pick it up', () => {
  render(<Grid />)
  layOut(1)
  fireEvent.pointerDown(grip('other issues'), at(10, 10))
  wait(1000)
  expect(now.drag).toBeNull()
})
