import { afterEach, beforeEach, describe, expect, expectTypeOf, it, vi } from 'vitest'
import { api, apiUrl, apiWithStatus, on404, type ApiAnswer, type ApiBody } from './client'
import { ApiError } from './request'
import type { components } from './schema'

type S = components['schemas']

const fetchMock = vi.fn<(url: string, init?: RequestInit) => Promise<Response>>(async () => new Response('{}'))
beforeEach(() => { vi.stubGlobal('fetch', fetchMock) })
afterEach(() => { fetchMock.mockClear(); vi.unstubAllGlobals() })
const sent = () => {
  const [url, init] = fetchMock.mock.lastCall!
  return { url, method: init?.method, body: init?.body, priority: init?.priority, keepalive: init?.keepalive }
}

describe('the request', () => {
  it('encodes a path parameter', async () => {
    await api.get('/api/v1/movies/{id}', { path: { id: 'a/b c%d' } })
    expect(sent()).toMatchObject({ url: '/api/v1/movies/a%2Fb%20c%25d', method: 'GET', body: undefined })
  })

  it('fills every path parameter', () => {
    expect(apiUrl('/api/v1/admin/oidc/clients/{id}/preview/{user_id}', { path: { id: 'c/1', user_id: 'u 1' } })).toBe('/api/v1/admin/oidc/clients/c%2F1/preview/u%201')
  })

  it('encodes query values, repeats an array and leaves out undefined', () => {
    expect(apiUrl('/api/v1/search', { query: { q: 'a&b c', kind: ['movie', 'series'], library_id: undefined, limit: 5 } })).toBe('/api/v1/search?q=a%26b+c&kind=movie&kind=series&limit=5')
    expect(apiUrl('/api/v1/search', { query: { q: 'x', kind: [] } })).toBe('/api/v1/search?q=x')
    expect(apiUrl('/api/v1/titles', { query: { cursor: undefined } })).toBe('/api/v1/titles')
  })

  it('sends zero, false and an empty string', () => {
    expect(apiUrl('/api/v1/jobs/{id}/logs', { path: { id: 'j' }, query: { after: 0 } })).toBe('/api/v1/jobs/j/logs?after=0')
    expect(apiUrl('/api/v1/search', { query: { q: '' } })).toBe('/api/v1/search?q=')
  })

  it('sends the body as JSON and passes the transport options on', async () => {
    await api.put('/api/v1/items/{id}/progress', { path: { id: 'm1' }, body: { position_ms: 1, duration_ms: 2, watched: false }, keepalive: true, priority: 'low' })
    expect(sent()).toEqual({ url: '/api/v1/items/m1/progress', method: 'PUT', body: '{"position_ms":1,"duration_ms":2,"watched":false}', keepalive: true, priority: 'low' })
  })

  it('gives undefined for an answer without a body, and the status when asked', async () => {
    fetchMock.mockResolvedValueOnce(new Response(null, { status: 204 }))
    expect(await api.delete('/api/v1/items/{id}/progress', { path: { id: 'm1' } })).toBeUndefined()
    fetchMock.mockResolvedValueOnce(new Response('{"id":"r1"}', { status: 201 }))
    expect(await apiWithStatus('get', '/api/v1/auth/me')).toEqual({ status: 201, data: { id: 'r1' } })
  })
})

/* Checked by `npm run typecheck`, never run. */
export async function types() {
  expectTypeOf(await api.get('/api/v1/movies/{id}', { path: { id: 'm1' } })).toEqualTypeOf<S['Movie']>()
  expectTypeOf(await api.delete('/api/v1/items/{id}/progress', { path: { id: 'm1' } })).toEqualTypeOf<undefined>()
  expectTypeOf<ApiAnswer<'delete', '/api/v1/libraries/{id}'>>().toEqualTypeOf<S['LibraryFilesDeleted'] | undefined>()
  expectTypeOf<ApiBody<'put', '/api/v1/items/{id}/progress'>>().toEqualTypeOf<S['ProgressUpdate']>()
  // A choice of paths gives a choice of answers.
  expectTypeOf(await api.get(Math.random() > 0.5 ? '/api/v1/movies/{id}' : '/api/v1/series/{id}', { path: { id: 't' } })).toEqualTypeOf<S['Movie'] | S['Series']>()
  const created = await apiWithStatus('post', '/api/v1/admin/oidc/clients/{id}/secrets', { path: { id: 'c' } })
  expectTypeOf(created.status).toEqualTypeOf<201>()

  // @ts-expect-error an unknown path
  void api.get('/api/v1/films')
  // @ts-expect-error the path has no such method
  void api.delete('/api/v1/movies/{id}', { path: { id: 'm1' } })
  // @ts-expect-error a missing path parameter
  void api.get('/api/v1/movies/{id}')
  // @ts-expect-error a wrong path parameter
  void api.get('/api/v1/movies/{id}', { path: { movie: 'm1' } })
  // @ts-expect-error a missing query parameter
  void api.get('/api/v1/search')
  // @ts-expect-error a wrong query name
  void api.get('/api/v1/titles', { query: { order: 'title' } })
  // @ts-expect-error a wrong query value
  void api.get('/api/v1/titles', { query: { sort: 'size' } })
  // @ts-expect-error a missing body
  void api.put('/api/v1/items/{id}/progress', { path: { id: 'm1' } })
  // @ts-expect-error a wrong body field
  void api.put('/api/v1/items/{id}/progress', { path: { id: 'm1' }, body: { position_ms: 1, duration_ms: 2, watched: false, seen: true } })
  // @ts-expect-error a body where the spec has none
  void api.get('/api/v1/titles', { body: {} })
  // @ts-expect-error a field that the answer does not have
  void (await api.get('/api/v1/movies/{id}', { path: { id: 'm1' } })).name
  // @ts-expect-error a text answer is not JSON
  void (await api.get('/api/v1/admin/logs/files/{name}', { path: { name: 'a' } })).length
}

it('on404 gives its value for a missing thing and throws the rest', async () => {
  fetchMock.mockResolvedValueOnce(new Response('{}', { status: 404 }))
  expect(await api.get('/api/v1/movies/{id}', { path: { id: 'm' } }).catch(on404(null))).toBeNull()
  fetchMock.mockResolvedValueOnce(new Response('{}', { status: 403 }))
  await expect(api.get('/api/v1/movies/{id}', { path: { id: 'm' } }).catch(on404(null))).rejects.toBeInstanceOf(ApiError)
})
