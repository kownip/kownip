import type { SVGProps } from 'react'

export type IconProps = SVGProps<SVGSVGElement> & {
  /** The set's round caps and joins. Only the 14px error glyph turns them off: its dot is a
   *  near-zero-length line, and round caps would swell it. */
  roundCaps?: boolean
}

/** The frame every stroke icon is drawn in: a 20px box, no fill, one 1.5 stroke, round caps and joins. */
export function Icon({ children, viewBox = '0 0 20 20', roundCaps = true, ...rest }: IconProps) {
  return (
    <svg
      viewBox={viewBox}
      fill="none"
      stroke="currentColor"
      strokeWidth={1.5}
      strokeLinecap={roundCaps ? 'round' : undefined}
      strokeLinejoin={roundCaps ? 'round' : undefined}
      aria-hidden="true"
      {...rest}
    >
      {children}
    </svg>
  )
}
