/** Largest first. A size is in units of 1024, as moss counts its caches: 1G is 1 GiB. */
const UNITS: [string, number][] = [['T', 1024 ** 4], ['G', 1024 ** 3], ['M', 1024 ** 2], ['K', 1024], ['B', 1]]

/** Bytes as a size that reads back to the same number, in the largest unit that divides it evenly: `1G`, `1536M`. */
export function formatSize(bytes: number): string {
  for (const [unit, size] of UNITS) {
    if (bytes >= size && bytes % size === 0) return `${bytes / size}${unit}`
  }
  return String(bytes)
}

/** The bytes in a typed size such as `512M`, `1.5 GB` or `2GiB`, or undefined when the text is not one. Only 0 needs no unit. */
export function parseSize(text: string): number | undefined {
  const match = /^(\d+(?:\.\d+)?)\s*(?:([KMGT])(?:I?B)?|B)$/.exec(text.trim().toUpperCase())
  if (!match) return /^\s*0\s*$/.test(text) ? 0 : undefined
  const size = UNITS.find(([unit]) => unit === (match[2] ?? 'B'))![1]
  return Math.round(Number(match[1]) * size)
}
