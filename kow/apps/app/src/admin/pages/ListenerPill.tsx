/* The state of a server port that kownip listens on (the NFS export, the port for Jellyfin apps), from its entry in the
   schedule list. */
import type { ListenerStatus } from '../api/queries/otherApps'
import { plainReason } from './otherAppsModel'

/** The listener in a pill, with why it does not listen when it is on. */
export function ListenerPill({ on, listener }: { on: boolean; listener: ListenerStatus | undefined }) {
  if (!listener) return null
  const [label, tone] = !on ? ['Off', ''] : listener.listening ? [`Listening on port ${listener.port}`, 'positive'] : ['Not listening', 'negative']
  return (
    <span className="kow-set-desc oa-listener">
      <span className={`pill ${tone}`}>{label}</span>
      {on && listener.error && <span className="oa-listener-error">{plainReason(listener.error)}</span>}
    </span>
  )
}
