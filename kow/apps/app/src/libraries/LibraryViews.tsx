import { Link } from 'react-router'
import { FoldToggle, Pill, PosterStrip, ServerIcon, Surface } from '@kow/shared'
import { LibraryActions } from './LibraryActions'
import { agoText, countText, titleCount, useRecentTitles, type Group, type Library, type Server } from './model'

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
      {recent.data && recent.data.length > 0 && <PosterStrip label={`Recently added to ${lib.name}`} items={recent.data} />}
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

function Shelf({ lib, v }: { lib: Library; v: ViewProps }) {
  const recent = useRecentTitles(lib.id, 12)
  const more = Math.max(0, (titleCount(lib) ?? 0) - (recent.data?.length ?? 0))
  return (
    <section className="lb-shelf">
      <div className="lb-shelf-head"><Link to={`/library/${lib.id}`}><b>{lib.name}</b></Link><span className="lb-sub">{countText(lib)}</span><LibraryActions lib={lib} pinned={v.isPinned(lib.id)} onPin={() => v.onPin(lib.id)} onInfo={() => v.onInfo(lib, v.serverOf(lib))} /></div>
      {recent.data && recent.data.length > 0
        ? <PosterStrip label={lib.name} items={recent.data} end={<Link to={`/library/${lib.id}`}>Open {lib.name}{more > 0 ? ` · ${more.toLocaleString('en-US')} more` : ''}</Link>} />
        : <p className="lb-sub">{recent.isPending ? 'Loading titles…' : 'Nothing here yet.'}</p>}
    </section>
  )
}

/** Shelves: a strip of recent titles per library. */
export function ShelvesView({ v }: { v: ViewProps }) {
  return (
    <div className="lb-shelves">
      {v.groups.map((g) => (
        <div key={g.server?.id ?? 'flat'}>
          <GroupHead group={g} v={v} />
          {shown(g, v) && g.libs.map((l) => <Shelf key={l.id} lib={l} v={v} />)}
        </div>
      ))}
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
