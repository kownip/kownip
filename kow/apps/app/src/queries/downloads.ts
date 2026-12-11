import { queryOptions } from '@tanstack/react-query'
import { api, type ApiAnswer } from '@kow/shared'

/* The downloads of a title and the actions on a grab. The portal uses the actions too. */

export type TitleAcquisitionList = ApiAnswer<'get', '/api/v1/titles/{id}/acquisition'>

/** `all` is for an action that does not know which title it changed (a grab from Manual Search). */
export const titleAcquisitionKeys = { all: ['title-acquisition'] as const, title: (id: string) => ['title-acquisition', id] as const }
export const titleAcquisitionQuery = (id: string) =>
  queryOptions({ queryKey: titleAcquisitionKeys.title(id), queryFn: () => api.get('/api/v1/titles/{id}/acquisition', { path: { id } }) })

/** Pause an open download in its client (`QueueEntry.can_pause`). `live.status` is `paused` after the next poll. */
export const pauseGrab = (id: string) => api.post('/api/v1/admin/grabs/{id}/pause', { path: { id } })
/** Resume a paused download in its client. */
export const resumeGrab = (id: string) => api.post('/api/v1/admin/grabs/{id}/resume', { path: { id } })
/** Try again to import a download that finished but could not be imported. */
export const retryGrabImport = (id: string) => api.post('/api/v1/admin/grabs/{id}/import', { path: { id } })
/** Stop a download. `blocklist` true also blocks its release, and moss searches for another one. */
export const removeGrab = (id: string, blocklist?: boolean) => api.delete('/api/v1/admin/grabs/{id}', { path: { id }, query: { blocklist } })
