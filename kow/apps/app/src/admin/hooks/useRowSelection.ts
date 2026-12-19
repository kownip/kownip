import { useCallback, useEffect, useRef, useState } from 'react'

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
 *
 * Select mode (`selecting`) is its own state. The toolbar's button (`SelectTools`) or a long press on a
 * row enters it; the same button or Escape leaves it and clears the selection. Deselecting the last
 * row does not leave it, and a selection never turns it on.
 */
export function useRowSelection(visibleIds: string[]) {
  const [selection, setSelection] = useState<ReadonlySet<string>>(() => new Set())
  const [selecting, setSelecting] = useState(false)
  // Once the mode has been entered, its button's icon changes with a motion; a page that loads is still.
  const [used, setUsed] = useState(false)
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

  /** Select these rows and no others: what is left to do after a bulk action that failed in part. */
  const setSelected = useCallback((ids: string[]) => {
    anchor.current = undefined
    setSelection(new Set(ids))
  }, [])

  const enter = useCallback(() => {
    setSelecting(true)
    setUsed(true)
  }, [])
  const leave = useCallback(() => {
    setSelecting(false)
    clear()
  }, [clear])

  const longPressRow = (id: string) => {
    enter()
    selectRow(id, { shift: false, meta: false, ctrl: false })
  }

  // Escape leaves select mode, unless a menu or dialog is open (each closes itself) or the press
  // belongs to a text field. Capture phase, and the press is marked handled, so the shell's
  // Escape-to-leave does not also fire.
  useEffect(() => {
    if (!selecting) return
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented) return
      if (document.querySelector('[role="menu"], [role="dialog"], [role="alertdialog"], dialog[open]')) return
      const target = event.target instanceof Element ? event.target : null
      if (target?.closest('input, textarea, select, [contenteditable="true"]')) return
      event.preventDefault()
      leave()
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [selecting, leave])

  /** The selected ids in the order on screen. */
  const selectedIds = () => {
    const ordered = order.current.filter((id) => selection.has(id))
    const seen = new Set(ordered)
    return [...ordered, ...visibleIds.filter((id) => selection.has(id) && !seen.has(id))]
  }

  return {
    selection, visibleCount: visibleIds.length, allVisibleSelected, selectRow, toggleAllVisible, setSelected, clear, selectedIds, rememberOrder,
    selecting, used, enter, leave, longPressRow,
  }
}

export type RowSelection = ReturnType<typeof useRowSelection>
