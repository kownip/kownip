import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { PasswordDrawer } from './PasswordDrawer'

const json = (status: number, body: unknown, headers: Record<string, string> = {}) => new Response(JSON.stringify(body), { status, headers })
const refusal = (status: number, code: string, headers: Record<string, string> = {}) => json(status, { error: { code, message: code } }, headers)

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const stub = (answer: () => Response) => {
  const fetchMock = vi.fn(async () => answer())
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

const open = (onChanged = vi.fn(), onClose = vi.fn()) => {
  render(<PasswordDrawer onClose={onClose} onChanged={onChanged} />)
  return { onChanged, onClose }
}
const fill = (current: string, next: string, confirm = next) => {
  fireEvent.change(screen.getByLabelText('Current password'), { target: { value: current } })
  fireEvent.change(screen.getByLabelText('New password'), { target: { value: next } })
  fireEvent.change(screen.getByLabelText('Confirm new password'), { target: { value: confirm } })
  fireEvent.click(screen.getByRole('button', { name: 'Change password' }))
}

test('the rules are checked before anything is sent', () => {
  const fetchMock = stub(() => new Response(null, { status: 204 }))
  open()
  fill('old password here', 'short')
  expect(screen.getByRole('alert')).toHaveTextContent('At least 12 characters')
  fill('old password here', 'a long enough new one', 'a different one entirely')
  expect(screen.getByRole('alert')).toHaveTextContent('do not match')
  fill('same password twelve', 'same password twelve')
  expect(screen.getByRole('alert')).toHaveTextContent('not using now')
  expect(fetchMock).not.toHaveBeenCalled()
})

test('a changed password is posted once and reported', async () => {
  const fetchMock = stub(() => new Response(null, { status: 204 }))
  const { onChanged } = open()
  fill('old password here', 'a long enough new one')
  await waitFor(() => expect(onChanged).toHaveBeenCalledWith(expect.stringContaining('Password changed')))
  expect(fetchMock).toHaveBeenCalledTimes(1)
  const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit]
  expect(url).toBe('/api/v1/auth/password')
  expect(init.method).toBe('POST')
  expect(JSON.parse(String(init.body))).toEqual({ current_password: 'old password here', new_password: 'a long enough new one' })
})

test('a wrong current password shows beside that field and keeps the drawer open', async () => {
  stub(() => refusal(401, 'invalid_credentials'))
  const { onChanged } = open()
  fill('wrong', 'a long enough new one')
  const error = await screen.findByText('That is not your current password.')
  expect(screen.getByLabelText('Current password').getAttribute('aria-describedby')).toContain(error.id)
  expect(onChanged).not.toHaveBeenCalled()
})

test('being rate limited says how long to wait', async () => {
  stub(() => refusal(429, 'too_many_attempts', { 'Retry-After': '30' }))
  open()
  fill('wrong', 'a long enough new one')
  expect(await screen.findByRole('alert')).toHaveTextContent('30 seconds')
})
