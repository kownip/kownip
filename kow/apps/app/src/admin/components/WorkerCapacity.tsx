import type { CSSProperties } from 'react'
import type { QueueLane } from '../api/queries/jobs'
import './WorkerCapacity.css'

const MAX_SEGMENTS = 20

export function WorkerCapacity({ workers, heading = false }: { workers?: QueueLane; heading?: boolean }) {
  const capacity = workers?.capacity ?? 0

  return (
    <div className="worker-capacity">
      <div className="worker-capacity-value">
        {heading ? <h2>Workers</h2> : <span>Workers busy</span>}
        <span><strong>{workers?.used.toLocaleString() ?? '—'}</strong>{workers && <> / {capacity.toLocaleString()}{heading && ' busy'}</>}</span>
      </div>
      {workers && capacity > 0 && (
        capacity <= MAX_SEGMENTS ? (
          <div
            className="worker-capacity-track"
            style={{ '--worker-segments': capacity } as CSSProperties}
            aria-hidden="true"
          >
            {Array.from({ length: capacity }, (_, index) => (
              <span key={index} data-busy={index < workers.used ? '' : undefined} />
            ))}
          </div>
        ) : (
          <div className="worker-capacity-track" data-continuous="" aria-hidden="true">
            <span data-busy="" style={{ inlineSize: `${Math.min(100, workers.used / capacity * 100)}%` }} />
          </div>
        )
      )}
    </div>
  )
}
