/* The People tab's list: search by name, sort by column and page, done here in the browser on the whole list moss sent.
   `viewPeople` is the one place that does it. When moss pages the list (search, sort and page as query parameters),
   the tab sends `PeopleQuery` instead and reads `PeopleView` from the answer, and this function goes away. */
import type { InsightsPeople } from '../../api/queries/insights'

export type Person = InsightsPeople['users'][number]

export type PeopleSortId = 'name' | 'plays' | 'watch' | 'direct' | 'finished' | 'seen'
export type PeopleSort = { id: PeopleSortId; dir: 'asc' | 'desc' }

/** The people on one page of a list. */
export const PEOPLE_PAGE_SIZE = 25

/** What the tab asks for: the text to find in a name, the order and the page (0-based). */
export interface PeopleQuery { search: string; sort: PeopleSort; page: number; size: number }

/** What the tab shows: the rows of the page, how many people match, and the page and pages (0-based page). */
export interface PeopleView { rows: Person[]; total: number; page: number; pages: number }

/** The value a column sorts by. */
export const PEOPLE_SORT_VALUE: Record<PeopleSortId, (p: Person) => number | string> = {
  name: (p) => p.name.toLowerCase(),
  plays: (p) => p.plays,
  watch: (p) => p.watch_ms,
  direct: (p) => p.direct_pct,
  finished: (p) => p.completed_pct,
  seen: (p) => new Date(p.last_seen_at).getTime(),
}

export function viewPeople(users: Person[], { search, sort, page, size }: PeopleQuery): PeopleView {
  const q = search.trim().toLowerCase()
  const found = q ? users.filter((u) => u.name.toLowerCase().includes(q)) : users
  const value = PEOPLE_SORT_VALUE[sort.id]
  const dir = sort.dir === 'asc' ? 1 : -1
  const sorted = found.toSorted((a, b) => {
    const av = value(a)
    const bv = value(b)
    const cmp = typeof av === 'number' && typeof bv === 'number' ? av - bv : String(av).localeCompare(String(bv))
    return cmp * dir || a.name.localeCompare(b.name)
  })
  const pages = Math.max(1, Math.ceil(sorted.length / size))
  const at = Math.min(Math.max(0, page), pages - 1)
  return { rows: sorted.slice(at * size, (at + 1) * size), total: sorted.length, page: at, pages }
}
