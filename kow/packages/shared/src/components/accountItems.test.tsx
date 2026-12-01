import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, renderHook } from '@testing-library/react'

const auth = vi.hoisted(() => ({ signOut: vi.fn() }))
vi.mock('../api/auth', () => ({ useAuth: () => auth }))

import { useSignOut } from './accountItems'

afterEach(() => { cleanup(); auth.signOut.mockReset() })

test('sign out reads "Signing out…" and ignores a second press until moss answers', async () => {
  let finish!: () => void
  auth.signOut.mockReturnValue(new Promise<void>((resolve) => { finish = resolve }))
  const { result } = renderHook(() => useSignOut())
  expect(result.current).toMatchObject({ busy: false, label: 'Sign out' })
  act(() => result.current.signOut())
  expect(result.current).toMatchObject({ busy: true, label: 'Signing out…' })
  act(() => result.current.signOut())
  expect(auth.signOut).toHaveBeenCalledOnce()
  await act(async () => { finish() })
  expect(result.current.busy).toBe(false)
})
