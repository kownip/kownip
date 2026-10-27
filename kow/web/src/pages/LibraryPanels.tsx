import type { ReactNode } from 'react'
import type { Job, Library } from '../api/client'
import { duration, hm, isMetadataResult, isScanResult, when } from './librariesModel'

const num = (n: number) => n.toLocaleString('en-GB')

export function ErrorIcon() {
  return (
    <svg viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <circle cx="7" cy="7" r="5.5" />
      <path d="M7 4v3.5M7 9.6v.2" />
    </svg>
  )
}

function PanelHead({ id, title, meta }: { id: string; title: string; meta?: string }) {
  return (
    <header>
      <h2 id={id}>{title}</h2>
      <span className="meta">{meta}</span>
    </header>
  )
}

export function RunPill({ children }: { children: ReactNode }) {
  return (
    <span className="pill">
      <svg viewBox="0 0 10 10" aria-hidden="true">
        <circle cx="5" cy="5" r="3.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
        <path d="M5 1.5a3.5 3.5 0 0 1 0 7z" fill="currentColor" />
      </svg>
      {children}
    </span>
  )
}

export function FailedFilesPanel({
  library,
  scan,
  loading,
  now,
}: {
  library: Library | undefined
  scan: Job | undefined
  loading: boolean
  now: Date
}) {
  if (loading) {
    return (
      <section className="panel glass failed" aria-labelledby="failed-h">
        <PanelHead id="failed-h" title="Failed files" />
        {[0, 1, 2].map((i) => (
          <div className="nest frow" key={i}>
            <span className="sk" style={{ width: '80%' }} />
            <span className="sk" style={{ width: '35%' }} />
          </div>
        ))}
      </section>
    )
  }
  if (!library) {
    return (
      <section className="panel glass failed" aria-labelledby="failed-h">
        <PanelHead id="failed-h" title="Failed files" />
        <div className="empty" role="status">Pick a library to see its failed files.</div>
      </section>
    )
  }
  const result = scan?.result
  const failed = isScanResult(result) ? result.failed : []
  const meta =
    scan?.finished_at && library.last_scan_at
      ? `${failed.length} ${failed.length === 1 ? 'file' : 'files'} · finished ${when(scan.finished_at, now)}`
      : undefined
  return (
    <section className="panel glass failed" aria-labelledby="failed-h">
      <PanelHead id="failed-h" title={`Failed files in the last ${library.name} scan`} meta={meta} />
      {failed.length ? (
        <>
          {failed.map((f) => (
            <div className="nest frow" key={f.path}>
              <span className="p mono" title={f.path}>{f.path}</span>
              <span className="m">{f.message}</span>
            </div>
          ))}
          <p className="note">
            The scan skipped these files. They are missing from {library.name} until a later scan reads them.
          </p>
        </>
      ) : (
        <div className="empty" role="status">
          {scan || library.last_scan_at
            ? `The last ${library.name} scan had no failed files.`
            : `${library.name} has not been scanned yet.`}
        </div>
      )}
    </section>
  )
}

const PHASE: Record<string, string> = {
  walking: 'Walking files',
  indexing: 'Indexing',
  probing: 'Probing files',
  cleaning: 'Cleaning up',
}

function jobName(j: Job, libs: Library[]) {
  const lib = libs.find((l) => l.id === j.key)
  return `${j.kind === 'scan' ? 'Scan' : 'Metadata'} · ${lib?.name ?? j.key}`
}

function JobRow({ job, libs, now }: { job: Job; libs: Library[]; now: Date }) {
  const name = jobName(job, libs)
  if (job.state === 'running') {
    const p = job.progress
    let phase = 'Starting'
    let detail: ReactNode = null
    if (p && 'phase' in p) {
      phase = PHASE[p.phase] ?? 'Working'
      detail = <div className="bar-l"><span>{num(p.found)} files found · {num(p.probed)} of {num(p.to_probe)} probed</span></div>
    } else if (p && 'total' in p) {
      phase = 'Matching metadata'
      const pc = p.total ? (p.done / p.total) * 100 : 0
      detail = (
        <>
          <div className="bar-l"><span>{num(p.done)} of {num(p.total)} matched</span><span>{pc.toFixed(1)}%</span></div>
          <div className="bar" role="progressbar" aria-label={name} aria-valuenow={Math.round(pc * 10) / 10} aria-valuemin={0} aria-valuemax={100}>
            <i style={{ width: `${pc}%` }} />
          </div>
        </>
      )
    }
    return (
      <div className="nest jrow">
        <div>
          <div className="t">{name}</div>
          <div className="s">{phase} · started {hm(new Date(job.started_at))}</div>
        </div>
        <RunPill>Running</RunPill>
        {detail}
      </div>
    )
  }
  const r = job.result
  const end = job.finished_at
  const sub = end ? `${when(end, now)} · took ${duration(job.started_at, end)}` : `Started ${when(job.started_at, now)}`
  let figures: ReactNode = null
  if (job.state === 'failed') figures = <div className="r2">{job.error ?? 'failed'}</div>
  else if (job.state === 'canceled') figures = <div className="r2">canceled</div>
  else if (isScanResult(r)) figures = <><div className="r">{r.added} added · {r.removed} removed</div><div className="r2">{r.failed.length} failed</div></>
  else if (isMetadataResult(r)) figures = <><div className="r">{r.matched} matched · {r.unmatched} unmatched</div><div className="r2">{r.failed} failed</div></>
  return (
    <div className="nest jrow">
      <div>
        <div className="t">{name}</div>
        <div className="s">{sub}</div>
      </div>
      <div>{figures}</div>
    </div>
  )
}

const CAP = 4

export function JobsPanel({
  jobs,
  libs,
  loading,
  failed,
  quiet,
  onRetry,
  now,
}: {
  jobs: Job[] | undefined
  libs: Library[]
  loading: boolean
  failed: boolean
  /** The libraries call already failed and shows the retry; do not offer a second one. */
  quiet: boolean
  onRetry: () => void
  now: Date
}) {
  if (failed && !jobs && quiet) {
    return (
      <section className="panel glass jobs" aria-labelledby="jobs-h">
        <PanelHead id="jobs-h" title="Jobs" />
        <div className="empty" role="status">Jobs are not loaded.</div>
      </section>
    )
  }
  if (failed && !jobs) {
    return (
      <section className="panel glass jobs" aria-labelledby="jobs-h">
        <PanelHead id="jobs-h" title="Jobs" />
        <div className="err" role="alert">
          <ErrorIcon />
          <span>Couldn't load jobs.</span>
          <button className="btn text" type="button" onClick={onRetry}>Retry</button>
        </div>
      </section>
    )
  }
  if (loading || !jobs) {
    return (
      <section className="panel glass jobs" aria-labelledby="jobs-h">
        <PanelHead id="jobs-h" title="Jobs" />
        {[0, 1, 2].map((i) => (
          <div className="nest jrow" key={i}>
            <span className="sk" style={{ width: '60%' }} />
            <span className="sk" style={{ width: 50 }} />
          </div>
        ))}
      </section>
    )
  }
  const running = jobs.filter((j) => j.state === 'running')
  const done = jobs.filter((j) => j.state !== 'running')
  const order = [...running, ...done]
  const list = order.slice(0, CAP)
  // moss keeps jobs in memory, so an empty list after a restart is not "nothing ever ran" (API.md)
  const note = 'moss keeps jobs in memory, so this list is empty after a restart.'
  return (
    <section className="panel glass jobs" aria-labelledby="jobs-h">
      <PanelHead id="jobs-h" title="Jobs" meta={`${running.length} running`} />
      {list.length ? (
        list.map((j) => <JobRow key={j.id} job={j} libs={libs} now={now} />)
      ) : (
        <div className="empty" role="status">No jobs since moss started.</div>
      )}
      <p className="note">
        {order.length > CAP ? `Showing ${CAP} of ${order.length}. ` : ''}
        {note}
      </p>
    </section>
  )
}
