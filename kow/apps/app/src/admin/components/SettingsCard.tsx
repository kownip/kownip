import { useId, type ReactNode } from 'react'
import './SettingsCard.css'

export interface CardAction {
  /** The accessible name and the tooltip. */
  label: string
  icon: ReactNode
  onPress: () => void
}

interface SettingsCardProps {
  name: string
  /** The accessible name of the button that opens the editor. */
  openLabel: string
  onOpen: () => void
  /** Small buttons at the top right of the card, such as Clone. */
  actions?: CardAction[]
  /** The line under the name: a dot (green when active, amber when it needs a look, grey when muted), then the
      segments. */
  status?: { dot: 'active' | 'warning' | 'muted'; segments: ReactNode[] }
  children?: ReactNode
}

/** A card on a settings page, as on Sonarr and Radarr: a name, small actions, a status line and a body. The whole card
    opens the editor. The actions and the body keep their own clicks. */
export function SettingsCard({ name, openLabel, onOpen, actions = [], status, children }: SettingsCardProps) {
  return (
    <li className="settings-card">
      <div className="settings-card-head">
        <button type="button" className="settings-card-open" aria-label={openLabel} onClick={onOpen}>{name}</button>
        {actions.length > 0 && (
          <span className="settings-card-actions">
            {actions.map((action) => (
              <button key={action.label} type="button" className="icon-btn" aria-label={action.label} title={action.label} onClick={action.onPress}>
                {action.icon}
              </button>
            ))}
          </span>
        )}
      </div>
      {status && (
        <p className="settings-card-status">
          <span className="settings-card-dot" data-dot={status.dot} aria-hidden="true" />
          {status.segments.filter(Boolean).map((segment, index) => (
            <span key={index} className="settings-card-segment">{segment}</span>
          ))}
        </p>
      )}
      {children}
    </li>
  )
}

/** The dashed card that adds an item. */
export function AddCard({ label, icon, onPress }: { label: string; icon: ReactNode; onPress: () => void }) {
  return (
    <li className="settings-card-add-cell">
      <button type="button" className="settings-card settings-card-add" onClick={onPress}>
        {icon} <span>{label}</span>
      </button>
    </li>
  )
}

/** A chip that shows the qualities of a group in a small panel on hover or keyboard focus. */
export function TipChip({ label, count, members, cutoff, title }: { label: string; count: number; members: string[]; cutoff?: boolean; title?: string }) {
  const tipId = useId()
  return (
    <button type="button" className="card-chip card-chip-tip" aria-describedby={tipId} data-cutoff={cutoff || undefined} title={title}>
      <span className="card-chip-text">{label}</span>
      <span className="card-chip-count">+{count}</span>
      <span id={tipId} role="tooltip" data-material="tip" className="card-tip">
        {members.map((member) => <span key={member} className="card-chip">{member}</span>)}
      </span>
    </button>
  )
}
