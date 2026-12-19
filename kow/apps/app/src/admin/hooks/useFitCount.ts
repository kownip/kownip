import { useLayoutEffect, useState, type RefObject } from 'react'

/** How many items fit, side by side, in `room` with `gap` between them. When not all fit, the count leaves room for a
    `more` item (the "+N" chip) after them. At least one item shows, so the row is never only the count. */
export function fitCount(widths: number[], room: number, gap: number, more: number): number {
  const total = widths.reduce((sum, w) => sum + w, 0) + gap * Math.max(0, widths.length - 1)
  if (total <= room) return widths.length
  let used = more
  let shown = 0
  for (const w of widths) {
    if (used + gap + w > room) break
    used += gap + w
    shown += 1
  }
  return Math.max(1, shown)
}

/** How many of the row's `[data-fit-item]` children fit on its one line, with its `[data-fit-more]` child after them.
    An item that does not fit stays in the row but is taken out of the flow (`data-fit-hidden`, see the CSS of the
    row), so its width can still be measured. While they are measured the row has
    `data-fit-measure`: its CSS must then let no item shrink. Counted again when the row's width or the items change. */
export function useFitCount(row: RefObject<HTMLElement | null>, items: number, key: string): number {
  const [shown, setShown] = useState(items)
  useLayoutEffect(() => {
    const el = row.current
    if (!el) return
    const measure = () => {
      // An item that may shrink is measured at its full width, or a cut item would always count as one that fits.
      el.setAttribute('data-fit-measure', '')
      const children = [...el.children] as HTMLElement[]
      const widths = children.filter((c) => c.dataset.fitItem != null).map((c) => c.getBoundingClientRect().width)
      const more = children.find((c) => c.dataset.fitMore != null)?.getBoundingClientRect().width ?? 0
      const gap = parseFloat(getComputedStyle(el).columnGap) || 0
      el.removeAttribute('data-fit-measure')
      setShown(fitCount(widths, el.clientWidth, gap, more))
    }
    measure()
    if (typeof ResizeObserver === 'undefined') return
    const watcher = new ResizeObserver(measure)
    watcher.observe(el)
    return () => watcher.disconnect()
  }, [row, items, key])
  return Math.min(shown, items)
}
