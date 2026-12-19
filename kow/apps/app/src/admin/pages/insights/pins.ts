/* The Insights cards an admin can pin to the Dashboard. A pin adds the widget of the card to the Dashboard's layout, and
   taking it off removes that widget; the widget reads the card's figures again over the last 30 days. */
import { WIDGETS, widgetDef } from '../dashboard/catalog'
import { addWidget, canAdd } from '../dashboard/layout'
import { useLayout } from '../dashboard/useLayout'

/** The pinnable cards, by the id of their widget: the ones that show the same figures on both pages. */
export const PIN_CARDS = {
  'viewing-time': { title: WIDGETS['viewing-time'].name, tab: 'playback' },
  'first-play': { title: WIDGETS['first-play'].name, tab: 'library' },
  ratings: { title: WIDGETS.ratings.name, tab: 'library' },
  decades: { title: WIDGETS.decades.name, tab: 'library' },
  genres: { title: WIDGETS.genres.name, tab: 'library' },
  coverage: { title: WIDGETS.coverage.name, tab: 'library' },
} as const

export type PinId = keyof typeof PIN_CARDS

export function usePins() {
  const { list, save } = useLayout()
  const has = (id: PinId) => list.some((w) => w.id === id)
  return {
    has,
    toggle: (id: PinId) => {
      if (has(id)) save(list.filter((w) => w.id !== id))
      else if (canAdd(list, id)) save(addWidget(list, id, widgetDef(id).start))
    },
  }
}
