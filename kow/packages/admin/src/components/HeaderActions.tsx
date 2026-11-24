// A page header's actions on the title row. Up to three show as icon buttons. With more, the two most used (the first
// two given) stay as icons and the rest go into a "More actions" menu. The settings button is always last, at the far
// right.
import type { ReactNode } from 'react'
import { DotsIcon, Menu } from '@kow/shared'
import './HeaderActions.css'

export interface HeaderAction {
  /** The accessible name and tooltip, also the menu row's label. */
  label: string
  icon: ReactNode
  onSelect: () => void
}

/** The most icons the row shows before the rest move into the menu. */
export const HEADER_ICON_MAX = 3

/** `actions` in order of use, the most used first. `settings` is the section's settings button (SettingsToggle or
    SectionGear). */
export function HeaderActions({ actions, settings }: { actions: HeaderAction[]; settings?: ReactNode }) {
  const crowded = actions.length > HEADER_ICON_MAX
  const icons = crowded ? actions.slice(0, 2) : actions
  const rest = crowded ? actions.slice(2) : []
  return (
    <span className="header-actions">
      {icons.map((a) => (
        <button key={a.label} type="button" className="icon-btn" data-material="control" aria-label={a.label} title={a.label} onClick={a.onSelect}>{a.icon}</button>
      ))}
      {rest.length > 0 && (
        <Menu label="More actions" triggerLabel="More actions" triggerClassName="icon-btn" triggerMaterial="control"
          items={rest.map((a) => ({ label: a.label, icon: a.icon, onSelect: a.onSelect }))}><DotsIcon /></Menu>
      )}
      {settings}
    </span>
  )
}
