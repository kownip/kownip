import { expect, test } from 'vitest'
import type { AdminSearchHit } from '@kow/shared'
import { adminHitPath } from './adminHits'

const hit = (kind: string, id: string): AdminSearchHit => ({ kind, id, title: 't', subtitle: '', matched: 'name' })

test('a user hit opens that user\'s page, by the user id', () => {
  expect(adminHitPath(hit('user', 'u-ada'))).toBe('/admin/users/u-ada')
  expect(adminHitPath(hit('user', 'a b/c'))).toBe('/admin/users/a%20b%2Fc')
})

test('a page hit opens the page and a job hit opens the job', () => {
  expect(adminHitPath(hit('page', 'admin.pages.users'))).toBe('/admin/users')
  expect(adminHitPath(hit('job', 'j1'))).toBe('/admin/jobs/j1')
})
