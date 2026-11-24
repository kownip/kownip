import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { Link, MemoryRouter } from 'react-router'
import { AuthProvider } from '@kow/shared'
import { KeyboardTip } from './KeyboardTip'

afterEach(() => {
  cleanup()
  localStorage.clear()
  vi.unstubAllGlobals()
})

const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200 })

/** The help on a signed-in page, with the viewer's appearance document on a stand-in moss (`stored` is what it holds;
    null is nothing saved yet). The puts it receives are collected. */
function help(stored: object | null, at = '/', isAdmin = false) {
  const puts: unknown[] = []
  let held = stored
  vi.stubGlobal('fetch', vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    if (String(url).includes('/me/preferences/appearance')) {
      if (init?.method === 'PUT') { const body = JSON.parse(String(init.body)); puts.push(body); held = body.value; return json({}) }
      return held ? json({ key: 'appearance', value: held }) : new Response(JSON.stringify({ error: { code: 'no_preference', message: 'none' } }), { status: 404 })
    }
    return json({ id: 'u2', username: 'bo', display_name: 'Bo', is_admin: isAdmin })
  }))
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(
    <QueryClientProvider client={client}>
      <AuthProvider>
        <MemoryRouter initialEntries={[at]}>
          <input aria-label="elsewhere" />
          <Link to="/title/t1">Open title</Link>
          <Link to="/">Go home</Link>
          <KeyboardTip />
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
  expect(dialog).toHaveTextContent('Open preferences')
  expect(dialog).not.toHaveTextContent('Open system')
})

test('the shortcut preview includes system for admins', async () => {
  help(null, '/', true)
  fireEvent.click(await screen.findByRole('button', { name: 'Keyboard shortcuts' }))
  expect(await screen.findByRole('dialog', { name: 'Keyboard shortcuts' })).toHaveTextContent('Open system')
})

test('the tip links to General preferences and is shown once per browser', async () => {
  help(null)
  await screen.findByRole('button', { name: 'Keyboard shortcuts' })
  act(() => { document.dispatchEvent(new CustomEvent('kow:poster-hint', { detail: true })) })
  expect(screen.getByRole('status')).toHaveTextContent('Space opens the title · Enter plays')
  expect(screen.getByRole('link', { name: /Keyboard tip/ })).toHaveAttribute('href', '/preferences/general')
  expect(localStorage.getItem('kow.keyboardTip.seen.u2.poster')).toBe('1')
  cleanup()
  help(null)
  await screen.findByRole('button', { name: 'Keyboard shortcuts' })
  act(() => { document.dispatchEvent(new CustomEvent('kow:poster-hint', { detail: true })) })
  expect(screen.queryByRole('status')).toBeNull()
})

test('the account preference suppresses tips even in a new browser', async () => {
  help({ version: 1, keyboardTipsDisabled: true })
  await screen.findByRole('button', { name: 'Keyboard shortcuts' })
  act(() => { document.dispatchEvent(new CustomEvent('kow:poster-hint', { detail: 'episode' })) })
  expect(screen.queryByRole('status')).toBeNull()
})

test('another browser can show a tip that was not disabled', async () => {
  help(null)
  await screen.findByRole('button', { name: 'Keyboard shortcuts' })
  act(() => { document.dispatchEvent(new CustomEvent('kow:poster-hint', { detail: true })) })
  cleanup()
  localStorage.clear()
  help(null)
  await screen.findByRole('button', { name: 'Keyboard shortcuts' })
  act(() => { document.dispatchEvent(new CustomEvent('kow:poster-hint', { detail: true })) })
  expect(screen.getByRole('status')).toHaveTextContent('Space opens the title')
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


test('the spotlight previews a tip even when the help button and tips are disabled', async () => {
  help({ version: 1, keyboardHelpButton: false, keyboardTipsDisabled: true })
  await waitFor(() => {
    fireEvent.keyDown(document.body, { key: '?' })
    expect(screen.getByRole('dialog', { name: 'Keyboard shortcuts' })).toBeInTheDocument()
  })
  fireEvent.keyDown(document.body, { key: '?' })
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Keyboard shortcuts' })).toBeNull())
  act(() => { document.dispatchEvent(new Event('kow:preview-keyboard-tip')) })
  const spotlight = screen.getByRole('dialog', { name: 'Keyboard tip preview' })
  expect(spotlight).toHaveTextContent('Space opens the title')
  expect(spotlight.querySelector('.spot-ring')).toBeNull()
  expect(spotlight.querySelector('.spot-card')).toHaveAttribute('data-static')
  expect(spotlight.querySelector('.kb-poster-hint .kb-poster-hint-content')).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Keyboard shortcuts' })).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Got it' }))
  expect(screen.queryByRole('dialog', { name: 'Keyboard tip preview' })).toBeNull()
  expect(screen.queryByRole('button', { name: 'Keyboard shortcuts' })).toBeNull()
  expect(localStorage.getItem('kow.keyboardTip.seen.u2.poster')).toBeNull()
})


test('the example waits for the spotlight, then disappears after a short hold', async () => {
  help(null)
  await screen.findByRole('button', { name: 'Keyboard shortcuts' })
  vi.useFakeTimers()
  try {
    act(() => { document.dispatchEvent(new Event('kow:preview-keyboard-tip')) })
    const example = screen.getByRole('dialog', { name: 'Keyboard tip preview' }).querySelector('.kb-preview-example')!
    expect(example).toHaveAttribute('data-visible', 'false')
    act(() => { vi.advanceTimersByTime(380) })
    expect(example).toHaveAttribute('data-visible', 'true')
    act(() => { vi.advanceTimersByTime(2500) })
    expect(example).toHaveAttribute('data-visible', 'false')
  } finally { vi.useRealTimers() }
})

test.each([['a phone', '(max-width: 760px)'], ['a touch tablet', '(hover: none) and (pointer: coarse)']])('on %s the round button is not drawn', async (_device, part) => {
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: query.includes(part), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
  help(null)
  await waitFor(() => expect(fetch).toHaveBeenCalled())
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, 20)) })
  expect(screen.queryByRole('button', { name: 'Keyboard shortcuts' })).toBeNull()
})
