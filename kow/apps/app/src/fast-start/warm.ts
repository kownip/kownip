import { useQuery } from '@tanstack/react-query'
import { request, type components } from '@kow/shared'

/* Download ahead: moss fetches the start and end of the file Play would start (Usenet only), so it plays at once.
   kow asks when the pointer rests on a Continue watching card, and when a title page opens. */

export type FastStartClient = components['schemas']['FastStartClient']
export type WarmReason = 'hover' | 'title_open'

/** When to warm. Off until moss answers, and off when it cannot. `on` false skips the request and keeps it off (demo
    titles). */
export function useFastStart(on = true): FastStartClient | undefined {
  const { data } = useQuery({
    queryKey: ['fast-start'],
    queryFn: () => request<FastStartClient>('/api/v1/fast-start', { priority: 'low' }),
    enabled: on,
    staleTime: 10 * 60_000,
    retry: false,
  })
  // A disabled query still returns a cached answer.
  return on ? data : undefined
}

/** The (id, reason) pairs sent in this page session. */
const sent = new Set<string>()

/** Asks moss to warm `id` (a movie, an episode or a series). Each (id, reason) goes once per page session. It does not
    wait and ignores every error: a warm that fails only means a slower start. */
export function warm(id: string, reason: WarmReason): void {
  const key = `${reason}:${id}`
  if (sent.has(key)) return
  sent.add(key)
  request<void>(`/api/v1/items/${encodeURIComponent(id)}/warm?reason=${reason}`, { method: 'POST', priority: 'low' }).catch(() => {})
}

/** For tests: forget what was sent. */
export function resetWarmed(): void {
  sent.clear()
}
