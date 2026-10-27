import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import {
  activeJob,
  cancelJob,
  getMockStore,
  libraryState,
  refreshMetadata,
  resetMockStore,
  scanLibrary,
  type MockJob,
} from './libraryStore'

beforeEach(() => {
  vi.useFakeTimers()
  resetMockStore()
})

afterEach(() => {
  resetMockStore()
  vi.useRealTimers()
})

const lib = (name: string) => {
  const found = getMockStore().libraries.find((l) => l.name === name)
  if (!found) throw new Error(`fixture ${name} is missing`)
  return found
}

const lastJob = (name: string): MockJob | undefined => {
  const jobs = getMockStore().jobs.filter((j) => j.libraryId === lib(name).id)
  return jobs[jobs.length - 1]
}

test('a second scan waits in the queue until the first one finishes', () => {
  scanLibrary(lib('Movies').id)
  scanLibrary(lib('Documentaries').id)

  expect(lastJob('Movies')?.state).toBe('queued')
  expect(lastJob('Documentaries')?.state).toBe('queued')

  vi.advanceTimersByTime(120)
  expect(lastJob('Movies')?.state).toBe('running')
  expect(lastJob('Documentaries')?.state).toBe('queued')
  expect(libraryState(lib('Documentaries'), getMockStore().jobs)).toBe('queued')

  // the first scan takes 16 steps of 120 ms; one step more promotes the queued one
  vi.advanceTimersByTime(1920)
  expect(lastJob('Movies')?.state).toBe('succeeded')
  expect(lastJob('Documentaries')?.state).toBe('queued')

  vi.advanceTimersByTime(120)
  expect(lastJob('Documentaries')?.state).toBe('running')
})

test('cancel stops the running job without writing a scan result', () => {
  const home = lib('Home videos')
  scanLibrary(home.id)
  vi.advanceTimersByTime(120)

  const running = activeJob(home.id, getMockStore().jobs)
  expect(running?.state).toBe('running')
  cancelJob(running?.id ?? '')

  expect(lastJob('Home videos')?.state).toBe('canceled')
  expect(activeJob(home.id, getMockStore().jobs)).toBeUndefined()
  expect(lib('Home videos').lastScanAt).toBeUndefined()

  vi.advanceTimersByTime(5000)
  expect(lib('Home videos').lastScanAt).toBeUndefined()
  expect(lastJob('Home videos')?.state).toBe('canceled')
  expect(libraryState(lib('Home videos'), getMockStore().jobs)).toBe('canceled')
})

test('a scan walks, probes, then succeeds and writes lastScanAt', () => {
  scanLibrary(lib('Home videos').id)

  // one step to promote the job, one to report the first walking step
  vi.advanceTimersByTime(240)
  const walking = lastJob('Home videos')
  expect(walking?.state).toBe('running')
  expect(walking?.progress).toEqual({ phase: 'walking', found: 24 })
  expect(walking?.progress).not.toHaveProperty('total')

  // steps 8 to 15 probe, so by step 9 there is a real x of y
  vi.advanceTimersByTime(960)
  const probing = lastJob('Home videos')
  expect(probing?.progress).toMatchObject({ phase: 'probing', toProbe: 14, probed: 4 })

  vi.advanceTimersByTime(960)
  expect(lastJob('Home videos')?.state).toBe('succeeded')
  expect(lastJob('Home videos')?.progress).toBeUndefined()
  expect(lib('Home videos').lastScanAt).toBeDefined()
  expect(libraryState(lib('Home videos'), getMockStore().jobs)).toBe('scanned')
})

test('a metadata refresh counts to its total and never touches lastScanAt', () => {
  const tv = lib('TV shows')
  const before = tv.lastScanAt
  refreshMetadata(tv.id)
  vi.advanceTimersByTime(240)

  const running = lastJob('TV shows')
  expect(running?.kind).toBe('metadata')
  expect(running?.progress).toMatchObject({ phase: 'metadata', total: 9870, done: 2468 })

  vi.advanceTimersByTime(1200)
  expect(lastJob('TV shows')?.state).toBe('succeeded')
  expect(lib('TV shows').lastScanAt).toBe(before)
})

test('a scan with failed files finishes as failed and still writes lastScanAt', () => {
  scanLibrary(lib('Documentaries').id)
  vi.advanceTimersByTime(2400)

  const job = lastJob('Documentaries')
  expect(job?.state).toBe('failed')
  expect(job?.error).toBe('1 file failed')
  expect(lib('Documentaries').lastScanAt).toBeDefined()
  expect(libraryState(lib('Documentaries'), getMockStore().jobs)).toBe('failed')
})
