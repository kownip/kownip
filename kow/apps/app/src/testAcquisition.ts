import { QueryClient, type QueryClientConfig } from '@tanstack/react-query'
import { serverInfoKeys } from '@kow/shared'

/* Test-only. */

/** A query client that already has the server's answer: it finds and downloads new media (`useAcquisition`). */
export function acquisitionClient(config?: QueryClientConfig): QueryClient {
  const client = new QueryClient(config)
  client.setQueryData(serverInfoKeys.all, { acquisition: true })
  return client
}
