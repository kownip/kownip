import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { Job } from '../api/client'
import type { components } from '../api/schema'
import { resetMockState, serveMock } from './server'

type Dashboard = components['schemas']['Dashboard']
type ApiError = components['schemas']['Error']

const get = (path: string) => serveMock(path)
const post = (path: string) => serveMock(path, { method: 'POST' })
const del = (path: string) => serveMock(path, { method: 'DELETE' })

const job = async (path: string) => (await (await post(path))!.json()) as Job
const errorCode = async (res: Response) => ((await res.json()) as ApiError).error.code
const base = Date.parse('2026-10-28T12:00:00Z')

beforeEach(() => {
  vi.useFakeTimers()
  vi.setSystemTime(base)
  resetMockState()
})

afterEach(() => {
  vi.useRealTimers()
})

test('a scan walks, then probes, then succeeds and stamps the library', async () => {
  const started = (await post('/api/v1/libraries/movies/scan'))!
  expect(started.status).toBe(202)
  expect(((await started.json()) as Job).state).toBe('running')

  const walking = (await (await get('/api/v1/libraries/movies/scan'))!.json()) as Job
  expect(walking.progress).toMatchObject({ phase: 'walking' })

  vi.setSystemTime(base + 9_000)
  const probing = (await (await get('/api/v1/libraries/movies/scan'))!.json()) as Job
  expect(probing.state).toBe('running')
  expect(probing.progress).toMatchObject({ phase: 'probing' })
  if (!probing.progress || !('phase' in probing.progress)) throw new Error('expected scan progress')
  expect(probing.progress.probed).toBeGreaterThan(0)
  expect(probing.progress.to_probe).toBeGreaterThanOrEqual(250)

  vi.setSystemTime(base + 41_000)
  const done = (await (await get('/api/v1/libraries/movies/scan'))!.json()) as Job
  expect(done.state).toBe('succeeded')
  expect(done.finished_at).toBe(new Date(base + 41_000).toISOString())
  expect(done.progress).toBeUndefined()
  expect(done.result).toMatchObject({ found: 1400, failed: [] })

  const library = (await (await get('/api/v1/libraries/movies'))!.json()) as { last_scan_at?: string }
  expect(library.last_scan_at).toBe(done.finished_at)
})

test('a finished failed scan keeps its failed file', async () => {
  await post('/api/v1/libraries/documentaries/scan')
  vi.setSystemTime(base + 41_000)
  const done = (await (await get('/api/v1/libraries/documentaries/scan'))!.json()) as Job
  expect(done.state).toBe('failed')
  expect(done.error).toContain('1 file')
  expect(done.result).toMatchObject({
    failed: [{ path: '/srv/media/documentaries/planets/extra-feature.mkv' }],
  })
})

test('a metadata refresh progresses for 30 seconds and ends with a result', async () => {
  const started = await job('/api/v1/libraries/tv/metadata/refresh')
  expect(started.kind).toBe('metadata')

  vi.setSystemTime(base + 15_000)
  const halfway = (await (await get('/api/v1/libraries/tv/metadata/refresh'))!.json()) as Job
  expect(halfway.state).toBe('running')
  if (!halfway.progress || !('total' in halfway.progress)) throw new Error('expected metadata progress')
  expect(halfway.progress.done).toBeGreaterThan(0)
  expect(halfway.progress.done).toBeLessThan(halfway.progress.total)

  vi.setSystemTime(base + 31_000)
  const done = (await (await get('/api/v1/libraries/tv/metadata/refresh'))!.json()) as Job
  expect(done.state).toBe('succeeded')
  expect(done.result).toMatchObject({ unmatched: 9, failed: 0 })
})

test('starting the same kind twice is already_running, with the running job in details', async () => {
  const first = await job('/api/v1/libraries/movies/scan')
  const again = (await post('/api/v1/libraries/movies/scan'))!
  expect(again.status).toBe(409)
  const body = (await again.json()) as ApiError
  expect(body.error.code).toBe('already_running')
  expect(body.error.details).toMatchObject({ id: first.id, state: 'running' })
})

test('canceling a running job stops it; canceling a finished one is not_running', async () => {
  const started = await job('/api/v1/libraries/movies/scan')
  const canceled = (await (await post(`/api/v1/jobs/${started.id}/cancel`))!.json()) as Job
  expect(canceled.state).toBe('canceled')
  expect(canceled.finished_at).toBeDefined()

  const again = (await post(`/api/v1/jobs/${started.id}/cancel`))!
  expect(again.status).toBe(409)
  expect(await errorCode(again)).toBe('not_running')

  vi.setSystemTime(base + 41_000)
  const scan = (await (await get('/api/v1/libraries/movies/scan'))!.json()) as Job
  expect(scan.state).toBe('canceled')
})

test('a library with a running job cannot be deleted', async () => {
  await post('/api/v1/libraries/movies/scan')
  const busy = (await del('/api/v1/libraries/movies'))!
  expect(busy.status).toBe(409)
  expect(await errorCode(busy)).toBe('library_busy')

  vi.setSystemTime(base + 41_000)
  expect((await del('/api/v1/libraries/movies'))!.status).toBe(204)
  expect((await get('/api/v1/libraries/movies'))!.status).toBe(404)
})

test('the dashboard has every section, with per-library counts and the running jobs', async () => {
  await post('/api/v1/libraries/movies/scan')
  const res = (await get('/api/v1/admin/dashboard?jobs=undefined&activity=undefined'))!
  expect(res.status).toBe(200)
  const dash = (await res.json()) as Dashboard
  expect(dash.unavailable).toEqual([])
  expect(dash.health.status).toBe('ok')
  expect(dash.server.spec_version).toBe('0.6.0')
  expect(dash.libraries).toHaveLength(5)
  expect(dash.library_counts?.find((c) => c.library_id === 'movies')).toMatchObject({
    movies: 1284,
    files: 1400,
    unprobed: 0,
  })
  expect(dash.jobs.running).toBe(1)
  expect(dash.jobs.recent[0]).toMatchObject({ kind: 'scan', state: 'running' })
  expect(dash.activity).toEqual({ dropped: 0, recent: [] })
})

test('the dashboard honours the jobs query and activity carries dropped', async () => {
  const recent = async (query: string) => {
    const dash = (await (await get(`/api/v1/admin/dashboard?jobs=${query}`))!.json()) as Dashboard
    return dash.jobs.recent.length
  }
  const seeded = await recent('50')
  expect(seeded).toBeGreaterThan(0)

  expect(await recent('2')).toBe(2)
  expect(await recent('0')).toBe(0)
  expect(await recent('-3')).toBe(0)
  expect(await recent('999')).toBe(seeded)
  // Missing, empty and non-numeric are the default, not an empty table.
  expect(await recent('')).toBe(seeded)
  expect(await recent('undefined')).toBe(seeded)
  const plain = (await (await get('/api/v1/admin/dashboard'))!.json()) as Dashboard
  expect(plain.jobs.recent).toHaveLength(seeded)

  const activity = (await (await get('/api/v1/activity'))!.json()) as { items: unknown[]; dropped: number }
  expect(activity).toEqual({ items: [], dropped: 0 })
})

test('the latest scan is a 404 until the library has one', async () => {
  const res = (await get('/api/v1/libraries/home-videos/scan'))!
  expect(res.status).toBe(404)
  expect(await errorCode(res)).toBe('not_found')

  await post('/api/v1/libraries/home-videos/scan')
  expect((await get('/api/v1/libraries/home-videos/scan'))!.status).toBe(200)
})

test('jobs are listed newest started first and an unknown job is a 404', async () => {
  const fresh = await job('/api/v1/libraries/movies/scan')
  const list = (await (await get('/api/v1/jobs'))!.json()) as { items: Job[] }
  expect(list.items[0]?.id).toBe(fresh.id)
  expect((await get(`/api/v1/jobs/${fresh.id}`))!.status).toBe(200)
  expect((await get('/api/v1/jobs/nope'))!.status).toBe(404)
})

test('creating a library validates the name, path and duplicate root, then accepts it', async () => {
  const create = (body: unknown) =>
    serveMock('/api/v1/libraries', { method: 'POST', body: JSON.stringify(body) })

  const badName = (await create({ name: ' ', kind: 'movies', root_path: '/srv/new' }))!
  expect(badName.status).toBe(400)
  expect(await errorCode(badName)).toBe('invalid_name')

  const badPath = (await create({ name: 'New', kind: 'movies', root_path: 'relative' }))!
  expect(badPath.status).toBe(400)
  expect(await errorCode(badPath)).toBe('invalid_root_path')

  const duplicate = (await create({ name: 'Again', kind: 'movies', root_path: '/srv/media/movies' }))!
  expect(duplicate.status).toBe(409)
  expect(await errorCode(duplicate)).toBe('library_exists')

  const created = (await create({ name: 'New', kind: 'shows', root_path: '/srv/new' }))!
  expect(created.status).toBe(201)
  const library = (await created.json()) as { id: string; scan_interval_s: number; kind: string }
  expect(library).toMatchObject({ scan_interval_s: 0, kind: 'shows' })
  expect((await get(`/api/v1/libraries/${library.id}`))!.status).toBe(200)
})
