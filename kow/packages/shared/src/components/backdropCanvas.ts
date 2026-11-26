// Paints the backdrop once into a canvas, blending the three glows and the left vignette in floating
// point and dithering before rounding to 8 bits, so there are no colour bands where fields overlap.
// FIELD must match scripts/gen-backdrop-assets.mjs (the mask variant's blob.png).
const FIELD = { k: 3.2, peak: 0.62 }

type Rgba = [number, number, number, number]
type Blob = { cx: number; cy: number; rx: number; ry: number }

/**
 * A CSS colour string as 0-255 channels and a 0-1 alpha. Reads hex (#rgb, #rgba, #rrggbb, #rrggbbaa),
 * rgb() and rgba(), and color(srgb ...). The production build minifies the --backdrop-* tokens from
 * rgba() to 8-digit hex, so hex must be read too.
 */
export function parseColor(text: string): Rgba {
  const t = text.trim()
  const hex = /^#([\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})$/i.exec(t)?.[1]
  if (hex) {
    const pairs = hex.length <= 4 ? [...hex].map((c) => c + c) : (hex.match(/../g) ?? [])
    const [r = 0, g = 0, b = 0, a = 255] = pairs.map((p) => parseInt(p, 16))
    return [r, g, b, a / 255]
  }
  const n = (t.replace(/^color\(\s*srgb/i, '').match(/[\d.]+%?/g) ?? []).map((s) =>
    s.endsWith('%') ? parseFloat(s) / 100 : parseFloat(s),
  )
  const scale = t.startsWith('color(') ? 255 : 1
  return [(n[0] ?? 0) * scale, (n[1] ?? 0) * scale, (n[2] ?? 0) * scale, n[3] ?? 1]
}

/** The three glow boxes, mirroring the sizes and offsets in Backdrop.css, grown by the blur reach. */
function blobs(vw: number, vh: number): Blob[] {
  const small = vw <= 1200
  const pad = small ? 450 : 600
  const boxes = small
    ? [
        { w: 660, h: 480, x: -0.12 * vw, y: -0.12 * vh },
        { w: 600, h: 460, x: vw + 0.16 * vw - 600, y: 0.3 * vh },
        { w: 660, h: 480, x: 0.1 * vw, y: vh + 0.18 * vh - 480 },
      ]
    : [
        { w: 900, h: 640, x: -0.08 * vw, y: -0.16 * vh },
        { w: 800, h: 600, x: vw + 0.1 * vw - 800, y: 0.2 * vh },
        { w: 880, h: 620, x: 0.22 * vw, y: vh + 0.26 * vh - 620 },
      ]
  return boxes.map((b) => ({ cx: b.x + b.w / 2, cy: b.y + b.h / 2, rx: b.w / 2 + pad, ry: b.h / 2 + pad }))
}

export function paintBackdrop(canvas: HTMLCanvasElement, root: HTMLElement) {
  const w = Math.max(1, window.innerWidth)
  const h = Math.max(1, window.innerHeight)
  const ctx = canvas.getContext('2d')
  if (!ctx) return
  canvas.width = w
  canvas.height = h

  const style = getComputedStyle(root)
  const tokens = [1, 2, 3].map((i) => parseColor(style.getPropertyValue(`--backdrop-${i}`)))
  const ground = parseColor(getComputedStyle(canvas.parentElement ?? root).backgroundColor)
  const opacity = w <= 600 ? 0.7 : 1
  const layers = blobs(w, h).map((blob, i) => ({ blob, color: tokens[i] ?? ([0, 0, 0, 0] as Rgba) }))
  const edge = Math.exp(-FIELD.k)

  const img = ctx.createImageData(w, h)
  const px = img.data
  let o = 0
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      let r = ground[0], g = ground[1], b = ground[2]
      for (const { blob: f, color } of layers) {
        const dx = (x + 0.5 - f.cx) / f.rx
        const dy = (y + 0.5 - f.cy) / f.ry
        const d2 = dx * dx + dy * dy
        if (d2 >= 1) continue
        const fall = (Math.exp(-FIELD.k * d2) - edge) / (1 - edge)
        const a = color[3] * opacity * FIELD.peak * fall
        r += (color[0] - r) * a
        g += (color[1] - g) * a
        b += (color[2] - b) * a
      }
      // the left vignette (Backdrop.css ::after): black at .75 -> .35 at 160px -> 0 at 420px
      const v = x < 160 ? 0.75 - (0.4 * x) / 160 : x < 420 ? (0.35 * (420 - x)) / 260 : 0
      const keep = 1 - v
      // triangular dither of about one level, so rounding never lines up into bands
      const n = Math.random() + Math.random() - 1
      px[o++] = r * keep + n
      px[o++] = g * keep + n
      px[o++] = b * keep + n
      px[o++] = 255
    }
  }
  ctx.putImageData(img, 0, 0)
}
