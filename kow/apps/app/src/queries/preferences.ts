import { queryOptions } from '@tanstack/react-query'
import { api, on404, type components } from '@kow/shared'

type PreferenceDoc = components['schemas']['PreferenceUpdate']['value']

/** A preference document of the user, or `undefined` when none is stored. moss stores a document as it is: the part of
    kow that writes one knows its shape and names it here. */
export const loadPreference = <T extends PreferenceDoc>(key: string): Promise<T | undefined> =>
  api.get('/api/v1/me/preferences/{key}', { path: { key } }).then((stored) => stored.value as T, on404(undefined))
export const savePreference = (key: string, value: PreferenceDoc) => api.put('/api/v1/me/preferences/{key}', { path: { key }, body: { value } })

/** The audio and subtitle languages that the files of a series have. */
export const seriesLanguagesQuery = (id: string) =>
  queryOptions({ queryKey: ['series-languages', id], queryFn: () => api.get('/api/v1/series/{id}/languages', { path: { id } }) })
