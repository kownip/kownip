import type { ReactNode } from 'react'
import type { Job } from '../api/client'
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
      {children}
    </span>
  )
}

/** The library state, in the same words and shapes the live page has always used. */
export function StatusPill({ kind, job }: { kind: StatusKind; job: Job | undefined }) {
  if (kind === 'running') return <RunPill>{job?.kind === 'metadata' ? 'Matching metadata' : 'Scanning'}</RunPill>
  if (kind === 'new') {
    return (
      <span className="pill">
        <svg viewBox="0 0 10 10" aria-hidden="true"><circle cx="5" cy="5" r="3.5" fill="none" stroke="currentColor" strokeWidth="1.5" /></svg>
        Not scanned yet
      </span>
    )
  }
  if (kind === 'failed') {
    return (
      <span className="pill neg">
        <svg viewBox="0 0 10 10" aria-hidden="true"><path d="M5 1 9.5 9h-9z" fill="currentColor" /></svg>
        Failed files
      </span>
    )
  }
  return (
    <span className="pill">
      <svg viewBox="0 0 10 10" aria-hidden="true"><circle cx="5" cy="5" r="4" fill="currentColor" /></svg>
      Scanned
    </span>
  )
}

const JOB_LABEL: Record<Job['state'], string> = {
  running: 'Running',
  succeeded: 'Succeeded',
  failed: 'Failed',
  canceled: 'Canceled',
}

function JobShape({ state }: { state: Job['state'] }) {
  if (state === 'succeeded') {
    return <svg viewBox="0 0 10 10" aria-hidden="true"><circle cx="5" cy="5" r="4" fill="currentColor" /></svg>
  }
  if (state === 'failed') {
    return <svg viewBox="0 0 10 10" aria-hidden="true"><path d="M5 1 9.5 9h-9z" fill="currentColor" /></svg>
  }
  if (state === 'canceled') {
    return (
      <svg viewBox="0 0 10 10" aria-hidden="true">
        <circle cx="5" cy="5" r="4" fill="none" stroke="currentColor" strokeWidth="1.4" />
        <path d="M2.6 7.4 7.4 2.6" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" />
      </svg>
    )
  }
  return (
    <svg viewBox="0 0 10 10" aria-hidden="true">
      <circle cx="5" cy="5" r="3.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
      <path d="M5 1.5a3.5 3.5 0 0 1 0 7z" fill="currentColor" />
    </svg>
  )
}

/** A finished or running job, in the drawer's job list. */
export function JobPill({ job }: { job: Job }) {
  return (
    <span className={`pill${job.state === 'failed' ? ' neg' : ''}`}>
      <JobShape state={job.state} />
      {JOB_LABEL[job.state]}
    </span>
  )
}
