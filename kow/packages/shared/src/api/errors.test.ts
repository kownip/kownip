import { afterEach, expect, test, vi } from 'vitest'
import { ApiError, NetworkError, recentFailures, requestInfo, requestWithStatus } from './request'
import { copyText, describeError, tooManyAttemptsText, waitText } from './errors'
import { readEventStream } from './sse'

afterEach(() => vi.unstubAllGlobals())

function respond(status: number, body: unknown, headers: Record<string, string> = {}) {
  const text = typeof body === 'string' ? body : JSON.stringify(body)
  vi.stubGlobal('fetch', vi.fn(async () => new Response(text, { status, headers })))
}

test('a failed fetch and a proxy 502 without a moss body are network errors', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => { throw new TypeError('Failed to fetch') }))
  expect(await requestWithStatus('/api/v1/x').catch((e: unknown) => e)).toBeInstanceOf(NetworkError)
  respond(502, '<html>Bad Gateway</html>')
  const proxy = (await requestWithStatus('/api/v1/x').catch((e: unknown) => e)) as NetworkError
  expect(proxy).toBeInstanceOf(NetworkError)
  expect(proxy.status).toBe(502)
  expect(describeError(proxy, "Couldn't load").kind).toBe('network')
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
  expect(waitText(1)).toBe('1 second')
  expect(waitText(0.4)).toBe('1 second')
  expect(waitText(30)).toBe('30 seconds')
  expect(waitText(90)).toBe('2 minutes')
  expect(waitText(60)).toBe('60 seconds')
  expect(waitText(3600)).toBe('60 minutes')
  expect(requestInfo('post', '/a?x=1&y=2')).toEqual({ method: 'POST', path: '/a', queryKeys: ['x', 'y'] })
})

test('a request carries a timeout signal; timeoutMs 0 sends none', async () => {
  const fetchMock = vi.fn<typeof fetch>(async () => new Response('{}', { status: 200 }))
  vi.stubGlobal('fetch', fetchMock)
  await requestWithStatus('/api/v1/x')
  expect(fetchMock.mock.calls[0]?.[1]?.signal).toBeInstanceOf(AbortSignal)
  await requestWithStatus('/api/v1/x', { timeoutMs: 0 })
  expect(fetchMock.mock.calls[1]?.[1]?.signal).toBeUndefined()
})

test('no answer in time is a NetworkError that says so', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => { throw new DOMException('signal timed out', 'TimeoutError') }))
  const err = (await requestWithStatus('/api/v1/slow').catch((e: unknown) => e)) as NetworkError
  expect(err).toBeInstanceOf(NetworkError)
  expect(err.timedOut).toBe(true)
  expect(describeError(err, "Couldn't load").message).toBe('The server did not answer in time. Try again.')
  expect(recentFailures().at(-1)?.code).toBe('timeout')
})

test('a body that stalls past the timeout is a timed-out NetworkError', async () => {
  const res = new Response('{}', { status: 200 })
  vi.spyOn(res, 'text').mockRejectedValue(new DOMException('signal timed out', 'TimeoutError'))
  vi.stubGlobal('fetch', vi.fn(async () => res))
  const err = (await requestWithStatus('/api/v1/slow-body').catch((e: unknown) => e)) as NetworkError
  expect(err).toBeInstanceOf(NetworkError)
  expect(err.timedOut).toBe(true)
})

test('an abort by the caller stays an abort', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => { throw new DOMException('aborted', 'AbortError') }))
  const err = await requestWithStatus('/api/v1/x').catch((e: unknown) => e)
  expect(err).toBeInstanceOf(DOMException)
  expect((err as DOMException).name).toBe('AbortError')
})

test('tooManyAttemptsText reads Retry-After, or says shortly without it', () => {
  expect(tooManyAttemptsText(1)).toBe('Too many attempts. Try again in 1 second.')
  expect(tooManyAttemptsText(30)).toBe('Too many attempts. Try again in 30 seconds.')
  expect(tooManyAttemptsText(900)).toBe('Too many attempts. Try again in 15 minutes.')
  expect(tooManyAttemptsText()).toBe('Too many attempts. Try again shortly.')
})

test('without the clipboard of a secure page the text is copied inside the open dialog, and the focus comes back', async () => {
  document.body.innerHTML = '<dialog open><button>Copy</button></dialog>'
  const button = document.querySelector('button')!
  button.focus()
  // outside the dialog it would be inert, and the browser would copy nothing
  const copy = vi.fn(() => document.querySelector<HTMLTextAreaElement>('dialog textarea')?.value === 'the text')
  Object.defineProperty(document, 'execCommand', { configurable: true, value: copy })
  expect(await copyText('the text')).toBe(true)
  expect(button).toHaveFocus()
  expect(document.querySelector('textarea')).toBeNull()
  Reflect.deleteProperty(document, 'execCommand')
  document.body.innerHTML = ''
})
