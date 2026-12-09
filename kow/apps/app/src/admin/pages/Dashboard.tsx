import type { ReactNode } from 'react'
import { AppLink, Link, libraryPath } from '../router'
import { ApiError, Panel, SkeletonBar, Surface, Tile, useNow } from '@kow/shared'
import { type ActivityEvent, type Dashboard as DashboardData, type Job, type LibraryCounts, useDashboard } from '../api/queries/jobs'
import type { Library } from '../api/queries/libraries'
import { ProgressBar } from '../components/ProgressBar'
import { Attributions } from '../components/Attributions'
import { Rows } from '../components/Rows'
import { jobStateKey, jobStateLabel, jobTarget, KIND_WORD, progressView } from './jobsModel'
import { formatBytes } from './librariesModel'
import './pages.css'
import './Dashboard.css'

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

/** How old a timestamp is, in words. Past two days the date says more than the age does. */
function ago(iso: string, now: Date): string {
  const seconds = Math.max(0, Math.round((now.getTime() - new Date(iso).getTime()) / 1000))
  if (Number.isNaN(seconds)) return when(iso)
  if (seconds < 60) return 'just now'
  const minutes = Math.floor(seconds / 60)
  if (minutes < 60) return `${minutes} min ago`
  const hours = Math.floor(minutes / 60)
  return hours < 48 ? `${hours} h ago` : when(iso)
}

function uptime(seconds: number): string {
  const d = Math.floor(seconds / 86400)
  const h = Math.floor((seconds % 86400) / 3600)
  const m = Math.floor((seconds % 3600) / 60)
  if (d > 0) return `${d}d ${h}h`
  if (h > 0) return `${h}h ${m}m`
  return `${m}m`
}

function sum(counts: LibraryCounts[], key: 'files' | 'unprobed' | 'unmatched' | 'size_bytes'): number {
  return counts.reduce((n, c) => n + c[key], 0)
}

/** The bar's figures for a running job, or undefined before the job has reported anything. */
function progressOf(job: Job) {
  const v = progressView(job)
  if (!v) return undefined
  return { done: v.bar?.done ?? 0, total: v.bar?.total ?? 0, text: v.bar ? undefined : v.text }
}

/** "Scan · Films". Without the library list the id stands in, never "Removed library". */
function jobName(job: Job, libraries: Library[] | undefined): string {
  if (job.kind === 'reindex') return KIND_WORD.reindex // runs on the whole server, not a library
  if (!libraries) return `${KIND_WORD[job.kind]} · ${job.key}`
  return `${KIND_WORD[job.kind]} · ${jobTarget(job, libraries.find((l) => l.id === job.key))}`
}

function pillClass(state: Job['state']): string {
  if (jobStateKey(state) === 'succeeded') return 'pill positive'
  if (state === 'failed') return 'pill negative'
  if (state === 'running') return 'pill warning'
  return 'pill neutral'
}

const SECTION_NAME = { jobs: 'Jobs', resources: 'Server resources', metadata_providers: 'Metadata providers', streams: 'Active streams' } as const

interface Attention {
  key: string
  tone: 'negative' | 'warning'
  text: string
  /** Where the problem is fixed. Absent when KOW has no page for it yet. */
  to?: string
  /** `to` is a page of the app rather than of the portal (a library's own page). */
  app?: boolean
}

function ItemLink({ to, app, className, children }: { to: string; app?: boolean; className: string; children: ReactNode }) {
  return app ? <AppLink className={className} to={to}>{children}</AppLink> : <Link className={className} to={to}>{children}</Link>
}

/** Everything that needs a person, from what moss reported. A section moss could not build is an
    item too: "nothing needs attention" must never be said about data KOW does not have. */
function attentionOf(data: DashboardData, libraries: Library[] | undefined): Attention[] {
  const items: Attention[] = []
  const name = (id: string) => libraries?.find((l) => l.id === id)?.name ?? 'Unknown library'

  if (data.health.status !== 'ok') {
    items.push({ key: 'db', tone: 'negative', text: 'Database is not answering' })
  }
  for (const job of data.jobs?.recent ?? []) {
    const where = jobName(job, libraries)
    if (job.state === 'failed') {
      items.push({ key: `job-${job.id}`, tone: 'negative', text: `${where} failed: ${job.error ?? 'no reason given'}`, to: `/jobs/${job.id}` })
    }
    const r = job.result
    if (r && 'added' in r && r.failed.length > 0) {
      items.push({ key: `scan-${job.id}`, tone: 'warning', text: `${r.failed.length.toLocaleString()} files failed in ${where}`, to: `/jobs/${job.id}` })
    }
    if (r && 'matched' in r && r.failed > 0) {
      items.push({ key: `meta-${job.id}`, tone: 'warning', text: `${r.failed.toLocaleString()} metadata lookups failed in ${where}`, to: `/jobs/${job.id}` })
    }
  }
  for (const c of data.library_counts ?? []) {
    if (c.unprobed > 0) {
      items.push({ key: `unprobed-${c.library_id}`, tone: 'warning', text: `${c.unprobed.toLocaleString()} not probed in ${name(c.library_id)}`, to: libraryPath(c.library_id), app: true })
    }
    if (c.unmatched > 0) {
      items.push({ key: `unmatched-${c.library_id}`, tone: 'warning', text: `${c.unmatched.toLocaleString()} not matched in ${name(c.library_id)}`, to: libraryPath(c.library_id), app: true })
    }
  }
  for (const root of data.resources?.library_roots ?? []) {
    if (!root.readable) {
      items.push({ key: `root-${root.library_id}`, tone: 'negative', text: `The root folder of ${name(root.library_id)} cannot be read`, to: libraryPath(root.library_id), app: true })
    }
  }
  for (const p of data.metadata_providers ?? []) {
    if (!p.configured) {
      items.push({ key: `provider-${p.name}`, tone: 'warning', text: `Metadata provider ${p.name} is not configured`, to: '/settings' })
    }
  }
  for (const section of ['jobs', 'resources', 'metadata_providers', 'streams'] as const) {
    if (data.unavailable.includes(section)) {
      items.push({ key: `no-${section}`, tone: 'warning', text: `${SECTION_NAME[section]} could not be read` })
    }
  }
  if (!data.libraries) {
    items.push({ key: 'no-libraries', tone: 'warning', text: 'The library list could not be loaded' })
  }
  if (!data.library_counts) {
    items.push({ key: 'no-counts', tone: 'warning', text: 'Library counts could not be read, so unprobed and unmatched items are unknown' })
  }
  return items
}

function AttentionPanel({ items }: { items: Attention[] }) {
  return (
    <Panel title="Needs attention" className="dash-attention">
      {items.length === 0 ? (
        <p className="dash-calm">Nothing needs attention.</p>
      ) : (
        <Rows>
          {items.map((a) => (
            <li key={a.key}>
              {a.to ? (
                <ItemLink className="dash-row-link" to={a.to} app={a.app}>
                  <span className={`pill ${a.tone}`}>{a.tone === 'negative' ? 'Failed' : 'Check'}</span>
                  <span>{a.text}</span>
                </ItemLink>
              ) : (
                <>
                  <span className={`pill ${a.tone}`}>{a.tone === 'negative' ? 'Failed' : 'Check'}</span>
                  <span>{a.text}</span>
                </>
              )}
            </li>
          ))}
        </Rows>
      )}
    </Panel>
  )
}

function Totals({ data }: { data: DashboardData }) {
  const counts = data.library_counts
  const figure = (key: 'files' | 'unprobed' | 'unmatched') =>
    counts ? sum(counts, key).toLocaleString() : '—'
  const note = counts ? undefined : 'Counts unavailable'
  const bytes = counts ? formatBytes(sum(counts, 'size_bytes')) : '—'
  const jobs = data.jobs
  const jobNote = jobs ? undefined : 'Jobs unavailable'
  return (
    <section className="dash-totals" aria-labelledby="dash-totals-title">
      <h2 id="dash-totals-title" className="dash-heading">Totals</h2>
      <div className="dash-tiles">
        <Tile label="Video files" value={figure('files')} note={note} />
        <Tile label="Library size" value={bytes} note={note} />
        <Tile label="Not probed" value={figure('unprobed')} note={note} />
        <Tile label="Not matched" value={figure('unmatched')} note={note} />
        <Tile label="Running jobs" value={jobs ? jobs.running.toLocaleString() : '—'} note={jobNote} />
        <Tile label="Queued jobs" value={jobs ? jobs.queued.toLocaleString() : '—'} note={jobNote} />
      </div>
    </section>
  )
}

function countsLine(kind: Library['kind'], c: LibraryCounts): string {
  return kind === 'movies'
    ? `${c.movies.toLocaleString()} movies · ${c.files.toLocaleString()} files`
    : `${c.series.toLocaleString()} series · ${c.episodes.toLocaleString()} episodes · ${c.files.toLocaleString()} files`
}

/** How many rows a list shows on the dashboard; the rest is one link to its full page. */
const LIBRARY_ROWS = 6
const JOB_ROWS = 5
const ACTIVITY_ROWS = 8

function Libraries({ items, counts }: { items: Library[]; counts: LibraryCounts[] | undefined }) {
  if (items.length === 0) return <p className="dash-calm">No libraries yet.</p>
  return (
    <>
      <Rows className="dash-libs">
        {items.slice(0, LIBRARY_ROWS).map((l) => {
          const c = counts?.find((x) => x.library_id === l.id)
          return (
            <li key={l.id}>
              <AppLink className="dash-row-link" to={libraryPath(l.id)}>
                {l.name}
              </AppLink>
              <span className="dash-muted">{c ? countsLine(l.kind, c) : 'Counts unavailable'}</span>
              <span className="dash-muted">
                Last scan <span className="nowrap">{when(l.last_scan_at)}</span>
              </span>
              <span className="dash-pills">
                {c && c.unprobed > 0 && <span className="pill warning">{c.unprobed.toLocaleString()} not probed</span>}
                {c && c.unmatched > 0 && <span className="pill warning">{c.unmatched.toLocaleString()} not matched</span>}
              </span>
            </li>
          )
        })}
      </Rows>
      {items.length > LIBRARY_ROWS && (
        <Link className="dash-more" to="/library">All {items.length.toLocaleString()} libraries</Link>
      )}
      {!counts && <p role="alert" className="panel-error">Item counts could not be built.</p>}
    </>
  )
}

function RunningJobs({ items, libraries }: { items: Job[]; libraries: Library[] | undefined }) {
  if (items.length === 0) return <p className="dash-calm">No job is running.</p>
  return (
    <Rows>
      {items.map((j) => {
        const p = progressOf(j)
        return (
          <li key={j.id} className="dash-job">
            <Link className="dash-row-link" to={`/jobs/${j.id}`}>
              {jobName(j, libraries)}
            </Link>
            {p ? (
              <ProgressBar
                done={p.done}
                total={p.total}
                text={p.text}
                label={`${jobName(j, libraries)} progress`}
              />
            ) : (
              <span className="dash-muted">Starting</span>
            )}
          </li>
        )
      })}
    </Rows>
  )
}

function RecentJobs({ items, libraries }: { items: Job[]; libraries: Library[] | undefined }) {
  if (items.length === 0) return <p className="dash-calm">No recent jobs.</p>
  return (
    <>
      <Rows>
        {items.slice(0, JOB_ROWS).map((j) => (
          <li key={j.id}>
            <Link className="dash-row-link" to={`/jobs/${j.id}`}>
              {jobName(j, libraries)}
            </Link>
            <span className={pillClass(j.state)}>{jobStateLabel(j.state)}</span>
            <span className="dash-muted">{jobSummary(j)}</span>
          </li>
        ))}
      </Rows>
      {items.length > JOB_ROWS && <Link className="dash-more" to="/jobs">All jobs</Link>}
    </>
  )
}

function jobSummary(job: Job): string {
  if (job.state === 'failed') return job.error ?? 'failed'
  if (job.state === 'running') return progressView(job)?.text ?? ''
  const r = job.result
  if (r && 'added' in r) return `${r.added} added, ${r.removed} removed, ${r.failed.length} failed`
  if (r && 'matched' in r) return `${r.matched} matched, ${r.unmatched} unmatched, ${r.failed} failed`
  return ''
}

function Activity({ items, dropped }: { items: ActivityEvent[]; dropped: number }) {
  if (items.length === 0) return <p className="dash-calm">No activity since kownip last started.</p>
  const hidden = items.length - ACTIVITY_ROWS
  return (
    <>
      <Rows>
        {items.slice(0, ACTIVITY_ROWS).map((e, i) => (
          <li key={`${e.time}-${i}`}>
            <span className="mono">{e.type}</span>
            <span className="mono">{e.file_id}</span>
            <span className="dash-muted">{e.error ? e.error : `${e.duration_ms} ms`}</span>
          </li>
        ))}
      </Rows>
      {hidden > 0 && <p className="dash-more-note">{hidden} more {hidden === 1 ? 'event' : 'events'} not shown here.</p>}
      {dropped > 0 && <p className="dash-muted">{dropped} older events dropped.</p>}
    </>
  )
}

/** What moss still cannot provide, in one quiet dashed panel. Each names the MOSS-REQUESTS.md section it waits on. */
const WAITING: { name: string; section: string }[] = [
  { name: 'Server load (CPU and bandwidth)', section: '9' },
]

function NotAvailable() {
  return (
    <Surface as="section" variant="pending" className="dash-na" aria-labelledby="dash-na-title">
      <h2 id="dash-na-title" className="dash-heading">Not available from kownip yet</h2>
      <Rows>
        {WAITING.map((w) => (
          <li key={w.name}>
            <span>{w.name}</span>
            <span className="dash-muted">Not available yet</span>
          </li>
        ))}
      </Rows>
    </Surface>
  )
}

function Resources({ data }: { data: NonNullable<DashboardData['resources']> }) {
  const { memory, data_dir: disk } = data
  if (!memory && !disk) return <p className="dash-calm">The server sent no figures.</p>
  return (
    <dl className="dash-figures">
      {memory && (
        <div>
          <dt>Memory</dt>
          <dd>{formatBytes(memory.alloc_bytes)} <span className="dash-muted">of {formatBytes(memory.sys_bytes)} from the system</span></dd>
        </div>
      )}
      {disk && (
        <div>
          <dt>Data disk free</dt>
          <dd>{formatBytes(disk.free_bytes)} <span className="dash-muted">of {formatBytes(disk.total_bytes)}</span></dd>
        </div>
      )}
    </dl>
  )
}

function Providers({ items }: { items: NonNullable<DashboardData['metadata_providers']> }) {
  if (items.length === 0) return <p className="dash-calm">No metadata provider in this build.</p>
  return (
    <Rows>
      {items.map((p) => (
        <li key={p.name}>
          <span className="mono">{p.name}</span>
          <span className={`pill ${p.configured ? 'positive' : 'warning'}`}>{p.configured ? 'Configured' : 'Not configured'}</span>
        </li>
      ))}
    </Rows>
  )
}

function streamTitle(item: NonNullable<DashboardData['streams']>['items'][number]['item']): string {
  if (item.kind === 'movie') return item.year ? `${item.title} (${item.year})` : item.title
  const se = item.season !== undefined && item.episode !== undefined ? ` S${item.season}E${item.episode}` : ''
  return `${item.series_title ?? item.title}${se}`
}

const STREAM_ROWS = 5

function Streams({ data }: { data: NonNullable<DashboardData['streams']> }) {
  if (data.active === 0) return <p className="dash-calm">Nobody is watching.</p>
  const hidden = data.active - Math.min(data.items.length, STREAM_ROWS)
  return (
    <>
      <p className="dash-muted">
        {data.active.toLocaleString()} open · {data.transcodes.toLocaleString()} transcoding
      </p>
      <Rows>
        {data.items.slice(0, STREAM_ROWS).map((s) => (
          <li key={s.id}>
            <span>{streamTitle(s.item)}</span>
            <span className="dash-muted">{s.user.name}{s.client ? ` · ${s.client.name}` : ''}</span>
            <span className={`pill ${s.idle ? 'neutral' : 'positive'}`}>
              {s.idle ? 'Idle' : s.mode === 'remux' ? 'Direct play' : 'Transcoding'}
            </span>
          </li>
        ))}
      </Rows>
      {hidden > 0 && <p className="dash-more-note">{hidden.toLocaleString()} more not shown here.</p>}
    </>
  )
}

/** The shape of the page while the first response is on its way: real structure, no bare "Loading…". */
function Skeleton() {
  return (
    <div className="dash-skeleton" role="status" aria-label="Loading the dashboard" aria-busy="true">
      <Surface as="div" variant="panel" className="dash-status" aria-hidden="true">
        <SkeletonBar className="dash-sk-pill" />
        <SkeletonBar className="dash-sk-line" />
        <SkeletonBar className="dash-sk-line" />
      </Surface>
      <div className="dash-body" aria-hidden="true">
        <div className="dash-main">
          <Surface as="div" variant="panel" className="dash-sk-panel">
            <SkeletonBar className="dash-sk-line" />
            <SkeletonBar className="dash-sk-line" />
            <SkeletonBar className="dash-sk-line" />
          </Surface>
          <Surface as="div" variant="panel" className="dash-sk-panel">
            <SkeletonBar className="dash-sk-line" />
            <SkeletonBar className="dash-sk-line" />
          </Surface>
        </div>
        <div className="dash-side">
          <div className="dash-tiles">
            <SkeletonBar className="dash-sk-tile" />
            <SkeletonBar className="dash-sk-tile" />
            <SkeletonBar className="dash-sk-tile" />
            <SkeletonBar className="dash-sk-tile" />
          </div>
          <Surface as="div" variant="panel" className="dash-sk-panel">
            <SkeletonBar className="dash-sk-line" />
            <SkeletonBar className="dash-sk-line" />
          </Surface>
        </div>
      </div>
    </div>
  )
}

export function Dashboard() {
  const { data, isPending, error } = useDashboard()
  const now = useNow()
  return (
    <>
      <div className="kow-page-title">
        <h1>Dashboard</h1>
        {data && (
          <time className="dash-muted" dateTime={data.generated_at} title={when(data.generated_at)}>
            Updated {ago(data.generated_at, now)}
          </time>
        )}
      </div>
      {isPending ? (
        <Skeleton />
      ) : error ? (
        <p role="alert" className="panel-error">
          Could not load the dashboard: {describeError(error)}
        </p>
      ) : (
        <div className="dash">
          <Surface as="section" variant="panel" className="dash-status" aria-label="Server">
            <span className={`pill ${data.health.status === 'ok' ? 'positive' : 'negative'}`}>
              {data.health.status === 'ok' ? 'Database healthy' : 'Database unhealthy'}
            </span>
            <dl className="dash-facts">
              <div>
                <dt>Server</dt>
                <dd>{data.server.version}</dd>
              </div>
              <div>
                <dt>API spec</dt>
                <dd>{data.server.spec_version}</dd>
              </div>
              <div>
                <dt>Uptime</dt>
                <dd>{uptime(data.server.uptime_s)}</dd>
              </div>
            </dl>
            <Attributions className="dash-attributions" />
          </Surface>
          <div className="dash-body">
            <div className="dash-main">
              <AttentionPanel items={attentionOf(data, data.libraries)} />
              <Panel title="Running jobs" className="dash-running">
                {data.jobs ? (
                  <RunningJobs items={data.jobs.recent.filter((j) => j.state === 'running')} libraries={data.libraries} />
                ) : (
                  <p role="alert" className="panel-error">Jobs could not be loaded.</p>
                )}
              </Panel>
              <Panel title="Libraries" className="dash-libraries">
                {data.libraries ? (
                  <Libraries items={data.libraries} counts={data.library_counts} />
                ) : (
                  <p role="alert" className="panel-error">Libraries could not be loaded.</p>
                )}
              </Panel>
              <Panel title="Recent jobs" className="dash-jobs">
                {data.jobs ? (
                  <RecentJobs items={data.jobs.recent} libraries={data.libraries} />
                ) : (
                  <p role="alert" className="panel-error">Jobs could not be loaded.</p>
                )}
              </Panel>
            </div>
            <div className="dash-side">
              <Totals data={data} />
              {data.streams && (
                <Panel title="Playing now" className="dash-streams">
                  <Streams data={data.streams} />
                </Panel>
              )}
              {data.resources && (
                <Panel title="Resources" className="dash-resources">
                  <Resources data={data.resources} />
                </Panel>
              )}
              {data.metadata_providers && (
                <Panel title="Metadata providers" className="dash-providers">
                  <Providers items={data.metadata_providers} />
                </Panel>
              )}
              <Panel title="Recent activity" className="dash-activity">
                <Activity items={data.activity.recent} dropped={data.activity.dropped} />
              </Panel>
              <NotAvailable />
            </div>
          </div>
        </div>
      )}
    </>
  )
}
