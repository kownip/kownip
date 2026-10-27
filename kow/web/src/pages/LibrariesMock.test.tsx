import { afterEach, beforeEach, expect, test } from 'vitest'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AppRoutes } from '../App'
import { resetMockStore } from '../mock/libraryStore'

beforeEach(() => {
  localStorage.clear()
})

afterEach(() => {
  cleanup()
  resetMockStore()
})

function renderMock() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={['/libraries?mock']}>
        <AppRoutes />
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

test('stacked shows both sections; tabs show one table at a time', () => {
  renderMock()

  expect(screen.getByText(/Counts, sizes, queued state and settings are mock data/)).toBeInTheDocument()
  expect(screen.getByRole('heading', { name: /^Movies/ })).toBeInTheDocument()
  expect(screen.getByRole('heading', { name: /^Shows/ })).toBeInTheDocument()
  expect(screen.getAllByRole('table')).toHaveLength(2)

  fireEvent.click(screen.getByRole('button', { name: 'Tabs' }))
  expect(screen.getAllByRole('table')).toHaveLength(1)
  expect(screen.getByRole('tab', { name: /Movies/ })).toHaveAttribute('aria-selected', 'true')
  expect(within(screen.getByRole('table')).getByRole('button', { name: 'Movies' })).toBeInTheDocument()

  fireEvent.click(screen.getByRole('tab', { name: /Shows/ }))
  expect(screen.getByRole('tab', { name: /Shows/ })).toHaveAttribute('aria-selected', 'true')
  expect(within(screen.getByRole('table')).getByRole('button', { name: 'TV shows' })).toBeInTheDocument()
  expect(within(screen.getByRole('table')).queryByRole('button', { name: 'Movies' })).toBeNull()
})

test('a scan from the row menu shows Queued and waiting in the queue', () => {
  renderMock()

  fireEvent.click(screen.getByRole('button', { name: 'Actions for Movies' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Scan library' }))

  const row = screen.getByRole('button', { name: 'Movies' }).closest('tr')!
  expect(within(row).getByText('Queued')).toBeInTheDocument()
  expect(within(row).getByText('Waiting in queue')).toBeInTheDocument()
})

test('a row opens the drawer, and Escape closes it and returns focus', () => {
  renderMock()

  const trigger = screen.getByRole('button', { name: 'Home videos' })
  trigger.focus()
  fireEvent.click(trigger)

  const dialog = screen.getByRole('dialog', { name: 'Home videos' })
  expect(dialog).toHaveFocus()
  expect(within(dialog).getByText('No failed files')).toBeInTheDocument()
  expect(within(dialog).getByText('No jobs yet')).toBeInTheDocument()

  fireEvent.keyDown(dialog, { key: 'Escape' })
  expect(screen.queryByRole('dialog')).toBeNull()
  expect(trigger).toHaveFocus()
})

test('the settings drawer marks every setting as unsupported by moss', () => {
  renderMock()

  fireEvent.click(screen.getByRole('button', { name: 'Library settings' }))
  const dialog = screen.getByRole('dialog', { name: 'Library settings' })
  expect(within(dialog).getAllByText('Not supported by moss yet')).toHaveLength(10)
  expect(within(dialog).getByRole('switch', { name: 'Scan on startup' })).toHaveAttribute('aria-checked', 'true')
})

test('removing a library asks first, then drops the row', () => {
  renderMock()

  fireEvent.click(screen.getByRole('button', { name: 'Actions for Anime' }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Remove library' }))

  const confirm = screen.getByRole('alertdialog', { name: 'Remove Anime?' })
  fireEvent.click(within(confirm).getByRole('button', { name: 'Remove library' }))

  expect(screen.queryByRole('button', { name: 'Anime' })).toBeNull()
  expect(screen.queryByRole('alertdialog')).toBeNull()
})
