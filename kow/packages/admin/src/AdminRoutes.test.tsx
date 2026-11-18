import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes } from 'react-router'
import { AdminPages } from './AdminRoutes'
import { adminPath } from './router'

/** The pages as the app mounts them, at admin/*; `path` is the page's own path ('/libraries'). */
function renderAt(path: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[adminPath(path)]}>
        <Routes>
          <Route path="admin/*" element={<AdminPages />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

beforeEach(() => {
  localStorage.clear()
  // the shell tests do not care about data: moss answers empty lists
  vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({ items: [], dropped: 0 }), { status: 200 })))
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

test('the side rail starts expanded; the toggle collapses it, expands it again, and persists the choice', () => {
  renderAt('/libraries')
  const app = document.querySelector('.app') as HTMLElement
  const toggle = screen.getByRole('button', { name: 'Collapse sidebar' })
  expect(app).toHaveAttribute('data-side-rail', 'open')
  expect(toggle).toHaveAttribute('aria-expanded', 'true')
  expect(within(toggle).getByText('Collapse')).toHaveClass('hint')
  expect(toggle.querySelector('.tip')).toBeNull()
  expect(toggle.querySelector('.lbl')).toBeNull()
  fireEvent.click(toggle)
  expect(localStorage.getItem('kow.rail')).toBe('closed')
  expect(app).toHaveAttribute('data-side-rail', 'closed')
  expect(toggle).toHaveAttribute('aria-expanded', 'false')
  expect(within(toggle).getByText('Expand sidebar')).toHaveClass('tip')
  fireEvent.click(toggle)
  expect(localStorage.getItem('kow.rail')).toBe('open')
  expect(app).toHaveAttribute('data-side-rail', 'open')
})

test('sidebar starts collapsed when the saved choice is closed', () => {
  localStorage.setItem('kow.rail', 'closed')
  renderAt('/libraries')
  expect(screen.getByRole('button', { name: 'Collapse sidebar' })).toHaveAttribute('aria-expanded', 'false')
})

test('hovering the side rail does not widen it', () => {
  localStorage.setItem('kow.rail', 'closed')
  renderAt('/libraries')
  const app = document.querySelector('.app') as HTMLElement
  fireEvent.pointerEnter(screen.getByRole('navigation', { name: 'Main' }), { pointerType: 'mouse' })
  expect(app).toHaveAttribute('data-side-rail', 'closed')
})

test('Actions menu: ArrowDown opens and focuses, arrows move, Escape returns focus', () => {
  renderAt('/libraries')
  const trigger = screen.getByRole('button', { name: 'Actions' })
  trigger.focus()
  fireEvent.keyDown(trigger, { key: 'ArrowDown' })
  const items = screen.getAllByRole('menuitem') as [HTMLElement, HTMLElement, HTMLElement, HTMLElement]
  expect(items.map((i) => i.textContent)).toEqual([
    'Scan all libraries',
    'Refresh metadata',
    'Clear cache',
    'Keyboard shortcuts',
  ])
  expect(items[0]).toHaveFocus()
  fireEvent.keyDown(items[0], { key: 'ArrowDown' })
  expect(items[1]).toHaveFocus()
  fireEvent.keyDown(items[1], { key: 'End' })
  expect(items[3]).toHaveFocus()
  fireEvent.keyDown(items[3], { key: 'Escape' })
  expect(screen.queryByRole('menu')).toBeNull()
  expect(trigger).toHaveFocus()
  expect(trigger).toHaveAttribute('aria-expanded', 'false')
})

test('choosing a mock action closes the menu and shows a toast', () => {
  renderAt('/libraries')
  fireEvent.click(screen.getByRole('button', { name: 'Actions' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Clear cache' }))
  expect(screen.queryByRole('menu')).toBeNull()
  expect(screen.getByRole('status')).toHaveTextContent(
    'Clear cache: mock action in this prototype, nothing was sent to moss.',
  )
})

test('an outside click closes the account menu', () => {
  renderAt('/libraries')
  fireEvent.click(screen.getByRole('button', { name: 'Account menu' }))
  expect(screen.getByRole('menu', { name: 'Account' })).toBeInTheDocument()
  fireEvent.click(document.body)
  expect(screen.queryByRole('menu')).toBeNull()
})

test('"/" focuses the search unless typing in a field; Escape blurs', () => {
  renderAt('/libraries')
  const search = within(screen.getByRole('search')).getByRole('searchbox')
  act(() => {
    fireEvent.keyDown(document.body, { key: '/' })
  })
  expect(search).toHaveFocus()
  fireEvent.keyDown(search, { key: 'Escape' })
  expect(search).not.toHaveFocus()
})

test('redirects / to the dashboard and marks the current link', () => {
  renderAt('/')
  expect(screen.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeInTheDocument()
  const nav = screen.getByRole('navigation', { name: 'Main' })
  expect(within(nav).getByRole('link', { name: 'Dashboard' })).toHaveAttribute('aria-current', 'page')
  expect(within(nav).getByRole('link', { name: 'Libraries' })).not.toHaveAttribute('aria-current')
})

test('the developer route renders its page, not a placeholder', () => {
  renderAt('/developer')
  expect(screen.getByRole('heading', { name: 'Developer' })).toBeInTheDocument()
  expect(screen.queryByText('Not built yet.')).not.toBeInTheDocument()
  const nav = screen.getByRole('navigation', { name: 'Main' })
  expect(within(nav).getByRole('link', { name: 'Developer' })).toHaveAttribute('aria-current', 'page')
})

test('the libraries route serves the live page by default', () => {
  renderAt('/libraries')
  expect(screen.queryByText(/Counts, sizes, queued state and settings are mock data/)).toBeNull()
})

test('the More screen lists every destination and More is current there', () => {
  renderAt('/more')
  expect(screen.getByRole('heading', { name: 'More' })).toBeInTheDocument()
  const all = within(screen.getByRole('navigation', { name: 'All pages' }))
  for (const name of ['Dashboard', 'Libraries', 'Jobs', 'Acquisition', 'Users', 'Logs', 'Developer']) {
    expect(all.getByRole('link', { name })).toBeInTheDocument()
  }
  const nav = screen.getByRole('navigation', { name: 'Main' })
  expect(within(nav).getByRole('link', { name: 'More' })).toHaveAttribute('aria-current', 'page')
})

test('a page reached through More keeps More current in the tab bar, a tab page does not', () => {
  renderAt('/users')
  const nav = screen.getByRole('navigation', { name: 'Main' })
  expect(within(nav).getByRole('link', { name: 'More' })).toHaveAttribute('aria-current', 'page')
  cleanup()
  renderAt('/acquisition')
  expect(within(screen.getByRole('navigation', { name: 'Main' })).getByRole('link', { name: 'More' })).not.toHaveAttribute('aria-current')
})

test('the side rail starts with a way back to where you came from', () => {
  renderAt('/libraries')
  const nav = screen.getByRole('navigation', { name: 'Main' })
  expect(within(nav).getByRole('link', { name: 'Back to Home' })).toHaveAttribute('href', '#/')
})
