/* Sign-in (`login`, `logout`, `getMe` in moss 0.25). The web UI uses the `moss_session` cookie moss sets, so the
   token in the login response is ignored and nothing is kept in JS storage. AUTH.md has the contract for nip. */
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { api, type ApiBody } from './client'
import { setUnauthenticatedHandler } from './request'
import { forgetRecentSearches } from './search'
import type { components } from './schema'

export type AuthUser = components['schemas']['User']

const sessionEndHandlers = new Set<() => void>()

/** Runs `fn` whenever a session ends (sign-out, or moss answering 401 to a session that was live): the place for a screen
    to remove the saved data of the person who left. Returns a function that stops it. */
export function onSessionEnd(fn: () => void): () => void {
  sessionEndHandlers.add(fn)
  return () => { sessionEndHandlers.delete(fn) }
}

export const getMe = () => api.get('/api/v1/auth/me')
export const login = (username: string, password: string) => api.post('/api/v1/auth/login', { body: { username, password } })
export const getSetup = () => api.get('/api/v1/auth/setup')
export type SetupBody = ApiBody<'post', '/api/v1/auth/setup'>
export const setup = (body: SetupBody) => api.post('/api/v1/auth/setup', { body })
/** Needs the current password; the server ends every other session and keeps this one. */
export const changePassword = (current_password: string, new_password: string) =>
  api.post('/api/v1/auth/password', { body: { current_password, new_password } })
export const logout = () => api.post('/api/v1/auth/logout')

export type AuthState =
  | { status: 'loading' }
  | { status: 'signedOut' }
  | { status: 'signedIn'; user: AuthUser }

export interface Auth {
  state: AuthState
  /** Resolves when signed in; rejects with the `ApiError` (`invalid_credentials`, `too_many_attempts`). */
  signIn: (username: string, password: string) => Promise<AuthUser>
  /** First run only: creates the first administrator and signs them in. */
  createAdmin: (body: SetupBody) => Promise<AuthUser>
  signOut: () => Promise<void>
  /** Records a sign-in that another call finished (a passkey, a login code). The session cookie is already set. */
  completeSignIn: (user: AuthUser) => void
  /** Forgets the signed-in user here without calling moss: for when the server already ended the session. */
  clearSession: () => void
}

/* Outside a provider (a component test) nobody is signed in and nothing can be done. */
const AuthContext = createContext<Auth>({
  state: { status: 'signedOut' },
  signIn: () => Promise.reject(new Error('useAuth needs an AuthProvider')),
  createAdmin: () => Promise.reject(new Error('useAuth needs an AuthProvider')),
  signOut: () => Promise.resolve(),
  completeSignIn: () => {},
  clearSession: () => {},
})

export function AuthProvider({ children }: { children: ReactNode }) {
  const queries = useQueryClient()
  const [state, setState] = useState<AuthState>({ status: 'loading' })

  /* Whatever was cached belongs to the previous session. */
  const drop = useCallback(() => {
    queries.clear()
    forgetRecentSearches() // what the person searched for is theirs, and the key is the same for every user of the browser
    sessionEndHandlers.forEach((fn) => fn())
    setState({ status: 'signedOut' })
  }, [queries])

  // Whether a session was live. Only then does an `unauthenticated` answer mean one ended. On a fresh load the
  // `getMe` probe itself answers `unauthenticated`; clearing the cache then threw away the login page's public
  // queries (server info, setup), so the form went blank, refetched and drew again, and the art started late.
  const wasSignedIn = useRef(false)
  useEffect(() => { wasSignedIn.current = state.status === 'signedIn' }, [state.status])

  useEffect(() => {
    let live = true
    getMe().then(
      (user) => { if (live) setState({ status: 'signedIn', user }) },
      () => { if (live) setState({ status: 'signedOut' }) },
    )
    setUnauthenticatedHandler(() => {
      if (wasSignedIn.current) drop()
      else setState({ status: 'signedOut' })
    })
    return () => {
      live = false
      setUnauthenticatedHandler(undefined)
    }
  }, [drop])

  const signIn = useCallback(async (username: string, password: string) => {
    const { user } = await login(username, password)
    setState({ status: 'signedIn', user })
    return user
  }, [])

  const completeSignIn = useCallback((user: AuthUser) => setState({ status: 'signedIn', user }), [])

  const createAdmin = useCallback(async (body: SetupBody) => {
    const { user } = await setup(body)
    setState({ status: 'signedIn', user })
    return user
  }, [])

  const signOut = useCallback(async () => {
    try {
      await logout()
    } finally {
      // The cookie is cleared server-side; even if the call failed the person asked to leave.
      drop()
    }
  }, [drop])

  const value = useMemo(() => ({ state, signIn, createAdmin, signOut, completeSignIn, clearSession: drop }), [state, signIn, createAdmin, signOut, completeSignIn, drop])
  return <AuthContext.Provider value={value}>{children}</AuthContext.Provider>
}

export const useAuth = () => useContext(AuthContext)

/** Whether the server has no accounts yet. Settles false on any error, so a broken check never traps the login page. */
export function useNeedsSetup(): { loading: boolean; needsSetup: boolean } {
  // No retry, even when the server does not answer: the sign-in form waits for this query.
  const query = useQuery({ queryKey: ['auth', 'setup'], queryFn: getSetup, retry: false, staleTime: 0, gcTime: 0 })
  return { loading: query.isPending, needsSetup: query.data?.needs_setup === true }
}
