import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { Link, MemoryRouter } from 'react-router'
import { AuthProvider } from '@kow/shared'
import { KeyboardHelp } from './KeyboardHelp'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200 })

/** The help on a signed-in page, with the viewer's appearance document on a stand-in moss (`stored` is what it holds;
    null is nothing saved yet). The puts it receives are collected. */
function help(stored: object | null, at = '/') {
  const puts: unknown[] = []
  let held = stored
  vi.stubGlobal('fetch', vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    if (String(url).includes('/me/preferences/appearance')) {
      if (init?.method === 'PUT') { const body = JSON.parse(String(init.body)); puts.push(body); held = body.value; return json({}) }
      return held ? json({ key: 'appearance', value: held }) : new Response(JSON.stringify({ error: { code: 'no_preference', message: 'none' } }), { status: 404 })
    }
    return json({ id: 'u2', username: 'bo', display_name: 'Bo', is_admin: false })
  }))
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(
    <QueryClientProvider client={client}>
      <AuthProvider>
        <MemoryRouter initialEntries={[at]}>
          <input aria-label="elsewhere" />
          <Link to="/title/t1">Open title</Link>
          <Link to="/">Go home</Link>
          <KeyboardHelp />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
  return puts
}

test('the round button opens the list of shortcuts', async () => {
  help(null)
  fireEvent.click(await screen.findByRole('button', { name: 'Keyboard shortcuts' }))
  const dialog = await screen.findByRole('dialog', { name: 'Keyboard shortcuts' })
  expect(dialog).toHaveTextContent('Show all keyboard shortcuts')
})

test('the poster hint unfolds beside the help button and expires', async () => {
  help(null)
  await screen.findByRole('button', { name: 'Keyboard shortcuts' })
  vi.useFakeTimers()
  try {
    act(() => { document.dispatchEvent(new CustomEvent('kow:poster-hint', { detail: true })) })
    expect(screen.getByRole('status')).toHaveTextContent('Space opens the title · Enter plays')
    act(() => { vi.advanceTimersByTime(2000) })
    act(() => { document.dispatchEvent(new CustomEvent('kow:poster-hint', { detail: true })) })
    act(() => { vi.advanceTimersByTime(2000) })
    expect(screen.getByRole('status')).toBeInTheDocument()
    act(() => { vi.advanceTimersByTime(750) })
    expect(screen.queryByRole('status')).toBeNull()
  } finally { vi.useRealTimers() }
})

test('the episode hint uses the same expanding help and dismisses when leaving', async () => {
  help(null, '/title/t1')
  await screen.findByRole('button', { name: 'Keyboard shortcuts' })
  act(() => { document.dispatchEvent(new CustomEvent('kow:poster-hint', { detail: 'episode' })) })
  expect(screen.getByRole('status')).toHaveTextContent('Enter plays')
  expect(screen.getByRole('status')).toHaveTextContent('Space expands text')
  act(() => { document.dispatchEvent(new CustomEvent('kow:poster-hint', { detail: true })) })
  expect(screen.getByRole('status')).toHaveTextContent('Space opens the title · Enter plays')
  act(() => { document.dispatchEvent(new CustomEvent('kow:poster-hint', { detail: false })) })
  expect(screen.queryByRole('status')).toBeNull()
})

test('leaving a hint cancels its timer before a new hint starts', async () => {
  help(null)
  await screen.findByRole('button', { name: 'Keyboard shortcuts' })
  vi.useFakeTimers()
  try {
    act(() => { document.dispatchEvent(new CustomEvent('kow:poster-hint', { detail: true })) })
    act(() => { vi.advanceTimersByTime(1000) })
    act(() => { document.dispatchEvent(new CustomEvent('kow:poster-hint', { detail: false })) })
    expect(screen.queryByRole('status')).toBeNull()
    act(() => { document.dispatchEvent(new CustomEvent('kow:poster-hint', { detail: true })) })
    act(() => { vi.advanceTimersByTime(1750) })
    expect(screen.getByRole('status')).toBeInTheDocument()
    act(() => { vi.advanceTimersByTime(1000) })
    expect(screen.queryByRole('status')).toBeNull()
  } finally { vi.useRealTimers() }
})

test('changing pages dismisses the previous hint in both directions', async () => {
  help(null)
  await screen.findByRole('button', { name: 'Keyboard shortcuts' })
  act(() => { document.dispatchEvent(new CustomEvent('kow:poster-hint', { detail: true })) })
  expect(screen.getByRole('status')).toHaveTextContent('Space opens the title')
  fireEvent.click(screen.getByRole('link', { name: 'Open title' }))
  expect(screen.queryByRole('status')).toBeNull()
  act(() => { document.dispatchEvent(new CustomEvent('kow:poster-hint', { detail: 'episode' })) })
  expect(screen.getByRole('status')).toHaveTextContent('Enter plays')
  fireEvent.click(screen.getByRole('link', { name: 'Go home' }))
  expect(screen.queryByRole('status')).toBeNull()
})

test('the ? key opens it, and closes it again, but is only a character while typing', async () => {
  help(null)
  await screen.findByRole('button', { name: 'Keyboard shortcuts' })
  fireEvent.keyDown(screen.getByLabelText('elsewhere'), { key: '?' })
  expect(screen.queryByRole('dialog')).toBeNull()
  fireEvent.keyDown(document.body, { key: '?' })
  await screen.findByRole('dialog', { name: 'Keyboard shortcuts' })
  fireEvent.keyDown(document.body, { key: '?' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
})

test('the switch in the preview hides the button and saves the choice on moss beside what else the document holds', async () => {
  const puts = help({ version: 1, scheme: 'ocean' })
  fireEvent.click(await screen.findByRole('button', { name: 'Keyboard shortcuts' }))
  fireEvent.click(await screen.findByRole('switch', { name: 'Show ? button' }))
  await waitFor(() => expect(puts).toEqual([{ value: { version: 1, scheme: 'ocean', keyboardHelpButton: false } }]))
  fireEvent.keyDown(document.body, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('button', { name: 'Keyboard shortcuts' })).toBeNull())
})

test('a viewer who turned the button off does not see it, and still has the key', async () => {
  help({ version: 1, keyboardHelpButton: false })
  await waitFor(() => { // the key listens once the viewer is known to be signed in
    fireEvent.keyDown(document.body, { key: '?' })
    expect(screen.getByRole('dialog')).toBeInTheDocument()
  })
  const toggle = await screen.findByRole('switch', { name: 'Show ? button' })
  expect(toggle).toHaveAttribute('aria-checked', 'false')
  expect(screen.queryByRole('button', { name: 'Keyboard shortcuts' })).toBeNull()
})

test('it is left off the sign-in page, the admin portal and the player', async () => {
  for (const at of ['/login', '/admin/jobs', '/watch/t1']) {
    help(null, at)
    await new Promise((r) => setTimeout(r, 20))
    expect(screen.queryByRole('button', { name: 'Keyboard shortcuts' })).toBeNull()
    fireEvent.keyDown(document.body, { key: '?' })
    expect(screen.queryByRole('dialog')).toBeNull()
    cleanup()
  }
})
