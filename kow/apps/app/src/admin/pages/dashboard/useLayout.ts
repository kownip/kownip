/* The saved layout of the Dashboard, for the page and for the pin buttons of Insights. It follows the person to every
   device with the portal's other preferences (`portalPrefs.ts`). */
import { useCallback, useMemo } from 'react'
import { clearStored, defineKey, useStored } from '@kow/shared'
import { DASHBOARD } from '../../../portalPrefs'
import { WIDGETS, isWidgetId, type WidgetId } from './catalog'
import { layoutOf, toSaved, withKeys, type Placed } from './layout'

/** The Insights cards this browser pinned before the Dashboard had widgets. Only read: they show at the end of the layout,
    and the first save makes them part of it and clears this key. Saving them at once could replace a layout that the
    person made on another device and that this browser has not read yet. */
export const OLD_PINS = defineKey<WidgetId[]>('kow.admin.dashboard.pins', [], (raw) =>
  Array.isArray(raw)
    ? [...new Set(raw.filter((id): id is WidgetId => typeof id === 'string' && isWidgetId(id) && WIDGETS[id].group === 'insights'))]
    : undefined)

export function useLayout(): { list: Placed[]; save: (next: readonly Placed[]) => void } {
  const [saved, setSaved] = useStored(DASHBOARD)
  const [oldPins] = useStored(OLD_PINS)
  const list = useMemo(() => withKeys(layoutOf(saved, oldPins)), [saved, oldPins])
  const save = useCallback((next: readonly Placed[]) => {
    setSaved(toSaved(next))
    clearStored(OLD_PINS)
  }, [setSaved])
  return { list, save }
}
