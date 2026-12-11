import type { CSSProperties } from 'react'
import { useNavigate } from 'react-router'
import { SlidersIcon, slideTo, usePhoneLayout } from '@kow/shared'
import { adminPath } from '../router'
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

/** The Settings button on a page's title row (top right). It opens the page's settings view and, while the view is
    open, closes it again and returns to the page. Library, Requests, Releases and Download use it. */
export function SettingsToggle({ open, page, settings, title }: SettingsToggleProps) {
  const navigate = useNavigate() // outside the portal's wrapper: slideTo takes a full path
  // A phone has the section's icon-only settings button (SectionGear) instead, and its page selector (SectionNav).
  if (usePhoneLayout()) return null
  return (
    <button
      type="button"
      className="btn settings-toggle"
      data-material={open ? 'control' : undefined}
      title={title}
      aria-pressed={open}
      style={{ '--on': open ? 1 : 0 } as CSSProperties}
      onClick={() => void slideTo(navigate, adminPath(open ? page : settings), 'cross')}
    >
      <SlidersIcon />
      Settings
    </button>
  )
}
