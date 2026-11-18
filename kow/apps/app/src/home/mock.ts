/** Placeholder data for the Home design. Titles, art and people are invented. Every field here that
    moss does not provide today is marked `needs moss`; see GLOSSARY.md and moss docs/backlog.md, Phase 14 leftovers. */

export interface Library { id: string; name: string; pinned: boolean; personal?: boolean; cluster: string }
export interface Title {
  id: string
  title: string
  year: number
  kind: 'movie' | 'series'
  lib: string
  genres: string[]
  /** needs moss: tags from the metadata scan */
  tags: string[]
  hue: number
  variant: 0 | 1 | 2 | 3
  meta: string
  offline?: boolean
  /** From moss: the poster URL (resolve with posterSrc). Without it the card paints `art()`. */
  poster?: string
  /** From moss: a movie with a file. Mock titles leave it out and are playable. */
  playable?: boolean
  /** From moss, for a continue-watching card: the item to play (the movie, or the episode it is on). */
  playId?: string
  resume?: { label: string; pos: number; left: string }
}
export interface Shortcut { id: string; name: string; pinned: boolean; kind?: 'movie' | 'series'; tags: string[] }
export interface Collection { id: string; name: string; items: string[] }

export const libraries: Library[] = [
  { id: 'movies', name: 'Movies', pinned: true, cluster: 'attic' },
  { id: 'tv', name: 'TV shows', pinned: true, cluster: 'attic' },
  { id: 'anime', name: 'Anime', pinned: true, cluster: 'basement' },
  { id: 'docs', name: 'Documentaries', pinned: false, cluster: 'basement' },
  { id: 'home', name: 'Home videos', pinned: false, personal: true, cluster: 'attic' },
]

const T = (t: Omit<Title, 'tags'> & { tags?: string[] }): Title => ({
  ...t,
  tags: [...t.genres.map((g) => g.toLowerCase()), ...(t.tags ?? [])],
})

export const titles: Title[] = [
  T({ id: 't1', title: 'Ashfall Tapes', year: 2024, kind: 'series', lib: 'tv', genres: ['Drama', 'Mystery'], hue: 18, variant: 0, meta: '3 seasons', resume: { label: 'S2 E4', pos: 0.38, left: '38 min left' } }),
  T({ id: 't2', title: 'Saltmarsh', year: 2023, kind: 'movie', lib: 'movies', genres: ['Thriller'], hue: 190, variant: 2, meta: '1h 53m', resume: { label: '', pos: 0.41, left: '67 min left' } }),
  T({ id: 't3', title: 'Moth & Lantern', year: 2022, kind: 'series', lib: 'anime', genres: ['Fantasy'], tags: ['anime'], hue: 275, variant: 1, meta: '1 season', resume: { label: 'S1 E7', pos: 0.62, left: '9 min left' } }),
  T({ id: 't4', title: 'Copper Line', year: 2021, kind: 'series', lib: 'tv', genres: ['Drama'], hue: 32, variant: 3, meta: '4 seasons', resume: { label: 'S3 E2', pos: 0.12, left: '44 min left' } }),
  T({ id: 't5', title: 'Paper Lanterns', year: 2024, kind: 'movie', lib: 'movies', genres: ['Romance', 'Drama'], hue: 345, variant: 0, meta: '1h 42m' }),
  T({ id: 't6', title: 'Northbound', year: 2022, kind: 'movie', lib: 'movies', genres: ['Adventure'], hue: 205, variant: 1, meta: '2h 12m' }),
  T({ id: 't7', title: 'A Quiet Orbit', year: 2025, kind: 'movie', lib: 'movies', genres: ['Sci-Fi'], hue: 262, variant: 3, meta: '2h 18m' }),
  T({ id: 't8', title: 'Kestrel', year: 2020, kind: 'movie', lib: 'movies', genres: ['Drama'], hue: 24, variant: 3, meta: '1h 35m', offline: true }),
  T({ id: 't9', title: 'The Salt Road', year: 2021, kind: 'movie', lib: 'movies', genres: ['Adventure'], hue: 58, variant: 2, meta: '1h 31m' }),
  T({ id: 't10', title: 'Nightshift Kitchen', year: 2025, kind: 'series', lib: 'tv', genres: ['Comedy'], hue: 48, variant: 2, meta: '1 season' }),
  T({ id: 't11', title: 'Tidewatchers', year: 2023, kind: 'series', lib: 'anime', genres: ['Fantasy'], tags: ['anime'], hue: 228, variant: 0, meta: '2 seasons' }),
  T({ id: 't12', title: 'Hanoi Rain', year: 2023, kind: 'series', lib: 'tv', genres: ['Drama'], tags: ['asian', 'vietnamese'], hue: 196, variant: 2, meta: '2 seasons' }),
  T({ id: 't13', title: 'Seoul Night Market', year: 2024, kind: 'series', lib: 'tv', genres: ['Drama', 'Romance'], tags: ['asian', 'k-drama'], hue: 350, variant: 0, meta: '1 season' }),
  T({ id: 't14', title: 'Kitchen Garden Club', year: 2022, kind: 'series', lib: 'tv', genres: ['Family'], tags: ['kids'], hue: 128, variant: 2, meta: '3 seasons' }),
]

export const byId = Object.fromEntries(titles.map((t) => [t.id, t]))
export const continueWatching = titles.filter((t) => t.resume)
export const recent = ['t7', 't5', 't1', 't6', 't10', 't2', 't9', 't13', 't14', 't12'].map((i) => byId[i]!)

/** needs moss: shortcuts are per user (filters plus a pin flag). */
export const shortcuts: Shortcut[] = [
  { id: 'h1', name: 'Movies', pinned: true, kind: 'movie', tags: [] },
  { id: 'h2', name: 'TV shows', pinned: true, kind: 'series', tags: [] },
  { id: 'h3', name: 'Anime', pinned: true, tags: ['anime'] },
  { id: 'h4', name: 'Asian dramas', pinned: true, tags: ['asian', 'drama'] },
]

/** Most shortcuts a user can pin; the unrolled row has to fit beside the nav icons. needs moss: enforce it on pinning. */
export const MAX_PINNED_SHORTCUTS = 5

/** needs moss: collections are admin-made, ordered, and assigned to users. */
export const collections: Collection[] = [
  { id: 'c1', name: 'Slow-burn mysteries', items: ['t1', 't2', 't5', 't8', 't7', 't13'] },
  { id: 'c2', name: 'Rainy-night picks', items: ['t12', 't6', 't9', 't3', 't11', 't14'] },
]

export const watching = { who: 'Mika', title: 'Ashfall Tapes', episode: 'S2 E3' }

/** How many cards a row shows before it ends in the "Browse all" card. */
export const MAX_ROW = 8

/** The art is a gradient from a hue, so no image files are needed. */
export function art(t: Pick<Title, 'hue' | 'variant'>, wide = false): string {
  const h = t.hue, h2 = (h + 42) % 360
  const layers: string[] = []
  if (t.variant === 0) layers.push(`radial-gradient(circle at ${wide ? 72 : 66}% 36%, hsl(${h} 90% 66%) 0 9%, hsl(${h} 90% 66% / 0) 9.4%)`)
  if (t.variant === 1) layers.push(`repeating-linear-gradient(115deg, hsl(${h} 70% 55% / 0.3) 0 12px, transparent 12px 34px)`)
  if (t.variant === 2) layers.push(`linear-gradient(180deg, transparent 60%, hsl(${h2} 55% 10%) 60%)`)
  if (t.variant === 3) layers.push(`radial-gradient(40% 55% at 30% 72%, hsl(${h} 80% 52% / 0.85), transparent 70%)`, `radial-gradient(35% 45% at 70% 30%, hsl(${h2} 80% 55% / 0.6), transparent 70%)`)
  layers.push(`radial-gradient(70% 90% at 82% 18%, hsl(${h} 70% 46% / 0.85), transparent 62%)`)
  layers.push(`radial-gradient(60% 70% at 12% 92%, hsl(${h2} 62% 34% / 0.85), transparent 66%)`)
  layers.push(`linear-gradient(165deg, hsl(${h} 45% 20%), hsl(${h2} 55% 6%))`)
  return layers.join(',')
}

export function matchShortcut(h: Shortcut): Title[] {
  return titles.filter((t) => (!h.kind || t.kind === h.kind) && h.tags.every((g) => t.tags.includes(g)))
}
