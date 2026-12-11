import type { SVGProps } from 'react'

export type ShapeProps = SVGProps<SVGSVGElement>

/** The frame for the pills' state shapes: the 10px box and nothing else. Every shape carries its own
 *  fill or stroke, so a filled dot stays filled and a ring stays a ring. */
export function Shape({ children, viewBox = '0 0 10 10', ...rest }: ShapeProps) {
  return (
    <svg viewBox={viewBox} aria-hidden="true" {...rest}>
      {children}
    </svg>
  )
}
