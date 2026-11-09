import { Link } from '../router'
import type { Queue, QueueLane } from '../api/client'
import './RunningTasks.css'

export type RunningTask = Queue['running_tasks'][number]

/** The tasks moss is running right now, one quiet line each: the kind, what it works on, a link to the task and a
    button that points a live log at it. moss names a running task by kind and key only, so the key is all there is
    to show; the task's own page has the rest. */
export function RunningTaskList({
  tasks,
  selectedId,
  onLog,
  onJobLog,
}: {
  tasks: RunningTask[]
  selectedId?: string
  onLog?: (task: RunningTask) => void
  onJobLog?: (task: RunningTask) => void
}) {
  return (
    <ul className="running-list">
      {tasks.map((task) => (
        <li key={task.id} data-selected={task.id === selectedId ? '' : undefined}>
          <span className="rt-kind">{task.kind}</span>
          <span className="rt-key" title={task.key}>{task.key}</span>
          <span className="rt-actions">
            <Link className="btn" to={`/tasks/${task.id}`} aria-label={`Details for ${task.kind} ${task.key}`}>Details</Link>
            {onLog && (
              <button
                type="button"
                className="btn"
                aria-pressed={task.id === selectedId}
                aria-label={`Log for ${task.kind} ${task.key}`}
                onClick={() => onLog(task)}
              >
                Log
              </button>
            )}
            {onJobLog && task.job_id && (
              <button type="button" className="btn" aria-label={`Job log for ${task.kind} ${task.key}`} onClick={() => onJobLog(task)}>
                Job log
              </button>
            )}
          </span>
        </li>
      ))}
    </ul>
  )
}

/** The `workers` lane drawn as its slots: one tile per slot, filled while a task runs and quiet while idle. moss does
    not say which worker holds a task, so tasks fill the slots in the order it lists them; read a tile as "a slot is
    busy with this", not as a fixed worker. */
export function WorkerSlots({ lane, tasks }: { lane: QueueLane; tasks: RunningTask[] }) {
  const slots = Array.from({ length: Math.max(lane.capacity, tasks.length) }, (_, i) => tasks[i])
  return (
    <ul className="worker-slots" aria-label={`${lane.used} of ${lane.capacity} worker slots busy`}>
      {slots.map((task, i) => (
        <li key={task?.id ?? `idle-${i}`} data-busy={task ? '' : undefined}>
          <span className="ws-n">Slot {i + 1}</span>
          {task ? (
            <>
              <span className="rt-kind">{task.kind}</span>
              <Link className="ws-key" to={`/tasks/${task.id}`} title={task.key}>{task.key}</Link>
            </>
          ) : (
            <span className="ws-idle">Idle</span>
          )}
        </li>
      ))}
    </ul>
  )
}
