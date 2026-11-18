import { useLayoutEffect, useRef, useState, type CSSProperties, type KeyboardEvent, type PointerEvent } from 'react'
import { Link } from 'react-router'
import { ChevronIcon, Collapse, FoldToggle, Pill, PosterStrip, ServerIcon, Surface, useStored } from '@kow/shared'
import { LibraryActions } from './LibraryActions'
import { agoText, countText, detailText, titleCount, useRecentTitles, type Group, type Library, type Server } from './model'

export interface ViewProps {
  groups: Group[]
  folds: boolean
  folded: string[]
  onFold: (serverId: string) => void
  isPinned: (id: string) => boolean
  onPin: (id: string) => void
  onInfo: (lib: Library, server: Server) => void
  serverOf: (lib: Library) => Server
}

/** A server's heading: foldable when the page lists several servers. */
function GroupHead({ group, v }: { group: Group; v: ViewProps }) {
  const s = group.server
  if (!s) return null
  const open = !v.folded.includes(s.id)
  const label = <><ServerIcon /><b>{s.name}</b><span className="lb-host">{s.host}</span>{!s.online && <Pill tone="negative">Offline</Pill>}<span className="lb-n">{group.libs.length}</span></>
  return v.folds
    ? <FoldToggle className="lb-head" open={open} label={`${open ? 'Hide' : 'Show'} libraries on ${s.name}`} onToggle={() => v.onFold(s.id)}>{label}</FoldToggle>
    : <div className="lb-head">{label}</div>
}

const shown = (group: Group, v: ViewProps) => !group.server || !v.folds || !v.folded.includes(group.server.id)

function Row({ lib, v, selected, onSelect }: { lib: Library; v: ViewProps; selected: boolean; onSelect: () => void }) {
  return (
    <li className="lb-row" data-selected={selected || undefined}>
      <button type="button" className="lb-pick" aria-pressed={selected} onClick={onSelect}><b>{lib.name}</b><span>{countText(lib)}</span></button>
      <LibraryActions lib={lib} pinned={v.isPinned(lib.id)} onPin={() => v.onPin(lib.id)} onInfo={() => v.onInfo(lib, v.serverOf(lib))} />
    </li>
  )
}

function Preview({ lib, v }: { lib: Library; v: ViewProps }) {
  const recent = useRecentTitles(lib.id, 8)
  const ago = agoText(lib.last_scan_at)
  return (
    <Surface className="lb-preview">
      <h2>{lib.name}</h2>
      <p className="lb-sub">{v.serverOf(lib).name} · {countText(lib)}{ago ? ` · scanned ${ago}` : ''}</p>
      <div className="lb-cta"><Link className="btn primary" to={`/library/${lib.id}`}>Open library</Link><button type="button" className="btn" onClick={() => v.onInfo(lib, v.serverOf(lib))}>Get info</button></div>
      {recent.data && recent.data.length > 0 && <PosterStrip label={`Recently added to ${lib.name}`} items={recent.data} focusable />}
      {recent.isPending && <p className="lb-sub" aria-live="polite">Loading titles…</p>}
    </Surface>
  )
}

/** List and preview: libraries by server on the left, the chosen one on the right. */
export function SplitView({ v, selected, onSelect }: { v: ViewProps; selected?: Library; onSelect: (id: string) => void }) {
  return (
    <div className="lb-split">
      <div className="lb-list">
        {v.groups.map((g) => (
          <Surface key={g.server?.id ?? 'flat'} as="section" className="lb-group">
            <GroupHead group={g} v={v} />
            {shown(g, v) && <ul>{g.libs.map((l) => <Row key={l.id} lib={l} v={v} selected={l.id === selected?.id} onSelect={() => onSelect(l.id)} />)}</ul>}
          </Surface>
        ))}
      </div>
      {selected && <Preview lib={selected} v={v} />}
    </div>
  )
}

/** A library as an accordion: its name, a line of facts and its actions in the header, a strip of recent titles inside. */
function Shelf({ lib, v, open, onToggle }: { lib: Library; v: ViewProps; open: boolean; onToggle: () => void }) {
  const recent = useRecentTitles(lib.id, 12, open) // a folded shelf asks for nothing
  const more = Math.max(0, (titleCount(lib) ?? 0) - (recent.data?.length ?? 0))
  const ago = agoText(lib.last_scan_at)
  const end = (
    <Link to={`/library/${lib.id}`} className="lb-end">
      <span className="lb-end-art"><ChevronIcon /><b>Open {lib.name}{more > 0 ? <><br />{more.toLocaleString('en-US')} more</> : null}</b></span>
    </Link>
  )
  return (
    <section className="lb-shelf" data-open={open || undefined} aria-label={lib.name}>
      {/* The whole row folds the shelf for a mouse; the chevron is the control for everyone else. The name is its own link. */}
      {/* eslint-disable-next-line jsx-a11y/click-events-have-key-events, jsx-a11y/no-static-element-interactions -- the chevron button is the keyboard control */}
      <div className="lb-shelf-head" onClick={(e) => { if (!(e.target as HTMLElement).closest('a, button')) onToggle() }}>
        <FoldToggle className="lb-shelf-toggle" open={open} label={`${open ? 'Hide' : 'Show'} ${lib.name}`} onToggle={onToggle} />
        <span className="lb-shelf-text">
          <span className="lb-shelf-line">
            <Link to={`/library/${lib.id}`} className="lb-shelf-link" aria-label={`Open ${lib.name}`}><b>{lib.name}</b><ChevronIcon /></Link>
            <span className="lb-sub">{countText(lib)}</span>
          </span>
          <span className="lb-sub">{[detailText(lib), ago ? `scanned ${ago}` : ''].filter(Boolean).join(' · ')}</span>
        </span>
        <LibraryActions open lib={lib} pinned={v.isPinned(lib.id)} onPin={() => v.onPin(lib.id)} onInfo={() => v.onInfo(lib, v.serverOf(lib))} />
      </div>
      <Collapse open={open}>
        {recent.data && recent.data.length > 0
          ? <PosterStrip label={lib.name} items={recent.data} focusable end={end} />
          : <p className="lb-sub lb-shelf-note">{recent.isPending ? 'Loading titles…' : 'Nothing here yet.'}</p>}
      </Collapse>
    </section>
  )
}

/** The libraries of one list as accordions. All start open. */
function ShelfList({ libs, v }: { libs: Library[]; v: ViewProps }) {
  const [closed, setClosed] = useState<string[]>([])
  const toggle = (id: string) => setClosed((c) => (c.includes(id) ? c.filter((x) => x !== id) : [...c, id]))
  return <div className="lb-shelf-list">{libs.map((l) => <Shelf key={l.id} lib={l} v={v} open={!closed.includes(l.id)} onToggle={() => toggle(l.id)} />)}</div>
}

const PANE = { min: 180, max: 480, start: 240, step: 16 }
const clampPane = (w: number) => Math.min(PANE.max, Math.max(PANE.min, Math.round(w)))

/** The drag handle between the server pane and the shelves: pointer drag, or the arrow keys when focused. */
function PaneHandle({ width, onChange }: { width: number; onChange: (w: number) => void }) {
  const drag = (e: PointerEvent<HTMLDivElement>) => {
    const from = e.clientX
    const start = width
    const el = e.currentTarget
    el.setPointerCapture(e.pointerId)
    const move = (m: globalThis.PointerEvent) => onChange(clampPane(start + m.clientX - from))
    const end = () => { el.removeEventListener('pointermove', move); el.removeEventListener('pointerup', end); el.removeEventListener('pointercancel', end) }
    el.addEventListener('pointermove', move)
    el.addEventListener('pointerup', end)
    el.addEventListener('pointercancel', end)
  }
  const key = (e: KeyboardEvent<HTMLDivElement>) => {
    const d = e.key === 'ArrowLeft' ? -PANE.step : e.key === 'ArrowRight' ? PANE.step : 0
    if (!d && e.key !== 'Home') return
    e.preventDefault()
    e.stopPropagation() // not the page's arrow navigation
    onChange(d ? clampPane(width + d) : PANE.start)
  }
  // A focusable separator is a widget in ARIA (the window splitter pattern); the lint rules do not know that.
  /* eslint-disable jsx-a11y/no-noninteractive-element-interactions, jsx-a11y/no-noninteractive-tabindex */
  return <div className="lb-handle" role="separator" aria-orientation="vertical" aria-label="Resize servers" aria-valuenow={width} aria-valuemin={PANE.min} aria-valuemax={PANE.max} tabIndex={0} onPointerDown={drag} onKeyDown={key} onDoubleClick={() => onChange(PANE.start)} />
  /* eslint-enable jsx-a11y/no-noninteractive-element-interactions, jsx-a11y/no-noninteractive-tabindex */
}

/** Shelves: servers in a pane on the left, the chosen server's libraries as accordions on the right. A page with no
    servers to choose between (a pinned list, a single server) is the accordions alone. */
export function ShelvesView({ v }: { v: ViewProps }) {
  const [pick, setPick] = useState<string>()
  const [width, setWidth] = useStored<number>('kow.libraries.pane', PANE.start)
  const servers = v.groups.filter((g) => g.server)
  const split = useRef<HTMLDivElement>(null)
  // The split fills what is left of the canvas below it, so the pane and the shelves each scroll inside it. Measured
  // against the canvas, and again once the page has settled in and whenever the canvas changes size.
  useLayoutEffect(() => {
    const el = split.current
    const canvas = el?.closest<HTMLElement>('.canvas')
    if (!el || !canvas) return
    const fit = () => {
      const below = el.getBoundingClientRect().top - canvas.getBoundingClientRect().top + canvas.scrollTop
      const pad = parseFloat(getComputedStyle(canvas).paddingBottom) || 0
      el.style.setProperty('--split-h', `${Math.max(360, Math.floor(canvas.clientHeight - below - pad))}px`)
    }
    fit()
    const settle = window.setTimeout(fit, 400)
    const watch = new ResizeObserver(fit)
    watch.observe(canvas)
    return () => { window.clearTimeout(settle); watch.disconnect() }
  }, [servers.length])
  if (servers.length === 0) return <ShelfList libs={v.groups.flatMap((g) => g.libs)} v={v} />
  const current = servers.find((g) => g.server!.id === pick) ?? servers[0]!
  return (
    <div ref={split} className="lb-split lb-split--shelves" style={{ '--pane': `${clampPane(width)}px` } as CSSProperties}>
      <nav className="lb-group lb-servers" aria-label="Servers">
        <ul>
          {servers.map((g) => {
            const s = g.server!
            const selected = s.id === current.server!.id
            return (
              <li key={s.id} className="lb-row" data-selected={selected || undefined}>
                <button type="button" className="lb-pick" aria-pressed={selected} onClick={() => setPick(s.id)}>
                  <b>{s.name}</b>
                  <span>{s.host} · {g.libs.length} {g.libs.length === 1 ? 'library' : 'libraries'}{!s.online ? ' · Offline' : ''}</span>
                </button>
              </li>
            )
          })}
        </ul>
      </nav>
      <PaneHandle width={clampPane(width)} onChange={setWidth} />
      <ShelfList key={current.server!.id} libs={current.libs} v={v} />
    </div>
  )
}

/** Table: every library on a row. Admin columns arrive with the admin slot. */
export function TableView({ v }: { v: ViewProps }) {
  const libs = v.groups.filter((g) => shown(g, v)).flatMap((g) => g.libs)
  return (
    <Surface className="lb-table-wrap">
      <table className="lb-table">
        <thead><tr><th scope="col">Name</th><th scope="col">Server</th><th scope="col">Type</th><th scope="col">Titles</th><th scope="col">Last scan</th><th scope="col"><span className="sr">Actions</span></th></tr></thead>
        <tbody>
          {libs.map((l) => (
            <tr key={l.id}>
              <th scope="row"><Link to={`/library/${l.id}`}>{l.name}</Link></th>
              <td>{v.serverOf(l).name}</td>
              <td>{l.kind === 'movies' ? 'Movies' : 'Shows'}</td>
              <td>{titleCount(l)?.toLocaleString('en-US') ?? '–'}</td>
              <td>{agoText(l.last_scan_at) ?? 'Never'}</td>
              <td><LibraryActions lib={l} pinned={v.isPinned(l.id)} onPin={() => v.onPin(l.id)} onInfo={() => v.onInfo(l, v.serverOf(l))} /></td>
            </tr>
          ))}
        </tbody>
      </table>
    </Surface>
  )
}
