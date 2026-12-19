import type { ReactNode } from 'react'
import { BackIcon } from '@kow/shared'
import { Link } from '../router'
import './Crumb.css'

/** The way back from a page that lies under another (a job under Jobs, a downloader under Clients): the first thing in
    the title row's `title-stack`, above the title. Where the room left of a centred page is wide enough it stands there,
    level with the title. */
export function Crumb({ to, children }: { to: string; children: ReactNode }) {
  return <Link className="crumb" to={to}><BackIcon />{children}</Link>
}
