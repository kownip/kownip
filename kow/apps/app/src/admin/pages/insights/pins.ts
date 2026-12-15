/* The Insights cards an admin can pin to the Dashboard. A pin is only the card's id, kept in this browser's
   localStorage; the Dashboard reads the card's figures again over the last 30 days. */
import { defineKey, useStored } from '@kow/shared'

/** The pinnable cards: the ones that show the same figures on both pages. */
export const PIN_CARDS = {
  'viewing-time': { title: 'Viewing time', tab: 'playback' },
  'first-play': { title: 'Time to first play', tab: 'library' },
  ratings: { title: 'Plays by content rating', tab: 'library' },
  decades: { title: 'Plays by release decade', tab: 'library' },
  genres: { title: 'Plays by genre', tab: 'library' },
  coverage: { title: 'Coverage', tab: 'library' },
} as const

export type PinId = keyof typeof PIN_CARDS
export const isPinId = (v: unknown): v is PinId => typeof v === 'string' && Object.hasOwn(PIN_CARDS, v)

/** The pinned ids, in the order they were pinned. An id this version does not know is dropped. */
const PINS = defineKey<PinId[]>('kow.admin.dashboard.pins', [], (raw) =>
  Array.isArray(raw) ? [...new Set(raw.filter(isPinId))] : undefined)

export function usePins() {
  const [pins, setPins] = useStored(PINS)
  return {
    pins,
    has: (id: PinId) => pins.includes(id),
    toggle: (id: PinId) => setPins((all) => (all.includes(id) ? all.filter((p) => p !== id) : [...all, id])),
    remove: (id: PinId) => setPins((all) => all.filter((p) => p !== id)),
  }
}
