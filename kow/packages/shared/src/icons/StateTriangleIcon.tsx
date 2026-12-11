import { Shape, type ShapeProps } from './Shape'

/** Failed, or failed files: a filled triangle. */
export function StateTriangleIcon(props: ShapeProps) {
  return (
    <Shape {...props}>
      <path d="M5 1 9.5 9h-9z" fill="currentColor" />
    </Shape>
  )
}
