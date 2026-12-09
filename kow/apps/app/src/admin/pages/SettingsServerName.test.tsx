import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { ToastProvider } from '@kow/shared'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'
import { useServers } from '../../libraries/model'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })

let name: string
let stored: boolean

const row = () => ({
  key: 'KOWNIP_SERVER_NAME', type: 'string', value: name || 'kownip', default: 'kownip', source: stored ? 'stored' : 'default',
  writable: true, restart_required: false, description: 'The name of this server.',
})

beforeEach(() => {
  localStorage.clear()
  localStorage.setItem('kow.settings.advanced', '1')
  name = 'Attic'
  stored = false
})

/** What the Libraries page reads its server name through. */
function LibrariesName() {
  return <p data-testid="libraries-name">{useServers()[0]?.name}</p>
}

function mount() {
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const path = String(url).split('?')[0]
    if (path === '/api/v1/server') return json({ name, version: '1.0.0' })
    if (path === '/api/v1/admin/config' && init?.method === 'PATCH') {
      const patch = JSON.parse(String(init.body)) as Record<string, string | null>
      name = patch.KOWNIP_SERVER_NAME ?? ''
      stored = patch.KOWNIP_SERVER_NAME !== null
      return json({ items: [row()] })
    }
    if (path === '/api/v1/admin/config') return json({ items: [row()] })
    return json({ error: { code: 'not_found', message: 'x' } }, 404)
  }))
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <ToastProvider>
        <LibrariesName />
        <MemoryRouter initialEntries={[adminPath('/settings')]}><PagesMount /></MemoryRouter>
      </ToastProvider>
    </QueryClientProvider>,
  )
}

test('Libraries shows the new server name after Admin saves it, and the default after a reset, with no reload', async () => {
  mount()
  await waitFor(() => expect(screen.getByTestId('libraries-name')).toHaveTextContent('Attic'))
  const field = await screen.findByRole('textbox', { name: 'Server Name' })
  fireEvent.change(field, { target: { value: 'Den' } })
  fireEvent.blur(field)
  await waitFor(() => expect(screen.getByTestId('libraries-name')).toHaveTextContent('Den'))

  fireEvent.click(await screen.findByRole('button', { name: 'Reset Server Name' }))
  await waitFor(() => expect(screen.getByTestId('libraries-name')).toHaveTextContent('kownip'))
})
