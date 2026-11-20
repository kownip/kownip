import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { StartLoungeButton } from './StartLounge'
import { SessionContext, type LoungeSession } from './session'

afterEach(() => { cleanup(); vi.unstubAllGlobals() })
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })

function mount(reply: Response) {
  const fetchMock = vi.fn(async () => reply.clone())
  vi.stubGlobal('fetch', fetchMock)
  const session: LoungeSession = { entered: null, enter: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn() }
  render(<QueryClientProvider client={new QueryClient()}><SessionContext.Provider value={session}><StartLoungeButton itemId="m1" /></SessionContext.Provider></QueryClientProvider>)
  fireEvent.click(screen.getByRole('button', { name: 'Start a Lounge Room' }))
  return { fetchMock, session }
}

test('asks for a name, creates the room for the title and enters it', async () => {
  const { fetchMock, session } = mount(json({ id: 'r1', code: 'C', name: 'Movie night' }, 201))
  fireEvent.change(screen.getByRole('textbox'), { target: { value: ' Movie night ' } })
  fireEvent.click(screen.getByRole('button', { name: 'Start room' }))
  await waitFor(() => expect(session.enter).toHaveBeenCalledWith({ id: 'r1' }))
  const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit]
  expect(url).toContain('/api/v1/lounges')
  expect(JSON.parse(String(init.body))).toEqual({ item_id: 'm1', name: 'Movie night' })
})

test('a user already in a room is told so', async () => {
  const { session } = mount(json({ error: { code: 'user_in_room', message: 'x' } }, 409))
  fireEvent.click(screen.getByRole('button', { name: 'Start room' }))
  expect((await screen.findByRole('alert')).textContent).toBe('You are already in a room. Leave it first.')
  expect(session.enter).not.toHaveBeenCalled()
})
