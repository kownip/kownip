/** Relative luminance of an sRGB pixel, 0 to 1 (WCAG). */
export function luminance(r: number, g: number, b: number): number {
  const lin = (c: number) => { const s = c / 255; return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4 }
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

/** The brightest picture a white icon may sit on and still keep about 3:1 contrast. */
const LIMIT = 0.3
/** A dark layer is always there, so the pane keeps its shape on a mid-tone picture. */
const FLOOR = 0.1
const CEIL = 0.62

/** How much black to lay under a glass button over a picture of luminance `l`: the floor while the picture is dark
    enough, then just enough to pull a bright one back to the limit. Black at alpha `a` scales sRGB by (1 - a), which
    is about (1 - a)^2.2 in light, so the alpha is the inverse of that. */
export function scrimFor(l: number): number {
  if (!(l > LIMIT)) return FLOOR
  return Math.min(CEIL, Math.max(FLOOR, 1 - (LIMIT / l) ** (1 / 2.2)))
}
