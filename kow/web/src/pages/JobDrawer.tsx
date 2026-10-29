import { useJobLogs } from '../api/hooks'
import { Drawer } from '../components/Drawer'
import { Dash, JobPill } from './LibraryStatus'
import { Progress } from './LiveLibraryTable'
import { duration, hms, isMetadataResult, isScanResult, when } from './librariesModel'
import {
  KIND_WORD,
  elapsedSeconds,
  formatElapsed,
  jobTitle,
  type JobRow,
} from './jobsModel'

const num = (n: number) => n.toLocaleString('en-GB')
const LEVEL: Record<string, string> = { debug: 'Debug', info: 'Info', warn: 'Warn', error: 'Error' }

function Stat({ label, value }: { label: string; value: number }) {
  return (
    <div>
      <span className="s-label">{label}</span>
      <span className="s-value">{num(value)}</span>
    </div>
  )
}

function Log({ jobId, running }: { jobId: string; running: boolean }) {
  const logs = useJobLogs(jobId, running)
  if (logs.isPending) return <p className="drawer-note" role="status">Loading the log…</p>
  if (logs.isError && !logs.data) return <p className="drawer-note" role="alert">Couldn't load the log.</p>
  const items = logs.data?.items ?? []
  if (items.length === 0) return <p className="drawer-note">This job has written no log lines.</p>
  const dropped = logs.data?.dropped ?? 0
  return (
    <>
      {dropped > 0 && <p className="drawer-note">{num(dropped)} older lines fell out of moss's log for this job.</p>}
      <ol className="job-log" aria-label="Job log">
        {items.map((entry) => (
          <li key={entry.seq} data-level={entry.level}>
            <time dateTime={entry.time}>{hms(new Date(entry.time))}</time>
            <span className="lvl">{LEVEL[entry.level] ?? entry.level}</span>
            <span className="msg">{entry.message}</span>
          </li>
        ))}
      </ol>
    </>
  )
}

interface JobDrawerProps {
  row: JobRow
  now: Date
  canceling: boolean
  onCancel: (jobId: string) => void
  onClose: () => void
}

export function JobDrawer({ row, now, canceling, onCancel, onClose }: JobDrawerProps) {
  const { job, library } = row
  const running = job.state === 'running'
  const result = job.result
  return (
    <Drawer title={jobTitle(row)} onClose={onClose}>
      <section className="drawer-section">
        <h3>Details</h3>
        <dl className="facts">
          <div><dt>State</dt><dd><JobPill job={job} /></dd></div>
          <div><dt>Kind</dt><dd>{KIND_WORD[job.kind]}</dd></div>
          <div><dt>Library</dt><dd>{library?.name ?? 'Removed library'}</dd></div>
          {library && <div><dt>Root path</dt><dd className="mono">{library.root_path}</dd></div>}
          <div><dt>Started</dt><dd>{when(job.started_at, now)}</dd></div>
          <div>
            <dt>{running ? 'Elapsed' : 'Took'}</dt>
            <dd>{job.finished_at ? duration(job.started_at, job.finished_at) : formatElapsed(elapsedSeconds(job, now))}</dd>
          </div>
          {running && <div><dt>Progress</dt><dd><Progress job={job} library={library?.name ?? 'Library'} /></dd></div>}
          <div><dt>Job id</dt><dd className="mono">{job.id}</dd></div>
        </dl>
        {running && (
          <button type="button" className="btn" disabled={canceling} onClick={() => onCancel(job.id)}>
            {canceling ? 'Canceling…' : 'Cancel job'}
          </button>
        )}
      </section>

      {job.error && (
        <section className="drawer-section">
          <h3>Error</h3>
          <p className="form-error" role="alert">{job.error}</p>
        </section>
      )}

      <section className="drawer-section">
        <h3>Result</h3>
        {!result ? (
          <p className="drawer-note">{running ? 'No result yet. moss reports it when the job ends.' : 'This job reported no result.'}</p>
        ) : isScanResult(result) ? (
          <div className="stats">
            <Stat label="Found" value={result.found} />
            <Stat label="Added" value={result.added} />
            <Stat label="Updated" value={result.updated} />
            <Stat label="Unchanged" value={result.unchanged} />
            <Stat label="Restored" value={result.restored} />
            <Stat label="Removed" value={result.removed} />
            <Stat label="Purged" value={result.purged} />
            <Stat label="Failed" value={result.failed.length} />
          </div>
        ) : isMetadataResult(result) ? (
          <div className="stats">
            <Stat label="Matched" value={result.matched} />
            <Stat label="Unmatched" value={result.unmatched} />
            <Stat label="Skipped" value={result.skipped} />
            <Stat label="Failed" value={result.failed} />
          </div>
        ) : (
          <Dash />
        )}
      </section>

      {result && isScanResult(result) && result.failed.length > 0 && (
        <section className="drawer-section">
          <h3>Failed files</h3>
          <ul className="failed-list">
            {result.failed.map((file) => (
              <li key={file.path}>
                <span className="mono">{file.path}</span>
                <span className="m">{file.message}</span>
              </li>
            ))}
          </ul>
        </section>
      )}

      {result && isMetadataResult(result) && result.errors.length > 0 && (
        <section className="drawer-section">
          <h3>Errors</h3>
          <ul className="failed-list">
            {result.errors.map((message, index) => (
              <li key={`${index}-${message}`}><span className="m">{message}</span></li>
            ))}
          </ul>
        </section>
      )}

      <section className="drawer-section">
        <h3>Log</h3>
        <Log jobId={job.id} running={running} />
      </section>
    </Drawer>
  )
}
