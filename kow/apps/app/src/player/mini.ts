/** The corner card's size and place. It is 16:9, never smaller than MIN wide, and never more than a third of the window
    across or down (the window can be too small for MIN, which wins). */
export const MIN = 220
export const SMALL = 260
export const DEFAULT = 340
export const GAP = 16

export interface Box { x: number; y: number; w: number }

export const heightOf = (w: number) => (w * 9) / 16

/** The widest the card may be: half the window across and half down. */
export function maxWidth(vw: number, vh: number): number {
  return Math.max(MIN, Math.floor(Math.min(vw / 2, (vh / 2) * (16 / 9))))
}

/** The three sizes, small to large; in a small window they may coincide. */
export const sizes = (vw: number, vh: number): [number, number, number] => {
  const max = maxWidth(vw, vh)
  return [Math.min(SMALL, max), Math.min(DEFAULT, max), max]
}

/** Which size a width is nearest to. */
export const sizeIndex = (w: number, vw: number, vh: number): 0 | 1 | 2 => {
  const all = sizes(vw, vh)
  return all.reduce<0 | 1 | 2>((best, s, i) => (Math.abs(s - w) < Math.abs(all[best] - w) ? (i as 0 | 1 | 2) : best), 0)
}

export function clampWidth(w: number, vw: number, vh: number): number {
  return Math.round(Math.min(maxWidth(vw, vh), Math.max(MIN, w)))
}

/** Keeps the whole card inside the window. */
export function clampBox(b: Box, vw: number, vh: number): Box {
  const w = clampWidth(b.w, vw, vh)
  return {
    w,
    x: Math.round(Math.min(Math.max(0, vw - w), Math.max(0, b.x))),
    y: Math.round(Math.min(Math.max(0, vh - heightOf(w)), Math.max(0, b.y))),
  }
}
