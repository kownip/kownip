import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, renderHook, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { ToastProvider } from '@kow/shared'
import { useLibraries as useHomeLibraries } from '../../home/useHomeRows'
import { useLibraries as useAdminLibraries, useUpdateLibrary } from './queries/libraries'

let name: string
const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } })

beforeEach(() => {
  name = 'Movies'
  vi.stubGlobal('fetch', vi.fn(async (_url: string, init?: RequestInit) => {
    if (init?.method === 'PATCH') { name = 'Films'; return json({ id: 'l1', name }) }
    return json({ items: [{ id: 'l1', name }] })
  }))
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

test('a library saved in the portal updates Home and the portal list', async () => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: 60_000 } } })
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}><ToastProvider>{children}</ToastProvider></QueryClientProvider>
  )
  const { result } = renderHook(() => ({ home: useHomeLibraries(), admin: useAdminLibraries(), update: useUpdateLibrary() }), { wrapper })
  await waitFor(() => expect(result.current.home[0]?.name).toBe('Movies'))
  expect(result.current.admin.data?.items[0]?.name).toBe('Movies')

  await act(async () => { await result.current.update.mutateAsync({ id: 'l1', patch: { name: 'Films' } }) })

  await waitFor(() => expect(result.current.home[0]?.name).toBe('Films'))
  expect(result.current.admin.data?.items[0]?.name).toBe('Films')
})
