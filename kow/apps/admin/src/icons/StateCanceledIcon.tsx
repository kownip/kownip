import { Shape, type ShapeProps } from './Shape'

/** Canceled: an open ring struck through, distinct from both the dot and the running half-ring. */
export function StateCanceledIcon(props: ShapeProps) {
  return (
    <Shape {...props}>
      <circle cx="5" cy="5" r="4" fill="none" stroke="currentColor" strokeWidth="1.4" />
      <path d="M2.6 7.4 7.4 2.6" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" />
    </Shape>
  )
}
