import { Link } from '../router'
import type { Queue } from '../api/queries/jobs'
import './RunningTasks.css'

export type RunningTask = Queue['running_tasks'][number]

/** The tasks moss is running right now, one quiet line each: the kind, what it works on, a link to the task and a
    button that points a live log at it. moss names a running task by kind and key only, so the key is all there is
    to show; the task's own page has the rest. */
export function RunningTaskList({
  tasks,
  selectedId,
  selectedJobTaskId,
  onLog,
  onJobLog,
}: {
  tasks: RunningTask[]
  selectedId?: string
  selectedJobTaskId?: string
  onLog?: (task: RunningTask) => void
  onJobLog?: (task: RunningTask) => void
}) {
  return (
    <ul className="running-list">
      {tasks.map((task) => (
        <li key={task.id} data-selected={task.id === selectedId || task.id === selectedJobTaskId ? '' : undefined}>
          <span className="rt-identity">
            <span className="rt-kind">{task.kind}</span>
            <span className="rt-key" title={task.key}>{task.key}</span>
          </span>
          <span className="rt-actions">
            <Link className="btn" to={`/tasks/${task.id}`} aria-label={`Details for ${task.kind} ${task.key}`}>Details</Link>
            {onLog && (
              <button
                type="button"
                className="btn"
                aria-pressed={task.id === selectedId}
                aria-label={`Task log for ${task.kind} ${task.key}`}
                onClick={() => onLog(task)}
              >
                Task log
              </button>
            )}
            {onJobLog && task.job_id && (
              <button
                type="button"
                className="btn"
                aria-pressed={task.id === selectedJobTaskId}
                aria-label={`Job log for ${task.kind} ${task.key}`}
                onClick={() => onJobLog(task)}
              >
                Job log
              </button>
            )}
          </span>
        </li>
      ))}
    </ul>
  )
}
