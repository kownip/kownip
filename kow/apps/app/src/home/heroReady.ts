// The hero's details for a title: moss's detail, and the backdrop and the clear art loaded and decoded, so a page shows
// them at once. Shared by the wide billboard and the phone hero.
import { queryOptions, skipToken, type QueryClient } from '@tanstack/react-query'
import { getConfig, posterSrc } from '@kow/shared'
import { heroArtQuery } from '../queries/titles'
import type { Movie, Series } from '../queries/titleCalls'
import type { Title } from './model'

export type ReadyHero = { detail?: Movie | Series; art: string; logo?: string; backdrop?: string }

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
  const [hasBackdrop, hasLogo] = await Promise.all([load(backdrop), load(logo)])
  return { detail, art: hasBackdrop ? `url("${backdrop}") center / cover` : 'var(--ground)', logo: hasLogo ? logo : undefined, backdrop: hasBackdrop ? backdrop : undefined }
}

/** A title's hero, ready to show. With no title the query does not run. */
export const heroReadyQuery = (client: QueryClient, t: Title | undefined) => queryOptions({
  queryKey: ['home-hero-ready', t?.kind, t?.id],
  queryFn: t ? () => prepareHero(client, t) : skipToken,
  staleTime: 60_000,
})
