import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, renderHook, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { signInKeys, useSignInApprovals } from './signInProviders'

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200 })

function poll(providers: { id: string; label: string }[]) {
  vi.stubGlobal('fetch', vi.fn(async (url: string) =>
    url === '/api/v1/server' ? json({ signin: { methods: ['password'], providers } }) : json({ items: [] })))
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>
  const { result } = renderHook(() => useSignInApprovals(), { wrapper })
  return { client, result }
}

const interval = (client: QueryClient) =>
  (client.getQueryCache().find({ queryKey: signInKeys.approvals })?.observers[0]?.options as { refetchInterval?: unknown }).refetchInterval

test('with a provider on, the approvals are asked for every 30 s', async () => {
  const { client, result } = poll([{ id: 'p1', label: 'Pocket ID' }])
  await waitFor(() => expect(result.current.isSuccess).toBe(true))
  await waitFor(() => expect(interval(client)).toBe(30_000))
})

test('with no provider on, the approvals are asked for once and not polled', async () => {
  const { client, result } = poll([])
  await waitFor(() => expect(result.current.isSuccess).toBe(true))
  await waitFor(() => expect(client.getQueryData(['server-info'])).toBeTruthy())
  expect(interval(client)).toBe(false)
})
