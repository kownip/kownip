import { Shape, type ShapeProps } from './Shape'

/** Scanned, succeeded, or anything finished well: a filled dot. */
export function StateDotIcon(props: ShapeProps) {
  return (
    <Shape {...props}>
      <circle cx="5" cy="5" r="4" fill="currentColor" />
    </Shape>
  )
}
