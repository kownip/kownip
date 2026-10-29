import { Shape, type ShapeProps } from './Shape'

/** Not scanned yet, queued or paused: a hollow ring, the neutral state. */
export function StateRingIcon(props: ShapeProps) {
  return (
    <Shape {...props}>
      <circle cx="5" cy="5" r="3.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
    </Shape>
  )
}
