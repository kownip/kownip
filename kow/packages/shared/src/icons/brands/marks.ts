import { AndroidMark } from './AndroidMark'
import { AppleMark } from './AppleMark'
import { BraveMark } from './BraveMark'
import { ChromeMark } from './ChromeMark'
import { FirefoxMark } from './FirefoxMark'
import { InfuseMark } from './InfuseMark'
import { JellyfinMark } from './JellyfinMark'
import { LgMark } from './LgMark'
import { OperaMark } from './OperaMark'
import { RokuMark } from './RokuMark'
import { SafariMark } from './SafariMark'
import { VivaldiMark } from './VivaldiMark'

/** Every brand mark by its id. A brand that is not here (Edge, Samsung, Fire TV, Plezy) has no mark in Simple Icons
 *  that reads at icon size: show a generic icon for it. */
export const BRAND_MARKS = {
  safari: SafariMark,
  chrome: ChromeMark,
  firefox: FirefoxMark,
  opera: OperaMark,
  brave: BraveMark,
  vivaldi: VivaldiMark,
  apple: AppleMark,
  android: AndroidMark,
  roku: RokuMark,
  lg: LgMark,
  infuse: InfuseMark,
  jellyfin: JellyfinMark,
} as const

export type BrandId = keyof typeof BRAND_MARKS

export const BRAND_IDS = Object.keys(BRAND_MARKS) as BrandId[]
