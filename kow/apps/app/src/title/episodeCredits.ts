import type { components } from '@kow/shared'

type Credit = components['schemas']['Credit']

/** TMDB numbers an episode's guest stars from 500 and the series regulars in it from 0. moss keeps both as cast. */
const GUEST_ORDER = 500
const WRITING_JOBS = new Set(['Writer', 'Teleplay', 'Story', 'Screenplay'])
/** Crew departments in the order the panel shows them. Other departments follow, A to Z. */
const DEPARTMENTS = ['Directing', 'Writing', 'Production', 'Camera', 'Editing', 'Sound', 'Art', 'Costume & Make-Up', 'Visual Effects', 'Lighting', 'Crew']

/** One person in a list: the name, the character (cast) or the jobs (crew), and the moss path of the person's photo
    (empty when moss has none). */
export interface Person { id: string; name: string; role: string; photo: string }
export interface CrewGroup { department: string; people: Person[] }
export interface EpisodeCredits { directors: string[]; writers: string[]; guests: Person[]; cast: Person[]; crew: CrewGroup[] }

/** One entry per person, in credit order. A person with two characters or two jobs gets both, joined. */
function people(credits: Credit[], role: (c: Credit) => string): Person[] {
  const byId = new Map<string, Person>()
  for (const c of credits.toSorted((a, b) => (a.order ?? Infinity) - (b.order ?? Infinity))) {
    const r = role(c)
    const known = byId.get(c.provider_id)
    if (!known) { byId.set(c.provider_id, { id: c.provider_id, name: c.name, role: r, photo: c.profile_url }); continue }
    if (r && !known.role.split(', ').includes(r)) known.role = known.role ? `${known.role}, ${r}` : r
  }
  return [...byId.values()]
}

const rank = (department: string) => { const i = DEPARTMENTS.indexOf(department); return i < 0 ? DEPARTMENTS.length : i }

/** An episode's credits, ready to show: the directors and writers by name, the guest stars, the regulars and the crew
    by department. */
export function episodeCredits(cast: Credit[] = [], crew: Credit[] = []): EpisodeCredits {
  const names = (job: (j: string) => boolean) => [...new Set(crew.filter((c) => job(c.job)).map((c) => c.name))]
  const departments = new Map<string, Credit[]>()
  for (const c of crew) departments.set(c.department || 'Crew', [...(departments.get(c.department || 'Crew') ?? []), c])
  return {
    directors: names((j) => j === 'Director'),
    writers: names((j) => WRITING_JOBS.has(j)),
    guests: people(cast.filter((c) => (c.order ?? 0) >= GUEST_ORDER), (c) => c.character),
    cast: people(cast.filter((c) => (c.order ?? 0) < GUEST_ORDER), (c) => c.character),
    crew: [...departments]
      .toSorted(([a], [b]) => rank(a) - rank(b) || a.localeCompare(b))
      .map(([department, list]) => ({ department, people: people(list, (c) => c.job) })),
  }
}
