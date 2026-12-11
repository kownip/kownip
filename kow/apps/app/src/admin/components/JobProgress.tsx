import { Dash } from '../pages/LibraryStatus'
import { KIND_WORD, progressView } from '../pages/jobsModel'
import type { Job } from '../api/queries/jobs'
import { ProgressBar } from './ProgressBar'

/** The running job's own progress: the walk in words, then the task counters, or nothing yet. */
export function Progress({ job, library, showPhase }: { job: Job | undefined; library: string; showPhase?: boolean }) {
  if (!job) return <Dash />
  const v = progressView(job)
  if (!v) return <Dash />
  if (v.bar) {
    return (
      <ProgressBar
        key={job.id}
        done={v.bar.done}
        total={v.bar.total}
        text={showPhase ? <span>{v.text}</span> : undefined}
        label={`${library} ${KIND_WORD[job.kind].toLowerCase()} progress`}
      />
    )
  }
  return <span className="live-walk">{v.text}</span>
}
