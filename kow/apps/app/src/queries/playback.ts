import { queryOptions } from '@tanstack/react-query'
import { api, on404, type components } from '@kow/shared'

/* Playing an item: the stream, the saved position and the download ahead. */

/** A saved position: of an item, or of an episode in its series' progress. */
export type Progress = Pick<components['schemas']['Progress'], 'position_ms' | 'duration_ms' | 'watched'>
export type PlaybackRequest = components['schemas']['PlaybackRequest']

export const startPlayback = (id: string, body: PlaybackRequest) =>
  api.post('/api/v1/items/{id}/playback', { path: { id }, body })

/** Ends a playback session. `keepalive`, so it is sent also while the page closes. */
export const stopPlayback = (sessionId: string) =>
  api.delete('/api/v1/playback/sessions/{id}', { path: { id: sessionId }, keepalive: true })

/** A signed link to the original file of a movie or an episode, relative to the server. */
export const fileDownload = (id: string) => api.post('/api/v1/files/{id}/download', { path: { id } })

/** The saved position, or `null` when there is none. */
export const loadProgress = (id: string) => api.get('/api/v1/items/{id}/progress', { path: { id } }).catch(on404(null))
export const putProgress = (id: string, body: components['schemas']['ProgressUpdate'], keepalive?: boolean) =>
  api.put('/api/v1/items/{id}/progress', { path: { id }, body, keepalive })
export const deleteProgress = (id: string) => api.delete('/api/v1/items/{id}/progress', { path: { id } })

export const fastStartQuery = () =>
  queryOptions({ queryKey: ['fast-start'], queryFn: () => api.get('/api/v1/fast-start', { priority: 'low' }), staleTime: 10 * 60_000 })
export type WarmReason = 'hover' | 'title_open'
export const warmItem = (id: string, reason: WarmReason) => api.post('/api/v1/items/{id}/warm', { path: { id }, query: { reason }, priority: 'low' })
