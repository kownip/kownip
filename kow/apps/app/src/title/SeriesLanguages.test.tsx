import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { ToastProvider } from '@kow/shared'
import { SeriesLanguages } from './SeriesLanguages'

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

test('saves both series defaults independently and can restore the account default', async () => {
  const calls = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => init?.method === 'PUT'
    ? new Response('{}', { status: 200, headers: { 'Content-Type': 'application/json' } })
    : new Response(JSON.stringify(String(url).endsWith('/languages') ? { audio: ['ja', 'en'], subtitle: ['fr', 'en'] } : { value: { version: 1, audioLanguage: 'ja' } }), { status: 200, headers: { 'Content-Type': 'application/json' } }))
  vi.stubGlobal('fetch', calls)
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}><ToastProvider><SeriesLanguages id="series-1" /></ToastProvider></QueryClientProvider>)
  fireEvent.click(await screen.findByRole('button', { name: 'Default subtitle language: Use account default' }))
  const options = screen.getAllByRole('menuitemradio')
  expect(options[0]).toHaveTextContent('Use account default')
  expect(options[1]).toHaveTextContent('English')
  expect(screen.getByRole('separator')).toBeInTheDocument()
  expect(options.map((option) => option.textContent)).toEqual(['Use account default', 'English', 'French'])
  expect(screen.queryByRole('menuitemradio', { name: 'Japanese' })).toBeNull()
  fireEvent.click(options[1]!)
  await waitFor(() => expect(calls.mock.calls.some(([url, init]) => String(url).endsWith('/series-playback-series-1') && init?.method === 'PUT' && JSON.parse(String(init.body)).value.subtitleLanguage === 'en' && JSON.parse(String(init.body)).value.audioLanguage === 'ja')).toBe(true))
  fireEvent.click(screen.getByRole('button', { name: 'Default audio language: Japanese' }))
  fireEvent.click(screen.getByRole('menuitemradio', { name: 'Use account default' }))
  await waitFor(() => expect(calls.mock.calls.some(([, init]) => init?.method === 'PUT' && !('audioLanguage' in JSON.parse(String(init.body)).value) && JSON.parse(String(init.body)).value.subtitleLanguage === 'en')).toBe(true))
})

test('shows a saved language that is no longer available and allows resetting it', async () => {
  vi.stubGlobal('fetch', vi.fn(async (url: RequestInfo | URL) => new Response(JSON.stringify(String(url).endsWith('/languages') ? { audio: [], subtitle: [] } : { value: { version: 1, audioLanguage: 'ja' } }), { status: 200, headers: { 'Content-Type': 'application/json' } })))
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}><ToastProvider><SeriesLanguages id="series-2" /></ToastProvider></QueryClientProvider>)
  fireEvent.click(await screen.findByRole('button', { name: 'Default audio language: Japanese (unavailable)' }))
  expect(screen.getByRole('menuitemradio', { name: 'Use account default' })).toBeInTheDocument()
  expect(screen.getByRole('menuitemradio', { name: 'Japanese (unavailable)' })).toBeChecked()
})
