import type { CSSProperties } from 'react'
import { useNavigate } from 'react-router'
import { SlidersIcon, slideTo, usePhoneLayout } from '@kow/shared'
import { adminPath } from '../router'
import './SectionNav.css'
import './SettingsToggle.css'

interface SettingsToggleProps {
  /** True on the settings view: the button is lit and goes back to the page. */
  open: boolean
  /** The page, as the portal names it (`/library`). */
  page: string
  /** The settings view (`/library/settings`). */
  settings: string
  /** The tooltip (`Library settings`). */
  title: string
}

/** A page's Settings button, at the right end of the title row: the sliders with the word, and on a phone the icon
    alone. `open` is for a button that switches between the page and its settings view; without it the button opens a
    dialog. */
export function SettingsButton({ title, open, onClick }: { title: string; open?: boolean; onClick: () => void }) {
  const phone = usePhoneLayout()
  const pressed = open === undefined ? { 'aria-haspopup': 'dialog' as const } : { 'aria-pressed': open }
  if (phone) {
    return (
      <button type="button" className="icon-btn section-gear" data-material="control" aria-label={title} title={title} {...pressed} onClick={onClick}>
        <SlidersIcon />
      </button>
    )
  }
  return (
    <button
      type="button"
      className="btn settings-toggle"
      data-material={open ? 'control' : undefined}
      title={title}
      {...pressed}
      style={{ '--on': open ? 1 : 0 } as CSSProperties}
      onClick={onClick}
    >
      <SlidersIcon />
      Settings
    </button>
  )
}

/** The Settings button of a page with a settings view. It opens the view and, while the view is open, closes it again
    and returns to the page. Library, Requests, Playback and Jobs use it. */
export function SettingsToggle({ open, page, settings, title }: SettingsToggleProps) {
  const navigate = useNavigate() // outside the portal's wrapper: slideTo takes a full path
  // A phone has the section's icon-only settings button (SectionGear) instead, and its page selector (SectionNav).
  if (usePhoneLayout()) return null
  return <SettingsButton title={title} open={open} onClick={() => void slideTo(navigate, adminPath(open ? page : settings), 'cross')} />
}
