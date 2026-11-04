/** The corner card's size and place. It is 16:9, never smaller than MIN wide, and never more than a third of the window
    across or down (the window can be too small for MIN, which wins). */
export const MIN = 220
export const DEFAULT = 340
export const GAP = 16

export interface Box { x: number; y: number; w: number }

export const heightOf = (w: number) => (w * 9) / 16

/** The widest the card may be: a third of the window across and a third down. */
export function maxWidth(vw: number, vh: number): number {
  return Math.max(MIN, Math.floor(Math.min(vw / 3, (vh / 3) * (16 / 9))))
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
