import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { installMockServer, isMockRequested, uninstallMockServer } from './install'
import { resetMockState } from './server'

const at = (url: string) => window.history.replaceState({}, '', url)

const libraryCount = (res: Response) => res.json() as Promise<{ items: unknown[] }>

beforeEach(() => {
  sessionStorage.clear()
  resetMockState()
})

afterEach(() => {
  uninstallMockServer()
  vi.unstubAllGlobals()
  sessionStorage.clear()
  document.documentElement.removeAttribute('data-mock')
})

test('?mock in the search turns mock mode on and is remembered for the tab', () => {
  at('/libraries?mock')
  expect(isMockRequested()).toBe(true)
  expect(sessionStorage.getItem('kow.mock')).toBe('1')

  // A later hash-only URL must not drop the flag.
  at('/#/libraries')
  expect(isMockRequested()).toBe(true)
})

test('?mock in the hash query works too', () => {
  at('/#/libraries?mock')
  expect(isMockRequested()).toBe(true)

  at('/#/libraries?mock=1')
  expect(isMockRequested()).toBe(true)
})

test('?mock=0 and ?mock=off clear the remembered flag', () => {
  at('/libraries?mock')
  expect(isMockRequested()).toBe(true)

  at('/libraries?mock=0')
  expect(isMockRequested()).toBe(false)
  expect(sessionStorage.getItem('kow.mock')).toBeNull()

  at('/libraries?mock')
  expect(isMockRequested()).toBe(true)
  at('/libraries?mock=off')
  expect(isMockRequested()).toBe(false)
})

test('install wraps fetch for the moss API only and passes other URLs through', async () => {
  at('/libraries?mock')
  const real = vi.fn(async () => new Response('config', { status: 200 }))
  vi.stubGlobal('fetch', real)
  expect(installMockServer()).toBe(true)
  expect(document.documentElement.dataset.mock).toBe('true')

  const config = await fetch('./config.json')
  expect(await config.text()).toBe('config')
  expect(real).toHaveBeenCalledTimes(1)

  const libraries = await fetch('/api/v1/libraries')
  expect(libraries.status).toBe(200)
  expect((await libraryCount(libraries)).items).toHaveLength(5)

  // Absolute apiBase keeps its path, so an off-origin request is still the mock's.
  const jobs = await fetch('http://moss.test/api/v1/jobs')
  expect(jobs.status).toBe(200)

  expect(real).toHaveBeenCalledTimes(1)
})

test('install is idempotent and does nothing without mock mode', () => {
  at('/libraries')
  expect(isMockRequested()).toBe(false)
  expect(installMockServer()).toBe(false)

  at('/libraries?mock')
  expect(installMockServer()).toBe(true)
  const wrapped = globalThis.fetch
  expect(installMockServer()).toBe(true)
  expect(globalThis.fetch).toBe(wrapped)
})
