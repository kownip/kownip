import { queryOptions, skipToken } from '@tanstack/react-query'
import { getTitleMetadata } from '../search'

/** A title's stored provider record. An id of `undefined` gives a query that does not run. */
export const titleMetadataKeys = { all: ['title-metadata'] as const, one: (id: string | undefined) => ['title-metadata', id] as const }
export const titleMetadataQuery = (id: string | undefined) =>
  queryOptions({ queryKey: titleMetadataKeys.one(id), queryFn: id === undefined ? skipToken : () => getTitleMetadata(id) })
