/* Other apps read the library: access keys (`/api/v1/admin/access-keys`), the last pass and rebuild of the .strm
   export, and the state of the NFS export and the library mount (entries of `/api/v1/admin/schedules`). A new key's secret is never kept in a query: the create call returns it once to the caller. */
import { queryOptions, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { POLL, api, pollWhile, type ApiBody, type components } from '@kow/shared'
import { jobsChanged } from '../../../changed'
import { useGuardedMutation } from '../recentSignIn'

export type AccessKey = components['schemas']['AccessKey']
export type AccessKeyCreated = components['schemas']['AccessKeyCreated']
export type Schedule = components['schemas']['Schedule']
export type RunStatus = components['schemas']['RunStatus']
export type ListenerStatus = components['schemas']['ListenerStatus']
export type MountStatus = components['schemas']['MountStatus']

/** The timer id of the .strm export in the schedule list. */
export const STRM_TIMER = 'export.strm'
/** The NFS export's entry (its `listener`) and the library mount's (its `mount`). */
export const NFS_TIMER = 'export.nfs'
export const MOUNT_TIMER = 'export.mount'
/** The listener for Jellyfin apps (its `listener`). */
export const JELLYFIN_TIMER = 'export.jellyfin'

export const accessKeyKeys = { all: ['access-keys'] as const }
export const accessKeysQuery = () =>
  queryOptions({ queryKey: accessKeyKeys.all, queryFn: () => api.get('/api/v1/admin/access-keys').then((r) => r.items) })

/** All entries of the schedule list share one query. */
export const scheduleKeys = { all: ['schedules'] as const }
export const schedulesQuery = () =>
  queryOptions({ queryKey: scheduleKeys.all, queryFn: () => api.get('/api/v1/admin/schedules').then((r) => r.items) })

export function useAccessKeys() {
  return useQuery(accessKeysQuery())
}

/** A new key needs a recent sign-in: it asks "Confirm it's you". */
export function useCreateAccessKey() {
  const queryClient = useQueryClient()
  return useGuardedMutation({
    mutationFn: (body: ApiBody<'post', '/api/v1/admin/access-keys'>) => api.post('/api/v1/admin/access-keys', { body }),
    onSuccess: () => void queryClient.invalidateQueries({ queryKey: accessKeyKeys.all }),
  })
}

export function useRevokeAccessKey() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => api.delete('/api/v1/admin/access-keys/{id}', { path: { id } }),
    // The .strm export runs a pass soon after a key is revoked; it fails when the revoked key is the export's.
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: accessKeyKeys.all })
      void queryClient.invalidateQueries({ queryKey: scheduleKeys.all })
    },
  })
}

/** One entry of the schedule list: a timer, with how its last pass went, or the state of a listener or the mount. The
    list is asked for again every 10 seconds, and every 2 seconds while the mount is being tried, so a change shows
    soon after it happens. All entries share one query. */
export function useSchedule(id: string) {
  return useQuery({
    ...schedulesQuery(),
    select: (items) => items.find((s) => s.id === id),
    refetchInterval: pollWhile<Schedule[]>((items) => !!items?.some((s) => s.mount?.state === 'mounting'), POLL.live, POLL.active),
  })
}

/** The .strm export's timer, with how its last pass went. */
export const useStrmTimer = () => useSchedule(STRM_TIMER)

export function useRebuildStrm() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: () => api.post('/api/v1/admin/exports/strm/rebuild'),
    onSettled: () => {
      jobsChanged(queryClient)
      void queryClient.invalidateQueries({ queryKey: scheduleKeys.all })
    },
  })
}
