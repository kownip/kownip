import type { ElementType, HTMLAttributes, ReactNode } from 'react'
import type { ContentRole } from '../materials/materials'
import './Surface.css'

/** The content roles Surface accepts: `panel` and `tile` are the quiet surfaces, `data` is the calm
    one behind figures and charts, `pending` is the dashed "not available yet" look, and `well` is a nested row one step darker than its parent. */
export type SurfaceVariant = ContentRole

export interface SurfaceProps extends HTMLAttributes<HTMLElement> {
  /** Element to render. Defaults to a div. */
  as?: ElementType
  /** The content material role: `panel` (16px radius), `tile` (12px), `data`, `pending` (dashed) or `well`. */
  variant?: SurfaceVariant
  children?: ReactNode
}

/** A quiet content surface: it names one of the content material roles, and the fill, base, line,
    edge and radius come from materials/materials.css. There is no backdrop blur and no interior
    shading: content sits on the backdrop, it does not float above it. Glass is the navigation layer. */
export function Surface({ as: Tag = 'div', variant = 'panel', className, children, ...rest }: SurfaceProps) {
  const cls = ['kow-surface', `kow-surface--${variant}`, className].filter(Boolean).join(' ')
  return (
    <Tag className={cls} data-material={variant} {...rest}>
      {children}
    </Tag>
  )
}
