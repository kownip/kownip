import {
  ApiError,
  type ActivityEvent,
  type Dashboard as DashboardData,
  type Job,
  type Library,
  type LibraryCounts,
} from '../api/client'
import { useDashboard } from '../api/hooks'
import { Panel } from '../components/Panel'
import { Rows } from '../components/Rows'
import { PendingTile, Tile } from '../components/Tile'
import './pages.css'

function describeError(error: unknown): string {
  if (!(error instanceof ApiError)) return 'unreachable'
  return error.code && error.code !== 'unknown'
    ? `${error.code} (${error.status})`
    : `HTTP ${error.status}`
}

function when(iso: string | undefined): string {
  if (!iso) return 'never'
  const d = new Date(iso)
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString()
}

function jobSummary(job: Job): string {
  const p = job.state === 'running' ? job.progress : undefined
  if (job.state === 'failed') return job.error ?? 'failed'
  if (p && 'phase' in p) return `${p.phase}: ${p.probed} of ${p.to_probe} probed, ${p.found} found`
  if (p && 'done' in p) return `${p.done} of ${p.total}`
  const r = job.result
  if (r && 'added' in r) return `${r.added} added, ${r.removed} removed, ${r.failed.length} failed`
  if (r && 'matched' in r) return `${r.matched} matched, ${r.unmatched} unmatched, ${r.failed} failed`
  return ''
}

function pillClass(state: Job['state']): string {
  if (state === 'succeeded') return 'pill positive'
  if (state === 'failed') return 'pill negative'
  if (state === 'running') return 'pill warning'
  return 'pill neutral'
}

function uptime(seconds: number): string {
  const d = Math.floor(seconds / 86400)
  const h = Math.floor((seconds % 86400) / 3600)
  const m = Math.floor((seconds % 3600) / 60)
  if (d > 0) return `${d}d ${h}h`
  if (h > 0) return `${h}h ${m}m`
  return `${m}m`
}

function sum(counts: LibraryCounts[], key: 'files' | 'unprobed' | 'unmatched'): number {
  return counts.reduce((n, c) => n + c[key], 0)
}

function Tiles({ data }: { data: DashboardData }) {
  const counts = data.library_counts
  const healthy = data.health.status === 'ok'
  const figure = (key: 'files' | 'unprobed' | 'unmatched') =>
    counts ? sum(counts, key).toLocaleString() : '—'
  const countNote = counts ? undefined : 'Counts unavailable'
  return (
    <div className="tiles">
      <Tile
        label="Database"
        value={healthy ? 'Healthy' : 'Unhealthy'}
        note={healthy ? 'Reachable' : 'Not answering'}
        tone={healthy ? 'positive' : 'negative'}
      />
      <Tile label="Moss" value={data.server.version} note={`API spec ${data.server.spec_version}`} />
      <Tile label="Uptime" value={uptime(data.server.uptime_s)} />
      <Tile label="Running jobs" value={data.jobs.running.toLocaleString()} />
      <Tile label="Video files" value={figure('files')} note={countNote} />
      <Tile label="Not probed" value={figure('unprobed')} note={countNote} />
      <Tile label="Not matched" value={figure('unmatched')} note={countNote} />
      <PendingTile label="Disk free" />
      <PendingTile label="Library size" />
      <PendingTile label="Metadata providers" />
    </div>
  )
}

const STREAM_COLUMNS = ['User', 'Watching', 'Mode', 'Client', 'Progress'] as const

/** Active streams moss does not report yet (MOSS-REQUESTS.md, section 8). A ghost table keeps the
    columns visible so real rows can drop in later. */
function PlayingNow() {
  return (
    <Panel title="Playing now" header className="wide">
      <table className="streams">
        <thead>
          <tr>
            {STREAM_COLUMNS.map((column) => (
              <th key={column}>{column}</th>
            ))}
          </tr>
        </thead>
        <tbody>
          <tr>
            <td colSpan={STREAM_COLUMNS.length}>
              <div className="streams-empty">
                Not available yet. Needs moss to report open streams (MOSS-REQUESTS.md, section 8).
              </div>
            </td>
          </tr>
        </tbody>
      </table>
    </Panel>
  )
}

/** Server load moss cannot report yet (MOSS-REQUESTS.md, section 9). Ghost axes only, no data. */
function ServerLoad() {
  return (
    <Panel title="Server load" header className="wide">
      <svg className="load-graph" viewBox="0 0 600 200" preserveAspectRatio="none" aria-hidden="true">
        <g className="grid" strokeWidth="1">
          <line x1="40" y1="20" x2="580" y2="20" />
          <line x1="40" y1="60" x2="580" y2="60" />
          <line x1="40" y1="100" x2="580" y2="100" />
          <line x1="40" y1="140" x2="580" y2="140" />
          <line x1="175" y1="20" x2="175" y2="180" />
          <line x1="310" y1="20" x2="310" y2="180" />
          <line x1="445" y1="20" x2="445" y2="180" />
        </g>
        <g className="axis" strokeWidth="1">
          <line x1="40" y1="20" x2="40" y2="180" />
          <line x1="40" y1="180" x2="580" y2="180" />
        </g>
      </svg>
      <div className="load-legend">
        <span className="load-key">
          <i className="load-swatch" aria-hidden="true" />
          CPU usage
        </span>
        <span className="load-key">
          <i className="load-swatch" aria-hidden="true" />
          Bandwidth (media sent)
        </span>
      </div>
      <p className="not-built">
        Not available yet. Needs moss to keep a CPU and bandwidth history (MOSS-REQUESTS.md, section 9).
      </p>
    </Panel>
  )
}

function countsLine(kind: Library['kind'], c: LibraryCounts): string {
  return kind === 'movies'
    ? `${c.movies.toLocaleString()} movies · ${c.files.toLocaleString()} files`
    : `${c.series.toLocaleString()} series · ${c.episodes.toLocaleString()} episodes · ${c.files.toLocaleString()} files`
}

function Libraries({ items, counts }: { items: Library[]; counts: LibraryCounts[] | undefined }) {
  if (items.length === 0) return <p className="not-built">No libraries yet.</p>
  return (
    <>
      <Rows>
        {items.map((l) => {
          const c = counts?.find((x) => x.library_id === l.id)
          return (
            <li key={l.id}>
              <span>{l.name}</span>
              <span className="mono">{l.root_path}</span>
              <span className="not-built">{c ? countsLine(l.kind, c) : 'Counts unavailable'}</span>
              {c && c.unprobed > 0 && <span className="pill warning">{c.unprobed.toLocaleString()} not probed</span>}
              {c && c.unmatched > 0 && <span className="pill warning">{c.unmatched.toLocaleString()} not matched</span>}
              <span className="not-built">
                Last scan: <span className="nowrap">{when(l.last_scan_at)}</span>
              </span>
            </li>
          )
        })}
      </Rows>
      {!counts && <p role="alert" className="panel-error">Item counts could not be built.</p>}
    </>
  )
}

function Jobs({ items, libraries }: { items: Job[]; libraries: Library[] }) {
  // Jobs live in moss memory, so an empty list after a restart is not "nothing ever ran".
  if (items.length === 0) return <p className="not-built">No jobs since moss last started.</p>
  const name = (id: string) => libraries.find((l) => l.id === id)?.name ?? id
  return (
    <Rows>
      {items.map((j) => (
        <li key={j.id}>
          <span>
            {j.kind} · {name(j.key)}
          </span>
          <span className={pillClass(j.state)}>{j.state}</span>
          <span className="not-built">{jobSummary(j)}</span>
        </li>
      ))}
    </Rows>
  )
}

function Activity({ items, dropped }: { items: ActivityEvent[]; dropped: number }) {
  if (items.length === 0) return <p className="not-built">No activity since moss last started.</p>
  return (
    <>
      <Rows>
        {items.map((e, i) => (
          <li key={`${e.time}-${i}`}>
            <span className="mono">{e.type}</span>
            <span className="mono">{e.file_id}</span>
            <span className="not-built">
              {e.error ? e.error : `${e.duration_ms} ms`}
            </span>
          </li>
        ))}
      </Rows>
      {dropped > 0 && <p className="not-built">{dropped} older events dropped.</p>}
    </>
  )
}

export function Dashboard() {
  const { data, isPending, error } = useDashboard()
  return (
    <>
      <div className="title-row">
        <h1>Dashboard</h1>
        {data && <span className="not-built">Updated {when(data.generated_at)}</span>}
      </div>
      {isPending ? (
        <p className="not-built">Loading…</p>
      ) : error ? (
        <p role="alert" className="panel-error">
          Could not load the dashboard: {describeError(error)}
        </p>
      ) : (
        <>
          <Tiles data={data} />
          <div className="panels">
            <PlayingNow />
            <ServerLoad />
            <Panel title="Libraries" header>
              {data.libraries ? (
                <Libraries items={data.libraries} counts={data.library_counts} />
              ) : (
                <p role="alert" className="panel-error">Libraries could not be loaded.</p>
              )}
            </Panel>
            <Panel title="Jobs" header>
              <Jobs items={data.jobs.recent} libraries={data.libraries ?? []} />
            </Panel>
            <Panel title="Activity" header>
              <Activity items={data.activity.recent} dropped={data.activity.dropped} />
            </Panel>
          </div>
        </>
      )}
    </>
  )
}
