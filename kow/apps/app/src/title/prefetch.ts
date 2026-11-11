import type { QueryClient } from '@tanstack/react-query'
import { ApiError, getConfig, posterSrc, request, type components } from '@kow/shared'
import { demoTitle } from './demo'
import type { LoadedTitle } from './TitleDetail'

type Movie = components['schemas']['Movie']
type Series = components['schemas']['Series']

/** A title id is a movie or a series; moss answers 404 for the other kind. */
export async function loadTitle(id: string): Promise<LoadedTitle> {
  const demo = demoTitle(id)
  if (demo) return demo
  try {
    return { kind: 'movie', movie: await request<Movie>(`/api/v1/movies/${encodeURIComponent(id)}`) }
  } catch (err) {
    if (!(err instanceof ApiError) || err.status !== 404) throw err
    return { kind: 'series', series: await request<Series>(`/api/v1/series/${encodeURIComponent(id)}`) }
  }
}

/** Fetch a title and decode its hero picture, so the title page can open complete. Opening a card morphs it into the
    page's hero, and a page that fills in during the morph (words, then a picture, as the answers arrive) flickers.
    Never rejects: a title that cannot load is the page's own error to show. */
export async function prefetchTitle(client: QueryClient, id: string): Promise<void> {
  await client.prefetchQuery({ queryKey: ['title', id], queryFn: () => loadTitle(id), retry: false })
  const t = client.getQueryData<LoadedTitle>(['title', id])
  if (!t || t.art) return // an invented title's picture is a gradient, which has nothing to load
  const info = t.kind === 'movie' ? t.movie : t.series
  const src = posterSrc(info.backdrop_url ?? info.poster_url, getConfig().apiBase)
  if (!src) return
  const img = new Image()
  img.src = src
  await img.decode().catch(() => undefined)
}
