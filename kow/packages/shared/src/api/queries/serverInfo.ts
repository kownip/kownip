import { queryOptions } from '@tanstack/react-query'
import { request } from '../request'
import type { components } from '../schema'

export const serverInfoKeys = { all: ['server-info'] as const }

/** What the server says it is and offers. The answer changes rarely, so it stays fresh for five minutes. */
export const serverInfoQuery = () =>
  queryOptions({
    queryKey: serverInfoKeys.all,
    queryFn: () => request<components['schemas']['ServerInfo']>('/api/v1/server'),
    staleTime: 300_000,
  })
