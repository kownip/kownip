import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, useLocation } from 'react-router'
import { AuthProvider } from '@kow/shared'
import { AppRoutes } from '../App'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

function Where() {
  const { pathname, search } = useLocation()
  return <output data-testid="where">{pathname + search}</output>
}

/** Home, signed in, with a probe that prints the current route. */
async function home() {
  const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200 })
  const added = { kind: 'movie', id: 't1', library_id: 'l1', title: 'Ashfall Tapes', year: 2021, genres: ['Drama'], poster_url: '/api/v1/images/t1', playable: true, added_at: '2026-11-01T00:00:00Z' }
  vi.stubGlobal('fetch', vi.fn(async (url: RequestInfo | URL) => {
    const path = String(url)
    if (path.includes('/api/v1/rows/just_added')) return json({ items: [added], has_more: false })
    if (path.includes('/api/v1/rows/')) return json({ items: [], has_more: false })
    if (path.includes('/api/v1/me/shortcuts')) return json({ items: [{ id: 's1', name: 'Documentaries', filter: { genre: 'Documentary' }, pinned: true, position: 0 }] })
    return json({ id: 'u2', username: 'bo', display_name: 'Bo', is_admin: false })
  }))
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(
    <QueryClientProvider client={client}>
      <AuthProvider>
        <MemoryRouter initialEntries={['/']}>
          <AppRoutes />
          <Where />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
  return (name: string) => within(screen.getByRole('heading', { name }).closest('section')!)
}

const where = () => screen.getByTestId('where').textContent

test('a title in Continue watching opens at its current episode', async () => {
  const shelf = await home()
  await screen.findAllByRole('button', { name: /^Ashfall Tapes/ })
  fireEvent.click(shelf('Continue watching').getByRole('button', { name: /^Ashfall Tapes/ }))
  expect(where()).toBe('/title/t1?resume')
})

test('a movie in Continue watching opens at the top of its page, like any other card', async () => {
  const shelf = await home()
  await screen.findAllByRole('button', { name: /^Saltmarsh/ })
  fireEvent.click(shelf('Continue watching').getByRole('button', { name: /^Saltmarsh/ }))
  expect(where()).toBe('/title/t2')
})

test('the same title in another shelf opens at the top of its page', async () => {
  const shelf = await home()
  fireEvent.click(await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ }))) // the row arrives from moss
  expect(where()).toBe('/title/t1')
})

test('Escape on a title page goes back to Home', async () => {
  const shelf = await home()
  fireEvent.click(await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ }))) // the row arrives from moss
  expect(where()).toBe('/title/t1')
  await screen.findByRole('heading', { level: 1, name: 'Ashfall Tapes' })
  fireEvent.keyDown(document.body, { key: 'Escape' })
  await waitFor(() => expect(where()).toBe('/'))
})

test('Just added comes from moss, with its poster, and an empty Top rated is left out', async () => {
  const shelf = await home()
  const card = await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ }))
  expect(card.querySelector<HTMLElement>('.hm-art')?.style.backgroundImage).toContain('/api/v1/images/t1')
  expect(screen.queryByRole('heading', { name: 'Top rated' })).toBeNull()
})
