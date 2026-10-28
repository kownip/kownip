import type { ElementType, HTMLAttributes, ReactNode } from 'react'
import './Glass.css'

export type GlassVariant = 'panel' | 'tile' | 'pending'

export interface GlassProps extends HTMLAttributes<HTMLElement> {
  /** Element to render. Defaults to a div. */
  as?: ElementType
  /** `panel` (full recipe), `tile` (smaller, same fill/blur/edge), `pending` (dashed, no blur). */
  variant?: GlassVariant
  /** Add the dark dim layer under the glass fill (on by default for panels). */
  dim?: boolean
  children?: ReactNode
}

/** The shared glass surface: a dark dim layer under the glass fill, backdrop blur, an inset 1px
    outline and a brighter top edge. Fallbacks for no backdrop-filter and reduced transparency live
    here once. */
export function Glass({ as: Tag = 'div', variant = 'panel', dim, className, children, ...rest }: GlassProps) {
  const cls = ['kow-glass', `kow-glass--${variant}`, dim ? 'kow-glass--dim' : '', className]
    .filter(Boolean)
    .join(' ')
  return (
    <Tag className={cls} {...rest}>
      {children}
    </Tag>
  )
}
