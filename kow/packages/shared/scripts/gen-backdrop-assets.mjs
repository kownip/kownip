// Writes the two images the "mask" backdrop variant uses:
//   blob.png   a soft white blob whose alpha is the glow's falloff (tinted by CSS with --backdrop-N)
//   noise.png  a faint tiled dither, laid over the backdrop to break up 8-bit colour banding
// The falloff must match FIELD in src/components/backdropCanvas.ts.
import { deflateSync, crc32 } from 'node:zlib'
import { writeFileSync, mkdirSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const OUT = join(dirname(fileURLToPath(import.meta.url)), '../src/components/backdrop')
const K = 3.2
const PEAK = 0.62

function png(width, height, colorType, data) {
  const bpp = colorType === 4 ? 2 : 4
  const raw = Buffer.alloc((width * bpp + 1) * height)
  for (let y = 0; y < height; y++) {
    raw[y * (width * bpp + 1)] = 0
    data.copy(raw, y * (width * bpp + 1) + 1, y * width * bpp, (y + 1) * width * bpp)
  }
  const chunk = (type, body) => {
    const len = Buffer.alloc(4); len.writeUInt32BE(body.length)
    const td = Buffer.concat([Buffer.from(type), body])
    const crc = Buffer.alloc(4); crc.writeUInt32BE(crc32(td))
    return Buffer.concat([len, td, crc])
  }
  const ihdr = Buffer.alloc(13)
  ihdr.writeUInt32BE(width, 0); ihdr.writeUInt32BE(height, 4); ihdr[8] = 8; ihdr[9] = colorType
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk('IHDR', ihdr), chunk('IDAT', deflateSync(raw, { level: 9 })), chunk('IEND', Buffer.alloc(0)),
  ])
}

mkdirSync(OUT, { recursive: true })

// blob: grey+alpha, 700 x 613 (the 2100 x 1840 padded box of the largest blob, divided by 3)
{
  const w = 700, h = 613
  const d = Buffer.alloc(w * h * 2)
  const edge = Math.exp(-K)
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
    const dx = (x + 0.5) / w * 2 - 1, dy = (y + 0.5) / h * 2 - 1
    const r2 = dx * dx + dy * dy
    const g = r2 >= 1 ? 0 : (Math.exp(-K * r2) - edge) / (1 - edge)
    const i = (y * w + x) * 2
    d[i] = 255
    d[i + 1] = Math.round(g * PEAK * 255)
  }
  writeFileSync(join(OUT, 'blob.png'), png(w, h, 4, d))
}

// noise: white with a random alpha of 0..5 / 255, 256 x 256
{
  const n = 256
  const d = Buffer.alloc(n * n * 4)
  for (let i = 0; i < n * n; i++) {
    d[i * 4] = d[i * 4 + 1] = d[i * 4 + 2] = 255
    d[i * 4 + 3] = Math.floor(Math.random() * 6)
  }
  writeFileSync(join(OUT, 'noise.png'), png(n, n, 6, d))
}
console.log('wrote', OUT)
