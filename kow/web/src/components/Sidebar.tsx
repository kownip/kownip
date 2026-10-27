import { NavLink } from 'react-router'
import { NavIcon, type NavIconName } from './icons'
import './Sidebar.css'

type Item = { icon: NavIconName; label: string; to: string } | null

const ITEMS: Item[] = [
  { icon: 'dashboard', label: 'Dashboard', to: '/dashboard' },
  { icon: 'libraries', label: 'Libraries', to: '/libraries' },
  { icon: 'inspector', label: 'Inspector', to: '/inspector' },
  null,
  { icon: 'policy', label: 'Policy', to: '/policy' },
  { icon: 'acquisition', label: 'Acquisition', to: '/acquisition' },
  { icon: 'users', label: 'Users', to: '/users' },
  null,
  { icon: 'logs', label: 'Logs', to: '/logs' },
  { icon: 'apidocs', label: 'API docs', to: '/api-docs' },
]

export function Sidebar() {
  return (
    <nav className="rail" id="main-nav" aria-label="Main">
      <ul className="rail-list">
        {ITEMS.map((item, n) =>
          item ? (
            <li key={item.to} className={item.icon}>
              <NavLink to={item.to} aria-label={item.label}>
                <NavIcon name={item.icon} />
                <span className="lbl">{item.label}</span>
                <span className="tip" aria-hidden="true">
                  {item.label}
                </span>
              </NavLink>
            </li>
          ) : (
            <li key={`gap${n}`} className="gap" aria-hidden="true" />
          ),
        )}
      </ul>
    </nav>
  )
}
