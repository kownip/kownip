import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { RequestBox } from './RequestBox'

const calls: { method: string; path: string; body: unknown }[] = []

beforeEach(() => {
  calls.length = 0
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const path = url.split('?')[0]!
    const method = init?.method ?? 'GET'
    calls.push({ method, path, body: init?.body ? JSON.parse(String(init.body)) : undefined })
    if (path === '/api/v1/libraries') {
      return new Response(JSON.stringify({ items: [
        { id: 'films', name: 'Films', kind: 'movies' },
        { id: 'tv', name: 'TV', kind: 'shows' },
        { id: 'tv2', name: 'More TV', kind: 'shows' },
      ] }), { status: 200 })
    }
    if (path === '/api/v1/requests') return new Response(JSON.stringify({ id: 'r1', state: 'pending' }), { status: 201 })
    return new Response('{}', { status: 404 })
  }))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const mount = (kind: string) =>
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <RequestBox metadataId="m1" kind={kind} />
    </QueryClientProvider>,
  )

test('a series is requested into a show library, with its season', async () => {
  mount('series')
  const library = await screen.findByLabelText('Library')
  expect([...(library as HTMLSelectElement).options].map((o) => o.textContent)).toEqual(['TV', 'More TV'])
  fireEvent.change(library, { target: { value: 'tv2' } })
  fireEvent.change(screen.getByLabelText('Season'), { target: { value: '3' } })
  fireEvent.click(screen.getByRole('button', { name: 'Request' }))
  expect(await screen.findByText('Requested. An administrator must approve it.')).toBeTruthy()
  await waitFor(() => expect(calls.find((c) => c.method === 'POST')?.body).toEqual({ metadata_id: 'm1', library_id: 'tv2', season: 3 }))
})

test('a film needs no library choice when there is one film library', async () => {
  mount('movie')
  fireEvent.click(await screen.findByRole('button', { name: 'Request' }))
  await waitFor(() => expect(calls.find((c) => c.method === 'POST')?.body).toEqual({ metadata_id: 'm1', library_id: 'films' }))
  expect(screen.queryByLabelText('Season')).toBeNull()
})
