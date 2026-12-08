import { queryOptions, skipToken } from '@tanstack/react-query'
import { dashboardKeys, jobKeys, jobTaskKeys, jobsKeys, queueKeys, scanKeys } from '@kow/shared'
import { getJob, getLatestScan, getQueue, getTask, listJobTasks, listJobs, type TaskState } from '../client'
import { getDashboard } from '../dashboard'

/* An id of `undefined` gives a query that does not run. Each hook adds its own `refetchInterval`. */

export const jobsQuery = () => queryOptions({ queryKey: jobsKeys.all, queryFn: listJobs })

export const jobQuery = (id: string | undefined) =>
  queryOptions({ queryKey: jobKeys.one(id), queryFn: id === undefined ? skipToken : () => getJob(id) })

export const jobTasksQuery = (jobId: string | undefined, state: TaskState) =>
  queryOptions({ queryKey: jobTaskKeys.list(jobId, state), queryFn: jobId === undefined ? skipToken : () => listJobTasks(jobId, state) })

export const taskKeys = { one: (id: string | undefined) => ['task', id] as const }
export const taskQuery = (id: string | undefined) =>
  queryOptions({ queryKey: taskKeys.one(id), queryFn: id === undefined ? skipToken : () => getTask(id) })

export const latestScanQuery = (libraryId: string) => queryOptions({ queryKey: scanKeys.library(libraryId), queryFn: () => getLatestScan(libraryId) })

export const schedulerQueueQuery = () => queryOptions({ queryKey: queueKeys.all, queryFn: getQueue })

export const dashboardQuery = () => queryOptions({ queryKey: dashboardKeys.all, queryFn: getDashboard })
