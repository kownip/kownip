import type { QueryClient } from '@tanstack/react-query'
import { getConfig, posterSrc } from '@kow/shared'
import type { LoadedTitle } from '../queries/titleCalls'
import { titleKeys, titleQuery } from '../queries/titles'

/** Fetch a title and decode its hero picture, so the title page can open complete. Opening a card morphs it into the
    page's hero, and a page that fills in during the morph (words, then a picture, as the answers arrive) flickers.
    Never rejects: a title that cannot load is the page's own error to show. */
export async function prefetchTitle(client: QueryClient, id: string): Promise<void> {
  await client.prefetchQuery(titleQuery(id))
  const t = client.getQueryData<LoadedTitle>(titleKeys.one(id))
  if (!t) return
  const info = t.kind === 'movie' ? t.movie : t.series
  const src = posterSrc(info.backdrop_url ?? info.poster_url, getConfig().apiBase)
  if (!src) return
  const img = new Image()
  img.src = src
  await img.decode().catch(() => undefined)
}
