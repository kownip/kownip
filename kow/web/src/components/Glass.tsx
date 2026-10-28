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

/** Glass, reserved for the navigation layer: the header, rail, menus, drawers and toasts float
    above the content, so they get the translucent fill, blur, inset outline and brighter top edge.
    Content (panels, tables, rows) uses Surface instead; never put one glass element on another.
    Fallbacks for no backdrop-filter and reduced transparency live here once. */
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
