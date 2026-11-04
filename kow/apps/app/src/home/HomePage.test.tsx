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
  vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({ id: 'u2', username: 'bo', display_name: 'Bo', is_admin: false }), { status: 200 })))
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
  await screen.findAllByRole('button', { name: /Ashfall Tapes/ })
  fireEvent.click(shelf('Continue watching').getByRole('button', { name: /Ashfall Tapes/ }))
  expect(where()).toBe('/title/t1?resume')
})

test('the same title in another shelf opens at the top of its page', async () => {
  const shelf = await home()
  await screen.findAllByRole('button', { name: /Ashfall Tapes/ })
  fireEvent.click(shelf('Just added').getByRole('button', { name: /Ashfall Tapes/ }))
  expect(where()).toBe('/title/t1')
})

test('Escape on a title page goes back to Home', async () => {
  const shelf = await home()
  await screen.findAllByRole('button', { name: /Ashfall Tapes/ })
  fireEvent.click(shelf('Just added').getByRole('button', { name: /Ashfall Tapes/ }))
  expect(where()).toBe('/title/t1')
  await screen.findByRole('heading', { level: 1, name: 'Ashfall Tapes' })
  fireEvent.keyDown(document.body, { key: 'Escape' })
  await waitFor(() => expect(where()).toBe('/'))
})
