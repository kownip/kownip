import { afterEach, expect, test, vi } from 'vitest'
import { installStaleBuildReload, reloadForNewBuild, RELOAD_GUARD_MS } from './staleBuild'

afterEach(() => sessionStorage.clear())

test('the first failure reloads; a second inside the guard does not', () => {
  const reload = vi.fn()
  expect(reloadForNewBuild(1_000_000, sessionStorage, reload)).toBe(true)
  expect(reloadForNewBuild(1_000_000 + RELOAD_GUARD_MS - 1, sessionStorage, reload)).toBe(false)
  expect(reload).toHaveBeenCalledOnce()
})

test('after the guard, a new failure reloads again', () => {
  const reload = vi.fn()
  reloadForNewBuild(1_000_000, sessionStorage, reload)
  expect(reloadForNewBuild(1_000_000 + RELOAD_GUARD_MS, sessionStorage, reload)).toBe(true)
  expect(reload).toHaveBeenCalledTimes(2)
})

test('blocked session storage never reloads', () => {
  const reload = vi.fn()
  const blocked = {
    getItem: () => { throw new DOMException('blocked', 'SecurityError') },
    setItem: () => { throw new DOMException('blocked', 'SecurityError') },
  } as unknown as Storage
  expect(reloadForNewBuild(1_000_000, blocked, reload)).toBe(false)
  expect(reloadForNewBuild(1_000_000, null, reload)).toBe(false)
  expect(reload).not.toHaveBeenCalled()
})

test('vite:preloadError reloads the page and leaves the event uncancelled', () => {
  const reload = vi.fn()
  vi.spyOn(window, 'location', 'get').mockReturnValue({ ...window.location, reload })
  const target = new EventTarget() as Window
  installStaleBuildReload(target)
  const event = new Event('vite:preloadError', { cancelable: true })
  target.dispatchEvent(event)
  expect(reload).toHaveBeenCalledOnce()
  expect(event.defaultPrevented).toBe(false)
  vi.restoreAllMocks()
})
