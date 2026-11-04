export type CardSize = 'compact' | 'medium' | 'large' | 'x-large'
export const CARD_SIZES: CardSize[] = ['compact', 'medium', 'large', 'x-large']
const SIZE_KEY = 'kow-card-size'

/** The poster size the person chose. needs moss: a per-user preference, kept in this browser for now. */
export const readSize = (): CardSize => {
  const v = typeof localStorage === 'undefined' ? null : localStorage.getItem(SIZE_KEY)
  return CARD_SIZES.includes(v as CardSize) ? (v as CardSize) : 'medium'
}
export const saveSize = (size: CardSize) => { try { localStorage.setItem(SIZE_KEY, size) } catch { /* blocked storage keeps the default */ } }
