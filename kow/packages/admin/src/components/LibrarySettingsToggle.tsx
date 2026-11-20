import type { CSSProperties } from 'react'
import { useNavigate } from 'react-router'
import { SlidersIcon, slideTo } from '@kow/shared'
import { adminPath } from '../router'
import { LIBRARY_PATH, LIBRARY_SETTINGS } from './navItems'
import './LibrarySettingsToggle.css'

/** The Settings button on the Library page's title row (top right). It opens the Library settings view and, while the
    view is open, closes it again and returns to the Library page. */
export function LibrarySettingsToggle({ open }: { open: boolean }) {
  const navigate = useNavigate() // outside the portal's wrapper: slideTo takes a full path
  return (
    <button
      type="button"
      className="btn settings-toggle"
      data-material={open ? 'control' : undefined}
      title="Library settings"
      aria-pressed={open}
      style={{ '--on': open ? 1 : 0 } as CSSProperties}
      onClick={() => void slideTo(navigate, adminPath(open ? LIBRARY_PATH : LIBRARY_SETTINGS), 'cross')}
    >
      <SlidersIcon />
      Settings
    </button>
  )
}
