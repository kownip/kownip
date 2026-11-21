import { afterEach, expect, test, vi } from 'vitest'
import { ApiError, NetworkError, recentFailures, request, requestInfo } from './request'
import { describeError, waitText } from './errors'
import { readEventStream } from './sse'

afterEach(() => vi.unstubAllGlobals())

function respond(status: number, body: unknown, headers: Record<string, string> = {}) {
  const text = typeof body === 'string' ? body : JSON.stringify(body)
  vi.stubGlobal('fetch', vi.fn(async () => new Response(text, { status, headers })))
}

test('an error body gives code, details and the request id from the body', async () => {
  respond(404, { error: { code: 'not_found', message: 'movie not found', details: { resource: 'movie', id: '7' }, request_id: 'abc123' } }, { 'X-Request-Id': 'header-id' })
  const err = await request('/api/v1/movies/7?fields=a&fields=b&q=secret').catch((e: unknown) => e)
  expect(err).toBeInstanceOf(ApiError)
  const api = err as ApiError
  expect(api.code).toBe('not_found')
  expect(api.requestId).toBe('abc123')
  expect(api.details).toEqual({ resource: 'movie', id: '7' })
  expect(api.request).toEqual({ method: 'GET', path: '/api/v1/movies/7', queryKeys: ['fields', 'q'] })
  const last = recentFailures().at(-1)
  expect(last?.requestId).toBe('abc123')
  expect(JSON.stringify(last)).not.toContain('secret')
})

test('a body without request_id falls back to the header', async () => {
  respond(404, 'not found', { 'X-Request-Id': 'header-id' })
  const err = (await request('/api/v1/nope').catch((e: unknown) => e)) as ApiError
  expect(err.code).toBe('unknown')
  expect(err.requestId).toBe('header-id')
})

test('a failed fetch and a proxy 502 without a moss body are network errors', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => { throw new TypeError('Failed to fetch') }))
  expect(await request('/api/v1/x').catch((e: unknown) => e)).toBeInstanceOf(NetworkError)
  respond(502, '<html>Bad Gateway</html>')
  const proxy = (await request('/api/v1/x').catch((e: unknown) => e)) as NetworkError
  expect(proxy).toBeInstanceOf(NetworkError)
  expect(proxy.status).toBe(502)
  expect(describeError(proxy, "Couldn't load").kind).toBe('network')
})

test('a moss 503 with an error body stays an api error', async () => {
  respond(503, { error: { code: 'unhealthy', message: 'database unreachable', request_id: 'r1' } })
  const err = (await request('/api/v1/x').catch((e: unknown) => e)) as ApiError
  expect(err).toBeInstanceOf(ApiError)
  expect(describeError(err, 'x').message).toContain('cannot reach its database')
})

test('the event stream builds the same errors', async () => {
  respond(403, { error: { code: 'forbidden', message: 'admin only', request_id: 'sse-1' } })
  const err = (await readEventStream('/api/v1/admin/queue/logs/stream', { signal: new AbortController().signal, onEvent: () => {} }).catch((e: unknown) => e)) as ApiError
  expect(err).toBeInstanceOf(ApiError)
  expect(err.requestId).toBe('sse-1')
})

test('describeError covers api, retry, network and unknown', () => {
  const limited = new ApiError(429, 'rate_limited', 'too many issues sent', undefined, 120, { requestId: 'r' })
  const d = describeError(limited, "Couldn't send")
  expect(d).toMatchObject({ title: "Couldn't send", kind: 'api', code: 'rate_limited', requestId: 'r', retryAfter: 120 })
  expect(d.message).toContain('Wait 2 minutes')
  expect(describeError(new ApiError(500, 'internal', 'internal error'), 'x').message).toContain('send the error to the admin')
  expect(describeError(new Error('boom'), 'x')).toMatchObject({ kind: 'unknown', message: 'boom' })
  expect(describeError('?', 'x').message).toBe('Something went wrong.')
})

test('waitText and requestInfo', () => {
  expect(waitText(30)).toBe('30 seconds')
  expect(waitText(60)).toBe('60 seconds')
  expect(waitText(3600)).toBe('60 minutes')
  expect(requestInfo('post', '/a?x=1&y=2')).toEqual({ method: 'POST', path: '/a', queryKeys: ['x', 'y'] })
})
