import { expect, test } from 'vitest'
import { adminHitPath } from './adminHits'

test('admin hits map to admin portal routes', () => {
  const base = { title: 't', subtitle: '', matched: 'label' }
  expect(adminHitPath({ ...base, kind: 'page', id: 'admin.pages.users' })).toBe('/admin/users')
  expect(adminHitPath({ ...base, kind: 'page', id: 'admin.pages.roles' })).toBe('/admin/users')
  expect(adminHitPath({ ...base, kind: 'page', id: 'admin.pages.streams' })).toBe('/admin/dashboard')
  expect(adminHitPath({ ...base, kind: 'setting', id: 'admin.settings.jobs.concurrency' })).toBe('/admin/settings')
  expect(adminHitPath({ ...base, kind: 'job', id: 'j1' })).toBe('/admin/jobs/j1')
  expect(adminHitPath({ ...base, kind: 'file', id: 'f' })).toBe('/admin/library')
})
