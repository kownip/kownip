import { Shape, type ShapeProps } from './Shape'

/** The running state's shape: a half-filled ring, so the shape says running without colour. */
export function StateRunningIcon(props: ShapeProps) {
  return (
    <Shape {...props}>
      <circle cx="5" cy="5" r="3.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
      <path d="M5 1.5a3.5 3.5 0 0 1 0 7z" fill="currentColor" />
    </Shape>
  )
}
