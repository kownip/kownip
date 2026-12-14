// Pixel checks on a screenshot, for layout bugs that the DOM cannot see (a blur drawn tile by tile, a black square
// behind a button). `measure` runs in a browser page (it needs a canvas): pass its source to page.evaluate, as the
// ultrawide journey does, or score a PNG from any browser with `verify-kownip.mjs measure`.

export /** Runs in the page: decodes a PNG screenshot and measures it. The screenshot is at device scale 1, so its pixels
    are CSS pixels of the viewport.
    - `edges(rect)`: the sharpest column-to-column step in `rect`, against the typical step. A soft blur changes
      slowly everywhere; a blur drawn tile by tile has columns where it jumps.
    - `mean(rect)`: the mean luminance (0-255).
    - `corners(rect)`: the darkest gap between a box's corner (inside its bounds, outside its rounded edge) and the
      page just outside the box. A black square behind a rounded button makes the corner much darker. */
async function measure(png, jobs) {
  const img = new Image()
  img.src = `data:image/png;base64,${png}`
  await img.decode()
  const canvas = document.createElement('canvas')
  canvas.width = img.width; canvas.height = img.height
  const ctx = canvas.getContext('2d')
  ctx.drawImage(img, 0, 0)
  const { data, width, height } = ctx.getImageData(0, 0, img.width, img.height)
  const lum = (x, y) => { const i = (Math.min(height - 1, Math.max(0, y)) * width + Math.min(width - 1, Math.max(0, x))) * 4; return 0.2126 * data[i] + 0.7152 * data[i + 1] + 0.0722 * data[i + 2] }
  const out = {}
  for (const [name, kind, r] of jobs) {
    const x0 = Math.max(1, Math.round(r.x)), x1 = Math.min(width - 1, Math.round(r.x + r.width)), y0 = Math.max(0, Math.round(r.y)), y1 = Math.min(height - 1, Math.round(r.y + r.height))
    if (kind === 'edges') {
      const steps = []
      for (let x = x0; x < x1; x++) { let s = 0; for (let y = y0; y < y1; y += 2) s += Math.abs(lum(x, y) - lum(x - 1, y)); steps.push(s / Math.ceil((y1 - y0) / 2)) }
      const sorted = [...steps].sort((a, b) => a - b)
      const typical = sorted[Math.floor(sorted.length / 2)] ?? 0
      const worst = sorted.at(-1) ?? 0
      out[name] = { worst: +worst.toFixed(2), typical: +typical.toFixed(2), at: x0 + steps.indexOf(worst) }
    } else if (kind === 'mean') {
      let s = 0, n = 0
      for (let y = y0; y < y1; y += 4) for (let x = x0; x < x1; x += 4) { s += lum(x, y); n++ }
      out[name] = +(s / n).toFixed(1)
    } else if (kind === 'corners') {
      const gaps = [[x0 + 1, y0 + 1, x0 - 3, y0 + 1], [x1 - 2, y0 + 1, x1 + 2, y0 + 1], [x0 + 1, y1 - 2, x0 - 3, y1 - 2], [x1 - 2, y1 - 2, x1 + 2, y1 - 2]]
        .map(([cx, cy, ox, oy]) => lum(ox, oy) - lum(cx, cy))
      out[name] = +Math.max(...gaps).toFixed(1)
    }
  }
  return out
}
