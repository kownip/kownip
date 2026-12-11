import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { adminPath } from '../router'
import { SignInStatus } from './SignInStatus'

const json = (status: number, body?: unknown) => new Response(JSON.stringify(body), { status })

function view(passkeys: boolean, oidc: boolean) {
  vi.stubGlobal('fetch', vi.fn(async (url: string) =>
    url === '/api/v1/server'
      ? json(200, { name: '', version: 'dev', spec_version: '1', signin: { methods: passkeys ? ['passkey', 'password'] : ['password'], artwork: 'forest' }, oidc_provider: oidc })
      : json(404, { error: { code: 'not_found', message: 'not found' } })))
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter initialEntries={[adminPath('/settings')]}><SignInStatus /></MemoryRouter>
    </QueryClientProvider>,
  )
}

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

test('shows both features on, with a link to Apps', async () => {
  view(true, true)
  expect(await screen.findByText(/People can add passkeys/)).toBeInTheDocument()
  expect(screen.getAllByText('On')).toHaveLength(3)
  expect(screen.getByRole('link', { name: 'Apps' })).toBeInTheDocument()
})

test('says how to turn each feature on when it is off', async () => {
  view(false, false)
  expect(await screen.findByText(/set Sign-in methods to both or passkey, and set a public URL with a host name/)).toBeInTheDocument()
  expect(screen.getByText(/set a public URL that uses https, or is localhost/)).toBeInTheDocument()
  expect(await screen.findAllByText('Off')).toHaveLength(2)
})
