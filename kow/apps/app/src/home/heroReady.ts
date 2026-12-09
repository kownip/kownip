// The hero's details for a title: moss's detail, and the backdrop and the clear art loaded and decoded, so a page shows
// them at once. Shared by the wide billboard and the phone hero.
import { queryOptions, skipToken, type QueryClient } from '@tanstack/react-query'
import { backdropImageWidth, getConfig, imageWidthFor, posterSrc, withImageWidth } from '@kow/shared'
import { heroArtQuery } from '../queries/titles'
import { readHomeCopy, type SavedHero } from './homeCopy'
import type { Title } from './model'

/** The hero's text, the art as a CSS background, and the clear art; `backdrop` and `logo` are the pictures' addresses with
    no width (what the saved copy keeps), loaded and decoded at the widths `heroBackdropSrc` and `heroLogoSrc` give. */
export type ReadyHero = { detail?: { tagline?: string; overview?: string }; art: string; logo?: string; backdrop?: string }

/** The backdrop and the clear art of a title, asked of moss at the width this window draws them. */
export const heroBackdropSrc = (url?: string) => withImageWidth(url, backdropImageWidth())
export const heroLogoSrc = (url?: string) => withImageWidth(url, imageWidthFor(640))

const artOf = (backdrop?: string) => backdrop ? `url("${heroBackdropSrc(backdrop)}") center / cover` : 'var(--ground)'

export const heroReadyKey = (kind: Title['kind'] | undefined, id: string | undefined) => ['home-hero-ready', kind, id] as const

/** What the saved copy keeps of a hero, and the hero it makes again. */
export const savedHero = (hero: ReadyHero): SavedHero => ({ backdrop: hero.backdrop, logo: hero.logo, tagline: hero.detail?.tagline, overview: hero.detail?.overview })
export const readyFromSaved = (hero: SavedHero): ReadyHero => ({ detail: { tagline: hero.tagline, overview: hero.overview }, art: artOf(hero.backdrop), logo: hero.logo, backdrop: hero.backdrop })

export async function prepareHero(client: QueryClient, t: Title): Promise<ReadyHero> {
  const detail = await client.fetchQuery(heroArtQuery(t, 'high')).catch(() => undefined)
  const backdrop = posterSrc(detail?.backdrop_url, getConfig().apiBase)
  const logo = posterSrc(detail?.logo_url, getConfig().apiBase)
  const load = (url?: string) => !url ? Promise.resolve(false) : new Promise<boolean>((resolve) => {
    const image = new Image()
    image.fetchPriority = 'high'
    const finish = (ok: boolean) => { window.clearTimeout(timer); image.onload = null; image.onerror = null; resolve(ok) }
    const timer = window.setTimeout(() => finish(false), 10_000)
    image.onload = () => { void (image.decode?.() ?? Promise.resolve()).then(() => finish(true), () => finish(false)) }
    image.onerror = () => finish(false)
    image.src = url
  })
  const [hasBackdrop, hasLogo] = await Promise.all([load(heroBackdropSrc(backdrop)), load(heroLogoSrc(logo))])
  return { detail: detail && { tagline: detail.tagline, overview: detail.overview }, art: artOf(hasBackdrop ? backdrop : undefined), logo: hasLogo ? logo : undefined, backdrop: hasBackdrop ? backdrop : undefined }
}

/** A title's hero, ready to show. With no title the query does not run. */
export const heroReadyQuery = (client: QueryClient, t: Title | undefined) => queryOptions({
  queryKey: heroReadyKey(t?.kind, t?.id),
  queryFn: t ? () => prepareHero(client, t) : skipToken,
  staleTime: 60_000,
})

/** Puts the saved heroes in the query cache, as old (they load again once a page asks for them), unless moss's answer is already there. */
export function seedHeroes(client: QueryClient, scope: string) {
  for (const [id, hero] of Object.entries(readHomeCopy(scope)?.heroes ?? {})) {
    const [kind, titleId] = [id.slice(0, id.indexOf(':')) as Title['kind'], id.slice(id.indexOf(':') + 1)]
    const key = heroReadyKey(kind, titleId)
    if (!client.getQueryData(key)) client.setQueryData(key, readyFromSaved(hero), { updatedAt: 0 })
  }
}
