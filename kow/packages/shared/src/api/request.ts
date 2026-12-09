import { getConfig } from '../config'
import type { components } from './schema'

/** Every `error.code` moss can send, from the spec. */
export type ErrorCode = components['schemas']['ErrorCode']

/** Where a failed request went, for the error report. Never holds a body or query values. */
export interface RequestInfo {
  method: string
  /** The path without the query string. */
  path: string
  /** The query parameter names only. */
  queryKeys: string[]
}

/** Non-2xx moss response. Branch on `code`, never on `message` (API.md). */
export class ApiError extends Error {
  readonly status: number
  readonly code: string
  readonly details: unknown
  /** Seconds to wait, from the `Retry-After` header (a 429 carries it). */
  readonly retryAfter?: number
  /** The id moss gave the request (`error.request_id`, else the `X-Request-Id` header). */
  readonly requestId?: string
  /** When the response came. */
  readonly at: Date
  /** The request that failed. */
  readonly request?: RequestInfo
  constructor(
    status: number,
    code: string,
    message: string,
    details?: unknown,
    retryAfter?: number,
    extra?: { requestId?: string; request?: RequestInfo; at?: Date },
  ) {
    super(message)
    this.name = 'ApiError'
    this.status = status
    this.code = code
    this.details = details
    this.retryAfter = retryAfter
    this.requestId = extra?.requestId
    this.request = extra?.request
    this.at = extra?.at ?? new Date()
  }
}

/** The server did not answer: the fetch failed, the request timed out, or a proxy answered 502, 503 or 504 without
    a moss error body. */
export class NetworkError extends Error {
  /** The proxy's status, when one answered. */
  readonly status?: number
  readonly at: Date
  readonly request?: RequestInfo
  /** True when no answer came before the timeout. */
  readonly timedOut: boolean
  constructor(message: string, status?: number, request?: RequestInfo, timedOut = false) {
    super(message)
    this.name = 'NetworkError'
    this.status = status
    this.request = request
    this.timedOut = timedOut
    this.at = new Date()
  }
}

/** How long `request` waits for an answer when the call gives no `timeoutMs`. Playback start can probe a file for
    up to 30 seconds. */
export const REQUEST_TIMEOUT_MS = 60_000

/** The request info for `path`: the query values are left out. */
export function requestInfo(method: string | undefined, path: string): RequestInfo {
  const [bare, query = ''] = path.split('?', 2)
  const keys = query ? [...new URLSearchParams(query).keys()] : []
  return { method: (method ?? 'GET').toUpperCase(), path: bare ?? path, queryKeys: [...new Set(keys)] }
}

/** One failed request, kept in memory for the error report. */
export interface FailedRequest extends RequestInfo {
  status?: number
  code: string
  requestId?: string
  at: Date
}

const RECENT_MAX = 20
const recent: FailedRequest[] = []

/** The last failed requests, oldest first. Nothing leaves the browser from here. */
export function recentFailures(): readonly FailedRequest[] {
  return recent
}

function remember(err: ApiError | NetworkError) {
  if (!err.request) return
  recent.push({
    ...err.request,
    status: err.status,
    code: err instanceof ApiError ? err.code : err.timedOut ? 'timeout' : 'network',
    requestId: err instanceof ApiError ? err.requestId : undefined,
    at: err.at,
  })
  if (recent.length > RECENT_MAX) recent.splice(0, recent.length - RECENT_MAX)
}

/** Builds the error for a non-2xx response from its parsed body. Shared by `request` and the event stream. */
export function errorFromResponse(res: Response, payload: unknown, request: RequestInfo): ApiError | NetworkError {
  const err = (payload as components['schemas']['Error'] | undefined)?.error
  const requestId = err?.request_id ?? res.headers.get('X-Request-Id') ?? undefined
  if (!err && [502, 503, 504].includes(res.status)) {
    const failure = new NetworkError("Can't reach the server.", res.status, request)
    remember(failure)
    return failure
  }
  const wait = Number(res.headers.get('Retry-After'))
  const failure = new ApiError(
    res.status,
    err?.code ?? 'unknown',
    err?.message ?? res.statusText,
    err?.details,
    Number.isFinite(wait) && wait > 0 ? wait : undefined,
    { requestId, request },
  )
  remember(failure)
  return failure
}

/** Turns a failed fetch or body read into a `NetworkError` and records it. An abort by the caller stays an abort. */
function networkFailure(e: unknown, request: RequestInfo): unknown {
  if (e instanceof DOMException && e.name === 'AbortError') return e
  const timedOut = e instanceof DOMException && e.name === 'TimeoutError'
  const failure = timedOut
    ? new NetworkError('The server did not answer in time.', undefined, request, true)
    : new NetworkError("Can't reach the server.", undefined, request)
  remember(failure)
  return failure
}

/** Runs `fetch`, turning a failure to connect or a timeout into a `NetworkError`. An abort stays an abort. */
export async function fetchOrNetworkError(url: string, init: RequestInit, request: RequestInfo): Promise<Response> {
  try {
    return await fetch(url, init)
  } catch (e) {
    throw networkFailure(e, request)
  }
}

/* Called when any request is answered `unauthenticated`: the session is gone or was never there. The auth
   provider registers it so the app drops back to the login page; `login` itself answers `invalid_credentials`. */
let onUnauthenticated: (() => void) | undefined
export function setUnauthenticatedHandler(handler: (() => void) | undefined) {
  onUnauthenticated = handler
}

export interface MossRequestInit {
  method?: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE'
  body?: unknown
  priority?: RequestPriority
  /** The browser finishes the request after the page is gone. */
  keepalive?: boolean
  timeoutMs?: number
}

/** Sends one JSON request to moss. It gives up after `timeoutMs` (default `REQUEST_TIMEOUT_MS`; 0 waits forever)
    with a `NetworkError` whose `timedOut` is true. */
export async function request<T>(path: string, init?: MossRequestInit): Promise<T> {
  return (await requestWithStatus<T>(path, init)).data
}

/** As `request`, and also gives the HTTP status of a successful answer (for an endpoint where 200 and 201 differ). */
export async function requestWithStatus<T>(path: string, init?: MossRequestInit): Promise<{ status: number; data: T }> {
  const body = init?.body
  const info = requestInfo(init?.method, path)
  const timeoutMs = init?.timeoutMs ?? REQUEST_TIMEOUT_MS
  const res = await fetchOrNetworkError(`${getConfig().apiBase}${path}`, {
    method: init?.method,
    priority: init?.priority,
    keepalive: init?.keepalive,
    signal: timeoutMs > 0 ? AbortSignal.timeout(timeoutMs) : undefined,
    headers: {
      Accept: 'application/json',
      ...(body === undefined ? {} : { 'Content-Type': 'application/json' }),
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  }, info)
  // The timeout also covers the body: a stalled body fails like a stalled answer.
  let text: string
  try {
    text = await res.text()
  } catch (e) {
    throw networkFailure(e, info)
  }
  let payload: unknown
  try {
    payload = text ? JSON.parse(text) : undefined
  } catch {
    payload = undefined
  }
  if (!res.ok) {
    const failure = errorFromResponse(res, payload, info)
    if (failure instanceof ApiError && res.status === 401 && failure.code === 'unauthenticated') onUnauthenticated?.()
    throw failure
  }
  return { status: res.status, data: payload as T }
}
