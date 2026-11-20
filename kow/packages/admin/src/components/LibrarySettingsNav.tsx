import { NavLink } from '../router'
import { AREAS, LIBRARY_AREAS } from '../pages/settingsModel'
import { LIBRARY_SETTINGS } from './navItems'
import './LibrarySettingsNav.css'

/** The tabs of the Library settings view, listed under Library in the side rail while the view is open. */
export function LibrarySettingsNav() {
  return (
    <ul className="lib-sub">
      {AREAS.filter((area) => LIBRARY_AREAS.includes(area.id)).map((area) => (
        <li key={area.id}>
          <NavLink className="lib-sub-link" to={`${LIBRARY_SETTINGS}/${area.id}`}>{area.title}</NavLink>
        </li>
      ))}
    </ul>
  )
}
