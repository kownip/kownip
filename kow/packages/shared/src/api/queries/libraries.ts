import { queryOptions } from '@tanstack/react-query'
import { request } from '../request'
import type { components } from '../schema'

export type LibraryList = { items: components['schemas']['Library'][] }

export const libraryKeys = { all: ['libraries'] as const }

/** The libraries the user may see, in moss's order. */
export const librariesQuery = () =>
  queryOptions({ queryKey: libraryKeys.all, queryFn: () => request<LibraryList>('/api/v1/libraries') })
