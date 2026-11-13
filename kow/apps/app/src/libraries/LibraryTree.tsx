import { useState, type ReactNode } from 'react'
import { Link, useMatch, useSearchParams } from 'react-router'
import { Collapse, FoldToggle, PinIcon, ServerIcon, StateTriangleIcon } from '@kow/shared'
import { byName, scopePath, serverOf, useLibraries, usePins, useServers } from './model'
import './LibraryTree.css'

/** Browse's branch of the rail: Pinned and its libraries, All libraries, then each server with its libraries. */
export function LibraryTree() {
  const onPage = useMatch('/library')
  const [params] = useSearchParams()
  const scope = onPage ? params.get('scope') ?? 'all' : undefined
  const libs = useLibraries()
  const servers = useServers()
  const { pins } = usePins()
  const [closed, setClosed] = useState<string[]>([])
  const pinned = libs.filter((l) => pins.includes(l.id)).sort(byName)
  const row = (to: string, active: boolean, children: ReactNode, off = false) => (
    <Link className="rt-row" to={to} aria-current={active ? 'page' : undefined} data-off={off || undefined}>{children}</Link>
  )
  const lib = (id: string, name: string) => <li key={id}>{row(`/library/${id}`, false, <span className="rt-name">{name}</span>)}</li>
  return (
    <nav className="rt" aria-label="Libraries">
      <ul>
        <li>{row(scopePath('pinned'), scope === 'pinned', <><PinIcon /><span className="rt-name">Pinned</span><span className="rt-n">{pinned.length}</span></>)}
          {pinned.length > 0 && <ul>{pinned.map((l) => lib(l.id, l.name))}</ul>}</li>
        <li>{row(scopePath('all'), scope === 'all', <span className="rt-name">All libraries</span>)}</li>
        {servers.map((s) => {
          const open = !closed.includes(s.id)
          const mine = libs.filter(() => serverOf() === s.id).sort(byName)
          return (
            <li key={s.id}>
              <div className="rt-server">
                <FoldToggle open={open} label={`${open ? 'Hide' : 'Show'} libraries on ${s.name}`} onToggle={() => setClosed((c) => (open ? [...c, s.id] : c.filter((x) => x !== s.id)))} />
                {row(scopePath(s.id), scope === s.id, <><ServerIcon /><span className="rt-name">{s.name}</span>{!s.online && <><StateTriangleIcon /><span className="sr">Offline</span></>}<span className="rt-n">{mine.length}</span></>, !s.online)}
              </div>
              {mine.length > 0 && <Collapse open={open}><ul>{mine.map((l) => lib(l.id, l.name))}</ul></Collapse>}
            </li>
          )
        })}
      </ul>
    </nav>
  )
}
