import type { ReactNode } from 'react'
import type { Job } from '../api/client'
import { jobStateKey, jobStateLabel } from './jobsModel'
import type { StatusKind } from './librariesModel'

export const Dash = ({ title }: { title?: string }) => (
  <span className="dash" aria-label="none" title={title}>—</span>
)

/** The running state's pill: a half-filled ring, so the shape says running without colour. */
export function RunPill({ children }: { children: ReactNode }) {
  return (
    <span className="pill">
      <svg viewBox="0 0 10 10" aria-hidden="true">
        <circle cx="5" cy="5" r="3.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
        <path d="M5 1.5a3.5 3.5 0 0 1 0 7z" fill="currentColor" />
      </svg>
      <span className="pill-label">{children}</span>
    </span>
  )
}

/** The library state's words; the cell's title keeps the full label when a column is narrow. */
export function statusLabel(kind: StatusKind, job: Job | undefined): string {
  if (kind === 'running') return job?.kind === 'metadata' ? 'Matching metadata' : 'Scanning'
  if (kind === 'new') return 'Not scanned yet'
  if (kind === 'failed') return 'Failed files'
  return 'Scanned'
}

/** The library state, in the same words and shapes the live page has always used. */
export function StatusPill({ kind, job }: { kind: StatusKind; job: Job | undefined }) {
  if (kind === 'running') return <RunPill>{statusLabel(kind, job)}</RunPill>
  if (kind === 'new') {
    return (
      <span className="pill">
        <svg viewBox="0 0 10 10" aria-hidden="true"><circle cx="5" cy="5" r="3.5" fill="none" stroke="currentColor" strokeWidth="1.5" /></svg>
        <span className="pill-label">{statusLabel(kind, job)}</span>
      </span>
    )
  }
  if (kind === 'failed') {
    return (
      <span className="pill neg">
        <svg viewBox="0 0 10 10" aria-hidden="true"><path d="M5 1 9.5 9h-9z" fill="currentColor" /></svg>
        <span className="pill-label">{statusLabel(kind, job)}</span>
      </span>
    )
  }
  return (
    <span className="pill">
      <svg viewBox="0 0 10 10" aria-hidden="true"><circle cx="5" cy="5" r="4" fill="currentColor" /></svg>
      <span className="pill-label">{statusLabel(kind, job)}</span>
    </span>
  )
}

function JobShape({ state }: { state: string }) {
  const key = jobStateKey(state)
  if (key === 'succeeded') {
    return <svg viewBox="0 0 10 10" aria-hidden="true"><circle cx="5" cy="5" r="4" fill="currentColor" /></svg>
  }
  if (key === 'failed') {
    return <svg viewBox="0 0 10 10" aria-hidden="true"><path d="M5 1 9.5 9h-9z" fill="currentColor" /></svg>
  }
  if (key === 'canceled') {
    return (
      <svg viewBox="0 0 10 10" aria-hidden="true">
        <circle cx="5" cy="5" r="4" fill="none" stroke="currentColor" strokeWidth="1.4" />
        <path d="M2.6 7.4 7.4 2.6" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" />
      </svg>
    )
  }
  if (key === 'running') {
    return (
      <svg viewBox="0 0 10 10" aria-hidden="true">
        <circle cx="5" cy="5" r="3.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
        <path d="M5 1.5a3.5 3.5 0 0 1 0 7z" fill="currentColor" />
      </svg>
    )
  }
  // Queued, paused and anything else: a hollow circle, distinct from the running half-ring.
  return (
    <svg viewBox="0 0 10 10" aria-hidden="true">
      <circle cx="5" cy="5" r="3.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
    </svg>
  )
}

/** A job's state, in the table and on its page. */
export function JobPill({ job }: { job: Job }) {
  return (
    <span className={`pill${jobStateKey(job.state) === 'failed' ? ' neg' : ''}`}>
      <JobShape state={job.state} />
      <span className="pill-label">{jobStateLabel(job.state)}</span>
    </span>
  )
}
