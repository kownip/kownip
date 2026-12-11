import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render as mount, screen, waitFor } from '@testing-library/react'
import type { ReactElement } from 'react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { SignInLink } from './SignInLink'
import type { User } from '../api/queries/users'
import { RecentSignInProvider } from '../api/recentSignIn'
import { cancelConfirm, confirmItsMe, withRecentSignInCheck } from '../testRecentSignIn'

const json = (status: number, body?: unknown) => new Response(body === undefined ? null : JSON.stringify(body), { status })
const user = { id: 'u-linus', username: 'linus', display_name: 'Linus' } as User

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const render = (ui: ReactElement) =>
  mount(<QueryClientProvider client={new QueryClient()}><RecentSignInProvider>{ui}</RecentSignInProvider></QueryClientProvider>)

function mock(respond: (body: { ttl_minutes: number }) => Response) {
  const fetchMock = vi.fn(async (_url: string, init?: RequestInit) => respond(JSON.parse(String(init?.body))))
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}
const made = () => json(201, { code: 'abc123', url: null, expires_at: '2030-05-01T12:00:00Z' })

test('sends the chosen expiry in minutes and shows the link and the warning', async () => {
  const fetchMock = mock(made)
  render(<SignInLink user={user} />)
  fireEvent.click(screen.getByRole('radio', { name: '7 days' }))
  fireEvent.click(screen.getByRole('button', { name: 'Create sign-in link' }))
  const link = (await screen.findByLabelText('One-time link')) as HTMLInputElement
  expect(fetchMock).toHaveBeenCalledWith('/api/v1/admin/users/u-linus/login-codes', expect.objectContaining({ method: 'POST', body: JSON.stringify({ ttl_minutes: 10080 }) }))
  expect(link.value).toBe(`${window.location.origin}${window.location.pathname}#/login/code/abc123`)
  expect(screen.getByText(/Anyone with this link can sign in as Linus once, until .*2030.*\. Creating a new link cancels older ones\./)).toBeInTheDocument()
})

test('defaults to one hour', async () => {
  const fetchMock = mock(made)
  render(<SignInLink user={user} />)
  fireEvent.click(screen.getByRole('button', { name: 'Create sign-in link' }))
  await screen.findByLabelText('One-time link')
  expect(JSON.parse(String(fetchMock.mock.calls[0]![1]?.body))).toEqual({ ttl_minutes: 60 })
})

test('Copy writes the link to the clipboard', async () => {
  mock(made)
  const writeText = vi.fn(async () => {})
  vi.stubGlobal('navigator', { clipboard: { writeText } })
  vi.stubGlobal('isSecureContext', true)
  render(<SignInLink user={user} />)
  fireEvent.click(screen.getByRole('button', { name: 'Create sign-in link' }))
  await screen.findByLabelText('One-time link')
  fireEvent.click(screen.getByRole('button', { name: 'Copy' }))
  await waitFor(() => expect(writeText).toHaveBeenCalledWith(expect.stringMatching(/#\/login\/code\/abc123$/)))
  expect(await screen.findByRole('button', { name: 'Copied' })).toBeInTheDocument()
})

test('Done and closing forget the code', async () => {
  mock(made)
  const { unmount } = render(<SignInLink user={user} />)
  fireEvent.click(screen.getByRole('button', { name: 'Create sign-in link' }))
  await screen.findByLabelText('One-time link')
  fireEvent.click(screen.getByRole('button', { name: 'Done' }))
  expect(screen.queryByLabelText('One-time link')).toBeNull()
  expect(document.body.textContent).not.toContain('abc123')
  fireEvent.click(screen.getByRole('button', { name: 'Create sign-in link' }))
  await screen.findByLabelText('One-time link')
  unmount()
  render(<SignInLink user={user} />)
  expect(screen.queryByLabelText('One-time link')).toBeNull()
})

test('a refusal shows a message', async () => {
  mock(() => json(400, { error: { code: 'invalid_ttl', message: 'bad' } }))
  render(<SignInLink user={user} />)
  fireEvent.click(screen.getByRole('button', { name: 'Create sign-in link' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('Pick a time from 1 minute to 7 days.')
})

test('an old sign-in: Confirm it\'s you, then the same request again, and the link shows', async () => {
  const { fetch, state } = withRecentSignInCheck(async (url) => (url.endsWith('/login-codes') ? made() : json(404, {})),
    (method, path) => method === 'POST' && path.endsWith('/login-codes'))
  vi.stubGlobal('fetch', fetch)
  render(<SignInLink user={user} />)
  fireEvent.click(screen.getByRole('radio', { name: '24 hours' }))
  fireEvent.click(screen.getByRole('button', { name: 'Create sign-in link' }))
  await confirmItsMe()
  await screen.findByLabelText('One-time link')
  const sent = fetch.mock.calls.filter(([url]) => url.endsWith('/login-codes')).map(([, init]) => JSON.parse(String(init?.body)))
  expect(sent).toEqual([{ ttl_minutes: 1440 }, { ttl_minutes: 1440 }])
  expect(state.guardedCalls).toHaveLength(2)
})

test('an old sign-in, then Cancel: no link, no error, and the expiry stays', async () => {
  const { fetch, state } = withRecentSignInCheck(async (url) => (url.endsWith('/login-codes') ? made() : json(404, {})),
    (method, path) => method === 'POST' && path.endsWith('/login-codes'))
  vi.stubGlobal('fetch', fetch)
  render(<SignInLink user={user} />)
  fireEvent.click(screen.getByRole('radio', { name: '7 days' }))
  fireEvent.click(screen.getByRole('button', { name: 'Create sign-in link' }))
  await cancelConfirm()
  expect(screen.queryByLabelText('One-time link')).toBeNull()
  expect(screen.queryByRole('alert')).toBeNull()
  expect(screen.getByRole('radio', { name: '7 days' })).toBeChecked()
  expect(screen.getByRole('button', { name: 'Create sign-in link' })).toBeEnabled()
  expect(state.guardedCalls).toHaveLength(1)
})
