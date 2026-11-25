import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AuthProvider } from '@kow/shared'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'

const SAVED = {
  replace_illegal: true,
  colon: 'smart',
  multi_episode: 'prefixed_range',
  movie_file: '{Movie Title} ({Release Year}) {Quality Full}',
  movie_folder: '{Movie Title} ({Release Year})',
  standard_episode: '{Series Title} - S{season:00}E{episode:00} - {Episode Title} {Quality Full}',
  daily_episode: '{Series Title} - {Air-Date} - {Episode Title} {Quality Full}',
  anime_episode: '{Series Title} - S{season:00}E{episode:00} - {Episode Title} {Quality Full}',
  series_folder: '{Series Title}',
  season_folder: 'Season {season}',
  specials_folder: 'Specials',
  movie_default_group: 'Radarr',
  episode_default_group: 'Sonarr',
}
const TOKENS = {
  movie_file: ['Movie Title', 'Release Year', 'Quality Full'],
  movie_folder: ['Movie Title', 'Release Year'],
  episode_file: ['Series Title', 'Episode Title'],
  series_folder: ['Series Title'],
  season_folder: ['season'],
}

/** moss's naming routes in memory. The test route names the sample from the movie format it was sent. */
function fakeServer() {
  let saved: Record<string, unknown> = { ...SAVED }
  const tests: Record<string, unknown>[] = []
  const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status })
  const check = (config: Record<string, unknown>) =>
    String(config.standard_episode).includes('{season') ? null : json(400, {
      error: { code: 'invalid_naming', message: 'invalid naming', details: { violations: [{ field: 'standard_episode', message: 'Must contain season and episode numbers OR Original Title' }] } },
    })
  const fetcher = vi.fn(async (url: string, init?: RequestInit) => {
    const path = url.split('?')[0]!
    const method = init?.method ?? 'GET'
    const body = init?.body ? JSON.parse(String(init.body)) : {}
    if (path === '/api/v1/admin/config') return json(200, { items: [] })
    if (path === '/api/v1/admin/qualities') return json(200, { items: [] })
    if (path === '/api/v1/admin/quality-profiles') return json(200, { items: [] })
    if (path === '/api/v1/admin/custom-formats') return json(200, { items: [] })
    if (path === '/api/v1/admin/naming' && method === 'GET') return json(200, { ...saved, tokens: TOKENS })
    if (path === '/api/v1/admin/naming' && method === 'PUT') {
      const refused = check(body)
      if (refused) return refused
      saved = body
      return json(200, { ...saved, tokens: TOKENS })
    }
    if (path === '/api/v1/admin/naming/test') {
      tests.push(body.config)
      const refused = check(body.config)
      if (refused) return refused
      const file = String(body.config.movie_file).replace('{Movie Title}', 'The Movie Title').replace('{Release Year}', '2010').replace('{Quality Full}', 'Bluray-1080p Proper')
      return json(200, { movie_file: file, movie_folder: 'The Movie Title (2010)', episode_file: 'The Series Title! (2010) - S01E01 - Episode Title (1) HDTV-720p Proper', series_folder: 'The Series Title! (2010)', season_folder: 'Season 1' })
    }
    return json(404, {})
  })
  return { fetcher, saved: () => saved, tests }
}

let server: ReturnType<typeof fakeServer>
beforeEach(() => {
  localStorage.clear()
  server = fakeServer()
  vi.stubGlobal('fetch', server.fetcher)
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

function renderNaming() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <AuthProvider>
        <MemoryRouter initialEntries={[adminPath('/library/settings/naming')]}>
          <PagesMount />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

const field = (label: string) => screen.getByLabelText(label) as HTMLInputElement

test('Library settings has a Naming tab with the saved formats and the names they make', async () => {
  renderNaming()
  await screen.findByRole('form', { name: 'File naming' })
  expect(screen.getByRole('tab', { name: 'Naming' })).toHaveAttribute('aria-selected', 'true')
  expect(field('Standard movie format').value).toBe(SAVED.movie_file)
  expect(field('Season folder format').value).toBe('Season {season}')
  expect(field('Movie release group').value).toBe('Radarr')
  expect(await screen.findByText('The Movie Title (2010) Bluray-1080p Proper')).toBeInTheDocument()
  expect(screen.getByText('Season 1')).toBeInTheDocument()
  expect(screen.queryByText('Not built yet')).not.toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Save' })).toBeDisabled()
})

test('a change names the sample again without saving, then Save sends the whole config', async () => {
  renderNaming()
  await screen.findByText('The Movie Title (2010) Bluray-1080p Proper')
  fireEvent.change(field('Standard movie format'), { target: { value: '{Movie Title} {Quality Full}' } })
  expect(await screen.findByText('The Movie Title Bluray-1080p Proper')).toBeInTheDocument()
  expect(server.saved().movie_file).toBe(SAVED.movie_file)
  fireEvent.click(screen.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(server.saved().movie_file).toBe('{Movie Title} {Quality Full}'))
  expect(server.saved()).toEqual({ ...SAVED, movie_file: '{Movie Title} {Quality Full}' })
  await waitFor(() => expect(screen.getByRole('button', { name: 'Save' })).toBeDisabled())
})

test('a format that breaks a rule shows the apps’ message under it, and Save is refused', async () => {
  renderNaming()
  await screen.findByText('The Movie Title (2010) Bluray-1080p Proper')
  fireEvent.change(field('Standard episode format'), { target: { value: '{Series Title}' } })
  expect(await screen.findByText('Must contain season and episode numbers OR Original Title')).toBeInTheDocument()
  expect(screen.getByText('The Movie Title (2010) Bluray-1080p Proper')).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(screen.getAllByText('Must contain season and episode numbers OR Original Title').length).toBeGreaterThan(0))
  expect(server.saved().standard_episode).toBe(SAVED.standard_episode)
})

test('a token chip goes into its field, and Discard changes puts the saved text back', async () => {
  renderNaming()
  await screen.findByText('The Movie Title (2010) Bluray-1080p Proper')
  const tokens = screen.getByLabelText('Tokens for Movie folder format')
  fireEvent.click(within(tokens).getByRole('button', { name: '{Movie Title}' }))
  expect(field('Movie folder format').value).toBe('{Movie Title} ({Release Year}) {Movie Title}')
  fireEvent.click(screen.getByRole('button', { name: 'Discard changes' }))
  expect(field('Movie folder format').value).toBe(SAVED.movie_folder)
})

test('the custom colon choice shows a text field and sends an object', async () => {
  renderNaming()
  await screen.findByText('The Movie Title (2010) Bluray-1080p Proper')
  fireEvent.click(screen.getByRole('button', { name: /Colon replacement/ }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: 'Custom' }))
  fireEvent.change(screen.getByLabelText('Custom colon replacement'), { target: { value: ' ~ ' } })
  fireEvent.click(screen.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(server.saved().colon).toEqual({ custom: ' ~ ' }))
})
