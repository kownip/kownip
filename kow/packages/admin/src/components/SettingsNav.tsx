import { NavLink } from '../router'
import './LibrarySettingsNav.css'

/** A page's settings tabs, listed under the page in the side rail while you are on the page (as Library does). A
    page whose settings view has no tabs gets one Settings link. */
export function SettingsNav({ settings, tabs }: { settings: string; tabs: { id: string; label: string }[] }) {
  const links = tabs.length > 0 ? tabs.map((t) => ({ to: `${settings}/${t.id}`, label: t.label })) : [{ to: settings, label: 'Settings' }]
  return (
    <ul className="lib-sub">
      {links.map((link) => (
        <li key={link.to}>
          <NavLink className="lib-sub-link" to={link.to}>{link.label}</NavLink>
        </li>
      ))}
    </ul>
  )
}
