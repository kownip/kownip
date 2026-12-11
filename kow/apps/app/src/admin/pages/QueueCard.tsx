import { Surface, ChevronIcon } from '@kow/shared'
import { Link } from '../router'
import { useSchedulerQueue } from '../api/queries/jobs'
import { WorkerCapacity } from '../components/WorkerCapacity'
import { PRIORITIES, PRIORITY_LABEL } from './jobsModel'
import './QueueCard.css'

/** The Jobs page summary links to the task queue. Dashes mark missing counts. */
export function QueueCard() {
  const { data } = useSchedulerQueue()
  const workers = data?.lanes.find((lane) => lane.name === 'workers')
  const byPriority = data ? PRIORITIES.flatMap((priority) => {
    const count = data.pending[priority] ?? 0
    return count > 0 ? [{ label: PRIORITY_LABEL[priority], count }] : []
  }) : []
  const waiting = data ? byPriority.reduce((sum, priority) => sum + priority.count, 0) : undefined
  const otherLanes = data?.lanes.filter((lane) => lane.name !== 'workers' && lane.used > 0) ?? []
  const paused = data?.lanes.some((lane) => lane.paused_until)

  return (
    <Link className="queue-card-link" to="/queue" aria-label="Open queue">
      <Surface variant="panel" className="queue-card">
        <div className="qc-head">
          <h2>Task queue</h2>
          <span className="qc-open">Open queue <ChevronIcon aria-hidden="true" /></span>
        </div>
        <WorkerCapacity workers={workers} />
        <div className="qc-counts">
          <span><strong>{data?.running.toLocaleString() ?? '—'}</strong> {data?.running === 1 ? 'task running' : 'tasks running'}</span>
          <span><strong data-waiting={waiting ? '' : undefined}>{waiting?.toLocaleString() ?? '—'}</strong> {waiting === 1 ? 'task waiting' : 'tasks waiting'}</span>
        </div>
        {byPriority.length > 0 && (
          <p className="qc-note">{byPriority.map(({ label, count }) => `${count.toLocaleString()} ${label.toLowerCase()}`).join(' · ')}</p>
        )}
        {otherLanes.length > 0 && (
          <p className="qc-note">In use: {otherLanes.map((lane) => `${lane.name} ${lane.used}/${lane.capacity}`).join(' · ')}</p>
        )}
        {paused && <p className="qc-note">A lane is paused</p>}
      </Surface>
    </Link>
  )
}
