import type { ReactNode } from 'react'
import { ApiError, type ActivityEvent, type Job, type Library } from '../api/client'
import type { Part } from '../api/dashboard'
import { useDashboard } from '../api/hooks'
import './pages.css'

function describeError(error: unknown): string {
  if (error instanceof ApiError) return `${error.code} (${error.status})`
  return 'unreachable'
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

function Panel<T>({
  title,
  part,
  children,
}: {
  title: string
  part: Part<T> | undefined
  children: (data: T) => ReactNode
}) {
  return (
    <section className="panel" aria-label={title}>
      <h2>{title}</h2>
      {!part ? (
        <p className="not-built">Loading…</p>
      ) : part.ok ? (
        children(part.data)
      ) : (
        <p role="alert" className="panel-error">
          Could not load: {describeError(part.error)}
        </p>
      )}
    </section>
  )
}

function Libraries({ items }: { items: Library[] }) {
  if (items.length === 0) return <p className="not-built">No libraries yet.</p>
  return (
    <ul className="rows">
      {items.map((l) => (
        <li key={l.id}>
          <span>{l.name}</span>
          <span className="mono">{l.root_path}</span>
          <span className="not-built">Last scan: {when(l.last_scan_at)}</span>
        </li>
      ))}
    </ul>
  )
}

function Jobs({ items, libraries }: { items: Job[]; libraries: Library[] }) {
  // Jobs live in moss memory, so an empty list after a restart is not "nothing ever ran".
  if (items.length === 0) return <p className="not-built">No jobs since moss last started.</p>
  const name = (id: string) => libraries.find((l) => l.id === id)?.name ?? id
  return (
    <ul className="rows">
      {items.map((j) => (
        <li key={j.id}>
          <span>
            {j.kind} · {name(j.key)}
          </span>
          <span className={pillClass(j.state)}>{j.state}</span>
          <span className="not-built">{jobSummary(j)}</span>
        </li>
      ))}
    </ul>
  )
}

function Activity({ items, dropped }: { items: ActivityEvent[]; dropped: number }) {
  if (items.length === 0) return <p className="not-built">No activity since moss last started.</p>
  return (
    <>
      <ul className="rows">
        {items.map((e, i) => (
          <li key={`${e.time}-${i}`}>
            <span className="mono">{e.type}</span>
            <span className="mono">{e.file_id}</span>
            <span className="not-built">
              {e.error ? e.error : `${e.duration_ms} ms`}
            </span>
          </li>
        ))}
      </ul>
      {dropped > 0 && <p className="not-built">{dropped} older events dropped.</p>}
    </>
  )
}

export function Dashboard() {
  const { data } = useDashboard()
  const libraries = data?.libraries.ok ? data.libraries.data.items : []
  return (
    <>
      <div className="title-row">
        <h1>Dashboard</h1>
      </div>
      <div className="panels">
        <Panel title="Server" part={data?.health}>
          {() => <p><span className="pill positive">healthy</span> Database reachable.</p>}
        </Panel>
        <Panel title="Libraries" part={data?.libraries}>
          {(d) => <Libraries items={d.items} />}
        </Panel>
        <Panel title="Jobs" part={data?.jobs}>
          {(d) => <Jobs items={d.items} libraries={libraries} />}
        </Panel>
        <Panel title="Activity" part={data?.activity}>
          {(d) => <Activity items={d.items} dropped={d.dropped} />}
        </Panel>
      </div>
    </>
  )
}
