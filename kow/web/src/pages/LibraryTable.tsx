/* The name button is the keyboard path into the drawer; clicking anywhere else on the row is a
   pointer shortcut for the same action, so the row itself carries no key handler. */
import { Menu, type MenuEntry } from '../components/Menu'
import { DotsIcon } from '../components/icons'
import {
  activeJob,
  cancelJob,
  formatSize,
  libraryState,
  refreshMetadata,
  scanLibrary,
  type LibraryKind,
  type LibraryState,
  type MockJob,
  type MockLibrary,
} from '../mock/libraryStore'
import { when } from './librariesModel'

const num = (n: number) => n.toLocaleString('en-GB')

const STATE_LABEL: Record<LibraryState, string> = {
  scanned: 'Scanned',
  new: 'Never scanned',
  queued: 'Queued',
  scanning: 'Scanning',
  matching: 'Matching metadata',
  failed: 'Failed files',
  canceled: 'Canceled',
}

const JOB_LABEL: Record<MockJob['state'], string> = {
  queued: 'Queued',
  running: 'Running',
  succeeded: 'Succeeded',
  failed: 'Failed',
  canceled: 'Canceled',
}

function MockTag() {
  return <span className="mock-tag">Mock</span>
}

const Dash = () => <span className="dash" aria-label="none">—</span>

/** One shape per state, as on the live page, so colour is never the only signal. */
function Shape({ state }: { state: LibraryState | MockJob['state'] }) {
  switch (state) {
    case 'queued':
      return (
        <svg viewBox="0 0 10 10" aria-hidden="true">
          <circle cx="5" cy="5" r="4" fill="none" stroke="currentColor" strokeWidth="1.4" />
          <path d="M5 2.6V5l1.8 1.2" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
        </svg>
      )
    case 'scanning':
    case 'matching':
    case 'running':
      return (
        <svg viewBox="0 0 10 10" aria-hidden="true">
          <circle cx="5" cy="5" r="3.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
          <path d="M5 1.5a3.5 3.5 0 0 1 0 7z" fill="currentColor" />
        </svg>
      )
    case 'failed':
      return (
        <svg viewBox="0 0 10 10" aria-hidden="true">
          <path d="M5 1 9.5 9h-9z" fill="currentColor" />
        </svg>
      )
    case 'canceled':
      return (
        <svg viewBox="0 0 10 10" aria-hidden="true">
          <circle cx="5" cy="5" r="4" fill="none" stroke="currentColor" strokeWidth="1.4" />
          <path d="M2.6 7.4 7.4 2.6" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" />
        </svg>
      )
    case 'new':
      return (
        <svg viewBox="0 0 10 10" aria-hidden="true">
          <circle cx="5" cy="5" r="3.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
        </svg>
      )
    case 'scanned':
    case 'succeeded':
      return (
        <svg viewBox="0 0 10 10" aria-hidden="true">
          <circle cx="5" cy="5" r="4" fill="currentColor" />
        </svg>
      )
  }
}

export function LibraryPill({ state }: { state: LibraryState }) {
  return (
    <span className={`pill${state === 'failed' ? ' neg' : ''}`}>
      <Shape state={state} />
      {STATE_LABEL[state]}
    </span>
  )
}

export function JobPill({ job }: { job: MockJob }) {
  return (
    <span className={`pill${job.state === 'failed' ? ' neg' : ''}`}>
      <Shape state={job.state} />
      {JOB_LABEL[job.state]}
    </span>
  )
}

function Progress({ job, library }: { job: MockJob | undefined; library: string }) {
  if (!job) return <Dash />
  if (job.state === 'queued') return <span className="mock-wait">Waiting in queue</span>
  const p = job.progress
  if (!p) return <Dash />
  if (p.phase === 'walking') {
    return <span className="mock-walk">Walking files · {num(p.found)} found</span>
  }
  const done = p.phase === 'probing' ? p.probed : p.done
  const total = p.phase === 'probing' ? p.toProbe : p.total
  const pct = total > 0 ? (done / total) * 100 : 0
  return (
    <div className="mock-bar">
      <div className="bar-l">
        <span>{num(done)} of {num(total)}</span>
        <span>{Math.round(pct)}%</span>
      </div>
      <div
        className="bar"
        role="progressbar"
        aria-label={`${library} progress`}
        aria-valuenow={Math.round(pct)}
        aria-valuemin={0}
        aria-valuemax={100}
      >
        <i style={{ width: `${pct}%` }} />
      </div>
    </div>
  )
}

const MOVIE_COLS = (
  <colgroup>
    <col className="mv-name" /><col className="mv-items" /><col className="mv-size" /><col className="mv-unmatched" />
    <col className="mv-notprobed" /><col className="mv-last" /><col className="mv-progress" /><col className="mv-state" /><col className="mv-act" />
  </colgroup>
)

const SHOW_COLS = (
  <colgroup>
    <col className="sh-name" /><col className="sh-series" /><col className="sh-seasons" /><col className="sh-episodes" />
    <col className="sh-size" /><col className="sh-unmatched" /><col className="sh-last" /><col className="sh-progress" /><col className="sh-state" /><col className="sh-act" />
  </colgroup>
)

function Head({ kind }: { kind: LibraryKind }) {
  return (
    <thead>
      <tr>
        <th>Library</th>
        {kind === 'movies' ? (
          <>
            <th className="n">Items <MockTag /></th>
            <th className="n">Size <MockTag /></th>
            <th className="n">Unmatched <MockTag /></th>
            <th className="n mock-gap">Not probed <MockTag /></th>
          </>
        ) : (
          <>
            <th className="n">Series <MockTag /></th>
            <th className="n">Seasons <MockTag /></th>
            <th className="n">Episodes <MockTag /></th>
            <th className="n">Size <MockTag /></th>
            <th className="n mock-gap">Unmatched <MockTag /></th>
          </>
        )}
        <th>Last scan</th>
        <th>Progress</th>
        <th>State <MockTag /></th>
        <th><span className="sr">Actions</span></th>
      </tr>
    </thead>
  )
}

interface LibraryTableProps {
  kind: LibraryKind
  libraries: MockLibrary[]
  jobs: MockJob[]
  now: Date
  onOpen: (id: string) => void
  onEdit: (id: string) => void
  onRemove: (id: string) => void
}

export function LibraryTable({ kind, libraries, jobs, now, onOpen, onEdit, onRemove }: LibraryTableProps) {
  return (
    <table className="mock-table">
      {kind === 'movies' ? MOVIE_COLS : SHOW_COLS}
      <Head kind={kind} />
      <tbody>
        {libraries.map((lib) => {
          const active = activeJob(lib.id, jobs)
          const state = libraryState(lib, jobs)
          const counts = lib.counts
          const items: MenuEntry[] = [
            { label: 'Scan library', onSelect: () => scanLibrary(lib.id) },
            { label: 'Refresh metadata', onSelect: () => refreshMetadata(lib.id) },
            ...(active ? [{ label: 'Cancel job', onSelect: () => cancelJob(active.id) }] : []),
            'separator',
            { label: 'Edit library', onSelect: () => onEdit(lib.id) },
            { label: 'Remove library', onSelect: () => onRemove(lib.id) },
          ]
          return (
            <tr
              key={lib.id}
              onClick={(e) => {
                if ((e.target as Element).closest('.mock-act')) return
                onOpen(lib.id)
              }}
            >
              <td className="name">
                <button type="button" className="nm" onClick={() => onOpen(lib.id)}>{lib.name}</button>
                <span className="p mono" title={lib.rootPath}>{lib.rootPath}</span>
                <span className="mock-meta2">
                  {kind === 'movies'
                    ? `${num(counts.items ?? 0)} items · ${formatSize(lib.sizeBytes)} · ${num(lib.unmatched)} unmatched · ${num(lib.notProbed)} not probed`
                    : `${num(counts.series ?? 0)} series · ${num(counts.seasons ?? 0)} seasons · ${num(counts.episodes ?? 0)} episodes · ${formatSize(lib.sizeBytes)} · ${num(lib.unmatched)} unmatched`}
                  <span className="mock-meta2-scan">
                    {lib.lastScanAt ? `Last scan ${when(lib.lastScanAt, now)}` : 'Never scanned'}
                  </span>
                </span>
              </td>
              {kind === 'movies' ? (
                <>
                  <td className="n" data-label="Items">{num(counts.items ?? 0)}</td>
                  <td className="n" data-label="Size">{formatSize(lib.sizeBytes)}</td>
                  <td className="n mock-secondary" data-label="Unmatched">{num(lib.unmatched)}</td>
                  <td className="n mock-secondary mock-gap" data-label="Not probed">{num(lib.notProbed)}</td>
                </>
              ) : (
                <>
                  <td className="n" data-label="Series">{num(counts.series ?? 0)}</td>
                  <td className="n" data-label="Seasons">{num(counts.seasons ?? 0)}</td>
                  <td className="n" data-label="Episodes">{num(counts.episodes ?? 0)}</td>
                  <td className="n" data-label="Size">{formatSize(lib.sizeBytes)}</td>
                  <td className="n mock-secondary mock-gap" data-label="Unmatched">{num(lib.unmatched)}</td>
                </>
              )}
              <td className="mock-last dim" data-label="Last scan" title={lib.lastScanAt}>
                {lib.lastScanAt ? when(lib.lastScanAt, now) : <Dash />}
              </td>
              <td className="mock-progress" data-label="Progress">
                <Progress job={active} library={lib.name} />
              </td>
              <td className="state" data-label="State">
                <LibraryPill state={state} />
              </td>
              <td className="mock-act">
                <Menu
                  label={`Actions for ${lib.name}`}
                  triggerClassName="icon-btn row-menu"
                  triggerLabel={`Actions for ${lib.name}`}
                  items={items}
                >
                  <DotsIcon />
                </Menu>
              </td>
            </tr>
          )
        })}
      </tbody>
    </table>
  )
}
