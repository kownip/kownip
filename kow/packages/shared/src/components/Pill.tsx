import type { ReactNode } from 'react'
import { StateDotIcon } from '../icons/StateDotIcon'
import { StateRingIcon } from '../icons/StateRingIcon'
import { StateRunningIcon } from '../icons/StateRunningIcon'
import { StateTriangleIcon } from '../icons/StateTriangleIcon'
import './Pill.css'

export type PillTone = 'neutral' | 'positive' | 'negative' | 'warning' | 'running'

const SHAPE: Record<PillTone, ReactNode> = {
  neutral: <StateRingIcon />,
  positive: <StateDotIcon />,
  negative: <StateTriangleIcon />,
  warning: <StateTriangleIcon />,
  running: <StateRunningIcon />,
}

/** A state as a word with a shape: never colour alone. The shape follows the tone (dot, ring, triangle, spinner). */
export function Pill({ tone = 'neutral', children }: { tone?: PillTone; children: ReactNode }) {
  return (
    <span className={`kow-pill ${tone}`}>
      {SHAPE[tone]}
      <span className="kow-pill-label">{children}</span>
    </span>
  )
}
