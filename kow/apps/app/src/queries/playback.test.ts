import { expect, test, vi } from 'vitest'
import { reportPlayback, stopPlayback } from './playback'

const stubFetch = () => {
  const fetch = vi.fn(async () => new Response(null, { status: 204 }))
  vi.stubGlobal('fetch', fetch)
  return fetch as unknown as ReturnType<typeof vi.fn<(url: string, init: RequestInit) => Promise<Response>>>
}

test('the stop is a DELETE of the session that survives the page closing (keepalive)', async () => {
  const fetch = stubFetch()
  try {
    await stopPlayback('s1')
    const [url, init] = fetch.mock.calls[0]!
    expect(String(url)).toMatch(/\/api\/v1\/playback\/sessions\/s1$/)
    expect(init).toMatchObject({ method: 'DELETE', keepalive: true })
  } finally { vi.unstubAllGlobals() }
})

test('the report is a POST of the body to the session', async () => {
  const fetch = stubFetch()
  try {
    await reportPlayback('s1', { first_frame: false, error: { code: 'x', message: 'y' } })
    const [url, init] = fetch.mock.calls[0]!
    expect(String(url)).toMatch(/\/api\/v1\/playback\/sessions\/s1\/report$/)
    expect(init.method).toBe('POST')
    expect(JSON.parse(init.body as string)).toEqual({ first_frame: false, error: { code: 'x', message: 'y' } })
  } finally { vi.unstubAllGlobals() }
})
