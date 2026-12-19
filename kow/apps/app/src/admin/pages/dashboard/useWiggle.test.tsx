import { useRef } from 'react'
import { act, cleanup, render } from '@testing-library/react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { swingOf, useWiggle } from './useWiggle'

/** What the browser would say about each cell; `null` while nobody watches. */
let tell: ((cells: Record<string, boolean>) => void) | null = null

beforeEach(() => {
  vi.stubGlobal('IntersectionObserver', class {
    watched: Element[] = []
    constructor(heard: IntersectionObserverCallback) {
      tell = (cells) => act(() => {
        heard(this.watched.map((target) => ({ target, isIntersecting: cells[target.id] ?? false }) as unknown as IntersectionObserverEntry), this as never)
      })
    }
    observe(cell: Element) { this.watched.push(cell) }
    disconnect() { tell = null }
  })
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  document.documentElement.removeAttribute('data-reduced-motion')
})

function Grid({ on, keys = ['a', 'b', 'c'] }: { on: boolean; keys?: string[] }) {
  const grid = useRef<HTMLUListElement>(null)
  useWiggle(grid, on, keys.join())
  return <ul ref={grid}>{keys.map((k) => <li key={k} id={k} />)}</ul>
}
const moving = () => [...document.querySelectorAll('[data-wiggle]')].map((cell) => cell.id).join(' ')

it('moves only the widgets on the screen, and follows the page', () => {
  const { rerender } = render(<Grid on />)
  tell!({ a: true, b: true })
  expect(moving()).toBe('a b')
  tell!({ b: true, c: true })
  expect(moving()).toBe('b c')
  rerender(<Grid on keys={['a', 'b', 'c', 'new']} />)
  tell!({ new: true })
  expect(moving()).toBe('new')
})

it('pauses every widget when it is turned off, and goes on after it', () => {
  const { rerender } = render(<Grid on />)
  tell!({ a: true, b: true })
  rerender(<Grid on={false} />)
  expect(moving()).toBe('')
  expect(tell).toBeNull()
  rerender(<Grid on />)
  tell!({ a: true })
  expect(moving()).toBe('a')
})

it('does not move under reduced motion, also when that is turned on in edit mode', async () => {
  render(<Grid on />)
  tell!({ a: true })
  await act(async () => { document.documentElement.setAttribute('data-reduced-motion', '') })
  expect(moving()).toBe('')
  expect(tell).toBeNull()
  cleanup()
  render(<Grid on />)
  expect(tell).toBeNull()
})

it('gives each widget its own swing, and the same one each time', () => {
  const keys = ['streams', 'egress-now', 'people', 'problems', 'movies', 'shows', 'storage', 'disk']
  expect(new Set(keys.map((k) => JSON.stringify(swingOf(k)))).size).toBe(keys.length)
  expect(swingOf('movies')).toEqual(swingOf('movies'))
})
