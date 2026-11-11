import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { ToastProvider } from '@kow/shared'
import { AudioLanguage, SubtitleLanguage, SubtitleMode } from './SubtitleChoosing'

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

test('subtitle language is enabled by the mode and saved as a language code', async () => {
  let doc = { version: 1, audio: { language: 'ja' }, subtitles: { mode: 'off', language: 'en' } }
  vi.stubGlobal('fetch', vi.fn(async (_url: string, init?: RequestInit) => {
    if (init?.method === 'PUT') doc = JSON.parse(init.body as string).value
    return new Response(JSON.stringify({ value: doc }), { status: 200 })
  }))
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <ToastProvider><SubtitleMode /><SubtitleLanguage /></ToastProvider>
  </QueryClientProvider>)
  const language = await screen.findByRole('button', { name: 'Preferred language: English' })
  await waitFor(() => expect(screen.getByRole('radio', { name: 'Always' })).toBeEnabled())
  expect(language).toHaveTextContent(/^English$/)
  expect(language).toBeDisabled()
  fireEvent.click(screen.getByRole('radio', { name: 'Always' }))
  await waitFor(() => expect(language).toBeEnabled())
  fireEvent.click(language)
  fireEvent.click(screen.getByRole('menuitemradio', { name: 'French' }))
  await waitFor(() => expect(doc.subtitles.language).toBe('fr'))
  expect(doc).toEqual({ version: 1, audio: { language: 'ja' }, subtitles: { mode: 'always', language: 'fr' } })
  await waitFor(() => expect(screen.getByRole('button', { name: 'Preferred language: French' })).toBeEnabled())
  fireEvent.click(screen.getByRole('radio', { name: 'Off' }))
  await waitFor(() => expect(language).toBeDisabled())
  expect(doc.subtitles.language).toBe('fr')
})


test('audio language menu offers none and saves choices without losing subtitles', async () => {
  let doc = { version: 1, audio: { language: 'ja' }, subtitles: { mode: 'always', language: 'en' } }
  vi.stubGlobal('fetch', vi.fn(async (_url: string, init?: RequestInit) => {
    if (init?.method === 'PUT') doc = JSON.parse(init.body as string).value
    return new Response(JSON.stringify({ value: doc }), { status: 200 })
  }))
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <ToastProvider><AudioLanguage /></ToastProvider>
  </QueryClientProvider>)
  const trigger = await screen.findByRole('button', { name: 'Preferred language: Japanese' })
  fireEvent.click(trigger)
  const menu = screen.getByRole('menu', { name: 'Preferred language' })
  expect(menu.children[0]).toHaveTextContent('None')
  expect(menu.children[1]).toHaveTextContent('English')
  expect(menu.children[2]).toHaveAttribute('role', 'separator')
  expect(screen.getAllByRole('menuitemradio', { name: 'English' })).toHaveLength(1)
  fireEvent.click(screen.getByRole('menuitemradio', { name: 'French' }))
  await waitFor(() => expect(doc.audio.language).toBe('fr'))
  expect(doc.subtitles).toEqual({ mode: 'always', language: 'en' })
  await waitFor(() => expect(screen.getByRole('button', { name: 'Preferred language: French' })).toBeEnabled())
  fireEvent.click(screen.getByRole('button', { name: 'Preferred language: French' }))
  fireEvent.click(screen.getByRole('menuitemradio', { name: 'None' }))
  await waitFor(() => expect(doc.audio.language).toBe('none'))
  await waitFor(() => expect(screen.getByRole('button', { name: 'Preferred language: None' })).toBeEnabled())
})
