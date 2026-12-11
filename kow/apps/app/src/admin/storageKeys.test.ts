import { afterEach, expect, test, vi } from 'vitest'
import { readStored } from '@kow/shared'
import { localStorageTablePrefs } from './components/tablePrefs'
import { getPrefs } from './prefs'
import { ADMIN_KEYS, ADMIN_TABLES, SETTINGS_ADVANCED } from './storageKeys'

afterEach(() => { localStorage.clear(); vi.restoreAllMocks() })

// What the code before the storage module wrote must read back the same.

test('admin prefs: a saved object reads back, a bad field keeps its default', () => {
  localStorage.setItem(ADMIN_KEYS.prefs, JSON.stringify({ refreshSeconds: 60 }))
  expect(getPrefs()).toEqual({ refreshSeconds: 60 })
  localStorage.setItem(ADMIN_KEYS.prefs, JSON.stringify({ refreshSeconds: 7 }))
  expect(getPrefs()).toEqual({ refreshSeconds: 5 })
  for (const raw of ['null', '[1]', '"x"']) {
    localStorage.setItem(ADMIN_KEYS.prefs, raw)
    expect(getPrefs()).toEqual({ refreshSeconds: 5 })
  }
})

test('table prefs: a saved object reads back, bad parts are dropped, a wrong shape is no choice', () => {
  const store = localStorageTablePrefs(ADMIN_TABLES.jobs)
  const saved = { v: 1, hidden: ['id', 'note'], widths: { name: 180, note: 90 } }
  localStorage.setItem('kow.jobs.table', JSON.stringify(saved))
  expect(store.read()).toEqual(saved)
  localStorage.setItem('kow.jobs.table', JSON.stringify({ v: 1, hidden: ['a', 3, 'a'], widths: { a: 5, b: 100, c: 'x' } }))
  expect(store.read()).toEqual({ v: 1, hidden: ['a'], widths: { b: 100 } })
  for (const raw of ['{"v":2}', '[1]', '7', '{nope']) {
    localStorage.setItem('kow.jobs.table', raw)
    expect(store.read()).toBeNull()
  }
  store.write(saved as never)
  expect(JSON.parse(localStorage.getItem('kow.jobs.table')!)).toEqual(saved)
})

test('table prefs: blocked storage never throws', () => {
  vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => { throw new Error('blocked') })
  vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new Error('blocked') })
  const store = localStorageTablePrefs(ADMIN_TABLES.users)
  expect(store.read()).toBeNull()
  expect(() => store.write({ v: 1, hidden: [], widths: {} })).not.toThrow()
})

test('advanced settings: the plain "1" and "0" the old code wrote', () => {
  expect(readStored(SETTINGS_ADVANCED)).toBe(false)
  localStorage.setItem('kow.settings.advanced', '1')
  expect(readStored(SETTINGS_ADVANCED)).toBe(true)
  localStorage.setItem('kow.settings.advanced', '0')
  expect(readStored(SETTINGS_ADVANCED)).toBe(false)
})
