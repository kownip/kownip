import { skipToken } from '@tanstack/react-query'
import { expect, test } from 'vitest'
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
