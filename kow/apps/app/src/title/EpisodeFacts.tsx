import { useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { Avatar, Collapse, FoldToggle, SkeletonBar, getConfig, posterSrc, type components } from '@kow/shared'
import { episodeCredits, type EpisodeCredits, type Person } from './episodeCredits'
import { clock } from './playback'
import { needsTranscode } from './specs'
import './EpisodeFacts.css'

type Credit = components['schemas']['Credit']
type VideoFile = components['schemas']['VideoFile']

/** A file's facts as label and value rows: container, duration, size, then one row per track. */
export function fileRows(file: VideoFile): [string, string][] {
  return [
    ['Container', file.container ?? '—'],
    ['Duration', file.duration_ms ? clock(file.duration_ms) : '—'],
    ['Size', file.size ? `${(file.size / 1e9).toFixed(2)} GB` : '—'],
    ...file.tracks.map((t, i): [string, string] => [`${t.type[0]!.toUpperCase()}${t.type.slice(1)} ${i + 1}`, [t.codec, t.language, t.channels && `${t.channels}ch`, t.width && `${t.width}×${t.height}`, t.title].filter(Boolean).join(' · ') || '—']),
  ]
}

/** The URL of a person's photo, sized for the discs (the largest is 96px, so 320 covers high-density screens). */
function photoSrc(p: Person): string | undefined {
  return posterSrc(p.photo, getConfig().apiBase, 320)
}

/** One row of people that scrolls sideways: a disc with the photo (or initials), the name, then the character. Its
    edges fade where more of the row is hidden: the right edge until the end, the left edge once it has scrolled. */
function Strip({ title, people }: { title: string; people: Person[] }) {
  const row = useRef<HTMLUListElement>(null)
  useLayoutEffect(() => {
    const el = row.current
    if (!el) return
    const update = () => {
      el.toggleAttribute('data-start', el.scrollLeft > 1)
      el.toggleAttribute('data-more', el.scrollLeft + el.clientWidth < el.scrollWidth - 1)
    }
    update()
    el.addEventListener('scroll', update, { passive: true })
    const resize = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(update)
    resize?.observe(el)
    return () => { el.removeEventListener('scroll', update); resize?.disconnect() }
  }, [people])
  return (
    <section className="ef-sec ef-strip-sec" aria-label={title}>
      <h4>{title}</h4>
      <ul ref={row} className="ef-strip">
        {people.map((p) => (
          <li key={p.id}><Avatar name={p.name} src={photoSrc(p)} /><b>{p.name}</b>{p.role && <span>{p.role}</span>}</li>
        ))}
      </ul>
    </section>
  )
}

/** A folded section: one row with the name and a short summary (a count, or the file's size), and the content under it. */
export function Fold({ title, summary, children }: { title: string; summary: string; children: ReactNode }) {
  const [open, setOpen] = useState(false)
  return (
    <section className="ef-sec ef-foldsec" aria-label={title}>
      <FoldToggle open={open} label={`${open ? 'Hide' : 'Show'} ${title.toLowerCase()}`} onToggle={() => setOpen(!open)} className="ef-fold"><h4>{title}</h4><span>{summary}</span></FoldToggle>
      <Collapse open={open}><div className="ef-fold-in">{children}</div></Collapse>
    </section>
  )
}

function PeopleGrid({ people }: { people: Person[] }) {
  return (
    <ul className="ef-people">
      {people.map((p) => (
        <li key={p.id}><Avatar name={p.name} src={photoSrc(p)} /><span><b>{p.name}</b>{p.role && <span>{p.role}</span>}</span></li>
      ))}
    </ul>
  )
}

/** The whole crew, folded, by department. */
function CrewFold({ groups }: { groups: EpisodeCredits['crew'] }) {
  const count = groups.reduce((n, g) => n + g.people.length, 0)
  return (
    <Fold title="Crew" summary={String(count)}>
      <div className="ef-crew-groups">
        {groups.map((g) => (
          <section key={g.department} className="ef-crew" aria-label={g.department}>
            <h5>{g.department}<span>{g.people.length}</span></h5>
            <ul>
              {g.people.map((p) => <li key={p.id}><b>{p.name}</b><span>{p.role}</span></li>)}
            </ul>
          </section>
        ))}
      </div>
    </Fold>
  )
}

/** The folded crew of `credits`, on its own (for a layout that shows it apart from the cast); nothing when there is none. */
export function CrewFolds({ credits }: { credits?: { crew?: Credit[] } }) {
  const groups = episodeCredits([], credits?.crew).crew
  return groups.length ? <div className="ef-folds"><CrewFold groups={groups} /></div> : null
}

/** What the episode details show under the overview: who made it, the guest stars (the regulars when there are no
    guests) in a row, then the rest of the cast, the crew and the file folded, and links out. `credits` holds the cast and
    crew from moss: the full episode's (undefined for an episode the server does not hold), or the season's (the series'
    for a season only the guide lists), or a film's or series' credits. `what` names the thing in the empty and loading
    text. A series lists no directors and writers on top: it has too many, and the crew holds them. `failed` says that
    the credits could not be loaded. `makers` false leaves the directors and writers out (the caller shows them); `crew` false
    leaves the crew fold out (the caller shows it with CrewFolds). */
export function EpisodeFacts({ credits: from, what = 'episode', pending, failed, file, links, makers = what !== 'series', crew = true }: {
  credits?: { cast?: Credit[]; crew?: Credit[] }; what?: string; pending: boolean; failed?: boolean; file?: VideoFile; links: { label: string; href: string }[]; makers?: boolean; crew?: boolean
}) {
  if (pending) {
    return (
      <div className="ef" aria-busy="true" aria-label={`Loading ${what} details`}>
        <SkeletonBar width="60%" /><SkeletonBar width="45%" /><SkeletonBar width="70%" />
      </div>
    )
  }
  const credits = episodeCredits(from?.cast, from?.crew)
  const named: [string, string[]][] = !makers ? [] : [['Directed by', credits.directors], ['Written by', credits.writers]]
  const made = named.filter(([, names]) => names.length)
  const crewCount = credits.crew.reduce((n, g) => n + g.people.length, 0)
  const strip = credits.guests.length ? { title: 'Guest stars', people: credits.guests } : { title: 'Cast', people: credits.cast }
  const castFolded = credits.guests.length > 0 && credits.cast.length > 0
  const empty = !made.length && !strip.people.length && !crewCount
  return (
    <div className="ef">
      {made.length > 0 && <dl className="ef-made">{made.map(([k, names]) => <div key={k}><dt>{k}</dt><dd>{names.join(', ')}</dd></div>)}</dl>}
      {strip.people.length > 0 && <Strip title={strip.title} people={strip.people} />}
      {failed && <p className="ef-none" role="alert">The cast and crew could not be loaded.</p>}
      {from && empty && <p className="ef-none">No cast or crew is known for this {what}.</p>}
      {(castFolded || (crew && crewCount > 0) || file) && (
        <div className="ef-folds">
          {castFolded && <Fold title="Cast" summary={String(credits.cast.length)}><PeopleGrid people={credits.cast} /></Fold>}
          {crew && crewCount > 0 && <CrewFold groups={credits.crew} />}
          {file && (
            <Fold title="File" summary={[file.container, file.size ? `${(file.size / 1e9).toFixed(2)} GB` : ''].filter(Boolean).join(' · ')}>
              <dl className="ef-kv">
                {fileRows(file).map(([k, v]) => <div key={k}><dt>{k}</dt><dd>{v}</dd></div>)}
                {needsTranscode(file) && <div><dt>Playback</dt><dd>Transcodes to play. This browser cannot play the file as it is.</dd></div>}
              </dl>
            </Fold>
          )}
        </div>
      )}
      {links.length > 0 && (
        <p className="ef-links">{links.map((l) => <a key={l.label} href={l.href} target="_blank" rel="noreferrer">{l.label} <span aria-hidden="true">↗</span></a>)}</p>
      )}
    </div>
  )
}
