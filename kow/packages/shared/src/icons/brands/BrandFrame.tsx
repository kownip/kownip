import type { SVGProps } from 'react'

export type BrandProps = SVGProps<SVGSVGElement>

/** The frame of a brand mark: the 24px box that Simple Icons draws in, filled with the text colour. A brand mark is a
 *  filled shape, not a stroke icon: it is the one exception to the `Icon` frame. */
export function BrandFrame({ children, ...rest }: BrandProps) {
  return (
    <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true" {...rest}>
      {children}
    </svg>
  )
}
