import { useId, type ReactNode } from 'react'
import type { UseQueryResult } from '@tanstack/react-query'
import {
  DriveIcon, ErrorPanel, GlobeIcon, MovieIcon, PlayIcon, SeriesIcon, SkeletonBar, Surface, Tile, UserIcon, useNow,
} from '@kow/shared'
import { AppLink, Link } from '../../router'
import type { Dashboard as DashboardData } from '../../api/queries/jobs'
import { useInsightsPeople } from '../../api/queries/insights'
import type { Library } from '../../api/queries/libraries'
import { useMetrics } from '../../api/queries/metrics'
import { formatBytes } from '../librariesModel'
import { browserZone, plural } from '../insights/insightsModel'
import { sum, uptime, when, type Attention } from './model'
import { egressNow, formatRate } from './series'

/** A widget of the grid: its title with the range in it ("Playback activity · last 24 h") at the left of the head, and at
    the right its figures (`stats`), a link to Insights and the range picker. It is a region named by the title. `size`
    is the widget's width on the 12-column grid (see Dashboard.css). */
export function Widget({ title, range, stats, to, linkLabel = 'Insights', picker, size, children }: {
  title: string
  /** The range in words, after the title: "last 24 h". */
  range?: string
  stats?: ReactNode
  /** An Insights page the head links to. */
  to?: string
  linkLabel?: string
  picker?: ReactNode
  size: 'half' | 'wide' | 'narrow' | 'full'
  children: ReactNode
}) {
  const id = useId()
  return (
    <Surface as="section" variant="panel" className="dash-w" data-size={size} aria-labelledby={id}>
      <header className="dash-w-head">
        <h2 id={id}>{title}{range && <>{' '}<span className="dash-w-range">· {range}</span></>}</h2>
        <div className="dash-w-tools">
          {stats && <span className="dash-w-stats">{stats}</span>}
          {to && <Link className="dash-w-link" to={to}>{linkLabel} <span aria-hidden="true">›</span></Link>}
          {picker}
        </div>
      </header>
      {children}
    </Surface>
  )
}

/** The body of a widget that loads by itself: flat bars before the first answer, the error with Retry, then the body. A
    new range keeps the old figures on screen, dimmed, until its answer arrives. */
export function QueryBody<T>({ query, what, children }: { query: UseQueryResult<T>; what: string; children: (data: T) => ReactNode }) {
  if (query.isPending) {
    return (
      <div className="dash-w-body" role="status" aria-label={`Loading ${what}`} aria-busy="true">
        <SkeletonBar className="ins-sk-chart" />
      </div>
    )
  }
  if (query.isError) return <ErrorPanel error={query.error} title={`Could not load ${what}`} onRetry={() => void query.refetch()} />
  return (
    <div className="dash-w-body" data-stale={query.isPlaceholderData || undefined} aria-busy={query.isPlaceholderData || undefined}>
      {children(query.data)}
    </div>
  )
}

/** The band over the grid when something needs a person: one row per problem, its text linking to where it is fixed. */
export function AttentionBand({ items }: { items: Attention[] }) {
  const id = useId()
  if (items.length === 0) return null
  return (
    <Surface as="section" variant="panel" className="dash-attention" aria-labelledby={id}>
      <h2 id={id}>Needs attention</h2>
      <ul className="dash-attention-list">
        {items.map((a) => {
          const text = a.to
            ? (a.app ? <AppLink className="dash-link" to={a.to}>{a.text}</AppLink> : <Link className="dash-link" to={a.to}>{a.text}</Link>)
            : a.text
          return (
            <li key={a.key}>
              <span>{text}</span>
              <span className={`pill ${a.tone}`}>{a.tone === 'negative' ? 'Failed' : 'Check'}</span>
            </li>
          )
        })}
      </ul>
    </Surface>
  )
}

const kindOf = (libraries: Library[] | undefined, id: string) => libraries?.find((l) => l.id === id)?.kind

/** The first row of the grid: six figures. The send speed comes from the newest metrics sample, the people from the
    insights of the last 24 hours. */
export function StatTiles({ data }: { data: DashboardData }) {
  const now = useNow(60_000)
  const speed = useMetrics('1m', '10s')
  // The last 24 hours, cut at the quarter hour so the query keeps its key while the minutes pass.
  const quarter = Math.floor(now.getTime() / 900_000) * 900_000
  const people = useInsightsPeople({ from: new Date(quarter - 864e5).toISOString(), tz: browserZone() })
  const counts = data.library_counts
  const withKind = (kind: Library['kind'], key: 'movies' | 'series' | 'files') =>
    counts ? counts.filter((c) => kindOf(data.libraries, c.library_id) === kind).reduce((n, c) => n + c[key], 0) : undefined
  const num = (n: number | undefined) => (n === undefined ? '—' : n.toLocaleString())
  const streams = data.streams
  const sent = speed.data ? egressNow(speed.data) : undefined
  return (
    <div className="dash-stats">
      <Tile
        icon={<PlayIcon />}
        label="Active streams"
        value={num(streams?.active)}
        note={streams ? `${plural(streams.active, 'session', 'sessions')}${streams.transcodes > 0 ? ` · ${streams.transcodes.toLocaleString()} transcoding` : ''}` : 'Streams unavailable'}
      />
      <Tile
        icon={<GlobeIcon />}
        label="Egress now"
        value={sent === undefined ? '—' : formatRate(sent)}
        note={sent === undefined ? (speed.isPending ? 'Reading the send speed' : 'Send speed unavailable') : 'media sent to players'}
      />
      <Tile
        icon={<UserIcon />}
        label="People in the last 24 h"
        value={people.data ? people.data.summary.active_users.toLocaleString() : '—'}
        note={people.data ? 'watched on this server' : people.isPending ? 'Reading the history' : 'History unavailable'}
      />
      <Tile icon={<MovieIcon />} label="Total movies" value={num(withKind('movies', 'movies'))} note={counts ? `${plural(withKind('movies', 'files') ?? 0, 'file', 'files')}` : 'Counts unavailable'} />
      <Tile icon={<SeriesIcon />} label="Total shows" value={num(withKind('shows', 'series'))} note={counts ? `${plural(withKind('shows', 'files') ?? 0, 'episode file', 'episode files')}` : 'Counts unavailable'} />
      <Tile icon={<DriveIcon />} label="Storage" value={counts ? formatBytes(sum(counts, 'size_bytes')) : '—'} note={counts ? plural(sum(counts, 'files'), 'file', 'files') : 'Counts unavailable'} />
    </div>
  )
}

/** The second row: the build, how long it has run, and the state of what it depends on. moss reports no database latency,
    so none is shown. */
export function HealthStrip({ data, attention }: { data: DashboardData; attention: Attention[] }) {
  const id = useId()
  const errors = attention.filter((a) => a.tone === 'negative').length
  const warnings = attention.length - errors
  const disk = data.resources?.data_dir
  const providers = data.metadata_providers
  const healthy = data.health.status === 'ok'
  return (
    <Surface as="section" variant="panel" className="dash-health" aria-labelledby={id}>
      <h2 id={id} className="dash-sr">Server health</h2>
      <div className="dash-health-tiles">
        <Tile label="Version" value={<span className="dash-mono">{data.server.version}</span>} note={`API spec ${data.server.spec_version}`} />
        <Tile label="Uptime" value={uptime(data.server.uptime_s)} note={`Started ${when(data.server.started_at)}`} />
        <Tile label="Database" tone={healthy ? 'positive' : 'negative'} value={healthy ? 'OK' : 'Not answering'} note="libraries, users and watch state" />
        <Tile
          label="Metadata providers"
          value={providers ? `${providers.filter((p) => p.configured).length.toLocaleString()} of ${providers.length.toLocaleString()}` : '—'}
          note={providers ? (providers.length === 0 ? 'none in this build' : 'configured') : 'Providers unavailable'}
        />
        <Tile
          label="Data disk free"
          value={disk ? formatBytes(disk.free_bytes) : '—'}
          note={disk ? `of ${formatBytes(disk.total_bytes)}` : 'Disk unavailable'}
        />
        <Tile
          label="Problems"
          tone={errors > 0 ? 'negative' : attention.length === 0 ? 'positive' : undefined}
          value={attention.length.toLocaleString()}
          note={`${plural(errors, 'error', 'errors')} · ${plural(warnings, 'warning', 'warnings')}`}
        />
      </div>
    </Surface>
  )
}
