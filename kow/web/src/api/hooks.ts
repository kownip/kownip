import { useQueries, useQuery } from '@tanstack/react-query'
import { getLatestScan, listJobs, listLibraries } from './client'
import { getDashboard } from './dashboard'

const REFRESH_MS = 5000

export function useLibraries() {
  return useQuery({ queryKey: ['libraries'], queryFn: listLibraries, refetchInterval: REFRESH_MS })
}

export function useJobs() {
  return useQuery({ queryKey: ['jobs'], queryFn: listJobs, refetchInterval: REFRESH_MS })
}

/** The latest scan job of each library, in library order. Holds the failed-file lists. */
export function useLatestScans(libraryIds: string[]) {
  return useQueries({
    queries: libraryIds.map((id) => ({
      queryKey: ['scan', id],
      queryFn: () => getLatestScan(id),
      refetchInterval: REFRESH_MS,
    })),
  })
}

export function useDashboard() {
  return useQuery({ queryKey: ['dashboard'], queryFn: getDashboard, refetchInterval: REFRESH_MS })
}
