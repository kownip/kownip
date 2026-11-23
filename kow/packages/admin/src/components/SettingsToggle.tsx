import type { CSSProperties } from 'react'
import { useNavigate } from 'react-router'
import { SlidersIcon, slideTo } from '@kow/shared'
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

/** A button on a page's title row that opens one of the page's other pages (`/download/history`) and, while that page
    is open, goes back to the page. It looks like the Settings button, without the icon. */
export function PageToggle({ open, page, target, label }: { open: boolean; page: string; target: string; label: string }) {
  const navigate = useNavigate()
  return (
    <button
      type="button"
      className="btn settings-toggle"
      data-material={open ? 'control' : undefined}
      aria-pressed={open}
      onClick={() => void slideTo(navigate, adminPath(open ? page : target), 'cross')}
    >
      {label}
    </button>
  )
}
