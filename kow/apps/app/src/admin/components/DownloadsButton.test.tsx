import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { ToastProvider } from '@kow/shared'
import type { HeldRelease } from '../api/queries/downloads'
import { DownloadsButton } from './DownloadsButton'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const T = '2026-12-18T10:00:00Z'
const waiting: HeldRelease = {
  id: 'h1', target: { kind: 'movie', library_id: 'l1', title: 'The Film', year: 2021, imdb_id: null, tmdb_id: null }, release_title: 'Waiting.Release', protocol: 'usenet', indexer_id: 'i1', indexer_name: 'Feed', size: 1_000_000_000,
  quality: 'webdl-1080p', quality_name: 'WEBDL-1080p', custom_formats: [], languages: [], info_url: null, releases: 1,
  due_at: new Date(Date.now() + 3 * 86_400_000).toISOString(), reason: 'delay', message: null, request_id: null, by_hand: false, created_at: T, updated_at: T,
}
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })

/** Opens the drawer over a moss that holds one release. `sent` lists the writes. */
async function openDrawer() {
  let held = [waiting]
  const sent: string[] = []
  vi.stubGlobal('fetch', vi.fn(async (input: string | Request, init?: RequestInit) => {
    const url = new URL(typeof input === 'string' ? input : input.url, 'http://moss')
    const method = init?.method ?? 'GET'
    if (method === 'GET') return json({ items: [], held })
    sent.push(`${method} ${url.pathname}${url.search}`)
    held = []
    return method === 'DELETE' ? new Response(null, { status: 204 }) : json({ release_title: waiting.release_title, client_name: 'SABnzbd' }, 201)
  }))
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <ToastProvider><MemoryRouter><DownloadsButton /></MemoryRouter></ToastProvider>
    </QueryClientProvider>,
  )
  fireEvent.click(screen.getByRole('button', { name: 'Downloads' }))
  return { sent, list: within(await screen.findByRole('list', { name: 'Waiting releases' })) }
}

test('the drawer lists a release that waits, with until when and why, and downloads it at once', async () => {
  const { sent, list } = await openDrawer()
  expect(list.getByText('Waiting.Release')).toBeInTheDocument()
  expect(list.getByText(/^Waiting until .+ · For a better release$/)).toBeInTheDocument()
  fireEvent.click(list.getByRole('button', { name: 'Actions for Waiting.Release' }))
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Download now' }))
  await waitFor(() => expect(sent).toEqual(['POST /api/v1/admin/held-releases/h1/grab']))
  await waitFor(() => expect(screen.queryByRole('list', { name: 'Waiting releases' })).toBeNull())
})

test('the drawer removes a release that waits after a question', async () => {
  const { sent, list } = await openDrawer()
  fireEvent.click(list.getByRole('button', { name: 'Actions for Waiting.Release' }))
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Remove…' }))
  const dialog = within(await screen.findByRole('alertdialog', { name: 'Remove Waiting.Release?' }))
  expect(sent).toEqual([])
  fireEvent.click(dialog.getByRole('button', { name: 'Remove' }))
  await waitFor(() => expect(sent).toEqual(['DELETE /api/v1/admin/held-releases/h1?blocklist=false']))
  await waitFor(() => expect(screen.queryByRole('list', { name: 'Waiting releases' })).toBeNull())
})
