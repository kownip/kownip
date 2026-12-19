import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { Link, MemoryRouter, useLocation } from 'react-router'
import { Shell } from './Shell'

/* jsdom has no layout: every element gets a width, and its top is its `data-y`. */
beforeEach(() => {
  vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(100)
  vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockReturnValue(36)
  vi.spyOn(HTMLElement.prototype, 'offsetTop', 'get').mockImplementation(function (this: HTMLElement) {
    return Number(this.dataset.y ?? 0)
  })
})
afterEach(() => { cleanup(); vi.restoreAllMocks() })

/** A destination's own list whose links live in the query, as the Download page's tabs do. */
function Tabs() {
  const { search } = useLocation()
  const on = (tab: string) => (new URLSearchParams(search).get('tab') === tab ? 'page' : undefined)
  return (
    <ul>
      <li><Link to="/download?tab=history" data-y="80" aria-current={on('history')}>History</Link></li>
      <li><Link to="/download?tab=blocklist" data-y="120" aria-current={on('blocklist')}>Blocklist</Link></li>
    </ul>
  )
}

function renderAt(path: string) {
  render(
    <MemoryRouter initialEntries={[path]}>
      <Shell
        groups={[[
          { to: '/download', label: 'Download', icon: null, sub: <Tabs />, leaveSub: true },
          { to: '/library', label: 'Library', icon: null },
        ]]}
        brandHref="#/"
        brandLabel="Home"
        account={null}
      />
    </MemoryRouter>,
  )
  const rail = screen.getByRole('navigation', { name: 'Main' })
  // The destinations sit at 40 and 200.
  screen.getByRole('link', { name: 'Download' }).dataset.y = '40'
  screen.getByRole('link', { name: 'Library' }).dataset.y = '200'
  return rail
}

const pillY = (rail: HTMLElement) => rail.style.getPropertyValue('--pill-y')

test('the capsule follows a link that changes only the query', async () => {
  const rail = renderAt('/download')
  act(() => { window.dispatchEvent(new Event('resize')) })
  expect(pillY(rail)).toBe('40px')
  fireEvent.click(screen.getByRole('link', { name: 'History' }))
  await waitFor(() => expect(pillY(rail)).toBe('80px'))
  fireEvent.click(screen.getByRole('link', { name: 'Blocklist' }))
  await waitFor(() => expect(pillY(rail)).toBe('120px'))
})

test('the capsule goes back to the destination when its list folds', async () => {
  const rail = renderAt('/download?tab=history')
  act(() => { window.dispatchEvent(new Event('resize')) })
  await waitFor(() => expect(pillY(rail)).toBe('80px'))
  // Pressing the destination while on it folds its list.
  fireEvent.click(screen.getByRole('link', { name: 'Download' }))
  await waitFor(() => expect(rail.querySelector('.side-rail-sub')).toHaveAttribute('data-folded'))
  await waitFor(() => expect(pillY(rail)).toBe('40px'))
})

test('a list folded by hand unfolds again when you come back to its page', async () => {
  const rail = renderAt('/download')
  const sub = () => rail.querySelector('.side-rail-sub') as HTMLElement
  await waitFor(() => expect(sub()).not.toHaveAttribute('data-folded'))
  // Fold it by pressing the destination you are on.
  fireEvent.click(screen.getByRole('link', { name: 'Download' }))
  await waitFor(() => expect(sub()).toHaveAttribute('data-folded'))
  // Leave, then come back to the same path: the first press unfolds it.
  fireEvent.click(screen.getByRole('link', { name: 'Library' }))
  await waitFor(() => expect(screen.getByRole('link', { name: 'Library' })).toHaveAttribute('aria-current', 'page'))
  fireEvent.click(screen.getByRole('link', { name: 'Download' }))
  await waitFor(() => expect(screen.getByRole('link', { name: 'Download' })).toHaveAttribute('aria-current', 'page'))
  await waitFor(() => expect(sub()).not.toHaveAttribute('data-folded'))
})

test.each([
  ['starts on the old page', false, '40px'],
  ['under reduced motion is at the new page at once', true, '200px'],
])('after a move that rebuilds the side rail, the capsule %s', (_, reduced, y) => {
  // Here each destination knows its place from the first frame.
  vi.spyOn(HTMLElement.prototype, 'offsetTop', 'get').mockImplementation(function (this: HTMLElement) {
    return { '/download': 40, '/library': 200 }[this.dataset.to ?? ''] ?? Number(this.dataset.y ?? 0)
  })
  document.documentElement.toggleAttribute('data-reduced-motion', reduced)
  renderAt('/download')
  cleanup()
  const rail = renderAt('/library')
  expect(pillY(rail)).toBe(y)
})

test('in a low window a new page brings its link into view', async () => {
  const seen: (string | null)[] = []
  HTMLElement.prototype.scrollIntoView = function (this: HTMLElement) { seen.push(this.textContent) }
  vi.spyOn(HTMLElement.prototype, 'scrollHeight', 'get').mockReturnValue(900)
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(300)
  try {
    renderAt('/download')
    fireEvent.click(screen.getByRole('link', { name: 'Blocklist' }))
    await waitFor(() => expect(seen.at(-1)).toBe('Blocklist'))
  } finally { delete (HTMLElement.prototype as Partial<HTMLElement>).scrollIntoView }
})
