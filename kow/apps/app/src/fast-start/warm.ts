import { useQuery } from '@tanstack/react-query'
import { useAcquisition, type components } from '@kow/shared'
import { fastStartQuery, warmItem, type WarmReason } from '../queries/playback'

/* Download ahead: moss fetches the start and end of the file Play would start (Usenet only), so it plays at once.
   kow asks when the pointer rests on a Continue watching card, and when a title page opens. */

export type FastStartClient = components['schemas']['FastStartClient']
export type { WarmReason }

/** When to warm. Off until moss answers, and off when it cannot. Without acquisition nothing is asked. */
export function useFastStart(): FastStartClient | undefined {
  const on = useAcquisition()
  const { data } = useQuery({ ...fastStartQuery(), enabled: on })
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
  warmItem(id, reason).catch(() => {})
}

/** For tests: forget what was sent. */
export function resetWarmed(): void {
  sent.clear()
}
