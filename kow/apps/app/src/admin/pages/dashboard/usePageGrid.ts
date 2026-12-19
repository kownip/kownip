import { useLayoutEffect, useState, type RefObject } from 'react'
import { gridAt } from './layout'

/** The grid that the page has room for now: its columns, the width of a cell and the gap. `page` is the element whose width
    the grid follows (`.dash-page`). */
export function usePageGrid(page: RefObject<HTMLElement | null>) {
  const [width, setWidth] = useState(1200)
  useLayoutEffect(() => {
    const el = page.current
    if (!el) return
    const read = () => { if (el.clientWidth > 0) setWidth(el.clientWidth) }
    read()
    if (typeof ResizeObserver === 'undefined') return
    const size = new ResizeObserver(read)
    size.observe(el)
    return () => size.disconnect()
  }, [page])
  return gridAt(width)
}
