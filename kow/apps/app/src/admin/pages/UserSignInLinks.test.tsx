import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { UserSignInLinks } from './UserSignInLinks'
import type { User } from '../api/queries/users'
import { RecentSignInProvider } from '../api/recentSignIn'
import { confirmItsMe, withRecentSignInCheck } from '../testRecentSignIn'

const json = (status: number, body?: unknown) => new Response(body === undefined ? null : JSON.stringify(body), { status })
const user = { id: 'u-linus', username: 'linus', display_name: 'Linus' } as User
const link = { id: 'l1', provider_id: 'p1', provider_label: 'Pocket ID', email: 'linus@example.com', username: 'linus', created_at: '2026-11-01T00:00:00Z', last_used_at: null }

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

function routes(items: unknown[]) {
  let links = items
  return async (url: string, init?: RequestInit) => {
    if (url === '/api/v1/admin/users/u-linus/sign-in-links') return json(200, { items: links })
    if (url === '/api/v1/admin/users/u-linus/sign-in-links/l1' && init?.method === 'DELETE') { links = []; return json(204) }
    return json(404, { error: { code: 'not_found', message: 'not found' } })
  }
}

function mock(items: unknown[]) {
  const fetchMock = vi.fn(routes(items))
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

const show = () => render(
  <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <RecentSignInProvider><UserSignInLinks user={user} /></RecentSignInProvider>
  </QueryClientProvider>,
)

test('Unlink asks first, then removes the link', async () => {
  const fetchMock = mock([link])
  show()
  fireEvent.click(await screen.findByRole('button', { name: 'Unlink Pocket ID account linus' }))
  const ask = (await screen.findByText('Unlink the Pocket ID account?')).closest('[role="alertdialog"]') as HTMLElement
  expect(within(ask).getByText(/If it was their only way to sign in, give them a sign-in link\./)).toBeTruthy()
  fireEvent.click(within(ask).getByRole('button', { name: 'Unlink' }))
  expect(await screen.findByText('No outside accounts are linked.')).toBeInTheDocument()
  expect(fetchMock).toHaveBeenCalledWith('/api/v1/admin/users/u-linus/sign-in-links/l1', expect.objectContaining({ method: 'DELETE' }))
})

test('Unlink that needs a recent sign-in asks "Confirm it\'s you", then unlinks', async () => {
  const fake = withRecentSignInCheck(routes([link]), (method, path) => method === 'DELETE' && path.includes('/sign-in-links/'))
  vi.stubGlobal('fetch', fake.fetch)
  show()
  fireEvent.click(await screen.findByRole('button', { name: 'Unlink Pocket ID account linus' }))
  const ask = (await screen.findByText('Unlink the Pocket ID account?')).closest('[role="alertdialog"]') as HTMLElement
  fireEvent.click(within(ask).getByRole('button', { name: 'Unlink' }))
  await confirmItsMe()
  expect(await screen.findByText('No outside accounts are linked.')).toBeInTheDocument()
  expect(fake.state.guardedCalls).toEqual(['DELETE /api/v1/admin/users/u-linus/sign-in-links/l1', 'DELETE /api/v1/admin/users/u-linus/sign-in-links/l1'])
})

test('with no links it says so instead of disappearing', async () => {
  mock([])
  show()
  expect(await screen.findByText('No outside accounts are linked.')).toBeInTheDocument()
})
