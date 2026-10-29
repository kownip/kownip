import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AppRoutes } from './App'

function renderAt(path: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[path]}>
        <AppRoutes />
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

test('the rail lock pins the sidebar open, shows the pressed padlock, and persists the choice', () => {
  renderAt('/libraries')
  const app = document.querySelector('.app') as HTMLElement
  const lock = screen.getByRole('button', { name: 'Lock sidebar' })
  expect(lock).toHaveAttribute('aria-pressed', 'false')
  expect(within(lock).getByText('Lock sidebar open')).toHaveClass('tip')
  expect(lock.querySelector('.shackle')).not.toBeNull()
  expect(lock.querySelector('.lbl')).toBeNull()
  fireEvent.click(lock)
  expect(localStorage.getItem('kow.rail')).toBe('open')
  expect(app).toHaveAttribute('data-rail', 'open')
  const unlock = screen.getByRole('button', { name: 'Lock sidebar' })
  expect(unlock).toHaveAttribute('aria-pressed', 'true')
  expect(within(unlock).getByText('Unlock sidebar')).toHaveClass('tip')
  expect(unlock.querySelector('.shackle')).not.toBeNull()
  fireEvent.click(unlock)
  expect(localStorage.getItem('kow.rail')).toBe('closed')
  expect(screen.getByRole('button', { name: 'Lock sidebar' })).toHaveAttribute('aria-pressed', 'false')
})

test('sidebar starts expanded when the saved choice is open', () => {
  localStorage.setItem('kow.rail', 'open')
  renderAt('/libraries')
  expect(screen.getByRole('button', { name: 'Lock sidebar' })).toHaveAttribute('aria-pressed', 'true')
})

test('hovering the rail widens it without locking it, and leaving narrows it again', () => {
  vi.useFakeTimers()
  try {
    renderAt('/libraries')
    const app = document.querySelector('.app') as HTMLElement
    const rail = screen.getByRole('navigation', { name: 'Main' })
    expect(app).toHaveAttribute('data-rail', 'closed')
    fireEvent.pointerEnter(rail, { pointerType: 'mouse' })
    act(() => { vi.advanceTimersByTime(100) })
    expect(app).toHaveAttribute('data-rail', 'open')
    expect(screen.getByRole('button', { name: 'Lock sidebar' })).toHaveAttribute('aria-pressed', 'false')
    fireEvent.pointerLeave(rail, { pointerType: 'mouse' })
    act(() => { vi.advanceTimersByTime(200) })
    expect(app).toHaveAttribute('data-rail', 'closed')
  } finally {
    vi.useRealTimers()
  }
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

test('the api docs route renders the real page, not a placeholder', () => {
  renderAt('/api-docs')
  expect(screen.getByRole('heading', { name: 'API docs' })).toBeInTheDocument()
  expect(screen.queryByText('Not built yet.')).not.toBeInTheDocument()
  const nav = screen.getByRole('navigation', { name: 'Main' })
  expect(within(nav).getByRole('link', { name: 'API docs' })).toHaveAttribute('aria-current', 'page')
})

test('the libraries route serves the live page by default', () => {
  renderAt('/libraries')
  expect(screen.queryByText(/Counts, sizes, queued state and settings are mock data/)).toBeNull()
})

test('the More screen lists every destination and More is current there', () => {
  renderAt('/more')
  expect(screen.getByRole('heading', { name: 'More' })).toBeInTheDocument()
  const all = within(screen.getByRole('navigation', { name: 'All pages' }))
  for (const name of ['Dashboard', 'Libraries', 'Jobs', 'Inspector', 'Acquisition', 'Policy', 'Users', 'Logs', 'API docs']) {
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
