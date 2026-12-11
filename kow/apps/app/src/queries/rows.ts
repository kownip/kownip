import { queryOptions } from '@tanstack/react-query'
import { api, type ApiQuery } from '@kow/shared'

/** One page of a row (`just_added`, `top_rated`). A filter narrows it. */
export const loadRow = (id: string, query: ApiQuery<'get', '/api/v1/rows/{id}'>, priority?: RequestPriority) =>
  api.get('/api/v1/rows/{id}', { path: { id }, query, priority })

/** The collections that Home shows as shelves. */
export const homeCollectionsQuery = () =>
  queryOptions({ queryKey: ['home-collections'], queryFn: () => api.get('/api/v1/collections', { query: { limit: 6 }, priority: 'low' }), staleTime: 60_000 })
