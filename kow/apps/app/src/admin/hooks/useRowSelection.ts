import { useCallback, useRef, useState } from 'react'

export interface RowModifiers {
  shift: boolean
  meta: boolean
  ctrl: boolean
}

/**
 * Row selection for a list page, the way Libraries does it. Selection is only ever a visible set:
 * search and filter prune it, sorting does not. A click toggles, a shift-click selects the range
 * between the last click and this one in the order shown. Give `visibleIds` in the page's order;
 * pass `rememberOrder` to the table's `onOrderChange` so ranges follow its sorting.
 */
export function useRowSelection(visibleIds: string[]) {
  const [selection, setSelection] = useState<ReadonlySet<string>>(() => new Set())
  const anchor = useRef<string | undefined>(undefined)
  const order = useRef<string[]>([])
  const rememberOrder = useCallback((ids: string[]) => { order.current = ids }, [])

  // Adjusting state during render is the documented way to derive it from the view: the prune is
  // committed before the new rows paint.
  const visibleKey = visibleIds.join('\u0001')
  const [view, setView] = useState(visibleKey)
  if (view !== visibleKey) {
    const visible = new Set(visibleKey ? visibleKey.split('\u0001') : [])
    setView(visibleKey)
    setSelection((previous) => {
      if ([...previous].every((id) => visible.has(id))) return previous
      return new Set([...previous].filter((id) => visible.has(id)))
    })
  }

  const allVisibleSelected = visibleIds.length > 0 && visibleIds.every((id) => selection.has(id))

  const selectRow = (id: string, modifiers: RowModifiers) => {
    const from = modifiers.shift ? anchor.current : undefined
    const start = from === undefined ? -1 : order.current.indexOf(from)
    const end = order.current.indexOf(id)
    const ranged = from !== undefined && start >= 0 && end >= 0
    setSelection((previous) => {
      const next = new Set(previous)
      if (ranged) {
        const [first, last] = start < end ? [start, end] : [end, start]
        for (let index = first; index <= last; index += 1) {
          const rowId = order.current[index]
          if (rowId !== undefined) next.add(rowId)
        }
        return next
      }
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
    if (!ranged) anchor.current = id
  }

  const toggleAllVisible = () => {
    setSelection((previous) => {
      const next = new Set(previous)
      if (allVisibleSelected) for (const id of visibleIds) next.delete(id)
      else for (const id of visibleIds) next.add(id)
      return next
    })
  }

  const clear = useCallback(() => {
    anchor.current = undefined
    setSelection(new Set<string>())
  }, [])

  /** The selected ids in the order on screen. */
  const selectedIds = () => {
    const ordered = order.current.filter((id) => selection.has(id))
    const seen = new Set(ordered)
    return [...ordered, ...visibleIds.filter((id) => selection.has(id) && !seen.has(id))]
  }

  return { selection, allVisibleSelected, selectRow, toggleAllVisible, clear, selectedIds, rememberOrder }
}
