import { useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { Link, useLocation, useMatch, useNavigate, useSearchParams } from 'react-router'
import { Collapse, LibrariesIcon, PinIcon, placeOn, ServerIcon, slideTo, StateTriangleIcon } from '@kow/shared'
import { byName, scopePath, serverOf, useLibraries, usePins, useServers } from './model'
import './LibraryTree.css'

/** Browse's branch of the side rail: Pinned and its libraries, All libraries, then each server with its libraries. */
export function LibraryTree() {
  const onPage = useMatch('/library')
  const inLibrary = useMatch('/library/:id')?.params.id
  const [params] = useSearchParams()
  const scope = onPage ? params.get('scope') ?? 'all' : undefined
  const libs = useLibraries()
  const servers = useServers()
  const { pins } = usePins()
  const [closed, setClosed] = useState<string[]>([])
  const pinned = libs.filter((l) => pins.includes(l.id)).sort(byName)
  const row = (to: string, active: boolean, children: ReactNode, off = false, onCurrentClick?: () => void, expanded?: boolean) => (
    <Link className="rt-row" to={to} aria-current={active ? 'page' : undefined} aria-expanded={expanded} data-off={off || undefined} onClick={(event) => {
      if (event.metaKey || event.ctrlKey || event.shiftKey) return
      if (active && onCurrentClick) {
        event.preventDefault()
        onCurrentClick()
        return
      }
      // Another library's page fades out first; the same page (another scope) fades its own body in.
      if (to.split('?')[0] === pathname) return
      event.preventDefault()
      void slideTo(navigate, to, 'fade')
    }}>{children}</Link>
  )
  const lib = (id: string, name: string) => <li key={id}>{row(`/library/${id}`, id === inLibrary, <span className="rt-name">{name}</span>)}</li>
  // One glass capsule rests under the chosen row and glides to the next, as the side rail's does under its pages.
  const nav = useRef<HTMLElement>(null)
  const { search, pathname } = useLocation()
  const navigate = useNavigate()
  useLayoutEffect(() => {
    const el = nav.current
    if (!el) return
    const settle = () => {
      const at = el.querySelector<HTMLElement>('a.rt-row[aria-current="page"]')
      const shown = !!at && at.offsetWidth > 0 // a folded branch has no room for it
      if (shown) placeOn(el, 'rt', at)
      el.style.setProperty('--rt-on', shown ? '1' : '0')
      requestAnimationFrame(() => el.setAttribute('data-ready', ''))
    }
    settle()
    const watch = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(settle) // folding a server moves the rows under it
    watch?.observe(el)
    return () => watch?.disconnect()
  }, [scope, inLibrary, search, closed, libs.length, servers.length, pins.length])
  return (
    <nav ref={nav} className="rt" aria-label="Libraries">
      <span className="rt-pill" aria-hidden="true" />
      <ul>
        <li>{row(scopePath('pinned'), scope === 'pinned', <><PinIcon /><span className="rt-name">Pinned</span><span className="rt-n">{pinned.length}</span></>)}
          {pinned.length > 0 && <ul>{pinned.map((l) => lib(l.id, l.name))}</ul>}</li>
        <li>{row(scopePath('all'), scope === 'all', <><LibrariesIcon /><span className="rt-name">All libraries</span></>)}</li>
        {servers.map((s) => {
          const open = !closed.includes(s.id)
          const mine = libs.filter(() => serverOf() === s.id).sort(byName)
          const toggle = () => setClosed((c) => c.includes(s.id) ? c.filter((x) => x !== s.id) : [...c, s.id])
          return (
            <li key={s.id}>
              <div className="rt-server">
                {row(scopePath(s.id), scope === s.id, <><ServerIcon /><span className="rt-name">{s.name}</span>{!s.online && <><StateTriangleIcon /><span className="sr">Offline</span></>}<span className="rt-n">{mine.length}</span></>, !s.online, toggle, open)}
              </div>
              {mine.length > 0 && <Collapse open={open}><ul>{mine.map((l) => lib(l.id, l.name))}</ul></Collapse>}
            </li>
          )
        })}
      </ul>
    </nav>
  )
}
