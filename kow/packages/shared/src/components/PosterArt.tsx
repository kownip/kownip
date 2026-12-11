import { forwardRef, type CSSProperties, type ReactNode } from 'react'
import './PosterArt.css'

/** Shared frame for poster artwork on Home and in library shelves. */
export const PosterArt = forwardRef<HTMLSpanElement, { className?: string; style?: CSSProperties; children?: ReactNode }>(
  function PosterArt({ className, style, children }, ref) {
    return <span ref={ref} className={`poster-art${className ? ` ${className}` : ''}`} data-material="tile" style={style}>{children}</span>
  },
)
