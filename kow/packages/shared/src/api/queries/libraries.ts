import { queryOptions } from '@tanstack/react-query'
import { api } from '../client'

export const libraryKeys = { all: ['libraries'] as const }

/** The libraries the user may see, in moss's order. */
export const listLibraries = () => api.get('/api/v1/libraries')
export const librariesQuery = () => queryOptions({ queryKey: libraryKeys.all, queryFn: () => listLibraries() })
