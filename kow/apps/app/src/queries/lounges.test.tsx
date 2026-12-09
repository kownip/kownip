import { afterEach, expect, test, vi } from 'vitest'
import { renderHook, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { useRoomItem } from './lounges'

afterEach(() => vi.unstubAllGlobals())

const movie = { id: 'm1', title: 'Night Train', files: [], poster_url: '/images/movies/m1/poster', backdrop_url: '/images/movies/m1/backdrop' }

test('a room asks for its title pictures at the width its widgets draw them', async () => {
  vi.stubGlobal('devicePixelRatio', 2)
  vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify(movie), { status: 200 })))
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>{children}</QueryClientProvider>
  const { result } = renderHook(() => useRoomItem('m1', 'movie', null), { wrapper })
  await waitFor(() => expect(result.current.data).toBeDefined())
  expect(result.current.data!.stills).toEqual(['/images/movies/m1/backdrop?w=320', '/images/movies/m1/poster?w=320'])
  expect(result.current.data!.posters).toEqual(['/images/movies/m1/poster?w=320', '/images/movies/m1/backdrop?w=320'])
})
