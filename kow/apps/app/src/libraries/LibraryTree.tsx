import { useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { Link, useLocation, useMatch, useNavigate, useSearchParams } from 'react-router'
import { Collapse, LibrariesIcon, PinIcon, placeOn, ServerIcon, slideTo, StateTriangleIcon } from '@kow/shared'
import { byName, scopePath, serverOf, useLibraries, usePins, useServers } from './model'
import './LibraryTree.css'

/** A server's libraries: at most eight and a half rows tall, the half row showing there is more. Past that it scrolls,
    and an edge fades only while there is something beyond it. */
function ScrollList({ children }: { children: ReactNode }) {
  const list = useRef<HTMLUListElement>(null)
  useLayoutEffect(() => {
    const el = list.current
    if (!el) return
    const edges = () => {
      el.toggleAttribute('data-top', el.scrollTop > 1)
      el.toggleAttribute('data-end', el.scrollTop + el.clientHeight < el.scrollHeight - 1)
    }
    edges()
    el.addEventListener('scroll', edges, { passive: true })
    const watch = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(edges)
    watch?.observe(el)
    return () => { el.removeEventListener('scroll', edges); watch?.disconnect() }
  }, [children])
  return <ul ref={list} className="rt-scroll">{children}</ul>
}

/** Browse's branch of the side rail: Pinned and its libraries, All libraries, then each server with its libraries. */
export function LibraryTree() {
  const onPage = useMatch('/library')
  const inLibrary = useMatch('/library/:id')?.params.id
  const [params] = useSearchParams()
  const scope = onPage ? params.get('scope') ?? 'all' : undefined
  const libs = useLibraries()
  const servers = useServers()
  const { pins } = usePins()
  // Only the server holding the current page starts unfolded (a server's own page, or one of its libraries), so a page
  // opened straight to All libraries has every server folded. Reaching a server later unfolds it and it then stays as left.
  const selected = servers.find((s) => s.id === scope)?.id ?? (inLibrary ? serverOf() : undefined)
  const [chosen, setChosen] = useState<Record<string, boolean>>({})
  const [seen, setSeen] = useState(selected)
  if (seen !== selected) { setSeen(selected); if (selected) setChosen((c) => ({ ...c, [selected]: true })) }
  const pinned = libs.filter((l) => pins.includes(l.id)).sort(byName)
  const row = (to: string, active: boolean, children: ReactNode, off = false, onCurrentClick?: () => void, expanded?: boolean, onGo?: () => void) => (
    <Link className="rt-row" to={to} aria-current={active ? 'page' : undefined} aria-expanded={expanded} data-off={off || undefined} onClick={(event) => {
      if (event.metaKey || event.ctrlKey || event.shiftKey) return
      if (active && onCurrentClick) {
        event.preventDefault()
        onCurrentClick()
        return
      }
      onGo?.()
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
      if (shown) {
        placeOn(el, 'rt', at)
        // A row scrolled partly out of its list takes the capsule's cut edge with it.
        const box = at.closest<HTMLElement>('.rt-scroll')?.getBoundingClientRect()
        const row = at.getBoundingClientRect()
        el.style.setProperty('--rt-cut-t', `${box ? Math.max(0, box.top - row.top) : 0}px`)
        el.style.setProperty('--rt-cut-b', `${box ? Math.max(0, row.bottom - box.bottom) : 0}px`)
      }
      el.style.setProperty('--rt-on', shown ? '1' : '0')
      requestAnimationFrame(() => el.setAttribute('data-ready', ''))
    }
    settle()
    let quiet: number | undefined
    const onScroll = () => { // the capsule follows the scrolling row at once, with no glide
      el.setAttribute('data-scrolling', '')
      settle()
      clearTimeout(quiet)
      quiet = window.setTimeout(() => el.removeAttribute('data-scrolling'), 120)
    }
    el.addEventListener('scroll', onScroll, true)
    const watch = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(settle) // folding a server moves the rows under it
    watch?.observe(el)
    return () => { watch?.disconnect(); el.removeEventListener('scroll', onScroll, true); clearTimeout(quiet) }
  }, [scope, inLibrary, search, chosen, libs.length, servers.length, pins.length])
  // The chosen library is brought into view when its server's list scrolls.
  useLayoutEffect(() => {
    const at = nav.current?.querySelector<HTMLElement>('a.rt-row[aria-current="page"]')
    const list = at?.closest<HTMLElement>('.rt-scroll')
    if (!at || !list) return
    const row = at.getBoundingClientRect()
    const box = list.getBoundingClientRect()
    if (row.top < box.top) list.scrollTop += row.top - box.top - 3
    else if (row.bottom > box.bottom) list.scrollTop += row.bottom - box.bottom + 3
  }, [inLibrary, libs.length])
  return (
    <nav ref={nav} className="rt" aria-label="Libraries" data-own-capsule="">
      <span className="rt-pill" aria-hidden="true" />
      <ul>
        <li>{row(scopePath('pinned'), scope === 'pinned', <><PinIcon /><span className="rt-name">Pinned</span><span className="rt-n">{pinned.length}</span></>)}
          {pinned.length > 0 && <ul>{pinned.map((l) => lib(l.id, l.name))}</ul>}</li>
        <li>{row(scopePath('all'), scope === 'all', <><LibrariesIcon /><span className="rt-name">All libraries</span></>)}</li>
        {servers.map((s) => {
          const open = chosen[s.id] ?? s.id === selected
          const mine = libs.filter(() => serverOf() === s.id).sort(byName)
          const toggle = () => setChosen((c) => ({ ...c, [s.id]: !open }))
          return (
            <li key={s.id}>
              <div className="rt-server">
                {row(scopePath(s.id), scope === s.id, <><ServerIcon /><span className="rt-name">{s.name}</span>{!s.online && <><StateTriangleIcon /><span className="sr">Offline</span></>}<span className="rt-n">{mine.length}</span></>, !s.online, toggle, open, () => setChosen((c) => ({ ...c, [s.id]: true })))}
              </div>
              {mine.length > 0 && <Collapse open={open}><ScrollList>{mine.map((l) => lib(l.id, l.name))}</ScrollList></Collapse>}
            </li>
          )
        })}
      </ul>
    </nav>
  )
}
