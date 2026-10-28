import { useEffect, useId, useRef, useState, type FormEvent } from 'react'
import type { Job, Library, LibraryCounts } from '../api/client'
import { mutationMessage, useDeleteLibrary, useUpdateLibrary } from '../api/hooks'
import { ConfirmDialog, Drawer } from '../components/Drawer'
import { Dash, JobPill, StatusPill } from './LibraryStatus'
import { formatInterval, INTERVAL_OPTIONS, isScanResult, statusOf, when } from './librariesModel'

const num = (n: number) => n.toLocaleString('en-GB')
const COUNT_NOTE = 'moss does not report library size or season counts yet'

function jobTime(job: Job, now: Date): string {
  if (job.state === 'running') return `Started ${when(job.started_at, now)}`
  if (job.finished_at) return `Finished ${when(job.finished_at, now)}`
  return `Started ${when(job.started_at, now)}`
}

interface LiveLibraryDrawerProps {
  library: Library
  jobs: Job[]
  /** The latest finished scan for this library, when one exists. */
  scan: Job | undefined
  counts: LibraryCounts | undefined
  now: Date
  /** Opened from the row menu: land on the edit form, or open the remove confirmation. */
  initialSection?: 'edit' | 'remove'
  onClose: () => void
}

/** The mock drawer, ported to moss. Every count, scan and job is live; kind and root path are
    read-only because moss fixes them when the library is created. */
export function LiveLibraryDrawer({
  library,
  jobs,
  scan,
  counts,
  now,
  initialSection,
  onClose,
}: LiveLibraryDrawerProps) {
  const update = useUpdateLibrary()
  const remove = useDeleteLibrary()
  const noteId = useId()
  const [confirming, setConfirming] = useState(initialSection === 'remove')
  const [saved, setSaved] = useState(false)
  const [name, setName] = useState(library.name)
  const [scanIntervalS, setScanIntervalS] = useState(library.scan_interval_s)
  const [formError, setFormError] = useState<string>()
  const edit = useRef<HTMLElement>(null)

  useEffect(() => {
    if (initialSection === 'edit') edit.current?.scrollIntoView?.({ block: 'start' })
  }, [initialSection])

  const state = statusOf(library, jobs, scan)
  const running = jobs.find((j) => j.key === library.id && j.state === 'running')
  const libJobs = jobs
    .filter((j) => j.key === library.id)
    .sort((a, b) => b.started_at.localeCompare(a.started_at))
  const result = scan?.result
  const failed = isScanResult(result) ? result.failed : []

  const editError = update.isError ? mutationMessage(update.error, 'update') : undefined
  const removeError = remove.isError ? mutationMessage(remove.error, 'delete') : undefined
  const error = formError ?? editError

  const clearErrors = () => {
    setFormError(undefined)
    setSaved(false)
    if (update.isError) update.reset()
    if (remove.isError) remove.reset()
  }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    const trimmed = name.trim()
    if (!trimmed) {
      setFormError('Give the library a name.')
      return
    }
    if (trimmed.length > 200) {
      setFormError('Keep the name under 200 characters.')
      return
    }
    setFormError(undefined)
    update.mutate(
      { id: library.id, patch: { name: trimmed, scan_interval_s: scanIntervalS } },
      { onSuccess: () => setSaved(true) },
    )
  }

  const stat = (label: string, value: number | undefined) => (
    <div key={label}>
      <span className="s-label">{label}</span>
      <span className="s-value">
        {value === undefined ? <Dash title={counts ? COUNT_NOTE : 'Counts are unavailable right now.'} /> : num(value)}
      </span>
    </div>
  )
  const stats =
    library.kind === 'movies'
      ? [
          stat('Items', counts?.movies),
          stat('Files', counts?.files),
          stat('Unmatched', counts?.unmatched),
          stat('Not probed', counts?.unprobed),
          <div key="Size"><span className="s-label">Size</span><span className="s-value"><Dash title={COUNT_NOTE} /></span></div>,
        ]
      : [
          stat('Series', counts?.series),
          stat('Episodes', counts?.episodes),
          stat('Files', counts?.files),
          stat('Unmatched', counts?.unmatched),
          <div key="Seasons"><span className="s-label">Seasons</span><span className="s-value"><Dash title={COUNT_NOTE} /></span></div>,
          <div key="Size"><span className="s-label">Size</span><span className="s-value"><Dash title={COUNT_NOTE} /></span></div>,
        ]

  return (
    <Drawer
      title={library.name}
      onClose={onClose}
      overlay={
        confirming ? (
          <ConfirmDialog
            title={`Remove ${library.name}?`}
            confirmLabel="Remove library"
            onConfirm={() => {
              setConfirming(false)
              remove.mutate(library.id, { onSuccess: onClose })
            }}
            onCancel={() => setConfirming(false)}
          >
            This removes the library from KOW and stops tracking its files. The files on disk stay where they are.
          </ConfirmDialog>
        ) : null
      }
    >
      <section className="drawer-section">
        <h3>Details</h3>
        <dl className="facts">
          <div><dt>Kind</dt><dd>{library.kind === 'movies' ? 'Movies' : 'Shows'}</dd></div>
          <div><dt>Root path</dt><dd className="mono">{library.root_path}</dd></div>
          <div><dt>Scan interval</dt><dd>{formatInterval(library.scan_interval_s)}</dd></div>
          <div><dt>Last scan</dt><dd>{library.last_scan_at ? when(library.last_scan_at, now) : 'Never'}</dd></div>
          <div><dt>State</dt><dd><StatusPill kind={state} job={running} /></dd></div>
        </dl>
      </section>

      <section className="drawer-section">
        <h3>Counts</h3>
        <div className="stats">{stats}</div>
        <p className="drawer-note">{counts ? `${COUNT_NOTE}.` : 'Counts are unavailable right now.'}</p>
      </section>

      <section className="drawer-section">
        <h3>Failed files</h3>
        {failed.length > 0 ? (
          <ul className="failed-list">
            {failed.map((f) => (
              <li key={f.path}>
                <span className="mono">{f.path}</span>
                <span className="m">{f.message}</span>
              </li>
            ))}
          </ul>
        ) : (
          <p className="drawer-empty">
            {scan || library.last_scan_at ? 'No failed files in the last scan.' : 'This library has not been scanned yet.'}
          </p>
        )}
      </section>

      <section className="drawer-section">
        <h3>Jobs</h3>
        {libJobs.length > 0 ? (
          <ul className="job-list">
            {libJobs.map((job) => (
              <li key={job.id}>
                <div>
                  <span>{job.kind === 'scan' ? 'Scan' : 'Metadata refresh'}</span>
                  <span className="s">{jobTime(job, now)}</span>
                  {job.error && <span className="e">{job.error}</span>}
                </div>
                <JobPill job={job} />
              </li>
            ))}
          </ul>
        ) : (
          <p className="drawer-empty">No jobs yet.</p>
        )}
      </section>

      <section className="drawer-section" ref={edit}>
        <h3>Edit</h3>
        <form className="edit-form" onSubmit={submit} aria-label={`Edit ${library.name}`}>
          <label>
            <span>Name</span>
            <input
              value={name}
              onChange={(e) => { setName(e.target.value); clearErrors() }}
              maxLength={200}
              autoComplete="off"
              data-autofocus={initialSection === 'edit' ? '' : undefined}
            />
          </label>
          <label>
            <span>Scan interval</span>
            <select
              value={scanIntervalS}
              onChange={(e) => { setScanIntervalS(Number(e.target.value)); clearErrors() }}
            >
              {INTERVAL_OPTIONS.map(([seconds, label]) => (
                <option key={seconds} value={seconds}>{label}</option>
              ))}
            </select>
          </label>
          <div className="field">
            <label>
              <span>Kind</span>
              <input value={library.kind === 'movies' ? 'Movies' : 'Shows'} readOnly aria-describedby={noteId} />
            </label>
            <label>
              <span>Root path</span>
              <input value={library.root_path} readOnly aria-describedby={noteId} />
            </label>
            <span className="field-hint" id={noteId}>
              moss fixes the kind and root path at creation. To change them, remove the library and add it again.
            </span>
          </div>
          {error && <p className="form-error" role="alert">{error}</p>}
          <div className="edit-actions">
            <button className="btn primary" type="submit" disabled={update.isPending}>Save</button>
            {saved && <span className="saved" role="status">Saved</span>}
          </div>
        </form>
      </section>

      <section className="drawer-section">
        <h3>Remove</h3>
        <p className="drawer-note">
          The library leaves KOW and its files stop being tracked. The files on disk stay where they are.
        </p>
        {removeError && <p className="form-error" role="alert">{removeError}</p>}
        <button className="btn danger" type="button" onClick={() => { clearErrors(); setConfirming(true) }}>
          Remove library
        </button>
      </section>
    </Drawer>
  )
}
