import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { PlayButton, resumeAt } from './TitlePages'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })

function button(progress: Response) {
  const calls = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input)
    if (url.endsWith('/progress')) return progress.clone()
    if (url.endsWith('/playback') && init?.method === 'POST') return json(200, { url: '/video/tok/item/master.m3u8' })
    return json(404, { error: { code: 'not_found', message: 'no' } })
  })
  vi.stubGlobal('fetch', calls)
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(<QueryClientProvider client={client}><PlayButton itemId="m1" label="Dune" /></QueryClientProvider>)
  return calls
}

test('resumeAt continues from the saved position unless watched', () => {
  expect(resumeAt(null)).toBe(0)
  expect(resumeAt({ item_id: 'm', position_ms: 90_000, duration_ms: 1, watched: false, updated_at: '' })).toBe(90_000)
  expect(resumeAt({ item_id: 'm', position_ms: 90_000, duration_ms: 1, watched: true, updated_at: '' })).toBe(0)
})

test('with saved progress the button continues, and the menu offers the beginning', async () => {
  const calls = button(json(200, { item_id: 'm1', position_ms: 600_000, duration_ms: 7_200_000, watched: false, updated_at: '' }))
  const cont = await screen.findByRole('button', { name: /Continue/ })
  expect(cont.textContent).toContain('10m')
  expect(screen.getByRole('button', { name: 'More ways to play' })).toBeTruthy()
  fireEvent.click(cont)
  await waitFor(() => expect(document.querySelector('video')?.getAttribute('data-start')).toBe('600000'))
  expect(calls.mock.calls.some(([u, i]) => String(u).endsWith('/api/v1/items/m1/playback') && i?.method === 'POST')).toBe(true)
  fireEvent.click(screen.getByRole('button', { name: 'More ways to play' }))
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Play from Beginning' }))
  await waitFor(() => expect(document.querySelector('video')?.getAttribute('data-start')).toBe('0'))
})

test('without progress the button just plays from the start', async () => {
  button(json(404, { error: { code: 'not_found', message: 'none' } }))
  const play = await screen.findByRole('button', { name: 'Play' })
  expect(screen.queryByRole('button', { name: 'More ways to play' })).toBeNull()
  fireEvent.click(play)
  await waitFor(() => expect(document.querySelector('video')?.getAttribute('src')).toBe('/video/tok/item/master.m3u8'))
})
