import { SkeletonBar, ErrorIcon } from '@kow/shared'
import type { ReactNode } from 'react'
import type { Job, Library, LibraryFileState } from '../api/client'
import { useLibraryFiles, useRetryTask } from '../api/hooks'
import { ProgressBar } from '../components/ProgressBar'
import { JobPill, RunPill } from './LibraryStatus'
import { jobStart, progressView } from './jobsModel'
import { duration, hm, isMetadataResult, isScanResult, KIND_LABEL, when } from './librariesModel'


function PanelHead({ id, title, meta }: { id: string; title: string; meta?: string }) {
  return (
    <header>
      <h2 id={id}>{title}</h2>
      <span className="meta">{meta}</span>
    </header>
  )
}

function LibraryFileList({ libraryId, state }: { libraryId: string; state: LibraryFileState }) {
  const files = useLibraryFiles(libraryId, state)
  const retry = useRetryTask()
  const label = state === 'failed' ? 'Failed files' : 'Unprobed files'
  return (
    <div className="act-files">
      <h3 className="act-sub">{label} {files.total !== undefined && <span className="act-count">{files.total}</span>}</h3>
      {state === 'unprobed' && <p className="note">Includes files whose probe failed.</p>}
      {files.query.isPending && <p role="status">Loading {label.toLowerCase()}…</p>}
      {files.query.isError && <p role="alert">Couldn't load {label.toLowerCase()}. <button className="btn" type="button" onClick={() => void files.query.refetch()}>Retry</button></p>}
      {files.query.data && (files.items.length === 0 ? <p className="empty">No {label.toLowerCase()}.</p> : <ul aria-label={label}>
        {files.items.map((file) => <li key={file.id} className="nest frow" data-material="well">
          <span className="p mono" title={file.path}>{file.path}</span>
          {file.error && <span className="m">{file.error}</span>}
          {state === 'failed' && file.task_id && <button className="btn" type="button" disabled={retry.isPending} onClick={() => retry.mutate(file.task_id!)}>Retry probe</button>}
        </li>)}
      </ul>)}
      {files.moreError && <p role="alert">Couldn't load more {label.toLowerCase()}.</p>}
      {files.hasMore && <button className="btn" type="button" aria-label={`Show more ${label.toLowerCase()}`} disabled={files.loadingMore} onClick={() => void files.more()}>Show more</button>}
    </div>
  )
}

function LibraryFileStates({ libraryId }: { libraryId: string }) {
  return <><LibraryFileList libraryId={libraryId} state="unprobed" /><LibraryFileList libraryId={libraryId} state="failed" /></>
}

function jobName(j: Job, libs: Library[]) {
  const lib = libs.find((l) => l.id === j.key)
  return `${j.kind === 'scan' ? 'Scan' : 'Metadata'} · ${lib?.name ?? j.key}`
}

/** One job, in the shape both panels use. `state` adds the finished job's pill, as Activity needs. */
function JobRow({ job, name, now, state = false }: { job: Job; name: string; now: Date; state?: boolean }) {
  if (job.state === 'running') {
    const v = progressView(job)
    const phase = v ? v.text.split(' · ')[0] : 'Starting'
    let detail: ReactNode = null
    if (v?.bar) {
      detail = <ProgressBar key={job.id} done={v.bar.done} total={v.bar.total} label={name} text={<span>{v.text}</span>} decimals={1} />
    } else if (v) {
      detail = <div className="bar-l"><span>{v.text}</span></div>
    }
    return (
      <div className="nest jrow" data-material="well">
        <div>
          <div className="t">{name}</div>
          <div className="s">{phase} · started {hm(new Date(jobStart(job)))}</div>
        </div>
        <RunPill>Running</RunPill>
        {detail}
      </div>
    )
  }
  const r = job.result
  const end = job.finished_at
  const sub = end ? `${when(end, now)} · took ${duration(jobStart(job), end)}` : `Started ${when(jobStart(job), now)}`
  let figures: ReactNode = null
  if (job.state === 'failed') figures = <div className="r2">{job.error ?? 'failed'}</div>
  else if (job.state === 'canceled') figures = <div className="r2">canceled</div>
  else if (isScanResult(r)) figures = <><div className="r">{r.added} added · {r.removed} removed</div><div className="r2">{r.failed.length} failed</div></>
  else if (isMetadataResult(r)) figures = <><div className="r">{r.matched} matched · {r.unmatched} unmatched</div><div className="r2">{r.failed} failed</div></>
  return (
    <div className="nest jrow" data-material="well">
      <div>
        <div className="t">{name}</div>
        <div className="s">{sub}</div>
      </div>
      <div className={state ? 'act-res' : undefined}>
        {state && <JobPill job={job} />}
        {figures}
      </div>
    </div>
  )
}

const ACTIVE_CAP = 5

/** The selected library's own recent jobs, plus the failed files from its latest finished scan. */
export function ActivityPanel({
  library,
  jobs,
  scan,
  loading,
  jobsLoading,
  jobsFailed,
  now,
}: {
  library: Library | undefined
  jobs: Job[] | undefined
  scan: Job | undefined
  /** The libraries call is still loading, so there is no library to talk about yet. */
  loading: boolean
  jobsLoading: boolean
  jobsFailed: boolean
  now: Date
}) {
  // A library is known only once the libraries call lands, so that load wins the skeleton; with no
  // library the panel says so even while jobs load, because no job could change that message.
  if (loading || (library !== undefined && jobsLoading)) {
    return (
      <section className="panel activity" aria-labelledby="activity-h">
        <PanelHead id="activity-h" title="Activity" />
        {[0, 1, 2].map((i) => (
          <div className="nest jrow" key={i} data-material="well">
            <SkeletonBar width="60%" />
            <SkeletonBar width={50} />
          </div>
        ))}
      </section>
    )
  }
  if (!library) {
    return (
      <section className="panel activity" aria-labelledby="activity-h">
        <PanelHead id="activity-h" title="Activity" />
        <div className="empty" role="status">Pick a library to see its activity.</div>
      </section>
    )
  }
  if (jobsFailed && !jobs) {
    return (
      <section className="panel activity" aria-labelledby="activity-h">
        <PanelHead id="activity-h" title="Activity" />
        <div className="empty" role="status">Activity is not loaded.</div>
        <LibraryFileStates key={library.id} libraryId={library.id} />
      </section>
    )
  }

  const events = jobs
    ? jobs.filter((job) => job.key === library.id).sort((a, b) => jobStart(b).localeCompare(jobStart(a)))
    : undefined
  const recent = events?.slice(0, ACTIVE_CAP) ?? []
  const result = scan?.result
  const failed = isScanResult(result) ? result.failed : []
  // Job history can be pruned; last_scan_at remains the library's record of a scan.
  const hasScan = scan !== undefined || library.last_scan_at !== undefined
  const showFiles = (events?.length ?? 0) > 0 || hasScan
  const meta = events?.length
    ? `${KIND_LABEL[library.kind]} · ${events.length} ${events.length === 1 ? 'event' : 'events'}`
    : KIND_LABEL[library.kind]
  return (
    <section className="panel activity" aria-labelledby="activity-h">
      <PanelHead id="activity-h" title="Activity" meta={meta} />
      {events === undefined ? (
        <div className="empty" role="status">Activity is not loaded.</div>
      ) : recent.length ? (
        <div className="act-list">
          {recent.map((job) => (
            <JobRow
              key={job.id}
              job={job}
              name={job.kind === 'scan' ? 'Scan' : 'Metadata refresh'}
              now={now}
              state
            />
          ))}
        </div>
      ) : (
        <div className="empty" role="status">No jobs for this library yet.</div>
      )}
      {events !== undefined && events.length > ACTIVE_CAP && (
        <p className="note">Showing {ACTIVE_CAP} of {events.length}.</p>
      )}
      {showFiles && (
        <div className="act-files">
          <h3 className="act-sub" id="activity-files-h">
            Last scan failures <span className="act-count">{failed.length}</span>
          </h3>
          <div role="group" aria-labelledby="activity-files-h">
            {failed.length ? (
              <>
                {failed.map((f) => (
                  <div className="nest frow" key={f.path} data-material="well">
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
          </div>
        </div>
      )}
      <LibraryFileStates key={library.id} libraryId={library.id} />
    </section>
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
      <section className="panel jobs" aria-labelledby="jobs-h">
        <PanelHead id="jobs-h" title="Jobs" />
        <div className="empty" role="status">Jobs are not loaded.</div>
      </section>
    )
  }
  if (failed && !jobs) {
    return (
      <section className="panel jobs" aria-labelledby="jobs-h">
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
      <section className="panel jobs" aria-labelledby="jobs-h">
        <PanelHead id="jobs-h" title="Jobs" />
        {[0, 1, 2].map((i) => (
          <div className="nest jrow" key={i} data-material="well">
            <SkeletonBar width="60%" />
            <SkeletonBar width={50} />
          </div>
        ))}
      </section>
    )
  }
  const running = jobs.filter((j) => j.state === 'running')
  const done = jobs.filter((j) => j.state !== 'running')
  const order = [...running, ...done]
  const list = order.slice(0, CAP)
  const note = 'Job history is kept according to the server’s retention settings.'
  return (
    <section className="panel jobs" aria-labelledby="jobs-h">
      <PanelHead id="jobs-h" title="Jobs" meta={`${running.length} running`} />
      {list.length ? (
        list.map((j) => <JobRow key={j.id} job={j} name={jobName(j, libs)} now={now} />)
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
