import { afterEach, beforeEach, expect, test } from 'vitest'
import { cleanup, renderHook } from '@testing-library/react'
import { useAdminRoot } from './adminRoot'
import { adminPath, stripAdminBase } from './router'

beforeEach(() => localStorage.clear())
afterEach(() => {
  cleanup()
  document.documentElement.removeAttribute('data-theme')
})

test('the page is marked as admin while the portal is mounted and unmarked when it leaves', () => {
  const root = document.documentElement
  expect(root.dataset.app).toBeUndefined()
  const { unmount } = renderHook(() => useAdminRoot())
  expect(root.dataset.app).toBe('admin')
  unmount()
  expect(root.dataset.app).toBeUndefined()
})

test('the saved preferences are put on <html> when the portal mounts', () => {
  renderHook(() => useAdminRoot())
  expect(document.documentElement).toHaveAttribute('data-theme', 'glass')
})

test('admin paths gain the mount point on the way out and lose it on the way in', () => {
  expect(adminPath('/jobs/7')).toBe('/admin/jobs/7')
  expect(adminPath('/')).toBe('/admin')
  expect(stripAdminBase('/admin/jobs/7')).toBe('/jobs/7')
  expect(stripAdminBase('/admin')).toBe('/')
  expect(stripAdminBase('/jobs/7')).toBe('/jobs/7')
  expect(stripAdminBase('/administrators')).toBe('/administrators')
})
