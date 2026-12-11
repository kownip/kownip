/* Passkeys and one-time login codes (`/api/v1/auth/passkey*`, `/api/v1/me/passkeys`, `/api/v1/auth/login-code`). */
import { useQuery } from '@tanstack/react-query'
import { describeError } from './errors'
import { api } from './client'
import { ApiError } from './request'
import type { components } from './schema'
import { createCredential, getCredential, isCancel, type CredentialJson, type OptionsJson } from './webauthn'
import type { AuthUser } from './auth'
import { serverInfoQuery } from './queries/serverInfo'

export type Passkey = components['schemas']['Passkey']
export type ServerInfo = components['schemas']['ServerInfo']

/** The sign-in methods the server offers. Undefined while moss has not answered. A reply with no `signin` (an older
    moss) means password only. */
const methodsOf = (info: ServerInfo | undefined) => (info ? (info.signin?.methods ?? ['password']) : undefined)

/** Whether this server offers passkeys now. Undefined while moss has not answered. */
export const passkeysOn = (info: ServerInfo | undefined) => methodsOf(info)?.includes('passkey')

/** Whether this server takes passwords now. Undefined while moss has not answered. */
export const passwordsOn = (info: ServerInfo | undefined) => methodsOf(info)?.includes('password')

/** What the server says it offers. The answer is shared and cached. */
export function useServerInfo() {
  return useQuery(serverInfoQuery())
}

/** Whether the server finds and downloads new media. Its routes answer 404 when it does not. False while moss has not answered. */
export const useAcquisition = (): boolean => useServerInfo().data?.acquisition ?? false

/** How the signed-in person can confirm it is them, for `ConfirmItsYou`. Null until it is known. moss is asked only
    while `enabled`. When the server offers no passkeys, or does not answer, the answer is the password: moss then says
    if it refuses one. */
export function useConfirmMethods(enabled: boolean): { hasPassword: boolean; hasPasskey: boolean } | null {
  const info = useServerInfo()
  const on = passkeysOn(info.data) === true
  const mine = useQuery({ queryKey: ['me', 'passkeys'], queryFn: listMyPasskeys, enabled: enabled && on, staleTime: 0 })
  if (info.isPending) return null
  if (!on || mine.isError) return { hasPassword: true, hasPasskey: false }
  if (!mine.data) return null
  return { hasPassword: mine.data.has_password, hasPasskey: mine.data.items.length > 0 }
}

export const startPasskeySignIn = () => api.post('/api/v1/auth/passkey/start')
export const finishPasskeySignIn = (ceremony_id: string, credential: CredentialJson) =>
  api.post('/api/v1/auth/passkey/finish', { body: { ceremony_id, credential } })
export const redeemLoginCode = (code: string) => api.post('/api/v1/auth/login-code', { body: { code } })

export const listMyPasskeys = () => api.get('/api/v1/me/passkeys')
export const renamePasskey = (id: string, name: string) => api.patch('/api/v1/me/passkeys/{id}', { path: { id }, body: { name } })
export const deletePasskey = (id: string) => api.delete('/api/v1/me/passkeys/{id}', { path: { id } })
export const removeMyPassword = () => api.delete('/api/v1/auth/password')

/** The name a passkey gets when the person gives none. */
export const defaultPasskeyName = () => `Passkey ${new Date().toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' })}`

/** Runs a whole sign-in with a passkey. Null when the person closed the prompt. `conditional` and `signal` are for
    the autofill ceremony. */
export async function signInWithPasskey(
  options: { conditional?: boolean; signal?: AbortSignal } = {},
): Promise<AuthUser | null> {
  const answer = await passkeyAssertion(options)
  if (!answer) return null
  return (await finishPasskeySignIn(answer.ceremony_id, answer.credential)).user
}

/** Starts a passkey sign-in ceremony and gets the authenticator's answer. Null when the person closed the prompt. */
async function passkeyAssertion(
  options: { conditional?: boolean; signal?: AbortSignal } = {},
): Promise<{ ceremony_id: string; credential: CredentialJson } | null> {
  const ceremony = await startPasskeySignIn()
  if (options.signal?.aborted) return null
  const result = await getCredential(ceremony.options as OptionsJson, options)
  if (result.status === 'cancelled' || options.signal?.aborted) return null
  return { ceremony_id: ceremony.ceremony_id, credential: result.credential }
}

/** True when moss refused because the session's last sign-in is too old (`recent_sign_in_required`). */
export const needsRecentSignIn = (err: unknown) => err instanceof ApiError && err.code === 'recent_sign_in_required'

/** Confirms who the signed-in person is with their password. The session stays; it counts as freshly signed in. */
export const reauthenticateWithPassword = (password: string) => api.post('/api/v1/auth/reauthenticate', { body: { password } })

/** Confirms who the signed-in person is with one of their passkeys. False when the person closed the prompt. */
export async function reauthenticateWithPasskey(): Promise<boolean> {
  const answer = await passkeyAssertion()
  if (!answer) return false
  await api.post('/api/v1/auth/reauthenticate', { body: answer })
  return true
}

/** One line for a failed confirmation. `method` is what the person used. */
export function reauthenticateError(err: unknown, method: 'password' | 'passkey'): string {
  if (err instanceof ApiError) {
    if (err.code === 'invalid_credentials') return method === 'password' ? 'That password is not correct.' : 'That passkey did not work. Try again.'
    if (err.code === 'passkey_rejected') return 'That passkey did not work. Try again.'
    if (err.code === 'password_signin_off') return 'Password sign-in is off. Use a passkey.'
  }
  return describeError(err, '').message
}

/** Runs a whole registration. Null when the person closed the prompt. */
export async function registerPasskey(name: string): Promise<Passkey | null> {
  const ceremony = await api.post('/api/v1/auth/passkeys/register/start')
  const result = await createCredential(ceremony.options as OptionsJson)
  if (result.status === 'cancelled') return null
  return api.post('/api/v1/auth/passkeys/register/finish', {
    body: { ceremony_id: ceremony.ceremony_id, name: name.trim() || defaultPasskeyName(), credential: result.credential },
  })
}

/** One line for a failed passkey sign-in. `withPassword` is whether the page also takes a password. */
export function passkeySignInError(err: unknown, withPassword = true): string {
  if (err instanceof ApiError && (err.code === 'passkey_rejected' || err.code === 'invalid_credentials')) {
    return withPassword ? 'That passkey did not work. Try again or use your password.' : 'That passkey did not work. Try again.'
  }
  return `Could not sign in. ${describeError(err, '').message}`
}

/** One line for a failed registration, or null when the person only closed the prompt. */
export function passkeyRegisterError(err: unknown): string | null {
  if (isCancel(err)) return null
  if ((err instanceof ApiError && err.code === 'passkey_exists') || (err instanceof DOMException && err.name === 'InvalidStateError')) {
    return 'This device already has a passkey for your account.'
  }
  if (err instanceof ApiError && err.code === 'passkey_rejected') return 'That passkey was not accepted. Try again.'
  if (err instanceof ApiError && err.code === 'passkeys_unavailable') return 'This server does not offer passkeys.'
  return describeError(err, '').message
}
