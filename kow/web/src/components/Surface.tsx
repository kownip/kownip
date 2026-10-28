import type { ElementType, HTMLAttributes, ReactNode } from 'react'
import './Surface.css'

export type SurfaceVariant = 'panel' | 'tile' | 'pending'

export interface SurfaceProps extends HTMLAttributes<HTMLElement> {
  /** Element to render. Defaults to a div. */
  as?: ElementType
  /** `panel` (16px radius), `tile` (12px radius), `pending` (dashed, transparent, no edge). */
  variant?: SurfaceVariant
  children?: ReactNode
}

/** A quiet content surface: a low white fill over a dark base, a hairline border and a crisp 1px
    lit top edge that fades toward the corners. No backdrop blur and no interior shading: content
    sits on the backdrop, it does not float above it. Glass is for the navigation layer (Glass.tsx). */
export function Surface({ as: Tag = 'div', variant = 'panel', className, children, ...rest }: SurfaceProps) {
  const cls = ['kow-surface', `kow-surface--${variant}`, className].filter(Boolean).join(' ')
  return (
    <Tag className={cls} {...rest}>
      {children}
    </Tag>
  )
}
