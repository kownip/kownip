// The reads and writes of a title request (the quick info card and the Request dialog), the body the dialog sends,
// and the text for moss's refusals.
import type { QueryClient } from '@tanstack/react-query'
import { ApiError, getConfig, request, type components } from '@kow/shared'
import { refusalText } from '../title/titleAdmin'

export type RequestOptions = components['schemas']['RequestOptions']
export type TitleRequest = components['schemas']['TitleRequest']
export type TitleRequestCreated = components['schemas']['TitleRequestCreated']
/** The body of `POST /requests`. Only `metadata_id` is required (the generated type marks the defaulted fields as required). */
export type RequestBody = { metadata_id: string } & Partial<Omit<components['schemas']['TitleRequestInput'], 'metadata_id'>>
export type Monitor = NonNullable<components['schemas']['TitleRequestInput']['monitor']>

export const optionsKey = (metadataId: string) => ['request-options', metadataId] as const
export const MY_REQUESTS_KEY = ['my-requests'] as const

export const loadRequestOptions = (metadataId: string) =>
  request<RequestOptions>(`/api/v1/requests/options?metadata_id=${encodeURIComponent(metadataId)}`)
export const loadMyRequests = () => request<{ items: TitleRequest[] }>('/api/v1/requests')
export const createRequest = (body: RequestBody) => request<TitleRequestCreated>('/api/v1/requests', { method: 'POST', body })

/** Puts the new request records in the caller's request list (so the card shows them at once), then reloads it. */
export function recordCreated(client: QueryClient, created: TitleRequestCreated) {
  const { also_created: more = [], ...first } = created
  client.setQueryData<{ items: TitleRequest[] }>(MY_REQUESTS_KEY, (old) => ({ items: [first, ...more, ...(old?.items ?? [])] }))
  void client.invalidateQueries({ queryKey: MY_REQUESTS_KEY })
  // The title page shows the request in its episode rows.
  void client.invalidateQueries({ queryKey: ['title-acquisition'] })
}

/** The moss servers kow knows. kow talks to one server: the one in `config.json` (`apiBase`), else the page's own. */
export function knownServers(): Array<{ id: string; name: string }> {
  const base = getConfig().apiBase
  let name = base
  try { name = new URL(base || window.location.origin, window.location.href).host } catch { /* keep the raw value */ }
  return [{ id: base, name: name || 'This server' }]
}

/** The request of the caller that is still open for the title, if any: the newest pending, wanted or grabbed one. */
export function openRequest(requests: TitleRequest[] | undefined, metadataId: string): TitleRequest | undefined {
  return requests?.find((r) => r.metadata_id === metadataId && (r.state === 'pending' || r.state === 'wanted' || r.state === 'grabbed'))
}

export const STATE_TEXT: Record<TitleRequest['state'], string> = {
  pending: 'Requested. An administrator must approve it.',
  wanted: 'Requested. kownip is looking for a release.',
  grabbed: 'Requested. The download has started.',
  available: 'It is in the library now.',
  declined: 'The request was declined.',
  cancelled: 'The request was cancelled.',
}

export const MONITORS: Array<{ value: Monitor; label: string }> = [
  { value: 'all', label: 'All Episodes' },
  { value: 'future', label: 'Future Episodes' },
  { value: 'missing', label: 'Missing Episodes' },
  { value: 'existing', label: 'Existing Episodes' },
  { value: 'first', label: 'First Season' },
  { value: 'latest', label: 'Latest Season' },
  { value: 'none', label: 'None' },
]

/** What the Request dialog holds. `profile_id` null follows the library's profile; `client_id` null is automatic. */
export type RequestDraft = {
  library_id: string | null
  profile_id: string | null
  client_id: string | null
  tags: string[]
  folder: string
  search: boolean
  seasons: number[]
  monitor: Monitor
  monitor_new_seasons: 'all' | 'none'
  series_type: 'standard' | 'daily' | 'anime'
  minimum_availability: 'announced' | 'in_cinemas' | 'released'
}

export function draftFrom(o: RequestOptions): RequestDraft {
  const d = o.defaults
  return {
    library_id: d.library_id ?? o.libraries.find((l) => l.default)?.id ?? o.libraries[0]?.id ?? null,
    profile_id: null,
    client_id: null,
    tags: d.tags,
    folder: '',
    search: d.search,
    seasons: d.seasons,
    monitor: (d.monitor as Monitor | null) ?? 'all',
    monitor_new_seasons: (d.monitor_new_seasons as RequestDraft['monitor_new_seasons'] | null) ?? 'all',
    series_type: (d.series_type as RequestDraft['series_type'] | null) ?? 'standard',
    minimum_availability: (d.minimum_availability as RequestDraft['minimum_availability'] | null) ?? 'released',
  }
}

/** The profile a request into the library takes when none is picked. */
export const libraryProfile = (o: RequestOptions, libraryId: string | null) =>
  o.libraries.find((l) => l.id === libraryId)?.profile_id ?? o.defaults.profile_id

/** The body for the draft. The library (and, for a series, the seasons) always go; an advanced field goes only when
    the caller may set it and it differs from moss's default, so a body without changes asks for the defaults. */
export function requestBody(o: RequestOptions, draft: RequestDraft): RequestBody {
  const d = o.defaults
  const body: RequestBody = { metadata_id: o.metadata_id }
  if (draft.library_id) body.library_id = draft.library_id
  const series = o.kind === 'series'
  if (series && o.seasons.length > 0) body.seasons = draft.seasons.toSorted((a, b) => a - b)
  if (!o.advanced) return body
  if (draft.profile_id && draft.profile_id !== libraryProfile(o, draft.library_id)) body.profile_id = draft.profile_id
  if (draft.client_id) body.client_id = draft.client_id
  if (draft.tags.join() !== d.tags.join()) body.tags = draft.tags
  if (draft.folder.trim()) body.folder = draft.folder.trim()
  if (draft.search !== d.search) body.search = draft.search
  if (series) {
    if (draft.monitor !== (d.monitor ?? 'all')) body.monitor = draft.monitor
    if (draft.monitor_new_seasons !== (d.monitor_new_seasons ?? 'all')) body.monitor_new_seasons = draft.monitor_new_seasons
    if (draft.series_type !== (d.series_type ?? 'standard')) body.series_type = draft.series_type
  } else if (draft.minimum_availability !== (d.minimum_availability ?? 'released')) {
    body.minimum_availability = draft.minimum_availability
  }
  return body
}

/** Why moss would refuse the folder name, or null. An empty name is not sent (the library's naming scheme names the
    folder). moss gives the final answer. */
export function folderProblem(raw: string): string | null {
  const name = raw.trim()
  if (!name) return null
  if (name === '.' || name === '..') return 'Error: the folder name cannot be "." or "..".'
  if (/[/\\]/.test(name)) return 'Error: the folder name cannot contain "/" or "\\". Give one folder, not a path.'
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f\u007f]/.test(name)) return 'Error: the folder name cannot contain control characters.'
  if (new TextEncoder().encode(name).length > 255) return 'Error: the folder name is too long (more than 255 bytes).'
  return null
}

const FIELD_NAMES: Record<string, string> = {
  profile_id: 'the quality profile', client_id: 'the download client', tags: 'the tags', folder: 'the folder name',
  search: 'Search now', monitor: 'Monitor', monitor_new_seasons: 'Monitor new seasons', series_type: 'the series type',
  minimum_availability: 'the minimum availability',
}

/** The text for a refused request. */
export function requestRefusal(err: unknown): string {
  if (err instanceof ApiError && err.code === 'missing_permission') {
    const field = (err.details as { field?: unknown } | undefined)?.field
    const what = typeof field === 'string' ? FIELD_NAMES[field] ?? field : undefined
    return what ? `You do not have permission to set ${what}.` : 'You do not have permission to make this request.'
  }
  return refusalText(err, "Couldn't request the title")
}
