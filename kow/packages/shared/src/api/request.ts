import { getConfig } from '../config'
import type { components } from './schema'

/** Non-2xx moss response. Branch on `code`, never on `message` (API.md). */
export class ApiError extends Error {
  readonly status: number
  readonly code: string
  readonly details: unknown
  /** Seconds to wait, from the `Retry-After` header (a 429 carries it). */
  readonly retryAfter?: number
  constructor(status: number, code: string, message: string, details?: unknown, retryAfter?: number) {
    super(message)
    this.name = 'ApiError'
    this.status = status
    this.code = code
    this.details = details
    this.retryAfter = retryAfter
  }
}

/* Called when any request is answered `unauthenticated`: the session is gone or was never there. The auth
   provider registers it so the app drops back to the login page; `login` itself answers `invalid_credentials`. */
let onUnauthenticated: (() => void) | undefined
export function setUnauthenticatedHandler(handler: (() => void) | undefined) {
  onUnauthenticated = handler
}

export async function request<T>(
  path: string,
  init?: { method?: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE'; body?: unknown; priority?: RequestPriority },
): Promise<T> {
  const body = init?.body
  const res = await fetch(`${getConfig().apiBase}${path}`, {
    method: init?.method,
    priority: init?.priority,
    headers: {
      Accept: 'application/json',
      ...(body === undefined ? {} : { 'Content-Type': 'application/json' }),
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  })
  const text = await res.text()
  let payload: unknown
  try {
    payload = text ? JSON.parse(text) : undefined
  } catch {
    payload = undefined
  }
  if (!res.ok) {
    const err = (payload as components['schemas']['Error'] | undefined)?.error
    const code = err?.code ?? 'unknown'
    if (res.status === 401 && code === 'unauthenticated') onUnauthenticated?.()
    const wait = Number(res.headers.get('Retry-After'))
    throw new ApiError(
      res.status,
      code,
      err?.message ?? res.statusText,
      err?.details,
      Number.isFinite(wait) && wait > 0 ? wait : undefined,
    )
  }
  return payload as T
}
