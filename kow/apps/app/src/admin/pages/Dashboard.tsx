import type { ReactNode } from 'react'
import { AppLink, Link, libraryPath } from '../router'
import {
  ApiError, Avatar, PageHeader, RefreshIcon, ScanIcon, SettingsEmpty, SettingsGroup, SettingsRow, SettingsSection, SkeletonBar, Surface, Tile,
  useNow,
} from '@kow/shared'
import { type Dashboard as DashboardData, type Job, type LibraryCounts, useDashboard } from '../api/queries/jobs'
import type { Library } from '../api/queries/libraries'
import { ProgressBar } from '../components/ProgressBar'
import { Attributions } from '../components/Attributions'
import { pageLead } from '../components/PageLead'
import { useScanAllLibraries } from '../api/queries/libraries'
import { jobDescription, jobStateKey, jobStateLabel, jobTarget, KIND_WORD, progressView } from './jobsModel'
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
  if (!libraries) {
    const target = jobTarget(job, undefined)
    return `${KIND_WORD[job.kind]} · ${target === 'Removed library' ? job.key : target}`
  }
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

const pill = (tone: Attention['tone']) => <span className={`pill ${tone}`}>{tone === 'negative' ? 'Failed' : 'Check'}</span>

/** A section of the page: its intro at the left, its panels at the right (the settings layout). The section is a
    region named by its title. */
function Section({ title, about, note, className, children }: { title: string; about: string; note?: ReactNode; className?: string; children: ReactNode }) {
  return (
    <SettingsSection title={title} about={about} note={note} className={className} aria-label={title}>
      {children}
    </SettingsSection>
  )
}

/** The figures in a row of tiles, the first thing on the page. */
function Overview({ data }: { data: DashboardData }) {
  const counts = data.library_counts
  const figure = (key: 'files' | 'unprobed' | 'unmatched') =>
    counts ? sum(counts, key).toLocaleString() : '—'
  const note = counts ? undefined : 'Counts unavailable'
  const jobs = data.jobs
  const jobNote = jobs ? undefined : 'Jobs unavailable'
  return (
    <div className="dash-tiles">
      <Tile label="Video files" value={figure('files')} note={note} />
      <Tile label="Library size" value={counts ? formatBytes(sum(counts, 'size_bytes')) : '—'} note={note} />
      <Tile label="Playing now" value={data.streams ? data.streams.active.toLocaleString() : '—'} note={data.streams ? undefined : 'Streams unavailable'} />
      <Tile label="Not probed" value={figure('unprobed')} note={note} />
      <Tile label="Not matched" value={figure('unmatched')} note={note} />
      <Tile label="Running jobs" value={jobs ? jobs.running.toLocaleString() : '—'} note={jobNote} />
      <Tile label="Queued jobs" value={jobs ? jobs.queued.toLocaleString() : '—'} note={jobNote} />
      <Tile label="Uptime" value={uptime(data.server.uptime_s)} />
    </div>
  )
}

function AttentionRows({ items }: { items: Attention[] }) {
  if (items.length === 0) return <SettingsGroup label="Needs attention"><SettingsRow name="Nothing needs attention." desc="Every check passed." /></SettingsGroup>
  return (
    <SettingsGroup label="Needs attention">
      {items.map((a) => (
        <SettingsRow
          key={a.key}
          name={a.to ? <ItemLink className="dash-row-link" to={a.to} app={a.app}>{a.text}</ItemLink> : a.text}
        >
          {pill(a.tone)}
        </SettingsRow>
      ))}
    </SettingsGroup>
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
const STREAM_ROWS = 5

function LibraryRows({ items, counts }: { items: Library[]; counts: LibraryCounts[] | undefined }) {
  if (items.length === 0) return <SettingsEmpty>No libraries yet. <Link to="/library">Add a library</Link></SettingsEmpty>
  return (
    <>
      <SettingsGroup label="Libraries">
        {items.slice(0, LIBRARY_ROWS).map((l) => {
          const c = counts?.find((x) => x.library_id === l.id)
          return (
            <SettingsRow
              key={l.id}
              name={<AppLink className="dash-row-link" to={libraryPath(l.id)}>{l.name}</AppLink>}
              desc={c ? countsLine(l.kind, c) : 'Counts unavailable'}
              meta={`Last scan ${when(l.last_scan_at)}`}
            >
              {c && c.unprobed > 0 && <span className="pill warning">{c.unprobed.toLocaleString()} not probed</span>}
              {c && c.unmatched > 0 && <span className="pill warning">{c.unmatched.toLocaleString()} not matched</span>}
              {c && c.unprobed === 0 && c.unmatched === 0 && <span className="pill positive">Up to date</span>}
            </SettingsRow>
          )
        })}
      </SettingsGroup>
      {items.length > LIBRARY_ROWS && (
        <Link className="dash-more" to="/library">All {items.length.toLocaleString()} libraries</Link>
      )}
      {!counts && <p role="alert" className="panel-error">Item counts could not be built.</p>}
    </>
  )
}


function JobGroups({ jobs, libraries }: { jobs: NonNullable<DashboardData['jobs']>; libraries: Library[] | undefined }) {
  const running = jobs.recent.filter((j) => j.state === 'running')
  return (
    <>
      <SettingsGroup title="Running" label="Running jobs">
        {running.length === 0 ? (
          <SettingsRow name="No job is running." desc={jobs.queued > 0 ? `${jobs.queued.toLocaleString()} queued.` : undefined} />
        ) : running.map((j) => {
          const p = progressOf(j)
          return (
            <SettingsRow
              key={j.id}
              className="dash-job"
              name={<Link className="dash-row-link" to={`/jobs/${j.id}`}>{jobName(j, libraries)}</Link>}
              desc={jobDescription(j)}
              extra={p ? <ProgressBar done={p.done} total={p.total} text={p.text} label={`${jobName(j, libraries)} progress`} /> : undefined}
            />
          )
        })}
      </SettingsGroup>
      <SettingsGroup title="Recent" label="Recent jobs">
        {jobs.recent.length === 0 ? (
          <SettingsRow name="No recent jobs." />
        ) : jobs.recent.slice(0, JOB_ROWS).map((j) => (
          <SettingsRow
            key={j.id}
            name={<Link className="dash-row-link" to={`/jobs/${j.id}`}>{jobName(j, libraries)}</Link>}
            desc={jobDescription(j)}
          >
            <span className={pillClass(j.state)}>{jobStateLabel(j.state)}</span>
          </SettingsRow>
        ))}
      </SettingsGroup>
      {jobs.recent.length > JOB_ROWS && <Link className="dash-more" to="/jobs">All jobs</Link>}
    </>
  )
}

function streamTitle(item: NonNullable<DashboardData['streams']>['items'][number]['item']): string {
  if (item.kind === 'movie') return item.year ? `${item.title} (${item.year})` : item.title
  const se = item.season !== undefined && item.episode !== undefined ? ` S${item.season}E${item.episode}` : ''
  return `${item.series_title ?? item.title}${se}`
}

function StreamRows({ data }: { data: NonNullable<DashboardData['streams']> }) {
  if (data.active === 0) return <SettingsGroup label="Streams"><SettingsRow name="Nobody is watching." /></SettingsGroup>
  const hidden = data.active - Math.min(data.items.length, STREAM_ROWS)
  return (
    <>
      <SettingsGroup title={`${data.active.toLocaleString()} open · ${data.transcodes.toLocaleString()} transcoding`} label="Streams">
        {data.items.slice(0, STREAM_ROWS).map((s) => (
          <SettingsRow key={s.id} name={streamTitle(s.item)} desc={`${s.user.name}${s.client ? ` · ${s.client.name}` : ''}`}>
            <span className={`pill ${s.idle ? 'neutral' : 'positive'}`}>
              {s.idle ? 'Idle' : s.mode === 'direct' ? 'Direct play' : s.mode === 'remux' ? 'Direct stream' : 'Transcoding'}
            </span>
          </SettingsRow>
        ))}
      </SettingsGroup>
      {hidden > 0 && <p className="dash-more-note">{hidden.toLocaleString()} more not shown here.</p>}
    </>
  )
}

/** The server's own state: the database, the build, and what it uses of the machine. */
function ServerGroups({ data }: { data: DashboardData }) {
  const memory = data.resources?.memory
  const disk = data.resources?.data_dir
  const providers = data.metadata_providers
  return (
    <>
      <SettingsGroup label="Status">
        <SettingsRow name="Database" desc="kownip keeps libraries, users and watch state here.">
          <span className={`pill ${data.health.status === 'ok' ? 'positive' : 'negative'}`}>
            {data.health.status === 'ok' ? 'Healthy' : 'Unhealthy'}
          </span>
        </SettingsRow>
        <SettingsRow name="Version" desc={`API spec ${data.server.spec_version}`}>
          <span className="mono dash-value">{data.server.version}</span>
        </SettingsRow>
        <SettingsRow name="Uptime" desc={`Started ${when(data.server.started_at)}`}>
          <span className="dash-value">{uptime(data.server.uptime_s)}</span>
        </SettingsRow>
      </SettingsGroup>
      {(memory || disk) && (
        <SettingsGroup title="Resources" label="Resources">
          {memory && (
            <SettingsRow name="Memory" desc={`${formatBytes(memory.sys_bytes)} taken from the system`}>
              <span className="dash-value">{formatBytes(memory.alloc_bytes)}</span>
            </SettingsRow>
          )}
          {disk && (
            <SettingsRow name="Data disk free" desc={`Of ${formatBytes(disk.total_bytes)}`} extra={<Meter used={disk.total_bytes - disk.free_bytes} total={disk.total_bytes} />}>
              <span className="dash-value">{formatBytes(disk.free_bytes)}</span>
            </SettingsRow>
          )}
        </SettingsGroup>
      )}
      {providers && (
        <SettingsGroup title="Metadata providers" label="Metadata providers">
          {providers.length === 0 ? (
            <SettingsRow name="No metadata provider in this build." />
          ) : providers.map((p) => (
            <SettingsRow key={p.name} name={<span className="mono">{p.name}</span>}>
              <span className={`pill ${p.configured ? 'positive' : 'warning'}`}>{p.configured ? 'Configured' : 'Not configured'}</span>
            </SettingsRow>
          ))}
        </SettingsGroup>
      )}
    </>
  )
}

/** How full a disk is: a thin bar, decoration for the figure beside it. It turns amber and then red as it fills. */
function Meter({ used, total }: { used: number; total: number }) {
  const share = total > 0 ? Math.min(1, Math.max(0, used / total)) : 0
  return (
    <span className="dash-meter" data-tone={share > 0.9 ? 'negative' : share > 0.75 ? 'warning' : undefined} aria-hidden="true">
      <span style={{ inlineSize: `${(share * 100).toFixed(1)}%` }} />
    </span>
  )
}

type Watch = NonNullable<DashboardData['watching']>['items'][number]

/** How long a person watched, from where they stopped: "Watched to 17:32". moss keeps the position, not the time
    spent, so a skip ahead counts as watched. */
const watchedTo = (w: Watch) => `Watched to ${clock(w.position_ms)}`

/** A position as h:mm:ss or m:ss. */
function clock(ms: number): string {
  const s = Math.floor(ms / 1000)
  const h = Math.floor(s / 3600)
  const mm = String(Math.floor((s % 3600) / 60)).padStart(h > 0 ? 2 : 1, '0')
  const ss = String(s % 60).padStart(2, '0')
  return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`
}

function episodeTitle(item: Watch['item']): string {
  if (item.kind === 'movie') return item.year ? `${item.title} (${item.year})` : item.title
  const se = item.season !== undefined && item.episode !== undefined ? ` S${item.season}E${item.episode}` : ''
  return `${item.series_title ?? item.title}${se}${item.series_title && item.title ? ` · ${item.title}` : ''}`
}

function WatchRows({ items, now }: { items: Watch[]; now: Date }) {
  if (items.length === 0) return <SettingsGroup label="Recently watched"><SettingsRow name="Nobody has watched anything yet." /></SettingsGroup>
  return (
    <SettingsGroup label="Recently watched">
      {items.map((w) => (
        <SettingsRow
          key={`${w.user.id}-${w.item.id}`}
          className="dash-watch"
          icon={<Avatar name={w.user.name} />}
          name={episodeTitle(w.item)}
          desc={<>{w.user.name} · <time dateTime={w.updated_at} title={when(w.updated_at)}>{ago(w.updated_at, now)}</time></>}
        >
          {w.watched ? <span className="pill positive">Finished</span> : <span className="dash-muted dash-value">{watchedTo(w)}</span>}
        </SettingsRow>
      ))}
    </SettingsGroup>
  )
}

/** What moss still cannot provide. Each names the MOSS-REQUESTS.md section it waits on. */
const WAITING: { name: string; section: string }[] = [
  { name: 'Server load (CPU and bandwidth)', section: '9' },
]

/** The shape of the page while the first response is on its way: real sections, no bare "Loading…". */
function Skeleton() {
  return (
    <div className="kow-set-area dash-skeleton" role="status" aria-label="Loading the dashboard" aria-busy="true">
      {[4, 3, 3].map((rows, i) => (
        <section key={i} className="kow-set-section" aria-hidden="true">
          <div className="kow-set-intro">
            <SkeletonBar className="dash-sk-title" />
            <SkeletonBar className="dash-sk-line" />
            <SkeletonBar className="dash-sk-line" />
          </div>
          {i === 0 ? (
            <div className="dash-tiles">
              {Array.from({ length: 8 }, (_, t) => <SkeletonBar key={t} className="dash-sk-tile" />)}
            </div>
          ) : (
            <Surface as="div" variant="panel" className="dash-sk-panel">
              {Array.from({ length: rows }, (_, r) => <SkeletonBar key={r} className="dash-sk-line" />)}
            </Surface>
          )}
        </section>
      ))}
    </div>
  )
}

function Body({ data, now }: { data: DashboardData; now: Date }) {
  const attention = attentionOf(data, data.libraries)
  return (
    <div className="kow-set-area dash">
      <Section title="Overview" about="The library and the server's work in numbers, from the last scan and the job queue.">
        <Overview data={data} />
      </Section>
      <Section
        title="Needs attention"
        about="Problems kownip found. Each one links to the page where it is fixed."
        className={attention.length > 0 ? 'dash-alert' : undefined}
      >
        <AttentionRows items={attention} />
      </Section>
      {data.streams && (
        <Section title="Playing now" about="Who is watching what. Direct play sends the file as it is; direct stream copies its video and audio into a stream without converting them; transcoding converts it on the server.">
          <StreamRows data={data.streams} />
        </Section>
      )}
      <Section title="Jobs" about="The work the server does in the background: scans, metadata lookups and the search index. Open a job for its log.">
        {data.jobs ? (
          <JobGroups jobs={data.jobs} libraries={data.libraries} />
        ) : (
          <p role="alert" className="panel-error">Jobs could not be loaded.</p>
        )}
      </Section>
      <Section title="Libraries" about="Each library's size and when it was last scanned. Scan all of them with the button at the top of the page.">
        {data.libraries ? (
          <LibraryRows items={data.libraries} counts={data.library_counts} />
        ) : (
          <p role="alert" className="panel-error">Libraries could not be loaded.</p>
        )}
      </Section>
      <Section title="Server" about="The kownip server: its database, version and uptime, what it uses of the machine, and where metadata comes from." note={<Attributions className="dash-attributions" />}>
        <ServerGroups data={data} />
      </Section>
      {data.watching && (
        <Section title="Recently watched" about="What people watched last, newest first: who, which title, and how far they got. Kept when the server restarts.">
          <WatchRows items={data.watching.items} now={now} />
        </Section>
      )}
      <Section title="Not available yet" about="Figures kownip cannot report yet.">
        <SettingsGroup label="Not available yet">
          {WAITING.map((w) => <SettingsRow key={w.name} name={w.name} tone="planned" tag="Not available yet" />)}
        </SettingsGroup>
      </Section>
    </div>
  )
}

export function Dashboard() {
  const query = useDashboard()
  const { data, isPending, error } = query
  const scanAll = useScanAllLibraries()
  const now = useNow()
  const libraries = data?.libraries ?? []
  return (
    <div className="list-page page-head kow-set-page dash-page">
      <PageHeader
        title="Dashboard"
        {...pageLead('dashboard')}
        actions={
          <div className="kow-page-actions dash-actions">
            {data && (
              <time className="dash-muted dash-updated" dateTime={data.generated_at} title={when(data.generated_at)}>
                Updated {ago(data.generated_at, now)}
              </time>
            )}
            <button type="button" className="btn" onClick={() => void query.refetch()} disabled={query.isFetching} aria-busy={query.isFetching}>
              <RefreshIcon />{query.isFetching && !isPending ? 'Refreshing…' : 'Refresh'}
            </button>
            <button
              type="button"
              className="btn primary"
              onClick={() => scanAll.mutate(libraries.map((l) => l.id))}
              disabled={scanAll.isPending || libraries.length === 0}
            >
              <ScanIcon />Scan all libraries
            </button>
          </div>
        }
      />
      {isPending ? (
        <Skeleton />
      ) : error ? (
        <p role="alert" className="panel-error">
          Could not load the dashboard: {describeError(error)}
        </p>
      ) : (
        <Body data={data} now={now} />
      )}
    </div>
  )
}
