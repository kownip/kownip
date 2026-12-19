import { useEffect, type RefObject } from 'react'

/** The lists of a widget that can be longer than its cell. */
const LISTS = '.kow-rows, .chart-bars, .dash-streams'

/** CSS lets a list wrap what does not fit into a column (or a row) outside its box, so a cell never shows half a row
    (Dashboard.css). This takes the rows that nobody sees out of the reach of the keyboard and of screen readers too. */
export function useCutRows(cell: RefObject<HTMLElement | null>) {
  useEffect(() => {
    const el = cell.current
    if (!el || typeof ResizeObserver === 'undefined') return
    const mark = () => {
      for (const list of el.querySelectorAll<HTMLElement>(LISTS)) {
        // Offsets, not rectangles: a widget that wiggles is turned a little.
        if (list.offsetHeight === 0) continue
        // A list that scrolls sideways has no cut rows: the ones outside its box are a swipe away.
        const scrolls = getComputedStyle(list).overflowX === 'auto'
        const rows = [...list.children] as HTMLElement[]
        for (const row of rows) {
          row.toggleAttribute('inert', !scrolls && (row.offsetHeight === 0 || row.offsetLeft - rows[0]!.offsetLeft >= list.clientWidth - 1))
        }
      }
    }
    const size = new ResizeObserver(mark)
    size.observe(el)
    const content = new MutationObserver(mark)
    content.observe(el, { childList: true, subtree: true, characterData: true })
    return () => {
      size.disconnect()
      content.disconnect()
    }
  }, [cell])
}
