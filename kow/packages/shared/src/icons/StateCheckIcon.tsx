import { Shape, type ShapeProps } from './Shape'

/** Healthy: a check mark, so the shape says "nothing to fix" without colour. */
export function StateCheckIcon(props: ShapeProps) {
  return (
    <Shape {...props}>
      <path d="M1.5 5.5 4 8l4.5-6" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
    </Shape>
  )
}
