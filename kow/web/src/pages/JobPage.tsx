import { useEffect, useRef } from 'react'
import { Link, useParams } from 'react-router'
import { ApiError } from '../api/client'
import { useCancelJob, useJob, useJobLogs, useLibraries } from '../api/hooks'
import { BackIcon } from '../components/icons'
import { Panel } from '../components/Panel'
import { useNow } from '../hooks/useNow'
import { Dash, JobPill } from './LibraryStatus'
import { Progress } from './LiveLibraryTable'
import { duration, hms, isMetadataResult, isScanResult, when } from './librariesModel'
import { KIND_WORD, elapsedSeconds, jobStart, formatElapsed, jobTitle, type JobRow } from './jobsModel'
import { ErrorIcon } from './LibraryPanels'
import './pages.css'
import '../components/ListPage.css'
import './Libraries.css'
import './Jobs.css'
import './JobPage.css'

const num = (n: number) => n.toLocaleString('en-GB')
const LEVEL: Record<string, string> = { debug: 'Debug', info: 'Info', warn: 'Warn', error: 'Error' }

/** A structured field's value: scalars as they are, everything else as JSON. */
const fieldText = (v: unknown): string => (typeof v === 'string' ? v : JSON.stringify(v))

function Stat({ label, value }: { label: string; value: number }) {
  return (
    <div data-material="well">
      <span className="s-label">{label}</span>
      <span className="s-value">{num(value)}</span>
    </div>
  )
}

/** The job's log: every entry with its level as a word, a capped scroll and a drop note. */
function Log({ jobId, running }: { jobId: string; running: boolean }) {
  const logs = useJobLogs(jobId, running)
  const list = useRef<HTMLOListElement>(null)
  const stick = useRef(true)

  // While the job runs, stay pinned to the newest line unless the reader has scrolled up.
  useEffect(() => {
    if (!running) return
    const el = list.current
    if (el && stick.current) el.scrollTop = el.scrollHeight
  }, [logs.data, running])

  if (logs.isPending) return <p className="drawer-note" role="status">Loading the log…</p>
  if (logs.isError && !logs.data) return <p className="drawer-note" role="alert">Couldn't load the log.</p>
  const items = logs.data?.items ?? []
  if (items.length === 0) return <p className="drawer-note">This job has written no log lines.</p>
  const dropped = logs.data?.dropped ?? 0
  return (
    <>
      {dropped > 0 && <p className="drawer-note">{num(dropped)} older lines fell out of moss's log for this job.</p>}
      <ol
        ref={list}
        className="job-log"
        aria-label="Job log"
        onScroll={() => {
          const el = list.current
          if (el) stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24
        }}
      >
        {items.map((entry) => {
          const fields = entry.fields
          const hasFields = !!fields && Object.keys(fields).length > 0
          return (
            <li key={entry.seq} data-level={entry.level}>
              <time dateTime={entry.time}>{hms(new Date(entry.time))}</time>
              <span className="lvl">{LEVEL[entry.level] ?? entry.level}</span>
              <span className="msg">
                {entry.message}
                {hasFields && (
                  <span className="fields">
                    {Object.entries(fields).map(([key, value]) => (
                      <span className="field" key={key}>
                        <span className="k">{key}</span>=<span className="v">{fieldText(value)}</span>
                      </span>
                    ))}
                  </span>
                )}
              </span>
            </li>
          )
        })}
      </ol>
    </>
  )
}

/** One job, on its own page: the details, its progress or result, and its log. */
export function JobPage() {
  const { id } = useParams()
  const now = useNow(1000)
  const jobQ = useJob(id)
  const libsQ = useLibraries()
  const cancel = useCancelJob()

  const job = jobQ.data
  const running = job?.state === 'running'
  const library = job && libsQ.data?.items.find((lib) => lib.id === job.key)
  const row: JobRow | undefined = job ? { job, library } : undefined

  const notFound = jobQ.isError && jobQ.error instanceof ApiError && jobQ.error.status === 404
  const failed = jobQ.isError && !notFound
  const loading = jobQ.isPending

  const title = notFound ? 'Job not found' : row ? jobTitle(row) : 'Job'

  return (
    <div className="list-page job-page">
      <div className="title-row">
        <div className="title-stack">
          <Link className="crumb" to="/jobs"><BackIcon />Jobs</Link>
          <h1>{title}</h1>
        </div>
      </div>

      {failed && (
        <div className="banner" role="alert">
          <ErrorIcon />
          <span>Couldn't load this job. Is moss running?</span>
          <button className="btn" type="button" onClick={() => void jobQ.refetch()}>Retry</button>
        </div>
      )}

      {notFound ? (
        <p className="empty">
          <span>There is no job with this id. It may have finished and moss restarted.</span>
          <Link className="btn" to="/jobs">Back to jobs</Link>
        </p>
      ) : loading && !failed ? (
        <p className="drawer-note" role="status">Loading…</p>
      ) : !job ? null : (
        <div className="job-body">
          <Panel title="Details">
            <dl className="facts">
              <div><dt>State</dt><dd><JobPill job={job} /></dd></div>
              <div><dt>Kind</dt><dd>{KIND_WORD[job.kind]}</dd></div>
              <div>
                <dt>Library</dt>
                <dd>{library ? <Link to={`/libraries/${library.id}`}>{library.name}</Link> : 'Removed library'}</dd>
              </div>
              {library && <div><dt>Root path</dt><dd className="mono">{library.root_path}</dd></div>}
              <div><dt>Started</dt><dd>{when(jobStart(job), now)}</dd></div>
              {job.finished_at && <div><dt>Finished</dt><dd>{when(job.finished_at, now)}</dd></div>}
              <div>
                <dt>{running ? 'Elapsed' : 'Took'}</dt>
                <dd>{job.finished_at ? duration(jobStart(job), job.finished_at) : formatElapsed(elapsedSeconds(job, now))}</dd>
              </div>
              <div><dt>Job id</dt><dd className="mono">{job.id}</dd></div>
            </dl>
            {job.error && <p className="form-error" role="alert">{job.error}</p>}
            {running && (
              <button type="button" className="btn job-cancel" disabled={cancel.isPending} onClick={() => cancel.mutate(job.id)}>
                {cancel.isPending ? 'Canceling…' : 'Cancel job'}
              </button>
            )}
          </Panel>

          {running && (
            <Panel title="Progress">
              {job.progress
                ? <Progress job={job} library={library?.name ?? 'Library'} />
                : <p className="drawer-note">No progress reported yet. moss reports it as the job runs.</p>}
            </Panel>
          )}

          <Panel title="Result">
            {!job.result ? (
              <p className="drawer-note">
                {running ? 'No result yet. moss reports it when the job ends.' : 'This job reported no result.'}
              </p>
            ) : isScanResult(job.result) ? (
              <div className="stats">
                <Stat label="Found" value={job.result.found} />
                <Stat label="Added" value={job.result.added} />
                <Stat label="Updated" value={job.result.updated} />
                <Stat label="Unchanged" value={job.result.unchanged} />
                <Stat label="Restored" value={job.result.restored} />
                <Stat label="Removed" value={job.result.removed} />
                <Stat label="Purged" value={job.result.purged} />
                <Stat label="Failed" value={job.result.failed.length} />
              </div>
            ) : isMetadataResult(job.result) ? (
              <div className="stats">
                <Stat label="Matched" value={job.result.matched} />
                <Stat label="Unmatched" value={job.result.unmatched} />
                <Stat label="Skipped" value={job.result.skipped} />
                <Stat label="Failed" value={job.result.failed} />
              </div>
            ) : (
              <Dash />
            )}
          </Panel>

          {job.result && isScanResult(job.result) && job.result.failed.length > 0 && (
            <Panel title="Failed files">
              <ul className="failed-list">
                {job.result.failed.map((file) => (
                  <li key={file.path} data-material="well">
                    <span className="mono">{file.path}</span>
                    <span className="m">{file.message}</span>
                  </li>
                ))}
              </ul>
            </Panel>
          )}

          {job.result && isMetadataResult(job.result) && job.result.errors.length > 0 && (
            <Panel title="Errors">
              <ul className="failed-list">
                {job.result.errors.map((message, index) => (
                  <li key={`${index}-${message}`} data-material="well"><span className="m">{message}</span></li>
                ))}
              </ul>
            </Panel>
          )}

          <Panel title="Log">
            <Log jobId={job.id} running={running} />
          </Panel>
        </div>
      )}
    </div>
  )
}
