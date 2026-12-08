/* Other apps read the library: access keys (`/api/v1/admin/access-keys`), the last pass and rebuild of the .strm
   export, and the state of the NFS export and the library mount (entries of `/api/v1/admin/schedules`). A new key's secret is never kept in a query: the create call returns it once to the caller. */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { request, type components } from '@kow/shared'
import { jobsChanged } from '../../changed'

export type AccessKey = components['schemas']['AccessKey']
export type AccessKeyCreated = components['schemas']['AccessKeyCreated']
export type Schedule = components['schemas']['Schedule']
export type RunStatus = components['schemas']['RunStatus']
export type JobStarted = components['schemas']['JobStarted']
export type ListenerStatus = components['schemas']['ListenerStatus']
export type MountStatus = components['schemas']['MountStatus']

const KEYS = '/api/v1/admin/access-keys'
/** The timer id of the .strm export in the schedule list. */
export const STRM_TIMER = 'export.strm'
/** The NFS export's entry (its `listener`) and the library mount's (its `mount`). */
export const NFS_TIMER = 'export.nfs'
export const MOUNT_TIMER = 'export.mount'

export function useAccessKeys() {
  return useQuery({
    queryKey: ['access-keys'],
    queryFn: () => request<components['schemas']['AccessKeyList']>(KEYS).then((r) => r.items),
  })
}

export function useCreateAccessKey() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (input: { name: string; user_id: string }) => request<AccessKeyCreated>(KEYS, { method: 'POST', body: input }),
    onSuccess: () => void queryClient.invalidateQueries({ queryKey: ['access-keys'] }),
  })
}

export function useRevokeAccessKey() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => request<void>(`${KEYS}/${encodeURIComponent(id)}`, { method: 'DELETE' }),
    // The .strm export runs a pass soon after a key is revoked; it fails when the revoked key is the export's.
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ['access-keys'] })
      void queryClient.invalidateQueries({ queryKey: ['schedules'] })
    },
  })
}

/** One entry of the schedule list: a timer, with how its last pass went, or the state of a listener or the mount. The
    list is asked for again every 10 seconds, and every 2 seconds while the mount is being tried, so a change shows
    soon after it happens. All entries share one query. */
export function useSchedule(id: string) {
  return useQuery({
    queryKey: ['schedules'],
    queryFn: () => request<{ items: Schedule[] }>('/api/v1/admin/schedules').then((r) => r.items),
    select: (items) => items.find((s) => s.id === id),
    refetchInterval: (query) => (query.state.data?.some((s) => s.mount?.state === 'mounting') ? 2000 : 10_000),
  })
}

/** The .strm export's timer, with how its last pass went. */
export const useStrmTimer = () => useSchedule(STRM_TIMER)

export function useRebuildStrm() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: () => request<JobStarted>('/api/v1/admin/exports/strm/rebuild', { method: 'POST' }),
    onSettled: () => {
      jobsChanged(queryClient)
      void queryClient.invalidateQueries({ queryKey: ['schedules'] })
    },
  })
}
