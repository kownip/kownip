import { skipToken } from '@tanstack/react-query'
import { expect, test } from 'vitest'
import { titleMetadataKeys, titleMetadataQuery } from './metadata'
import { issueKeys, issueSummaryKeys, issuesKeys } from './issues'
import { dashboardKeys, isActiveState, jobKeys, jobQuery, pollActiveJob, jobTaskKeys, jobsKeys, queueKeys, scanKeys } from './jobs'
import { serverInfoKeys, serverInfoQuery } from './serverInfo'
import { librariesQuery, libraryKeys } from './libraries'

/* Persisted rows and other screens depend on these key values: change one only on purpose. */
test('library keys', () => {
  expect(libraryKeys.all).toEqual(['libraries'])
  expect(librariesQuery().queryKey).toBe(libraryKeys.all)
})

test('title metadata keys', () => {
  expect(titleMetadataKeys.all).toEqual(['title-metadata'])
  expect(titleMetadataQuery('x').queryKey).toEqual(['title-metadata', 'x'])
  expect(titleMetadataQuery(undefined).queryKey).toEqual(['title-metadata', undefined])
  expect(titleMetadataQuery(undefined).queryFn).toBe(skipToken)
})

test('server info key', () => {
  expect(serverInfoKeys.all).toEqual(['server-info'])
  expect(serverInfoQuery().queryKey).toBe(serverInfoKeys.all)
  expect(serverInfoQuery().staleTime).toBe(300_000)
})

test('job keys', () => {
  expect(jobsKeys.all).toEqual(['jobs'])
  expect(jobKeys.all).toEqual(['job'])
  expect(jobKeys.one('j1')).toEqual(['job', 'j1'])
  expect(jobTaskKeys.all).toEqual(['job-tasks'])
  expect(jobTaskKeys.list('j1', 'failed')).toEqual(['job-tasks', 'j1', 'failed'])
  expect(scanKeys.all).toEqual(['scan'])
  expect(scanKeys.library('l1')).toEqual(['scan', 'l1'])
  expect(queueKeys.all).toEqual(['queue'])
  expect(dashboardKeys.all).toEqual(['dashboard'])
})

test('issue keys', () => {
  expect(issuesKeys.all).toEqual(['issues'])
  expect(issuesKeys.list('open')).toEqual(['issues', 'open'])
  expect(issueKeys.all).toEqual(['issue'])
  expect(issueKeys.one('i1')).toEqual(['issue', 'i1'])
  expect(issueSummaryKeys.all).toEqual(['issue-summary'])
})

test('job query', () => {
  expect(jobQuery('j1').queryKey).toEqual(['job', 'j1'])
  expect(jobQuery(undefined).queryFn).toBe(skipToken)
})

test('a job is polled while it can still change', () => {
  const poll = pollActiveJob(2_000)
  const at = (state?: string) => poll({ state: { data: state ? { state } as never : undefined } })
  expect(['queued', 'running', 'paused'].map(at)).toEqual([2_000, 2_000, 2_000])
  expect(['completed', 'failed', 'canceled'].map(at)).toEqual([false, false, false])
  expect(at(undefined)).toBe(false)
  expect(pollActiveJob(false)({ state: { data: { state: 'running' } as never } })).toBe(false)
  expect(isActiveState('paused')).toBe(true)
})
