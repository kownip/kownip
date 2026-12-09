import { defineTextKey, readStored, useStored, writeStored } from '@kow/shared'
import { APP_KEYS } from './storageKeys'

export type CardSize = 'compact' | 'medium' | 'large' | 'x-large'
export const CARD_SIZES: CardSize[] = ['compact', 'medium', 'large', 'x-large']

/** The poster size, as plain text. */
export const CARD_SIZE = defineTextKey<CardSize>(APP_KEYS.cardSize, 'medium', (v) => (CARD_SIZES.includes(v as CardSize) ? (v as CardSize) : undefined), (size) => size)

/** The poster size the person chose. It follows the user (moss key `appearance`, see `preferences/follow/`). */
export const readSize = (): CardSize => readStored(CARD_SIZE)
/** The poster size, read again when it changes here or on another device. */
export const useCardSize = (): CardSize => useStored(CARD_SIZE)[0]
export const saveSize = (size: CardSize) => writeStored(CARD_SIZE, size)

const SCALE: Record<CardSize, number> = { compact: 0.8, medium: 1, large: 1.4, 'x-large': 1.8 }

/** How wide a Home card is drawn, in CSS pixels (the `grid-auto-columns` of `.hm-row` in HomePage.css). */
export const cardCssWidth = (size: CardSize, wide: boolean, phone: boolean) => (wide ? (phone ? 252 : 300) : phone ? 138 : 168) * SCALE[size]
