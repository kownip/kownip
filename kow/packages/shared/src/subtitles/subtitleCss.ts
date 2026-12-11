import type { CSSProperties } from 'react'
import { subtitleFont } from './fonts'
import type { SubtitleEdge, SubtitleStyle } from './style'

/** The safe area is inset by this percent of the frame on every side. */
export const SAFE_INSET = 5

function rgba(hex: string, alpha: number): string {
  const n = parseInt(hex.slice(1), 16)
  return `rgba(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}, ${alpha})`
}

const em = (n: number) => `${+n.toFixed(3)}em`

/** An outline of width `r` as a ring of hard shadows. Unlike `-webkit-text-stroke`, whose sharp corners spike on
    letters like W and k, a ring of shadows is round at every corner and never eats into the letter. */
function ring(r: number, ink: string, dx = 0, dy = 0): string {
  const steps = 24
  return Array.from({ length: steps }, (_, i) => {
    const a = (i / steps) * Math.PI * 2
    return `${em(Math.cos(a) * r + dx)} ${em(Math.sin(a) * r + dy)} 0 ${ink}`
  }).join(', ')
}

/** The edge as one text-shadow. `k` is the style's edge size, `angle` the way a shadow falls (degrees clockwise from
    the right; 45 is down and right), `edgeColor` the ink. */
function shadowFor(edge: SubtitleEdge, k: number, angle: number, edgeColor: string): string {
  const soft = (a: number) => rgba(edgeColor, a)
  // A step of `m` em along the angle. The designs below were drawn for 45 degrees, where a step of m is (m, m).
  const rad = (angle * Math.PI) / 180
  const ux = Math.cos(rad) * Math.SQRT2
  const uy = Math.sin(rad) * Math.SQRT2
  const at = (m: number, blur = 0) => `${em(m * k * ux)} ${em(m * k * uy)} ${em(blur * k)}`
  switch (edge) {
    case 'none':
      return 'none'
    case 'outline':
      return ring(0.08 * k, soft(0.95))
    // The outline plus a hard offset copy of the whole outlined letter, as libass draws an ASS shadow. The shadow has
    // to be the outlined shape (a ring and its centre, moved together), or the outline hides it.
    case 'outline-shadow': {
      const ink = soft(0.95)
      const dx = 0.05 * k * ux
      const dy = 0.05 * k * uy
      return `${ring(0.097 * k, ink)}, ${ring(0.097 * k, ink, dx, dy)}, ${at(0.05)} ${ink}`
    }
    // Layered so the shadow keeps the text legible on a bright picture without an outline. The offsets are large
    // enough to read at the preview's small size, where 0.06em is under a pixel.
    case 'shadow':
      return `${at(0.1, 0.06)} ${soft(0.95)}, ${at(0.18, 0.14)} ${soft(0.95)}, ${at(0.24, 0.3)} ${soft(0.8)}, 0 0 ${em(0.35 * k)} ${soft(0.8)}`
    // A light edge on the side the light comes from and a dark one on the side the shadow falls: the letters look
    // pressed out of the picture.
    case 'raised':
      return `${at(-0.06)} rgba(255, 255, 255, 0.85), ${at(0.1)} ${soft(0.95)}, ${at(0.16, 0.08)} ${soft(0.95)}, ${at(0.22, 0.2)} ${soft(0.7)}, 0 0 ${em(0.3 * k)} ${soft(0.6)}`
  }
}

/**
 * The style as CSS custom properties plus the font size. Size is in `cqh`, so the nearest ancestor
 * must be a size container (`container-type: size`; the player frame). Pure: same style, same output.
 * `.kow-subtitle` (subtitles.css) reads the custom properties.
 */
export function subtitleCss(style: SubtitleStyle): CSSProperties {
  const offset = SAFE_INSET + (style.position / 100) * (100 - 2 * SAFE_INSET)
  const vars: Record<string, string> = {
    '--sub-font': subtitleFont(style.font).stack,
    '--sub-size': `${style.size}cqh`,
    '--sub-color': style.color,
    '--sub-bg': rgba(style.background.color, style.background.opacity),
    '--sub-pad': `${style.background.padding}em`,
    '--sub-shadow': shadowFor(style.edge, style.edgeSize, style.edgeAngle, style.edgeColor),
    '--sub-offset': `${offset}cqh`,
  }
  return vars as CSSProperties
}
