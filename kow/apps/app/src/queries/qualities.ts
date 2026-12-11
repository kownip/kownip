import { queryOptions } from '@tanstack/react-query'
import { api } from '@kow/shared'

/* The quality list and the quality profiles. Both are admin reads. */

export const qualitiesQuery = () => queryOptions({ queryKey: ['qualities'], queryFn: () => api.get('/api/v1/admin/qualities') })
export const qualityProfilesQuery = () => queryOptions({ queryKey: ['quality-profiles'], queryFn: () => api.get('/api/v1/admin/quality-profiles') })
