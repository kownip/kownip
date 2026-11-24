/* Passkeys and one-time login codes (`/api/v1/auth/passkey*`, `/api/v1/me/passkeys`, `/api/v1/auth/login-code`). */
import { useQuery } from '@tanstack/react-query'
import { describeError } from './errors'
import { ApiError, request } from './request'
import type { components } from './schema'
import { createCredential, getCredential, isCancel, type OptionsJson } from './webauthn'
import type { AuthUser } from './auth'

export type Passkey = components['schemas']['Passkey']
export type PasskeyCeremony = components['schemas']['PasskeyCeremony']
type LoginResponse = components['schemas']['LoginResponse']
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
  return useQuery({ queryKey: ['server-info'], queryFn: () => request<ServerInfo>('/api/v1/server'), staleTime: 300_000 })
}

const post = <T,>(path: string, body?: unknown) => request<T>(path, { method: 'POST', body })

export const startPasskeySignIn = () => post<PasskeyCeremony>('/api/v1/auth/passkey/start')
export const finishPasskeySignIn = (ceremony_id: string, credential: unknown) =>
  post<LoginResponse>('/api/v1/auth/passkey/finish', { ceremony_id, credential })
export const redeemLoginCode = (code: string) => post<LoginResponse>('/api/v1/auth/login-code', { code })

export const listMyPasskeys = () => request<{ items: Passkey[]; has_password: boolean }>('/api/v1/me/passkeys')
export const renamePasskey = (id: string, name: string) =>
  request<Passkey>(`/api/v1/me/passkeys/${encodeURIComponent(id)}`, { method: 'PATCH', body: { name } })
export const deletePasskey = (id: string) => request<void>(`/api/v1/me/passkeys/${encodeURIComponent(id)}`, { method: 'DELETE' })
export const removeMyPassword = () => request<void>('/api/v1/auth/password', { method: 'DELETE' })

/** The name a passkey gets when the person gives none. */
export const defaultPasskeyName = () => `Passkey ${new Date().toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' })}`

/** Runs a whole sign-in with a passkey. Null when the person closed the prompt. `conditional` and `signal` are for
    the autofill ceremony. */
export async function signInWithPasskey(
  options: { conditional?: boolean; signal?: AbortSignal } = {},
): Promise<AuthUser | null> {
  const ceremony = await startPasskeySignIn()
  if (options.signal?.aborted) return null
  const result = await getCredential(ceremony.options as OptionsJson, options)
  if (result.status === 'cancelled' || options.signal?.aborted) return null
  return (await finishPasskeySignIn(ceremony.ceremony_id, result.credential)).user
}

/** Runs a whole registration. Null when the person closed the prompt. */
export async function registerPasskey(name: string): Promise<Passkey | null> {
  const ceremony = await post<PasskeyCeremony>('/api/v1/auth/passkeys/register/start')
  const result = await createCredential(ceremony.options as OptionsJson)
  if (result.status === 'cancelled') return null
  return post<Passkey>('/api/v1/auth/passkeys/register/finish', { ceremony_id: ceremony.ceremony_id, name: name.trim() || defaultPasskeyName(), credential: result.credential })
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
