import { queryOptions } from '@tanstack/react-query'
import { ApiError, api, on404, type components } from '@kow/shared'

export type PreferenceDoc = components['schemas']['PreferenceUpdate']['value']

/** A preference document of the user, or `undefined` when none is stored. moss stores a document as it is: the part of
    kow that writes one knows its shape and names it here. */
export const loadPreference = <T extends PreferenceDoc>(key: string): Promise<T | undefined> =>
  api.get('/api/v1/me/preferences/{key}', { path: { key } }).then((stored) => stored.value as T, on404(undefined))
/** The document of a key that follows the user, or `undefined` when moss has none (404 `no_preference`). Any other failure,
    a 404 `unknown_preference` too, is thrown: it is not "nothing stored". */
export const loadFollowedPreference = <T extends PreferenceDoc>(key: string): Promise<T | undefined> =>
  api.get('/api/v1/me/preferences/{key}', { path: { key } }).then((stored) => stored.value as T, (err: unknown) => {
    if (err instanceof ApiError && err.status === 404 && err.code === 'no_preference') return undefined
    throw err
  })
export const savePreference = (key: string, value: PreferenceDoc) => api.put('/api/v1/me/preferences/{key}', { path: { key }, body: { value } })

/** The audio and subtitle languages that the files of a series have. */
export const seriesLanguagesQuery = (id: string) =>
  queryOptions({ queryKey: ['series-languages', id], queryFn: () => api.get('/api/v1/series/{id}/languages', { path: { id } }) })
