import { expect, test } from 'vitest'
import { coveredBy } from '../../../events/refresh'
import { acquisitionKeys } from './acquisitionKeys'
import { jobTasksQuery, jobsQuery, taskQuery } from './jobs'

/* The event stream names the portal's keys as plain values (the viewer cannot import the portal): they must stay equal. */
test('the portal keys that the event stream refetches', () => {
  expect(coveredBy(jobsQuery().queryKey)).toEqual({ kind: 'job' })
  expect(coveredBy(jobTasksQuery('j1', 'failed').queryKey)).toEqual({ kind: 'job', id: 'j1' })
  expect(coveredBy(taskQuery('t1').queryKey)).toEqual({ kind: 'job' })
  expect(coveredBy([...acquisitionKeys.grabs, 'one', 'g1'])).toEqual({ kind: 'grab', id: 'g1' })
  expect(coveredBy([...acquisitionKeys.grabs, 'request', 'r1'])).toEqual({ kind: 'grab' })
  expect(coveredBy(acquisitionKeys.downloadQueue)).toEqual({ kind: 'grab' })
  expect(coveredBy(acquisitionKeys.history)).toEqual({ kind: 'grab' })
  expect(coveredBy([...acquisitionKeys.requests, 'one', 'r1'])).toEqual({ kind: 'request', id: 'r1' })
  expect(coveredBy([...acquisitionKeys.requests, 'pending', 12])).toEqual({ kind: 'request' })
  expect(coveredBy(acquisitionKeys.blocklist)).toBeNull()
})
