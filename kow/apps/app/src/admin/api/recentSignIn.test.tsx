import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { useState } from 'react'
import { ApiError } from '@kow/shared'
import { NotConfirmed, RecentSignInProvider, withRecentSignIn } from './recentSignIn'
import { useCreateAccessKey } from './queries/otherApps'
import { cancelConfirm, confirmDialog, confirmItsMe, withRecentSignInCheck } from '../testRecentSignIn'

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const notRecent = () => new ApiError(403, 'recent_sign_in_required', 'needs a recent sign-in')

test('withRecentSignIn: a call that passes is sent once and confirm is not asked', async () => {
  const call = vi.fn(async () => 'ok')
  const confirm = vi.fn(async () => true)
  await expect(withRecentSignIn(call, confirm)).resolves.toBe('ok')
  expect(call).toHaveBeenCalledTimes(1)
  expect(confirm).not.toHaveBeenCalled()
})

test('withRecentSignIn: after a confirm the same call is sent once more', async () => {
  const call = vi.fn().mockRejectedValueOnce(notRecent()).mockResolvedValueOnce('ok')
  await expect(withRecentSignIn(call, async () => true)).resolves.toBe('ok')
  expect(call).toHaveBeenCalledTimes(2)
})

test('withRecentSignIn: a cancel throws NotConfirmed and sends nothing more', async () => {
  const call = vi.fn().mockRejectedValue(notRecent())
  await expect(withRecentSignIn(call, async () => false)).rejects.toBeInstanceOf(NotConfirmed)
  expect(call).toHaveBeenCalledTimes(1)
})

test('withRecentSignIn: a second refusal after the confirm is the error, with no second confirm', async () => {
  const call = vi.fn().mockRejectedValue(notRecent())
  const confirm = vi.fn(async () => true)
  await expect(withRecentSignIn(call, confirm)).rejects.toMatchObject({ code: 'recent_sign_in_required' })
  expect(call).toHaveBeenCalledTimes(2)
  expect(confirm).toHaveBeenCalledTimes(1)
})

test('withRecentSignIn: other errors pass through without a confirm', async () => {
  const confirm = vi.fn(async () => true)
  await expect(withRecentSignIn(async () => { throw new ApiError(403, 'forbidden', 'no') }, confirm)).rejects.toMatchObject({ code: 'forbidden' })
  expect(confirm).not.toHaveBeenCalled()
})

/** A form that saves one name through a guarded mutation (useGuardedMutation, by way of useCreateAccessKey). */
function NameForm({ onSaved, onFailed }: { onSaved: () => void; onFailed: (e: Error) => void }) {
  const [name, setName] = useState('')
  const save = useCreateAccessKey()
  return (
    <form onSubmit={(e) => { e.preventDefault(); save.mutate({ name, user_id: 'u1' }, { onSuccess: onSaved, onError: onFailed }) }}>
      <input aria-label="Name" value={name} onChange={(e) => setName(e.target.value)} />
      <button type="submit" disabled={save.isPending}>{save.isPending ? 'Saving…' : 'Save'}</button>
      <output>{save.status}</output>
    </form>
  )
}

function mount() {
  const created = vi.fn()
  const { fetch, state } = withRecentSignInCheck(
    async (url, init) => {
      if (url === '/api/v1/admin/access-keys') { created(JSON.parse(String(init?.body))); return Response.json({ id: 'k1' }, { status: 201 }) }
      return Response.json({}, { status: 404 })
    },
    (method, path) => method === 'POST' && path === '/api/v1/admin/access-keys',
  )
  vi.stubGlobal('fetch', fetch)
  const onSaved = vi.fn()
  const onFailed = vi.fn()
  render(
    <QueryClientProvider client={new QueryClient()}>
      <RecentSignInProvider><NameForm onSaved={onSaved} onFailed={onFailed} /></RecentSignInProvider>
    </QueryClientProvider>,
  )
  fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'Kodi' } })
  fireEvent.click(screen.getByRole('button', { name: 'Save' }))
  return { created, state, onSaved, onFailed }
}

test('useGuardedMutation: stays pending while it asks, then sends the same request again after the confirm', async () => {
  const { created, state, onSaved, onFailed } = mount()
  await confirmDialog()
  expect(screen.getByRole('status', { hidden: true })).toHaveTextContent('pending')
  await confirmItsMe()
  await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(1))
  expect(created).toHaveBeenCalledWith({ name: 'Kodi', user_id: 'u1' })
  expect(state.guardedCalls).toEqual(['POST /api/v1/admin/access-keys', 'POST /api/v1/admin/access-keys'])
  expect(onFailed).not.toHaveBeenCalled()
})

test('useGuardedMutation: a cancel goes back to idle, runs no callback and keeps the input', async () => {
  const { created, state, onSaved, onFailed } = mount()
  await cancelConfirm()
  await waitFor(() => expect(screen.getByRole('status', { hidden: true })).toHaveTextContent('idle'))
  expect(onSaved).not.toHaveBeenCalled()
  expect(onFailed).not.toHaveBeenCalled()
  expect(created).not.toHaveBeenCalled()
  expect(state.guardedCalls).toHaveLength(1)
  expect(screen.getByLabelText('Name')).toHaveValue('Kodi')
  expect(screen.getByRole('button', { name: 'Save' })).toBeEnabled()
})

test('useGuardedMutation: a wrong password keeps the dialog open with an error', async () => {
  const { created } = mount()
  const dialog = await confirmDialog()
  fireEvent.change(within(dialog).getByLabelText('Password'), { target: { value: 'wrong' } })
  await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Confirm' })) })
  expect(await within(dialog).findByRole('alert')).toHaveTextContent('That password is not correct.')
  expect(created).not.toHaveBeenCalled()
})
