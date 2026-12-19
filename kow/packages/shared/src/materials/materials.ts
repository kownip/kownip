/** The material contract: every translucent surface in KOW is one of these roles, and a theme
    implements each role once in `packages/shared/src/tokens/themes/<name>.css`. Components name a role; the theme decides
    the look. Chrome (glass) floats above the content; content roles sit on the backdrop. See
    MATERIALS.md. */

/** The chrome roles: the floating layer that sits over the content. Glass selects one of these. */
export const GLASS_ROLES = ['bar', 'side-rail', 'menu', 'sheet', 'toast', 'tip', 'control'] as const

/** The content roles: the quiet surface on the page. Surface selects one of these. */
export const CONTENT_ROLES = ['panel', 'tile', 'data', 'pending', 'well'] as const

/** The roles, in the order MATERIALS.md lists them: chrome first, content after. */
export const MATERIAL_ROLES = [...GLASS_ROLES, ...CONTENT_ROLES] as const

export type GlassRole = (typeof GLASS_ROLES)[number]

export type ContentRole = (typeof CONTENT_ROLES)[number]

export type MaterialRole = (typeof MATERIAL_ROLES)[number]

/** Every role defines all of these, so the contract is uniform. Content roles set `blur` to `none`. */
export const MATERIAL_PROPERTIES = [
  'fill',
  'base',
  'blur',
  'line',
  'edge',
  'shadow',
  'radius',
  'fallback',
] as const

export type MaterialProperty = (typeof MATERIAL_PROPERTIES)[number]

/** The custom property for one role property: `materialToken('sheet', 'blur')` is `--mat-sheet-blur`. */
export function materialToken(
  role: MaterialRole,
  prop: MaterialProperty,
): `--mat-${MaterialRole}-${MaterialProperty}` {
  return `--mat-${role}-${prop}`
}
