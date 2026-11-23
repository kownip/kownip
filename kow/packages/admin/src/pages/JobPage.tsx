import { useEffect, useRef, useState } from 'react'
import { useParams } from 'react-router'
import { AppLink, Link, libraryPath } from '../router'
import { ApiError, BackIcon, ErrorPanel, useNow, useServerInfo } from '@kow/shared'
import { JobReportActions } from '../components/JobReportActions'
import { isActiveState, useCancelJob, useJob, useJobLogs, useJobTasks, useLibraries, usePromoteJob, useQueue, useRetryTask } from '../api/hooks'
import { PageSection } from '../components/PageSection'
import { LiveLogPanel } from '../components/LiveLog'
import { RunningTaskList } from '../components/RunningTasks'
import type { LogTarget } from '../api/logStream'
import { Dash, JobPill } from './LibraryStatus'
import { Progress } from '../components/JobProgress'
import { duration, hms, isMetadataResult, isScanResult, when } from './librariesModel'
import { KIND_WORD, PRIORITY_LABEL, elapsedSeconds, jobStart, formatElapsed, jobTarget, jobTitle, type JobRow } from './jobsModel'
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
    <div>
      <span className="s-label">{label}</span>
      <span className="s-value">{num(value)}</span>
    </div>
  )
}

/** The job's failed tasks, each with what went wrong, a retry and a link to its own page. */
function FailedTasks({ jobId, count, active }: { jobId: string; count: number; active: boolean }) {
  const tasks = useJobTasks(jobId, active)
  const retry = useRetryTask()
  if (tasks.isPending) return <p className="drawer-note" role="status">Loading the failed tasks…</p>
  if (tasks.isError) return <p className="drawer-note" role="alert">Couldn't load the failed tasks.</p>
  const items = tasks.data.items
  if (items.length === 0) return <p className="drawer-note">No failed task is stored.</p>
  return (
    <>
      {count > items.length && <p className="drawer-note">Showing {num(items.length)} of {num(count)} failed tasks.</p>}
      <ul className="failed-list task-list">
        {items.map((task) => (
          <li key={task.id}>
            <span className="mono">{task.label ?? task.key}</span>
            <span className="m">{task.last_error ?? 'No error was recorded.'}</span>
            <span className="task-meta">
              {task.kind} · {task.attempts} of {task.max_attempts} attempts
              {task.retry_at ? ` · retries automatically ${when(task.retry_at, new Date())}` : ''}
            </span>
            <span className="task-actions">
              <Link className="btn" to={`/tasks/${task.id}`} aria-label={`Details for ${task.label ?? task.key}`}>Details</Link>
              <button
                type="button"
                className="btn"
                aria-label={`Retry ${task.label ?? task.key}`}
                disabled={retry.isPending && retry.variables === task.id}
                onClick={() => retry.mutate(task.id)}
              >
                Retry
              </button>
            </span>
          </li>
        ))}
      </ul>
    </>
  )
}

/** Failed attempts that have been requeued and are waiting for their backoff to expire. */
function RetryingTasks({ jobId, active }: { jobId: string; active: boolean }) {
  const tasks = useJobTasks(jobId, active, 'pending')
  if (tasks.isPending || tasks.isError) return null
  const items = tasks.data.items.filter((task) => task.attempts > 0 && !!task.last_error)
  if (items.length === 0) return null
  return (
    <PageSection title="Retrying tasks">
      <ul className="failed-list task-list">
        {items.map((task) => (
          <li key={task.id}>
            <span className="mono">{task.label ?? task.key}</span>
            <span className="m">Last error: {task.last_error}</span>
            <span className="task-meta">
              {task.kind} · {task.attempts} of {task.max_attempts} attempts
              {task.run_after && ` · next attempt ${when(task.run_after, new Date())}`}
            </span>
            <span className="task-actions">
              <Link className="btn" to={`/tasks/${task.id}`} aria-label={`Details for ${task.label ?? task.key}`}>Details</Link>
            </span>
          </li>
        ))}
      </ul>
    </PageSection>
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
      {dropped > 0 && <p className="drawer-note">{num(dropped)} older lines fell out of kownip's log for this job.</p>}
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
                      <span className="log-field" key={key}>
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

function ServerName() {
  const { data } = useServerInfo()
  return data?.name || 'kownip'
}

/** One job, on its own page: the details, its progress or result, and its log. */
export function JobPage() {
  const { id } = useParams()
  const now = useNow(1000)
  const jobQ = useJob(id)
  const libsQ = useLibraries()
  const cancel = useCancelJob()
  const promote = usePromoteJob()
  const [taskLog, setTaskLog] = useState<string>()

  const job = jobQ.data
  const running = job?.state === 'running'
  const active = isActiveState(job?.state)
  const queue = useQueue(active)
  const runningTasks = queue.data?.running_tasks.filter((task) => task.job_id === job?.id) ?? []
  const logTarget: LogTarget = taskLog ? { type: 'task', id: taskLog } : { type: 'job-live', id: id ?? '' }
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

      {failed && <ErrorPanel error={jobQ.error} title="Couldn't load this job" onRetry={() => void jobQ.refetch()} />}

      {notFound ? (
        <p className="empty">
          <span>There is no job with this id. kownip prunes finished jobs after a while.</span>
          <Link className="btn" to="/jobs">Back to jobs</Link>
        </p>
      ) : loading && !failed ? (
        <p className="drawer-note" role="status">Loading…</p>
      ) : !job ? null : (
        <div className="job-body">
          <PageSection title="Details">
            <dl className="facts">
              <div><dt>State</dt><dd><JobPill job={job} /></dd></div>
              <div><dt>Kind</dt><dd>{KIND_WORD[job.kind]}</dd></div>
              <div><dt>Priority</dt><dd>{PRIORITY_LABEL[job.priority] ?? job.priority}</dd></div>
              <div>
                <dt>Created by</dt>
                <dd className={job.created_by ? 'mono' : undefined}>{job.created_by ?? <ServerName />}</dd>
              </div>
              <div><dt>Created</dt><dd>{when(job.created_at, now)}</dd></div>
              <div>
                <dt>Library</dt>
                <dd>{library ? <AppLink to={libraryPath(library.id)}>{library.name}</AppLink> : job.kind === 'reindex' ? 'All libraries' : jobTarget(job, undefined)}</dd>
              </div>
              {library && <div><dt>Root path</dt><dd className="mono">{library.root_path}</dd></div>}
              <div><dt>{job.started_at ? 'Started' : 'Queued'}</dt><dd>{when(jobStart(job), now)}</dd></div>
              {job.finished_at && <div><dt>Finished</dt><dd>{when(job.finished_at, now)}</dd></div>}
              <div>
                <dt>{running ? 'Elapsed' : 'Took'}</dt>
                <dd>{job.finished_at ? duration(jobStart(job), job.finished_at) : formatElapsed(elapsedSeconds(job, now))}</dd>
              </div>
              <div><dt>Job id</dt><dd className="mono">{job.id}</dd></div>
            </dl>
            {job.error && <p className="form-error" role="alert">{job.error}</p>}
            {job.state === 'queued' && job.priority !== 'requested' && (
              <button type="button" className="btn job-cancel" disabled={promote.isPending} onClick={() => promote.mutate(job.id)}>
                {promote.isPending ? 'Moving…' : 'Run now'}
              </button>
            )}
            {running && (
              <button type="button" className="btn job-cancel" disabled={cancel.isPending} onClick={() => cancel.mutate(job.id)}>
                {cancel.isPending ? 'Canceling…' : 'Cancel job'}
              </button>
            )}
            <JobReportActions jobId={job.id} />
          </PageSection>

          {job.warnings && job.warnings.length > 0 && (
            <PageSection title="Warnings">
              <ul className="failed-list">
                {job.warnings.map((message, index) => (
                  <li key={`${index}-${message}`}><span className="m">{message}</span></li>
                ))}
              </ul>
            </PageSection>
          )}

          {active && (
            <PageSection title="Running now">
              {queue.isPending ? (
                <p className="drawer-note" role="status">Checking what is running…</p>
              ) : queue.isError && !queue.data ? (
                <p className="drawer-note" role="alert">Couldn't load the running tasks.</p>
              ) : runningTasks.length === 0 ? (
                <p className="drawer-note">
                  {job.state === 'queued' ? 'Waiting for a free worker.' : 'No task of this job is running at this moment.'}
                  {' '}<Link to="/queue">See the whole queue</Link>
                </p>
              ) : (
                <RunningTaskList tasks={runningTasks} selectedId={taskLog} onLog={(task) => setTaskLog(task.id)} />
              )}
            </PageSection>
          )}

          <PageSection title="Tasks">
            <div className="stats">
              <Stat label="Total" value={job.tasks.total} />
              <Stat label="Done" value={job.tasks.done} />
              <Stat label="Failed" value={job.tasks.failed} />
              <Stat label="Left" value={Math.max(0, job.tasks.total - job.tasks.done - job.tasks.failed)} />
            </div>
          </PageSection>

          {job.tasks.failed > 0 && (
            <PageSection title="Failed tasks">
              <FailedTasks jobId={job.id} count={job.tasks.failed} active={active} />
            </PageSection>
          )}

          {active && <RetryingTasks jobId={job.id} active={active} />}

          {running && (
            <PageSection title="Progress">
              {job.progress
                ? <Progress job={job} library={library?.name ?? 'Library'} />
                : <p className="drawer-note">No progress reported yet. kownip reports it as the job runs.</p>}
            </PageSection>
          )}

          <PageSection title="Result">
            {!job.result ? (
              <p className="drawer-note">
                {running ? 'No result yet. kownip reports it when the job ends.' : 'This job reported no result.'}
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
          </PageSection>

          {job.result && isScanResult(job.result) && job.result.failed.length > 0 && (
            <PageSection title="Failed files">
              <ul className="failed-list">
                {job.result.failed.map((file) => (
                  <li key={file.path}>
                    <span className="mono">{file.path}</span>
                    <span className="m">{file.message}</span>
                  </li>
                ))}
              </ul>
            </PageSection>
          )}

          {job.result && isMetadataResult(job.result) && job.result.errors.length > 0 && (
            <PageSection title="Errors">
              <ul className="failed-list">
                {job.result.errors.map((message, index) => (
                  <li key={`${index}-${message}`}><span className="m">{message}</span></li>
                ))}
              </ul>
            </PageSection>
          )}

          <PageSection title="Log">
            <Log jobId={job.id} running={active} />
          </PageSection>

          {active && (
            <>
              {taskLog && <button type="button" className="btn live-open" onClick={() => setTaskLog(undefined)}>Show every task of this job</button>}
              <LiveLogPanel flat key={`${job.id}:${taskLog ?? ''}`} title="Live task log" target={logTarget} />
            </>
          )}
        </div>
      )}
    </div>
  )
}
