import { afterEach, expect, test, vi } from 'vitest'
import { loadSeason } from './titleCalls'

afterEach(() => vi.unstubAllGlobals())

const answer = (status: number, body: unknown) => vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } })))

test('a season reads its own route', async () => {
  answer(200, { id: 'se1', number: 1, cast: [], crew: [] })
  await expect(loadSeason('s1', 1)).resolves.toMatchObject({ id: 'se1' })
  expect(String(vi.mocked(fetch).mock.calls[0]![0])).toContain('/api/v1/series/s1/seasons/1')
})

test('a season only the guide lists (404) is null, not an error', async () => {
  answer(404, { error: { code: 'not_found', message: 'no' } })
  await expect(loadSeason('s1', 3)).resolves.toBeNull()
})

test('any other failure stays an error', async () => {
  answer(500, { error: { code: 'internal', message: 'down' } })
  await expect(loadSeason('s1', 1)).rejects.toThrow()
})
