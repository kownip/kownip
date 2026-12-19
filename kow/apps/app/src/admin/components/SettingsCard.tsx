import { useId, type ReactNode } from 'react'
import { CheckIcon } from '@kow/shared'
import { useLongPress } from '../hooks/useLongPress'
import type { RowModifiers } from '../hooks/useRowSelection'
import './SettingsCard.css'

export interface CardAction {
  /** The accessible name and the tooltip. */
  label: string
  icon: ReactNode
  onPress: () => void
}

/** A card of a list with select mode. While it is on, the whole card selects, and its actions are away. */
export interface CardSelection {
  selecting: boolean
  selected: boolean
  onSelect: (modifiers: RowModifiers) => void
  /** A press and hold on the card enters the mode. */
  onLongPress: () => void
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
  selection?: CardSelection
  children?: ReactNode
}

/** A card on a settings page, as on Sonarr and Radarr: a name, small actions, a status line and a body. The whole card
    opens the editor. The actions and the body keep their own clicks. */
export function SettingsCard({ name, openLabel, onOpen, actions = [], status, selection, children }: SettingsCardProps) {
  const press = useLongPress(() => selection?.onLongPress())
  const selecting = selection?.selecting ?? false
  return (
    <li className="settings-card" data-selected={selection?.selected || undefined} data-selecting={selecting || undefined}>
      <div className="settings-card-head">
        <button
          type="button"
          className="settings-card-open"
          aria-label={selecting ? `Select ${name}` : openLabel}
          aria-pressed={selecting ? selection?.selected : undefined}
          {...(selection ? press.handlers : {})}
          onClick={(event) => {
            if (press.swallowed(event)) return
            if (selection && selecting) selection.onSelect({ shift: event.shiftKey, meta: event.metaKey, ctrl: event.ctrlKey })
            else onOpen()
          }}
        >
          {name}
        </button>
        {selecting && <span className="settings-card-check" aria-hidden="true">{selection?.selected && <CheckIcon />}</span>}
        {!selecting && actions.length > 0 && (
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
