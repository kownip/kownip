import { skipToken } from '@tanstack/react-query'
import { expect, test } from 'vitest'
import { issueQuery, issueSummaryQuery, issuesQuery } from './issues'
import { oidcKeys } from './oidc'
import { accessKeyKeys, accessKeysQuery, scheduleKeys, schedulesQuery } from './otherApps'
import { userKeys } from './users'
import { dashboardQuery, jobQuery, jobTasksQuery, jobsQuery, latestScanQuery, schedulerQueueQuery, taskKeys, taskQuery } from './jobs'

/* The portal's keys and the viewer's invalidations must stay equal: change a value only on purpose. */
test('job queries', () => {
  expect(jobsQuery().queryKey).toEqual(['jobs'])
  expect(jobQuery('j1').queryKey).toEqual(['job', 'j1'])
  expect(jobTasksQuery('j1', 'failed').queryKey).toEqual(['job-tasks', 'j1', 'failed'])
  expect(taskKeys.one('t1')).toEqual(['task', 't1'])
  expect(latestScanQuery('l1').queryKey).toEqual(['scan', 'l1'])
  expect(schedulerQueueQuery().queryKey).toEqual(['queue'])
  expect(dashboardQuery().queryKey).toEqual(['dashboard'])
})

test('a query without an id does not run', () => {
  expect(jobQuery(undefined).queryFn).toBe(skipToken)
  expect(jobTasksQuery(undefined, 'failed').queryFn).toBe(skipToken)
  expect(taskQuery(undefined).queryFn).toBe(skipToken)
})

test('issue queries', () => {
  expect(issueSummaryQuery().queryKey).toEqual(['issue-summary'])
  expect(issuesQuery('open').queryKey).toEqual(['issues', 'open'])
  expect(issueQuery('i1').queryKey).toEqual(['issue', 'i1'])
  expect(issueQuery(undefined).queryFn).toBe(skipToken)
})

test('other apps, users and oidc keys', () => {
  expect(accessKeysQuery().queryKey).toEqual(['access-keys'])
  expect(accessKeyKeys.all).toEqual(['access-keys'])
  expect(schedulesQuery().queryKey).toEqual(['schedules'])
  expect(scheduleKeys.all).toEqual(['schedules'])
  expect(userKeys.directory).toEqual(['directory'])
  expect(userKeys.list).toEqual(['users', 'list'])
  expect(oidcKeys.clients).toEqual(['oidc', 'clients'])
  expect(oidcKeys.secrets('c1')).toEqual(['oidc', 'secrets', 'c1'])
  expect(oidcKeys.preview('c1', 'u1')).toEqual(['oidc', 'preview', 'c1', 'u1'])
})
