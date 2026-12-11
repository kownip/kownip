import { afterEach, expect, test, vi } from 'vitest'
import { ApiError } from './request'
import { readEventStream, SseParser, type SseEvent } from './sse'

afterEach(() => vi.unstubAllGlobals())

test('parses events, ids, multi-line data and ignores comments', () => {
  const p = new SseParser()
  const out = p.push(': keepalive\n\nevent: log\nid: 7\ndata: {"a":1}\n\nevent: end\ndata: {"state":"completed"}\n\n')
  expect(out).toEqual([
    { event: 'log', data: '{"a":1}', id: '7' },
    { event: 'end', data: '{"state":"completed"}', id: '7' },
  ])
  expect(p.push('data: a\ndata: b\n\n')[0]?.data).toBe('a\nb')
  expect(p.push('data: x\n\n')[0]?.event).toBe('message')
})

test('handles chunks split anywhere and CRLF', () => {
  const p = new SseParser()
  const all = 'event: log\r\ndata: one\r\n\r\nevent: log\r\ndata: two\r\n\r\n'
  const got: SseEvent[] = []
  for (const ch of all) got.push(...p.push(ch))
  expect(got.map((e) => e.data)).toEqual(['one', 'two'])
})

function streamOf(chunks: string[]) {
  const enc = new TextEncoder()
  return new Response(new ReadableStream({
    start(c) { chunks.forEach((x) => c.enqueue(enc.encode(x))); c.close() },
  }), { status: 200, headers: { 'Content-Type': 'text/event-stream' } })
}

test('readEventStream sends Accept and Last-Event-ID and delivers events', async () => {
  const fetchMock = vi.fn(async () => streamOf(['event: log\nid: 3\nda', 'ta: hi\n\n']))
  vi.stubGlobal('fetch', fetchMock)
  const events: SseEvent[] = []
  const onOpen = vi.fn()
  await readEventStream('/api/v1/jobs/j1/logs', { signal: new AbortController().signal, lastEventId: '2', onOpen, onEvent: (e) => events.push(e) })
  const init = (fetchMock.mock.calls[0] as unknown as [string, RequestInit])[1]
  expect(init.headers).toMatchObject({ Accept: 'text/event-stream', 'Last-Event-ID': '2' })
  expect(onOpen).toHaveBeenCalled()
  expect(events).toEqual([{ event: 'log', data: 'hi', id: '3' }])
})

test('a refusal is an ApiError with moss code', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({ error: { code: 'not_found', message: 'no' } }), { status: 404 })))
  await expect(readEventStream('/x', { signal: new AbortController().signal, onEvent: () => {} }))
    .rejects.toMatchObject({ status: 404, code: 'not_found' })
  await expect(readEventStream('/x', { signal: new AbortController().signal, onEvent: () => {} })).rejects.toBeInstanceOf(ApiError)
})
