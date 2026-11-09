import { Surface, ChevronIcon } from '@kow/shared'
import { Link } from '../router'
import { useQueue } from '../api/hooks'
import { PRIORITIES, PRIORITY_LABEL } from './jobsModel'
import './QueueCard.css'

/** A small read of the scheduler beside the running jobs; the whole card opens the queue page. When moss cannot
    say, it still links there, with dashes for the figures. */
export function QueueCard() {
  const { data } = useQueue()
  const workers = data?.lanes.find((lane) => lane.name === 'workers')
  const waiting = data ? PRIORITIES.reduce((sum, priority) => sum + data.pending[priority], 0) : undefined
  const paused = data?.lanes.some((lane) => lane.paused_until)
  const figures: [string, string][] = [
    ['Workers busy', workers ? `${workers.used} of ${workers.capacity}` : '—'],
    ['Tasks running', data ? String(data.running) : '—'],
    ['Tasks waiting', waiting === undefined ? '—' : String(waiting)],
  ]
  const byPriority = data ? PRIORITIES.filter((priority) => data.pending[priority] > 0) : []
  const otherLanes = data?.lanes.filter((lane) => lane.name !== 'workers' && lane.used > 0) ?? []

  return (
    <Link className="queue-card-link" to="/queue" aria-label="Open the task queue">
      <Surface variant="panel" className="queue-card">
        <div className="qc-head">
          <h2>Task queue</h2>
          <span className="qc-open" aria-hidden="true"><ChevronIcon /></span>
        </div>
        <dl className="qc-figures">
          {figures.map(([label, value]) => (
            <div key={label}><dt>{label}</dt><dd>{value}</dd></div>
          ))}
        </dl>
        {byPriority.length > 0 && (
          <ul className="qc-split" aria-label="Waiting by priority">
            {byPriority.map((priority) => (
              <li key={priority}><span>{PRIORITY_LABEL[priority]}</span><span>{data!.pending[priority]}</span></li>
            ))}
          </ul>
        )}
        {otherLanes.length > 0 && (
          <p className="qc-note">In use: {otherLanes.map((lane) => `${lane.name} ${lane.used}/${lane.capacity}`).join(' · ')}</p>
        )}
        {paused && <p className="qc-note">A lane is paused</p>}
      </Surface>
    </Link>
  )
}
