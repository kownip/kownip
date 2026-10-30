import { getDashboard as fetchDashboard, type Dashboard } from './client'

export type { Dashboard }

/** Recent jobs and activity events to ask moss for. */
const RECENT = 10

/** Everything the dashboard shows, in one call. Failed sections are named in `unavailable`. */
export const getDashboard = () => fetchDashboard({ jobs: RECENT, activity: RECENT })
