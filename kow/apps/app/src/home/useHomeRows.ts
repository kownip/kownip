import { useQuery } from '@tanstack/react-query'
import { getRow, listShortcuts, type Shortcut, type TitleListItem } from '@kow/shared'
import type { Title } from './mock'

/** The moss rows Home shows, in order: the row id is the endpoint's, the name is what the shelf says. */
export const HOME_ROWS = [
  { id: 'just_added', name: 'Just added' },
  { id: 'top_rated', name: 'Top rated' },
] as const

const ROW_LIMIT = 20

/** A hue from the title text, so a title without a poster still gets a stable colour. */
function hueOf(text: string): number {
  let h = 0
  for (const ch of text) h = (h * 31 + ch.charCodeAt(0)) % 360
  return h
}

/** A moss title as the Home card draws it. Fields moss does not have (tags, a second line) stay empty. */
export function toCard(t: TitleListItem): Title {
  const hue = hueOf(t.title)
  return {
    id: t.id,
    title: t.title,
    year: t.year ?? 0,
    kind: t.kind,
    lib: t.library_id ?? '',
    genres: t.genres,
    tags: [],
    hue,
    variant: (hue % 4) as Title['variant'],
    meta: t.genres.slice(0, 2).join(', '),
    poster: t.poster_url,
    playable: t.playable,
  }
}

export interface HomeRow { id: string; name: string; items: Title[] }

/** moss `GET /api/v1/rows/{id}`; a row that fails or is empty is left out, so Home never shows an empty shelf. */
export function useHomeRows(): HomeRow[] {
  const results = HOME_ROWS.map((row) =>
    // eslint-disable-next-line react-hooks/rules-of-hooks -- HOME_ROWS is a constant, so the hook count never changes
    useQuery({ queryKey: ['row', row.id], queryFn: () => getRow(row.id, { limit: ROW_LIMIT }), staleTime: 60_000 }),
  )
  return HOME_ROWS.flatMap((row, i) => {
    const items = results[i]?.data?.items.map(toCard) ?? []
    return items.length ? [{ ...row, items }] : []
  })
}

/** The user's pinned shortcuts, in their order. Empty while loading or if moss fails. */
export function usePinnedShortcuts(): Shortcut[] {
  const res = useQuery({ queryKey: ['shortcuts'], queryFn: listShortcuts, staleTime: 60_000 })
  return (res.data ?? []).filter((s) => s.pinned).sort((a, b) => a.position - b.position)
}
