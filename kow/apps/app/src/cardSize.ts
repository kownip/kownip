import { useSyncExternalStore } from 'react'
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

/** How much the window enlarges a card: 1 up to a 1600x900 window, then the smaller of width / 1600 and height / 900,
    at most 2. It is `--card-px` in kow.css, as a number. */
export const windowCardScale = (width: number, height: number) => Math.min(2, Math.max(1, Math.min(width / 1600, height / 900)))

/** The window's card scale now. */
export const readWindowScale = () => (typeof window === 'undefined' ? 1 : windowCardScale(window.innerWidth, window.innerHeight))
/** The scale rounded up to a step of 0.05: a card asks for an image that is never too small, and a resize re-renders
    the cards about 20 times over the whole range, not on each frame. */
const readScaleStep = () => Math.ceil(readWindowScale() * 20) / 20
const onResize = (change: () => void) => { window.addEventListener('resize', change); return () => window.removeEventListener('resize', change) }
/** The window's card scale, for the width of a card's image. It changes in steps of 0.05 as the window resizes. */
export const useWindowCardScale = () => useSyncExternalStore(onResize, readScaleStep, () => 1)

/** Keeps `--window-scale` on the root, the window's card scale as a number, for CSS that cannot get a number from a
    length (the Home hero's text and clear art are zoomed by it). It is set on each resize, outside React. */
export function installWindowScale() {
  const set = () => document.documentElement.style.setProperty('--window-scale', String(readWindowScale()))
  set()
  window.addEventListener('resize', set)
}

/** How wide a Home card is drawn, in CSS pixels (the `grid-auto-columns` of `.hm-row` in HomePage.css). The phone layout
    is narrower than 1600px, so its scale is always 1. */
export const cardCssWidth = (size: CardSize, wide: boolean, phone: boolean, scale = 1) => (wide ? (phone ? 252 : 300) : phone ? 138 : 168) * SCALE[size] * scale
