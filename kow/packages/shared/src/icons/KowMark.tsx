import type { SVGProps } from 'react'

/** The wordmark's mark: its own 24px drawing with a heavier square-cap stroke, not the 20px set. */
export function KowMark(props: SVGProps<SVGSVGElement>) {
  return (
    <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="square" aria-hidden="true" {...props}>
      <path d="M6 4v16M18 4 8.5 12.5M11.5 10.5 18 20" />
    </svg>
  )
}
