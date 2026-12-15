import type { ReactNode } from 'react'
import type { Job } from '../api/queries/jobs'
import {
  StateCanceledIcon,
  StateCheckIcon,
  StateDotIcon,
  StateRingIcon,
  StateRunningIcon,
  StateTriangleIcon,
} from '@kow/shared'
import { jobStateKey, jobStateLabel } from './jobsModel'
import type { StatusKind } from './librariesModel'

export const Dash = ({ title }: { title?: string }) => (
  <span className="dash" aria-label="none" title={title}>—</span>
)

/** The running state's pill: a half-filled ring, so the shape says running without colour. */
export function RunPill({ children }: { children: ReactNode }) {
  return (
    <span className="pill">
      <StateRunningIcon />
      <span className="pill-label">{children}</span>
    </span>
  )
}

/** The library state's words; the cell's title keeps the full label when a column is narrow. */
export function statusLabel(kind: StatusKind, job: Job | undefined): string {
  if (kind === 'running') {
    if (job?.kind === 'metadata') return 'Matching metadata'
    if (job?.kind === 'segments' || job?.kind === 'segments.now' || job?.kind === 'segments.community') {
      return 'Detecting segments'
    }
    return 'Scanning'
  }
  if (kind === 'new') return 'Not scanned yet'
  if (kind === 'failed') return 'Failed files'
  if (kind === 'healthy') return 'Healthy'
  return 'Scanned'
}

/** The library state, in the same words and shapes the live page has always used. */
export function StatusPill({ kind, job }: { kind: StatusKind; job: Job | undefined }) {
  if (kind === 'running') return <RunPill>{statusLabel(kind, job)}</RunPill>
  if (kind === 'new') {
    return (
      <span className="pill">
        <StateRingIcon />
        <span className="pill-label">{statusLabel(kind, job)}</span>
      </span>
    )
  }
  if (kind === 'failed') {
    return (
      <span className="pill neg">
        <StateTriangleIcon />
        <span className="pill-label">{statusLabel(kind, job)}</span>
      </span>
    )
  }
  if (kind === 'healthy') {
    return (
      <span className="pill">
        <StateCheckIcon />
        <span className="pill-label">{statusLabel(kind, job)}</span>
      </span>
    )
  }
  return (
    <span className="pill">
      <StateDotIcon />
      <span className="pill-label">{statusLabel(kind, job)}</span>
    </span>
  )
}

function JobShape({ state }: { state: string }) {
  const key = jobStateKey(state)
  if (key === 'succeeded') return <StateDotIcon />
  if (key === 'failed') return <StateTriangleIcon />
  if (key === 'canceled') return <StateCanceledIcon />
  if (key === 'running') return <StateRunningIcon />
  // Queued, paused and anything else: a hollow circle, distinct from the running half-ring.
  return <StateRingIcon />
}

/** A job or task state as a pill: its shape and a word (`label`, or the job state's own). */
export function StatePill({ state, label }: { state: string; label?: string }) {
  return (
    <span className={`pill${jobStateKey(state) === 'failed' ? ' neg' : ''}`}>
      <JobShape state={state} />
      <span className="pill-label">{label ?? jobStateLabel(state)}</span>
    </span>
  )
}

/** A job's state, in the table and on its page. */
export function JobPill({ job }: { job: Job }) {
  return <StatePill state={job.state} />
}

/** A job's state as a small dot, for a narrow column. The word is its title and its text for screen readers. */
export function JobDot({ state }: { state: string }) {
  const label = jobStateLabel(state)
  return (
    <span className="job-dot" data-state={jobStateKey(state)} title={label}>
      <span className="sr">{label}</span>
    </span>
  )
}
