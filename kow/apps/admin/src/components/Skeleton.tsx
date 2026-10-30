import type { CSSProperties } from 'react'
import './Skeleton.css'

export interface SkeletonBarProps {
  /** Width of the bar: a CSS length, or a number of pixels. */
  width?: CSSProperties['width']
  className?: string
}

/** One loading bar. Use it where a value or a line will be; keep the real layout around it. */
export function SkeletonBar({ width, className }: SkeletonBarProps) {
  const cls = ['sk', className].filter(Boolean).join(' ')
  return <span className={cls} style={width === undefined ? undefined : { width }} />
}
