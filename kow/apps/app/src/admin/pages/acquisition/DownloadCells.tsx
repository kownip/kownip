import { type ReactNode } from 'react'
import { PauseIcon, PlayIcon, TrashIcon, useErrorToast, useToast } from '@kow/shared'
import { AppLink } from '../../router'
import { usePauseGrab, useResumeGrab, useRetryGrabImport, type Grab, type QueueEntry } from '../../api/queries/downloads'
import { DETAIL_SEP, type StatusTone, episodeHref, episodeLabel, progressPercent, queueRate, statusDetail, statusTone, statusWord, targetTitle, titleHref } from './queueModel'

/** The Title cell: the title (with the film's year), linked to its title page, then the release name, faint, on one
    line. */
export function TitleCell({ g }: { g: Pick<Grab, 'target' | 'release_title'> }) {
  const href = titleHref(g.target)
  return (
    <>
      {href ? <AppLink className="dl-t1 dl-link" to={href}>{targetTitle(g)}</AppLink> : <span className="dl-t1">{targetTitle(g)}</span>}
      {g.target && <span className="dl-t2">{g.release_title}</span>}
    </>
  )
}

/** The Episode cell: `3x12 (60)` over the episode's title, `2x01–10` over the count, or `Film`. */
export function EpisodeCell({ target }: { target: Grab['target'] }) {
  const label = episodeLabel(target)
  if (!label) return null
  const href = episodeHref(target)
  const main = (
    <>
      {label.main}
      {label.absolute != null && <span className="dl-abs"> ({label.absolute})</span>}
    </>
  )
  return (
    <>
      {href ? (
        // The series page opens with the hero folded, so the focused episode is in view.
        <AppLink className="dl-t1 dl-ep dl-link" to={href} state={{ collapseHero: true }}>{main}</AppLink>
      ) : (
        <span className="dl-t1 dl-ep">{main}</span>
      )}
      {label.sub && <span className="dl-t2 dl-ep-sub">{label.sub}</span>}
    </>
  )
}

/** moss sends the display name with the key; it leaves the name out only for a key it does not know, and then the key shows. */
export function QualityCell({ g }: { g: Pick<Grab, 'quality' | 'quality_name'> }) {
  return g.quality ? <span className="pill neutral"><span className="pill-label">{g.quality_name ?? g.quality}</span></span> : null
}

/** `+1200`, `-50`, `0`. */
const signed = (n: number) => (n > 0 ? `+${n}` : String(n))

/** The Formats cell: each custom format the release matched with its score, then its languages. */
export function FormatsCell({ g }: { g: Pick<Grab, 'custom_formats' | 'languages'> }) {
  if (g.custom_formats.length === 0 && g.languages.length === 0) return null
  return (
    <span className="dl-chips">
      {g.custom_formats.map((f) => (
        <span key={f.name} className="dl-cf">{f.name} <span className="dl-cf-score">{signed(f.score)}</span></span>
      ))}
      {g.languages.map((l) => <span key={l} className="dl-lang">{l}</span>)}
    </span>
  )
}

/** The hover text of the Formats cell. */
export const formatsTitle = (g: Pick<Grab, 'custom_formats' | 'languages'>) =>
  [...g.custom_formats.map((f) => `${f.name} ${signed(f.score)}`), ...g.languages].join(', ') || undefined

/** The total custom format score, for sorting. */
export const formatScore = (g: Pick<Grab, 'custom_formats'>) => g.custom_formats.reduce((sum, f) => sum + f.score, 0)

/** The Status cell: the word in its tone, the download rate beside it and the percent at the end of the line; a thin
    bar under them while the percent is known; then the detail. The detail wraps between its parts (the sizes, the time
    left), so no part is cut short at the column's width. An error wraps where it must. */
export function StatusCell({ word, tone, percent, detail, rate }: { word: string; tone: StatusTone; percent: number | null; detail: { text: string; error: boolean }; rate?: string }) {
  const bar = percent != null && !detail.error
  return (
    <>
      <span className="dl-st">
        <span className={`dl-word tone-${tone}`}>{word}</span>
        {rate && <span className="dl-rate">{rate}</span>}
        {bar && <span className="dl-pct">{percent}%</span>}
      </span>
      {bar && (
        <span className={`dl-bar tone-${tone}`} aria-hidden="true">
          <span style={{ width: `${Math.min(100, Math.max(0, percent))}%` }} />
        </span>
      )}
      {detail.text && (detail.error ? (
        <span className="dl-t3 dl-detail dl-error">{detail.text}</span>
      ) : (
        <span className="dl-t3 dl-detail">
          {detail.text.split(DETAIL_SEP).map((part, i) => <span key={i} className="dl-detail-part">{part}</span>)}
        </span>
      ))}
    </>
  )
}

export const QueueStatusCell = ({ entry }: { entry: QueueEntry }) => (
  <StatusCell word={statusWord(entry)} tone={statusTone(entry)} percent={progressPercent(entry)} detail={statusDetail(entry)} rate={queueRate(entry)} />
)

/** The row's actions: Retry import on a failed import (always shown), then Pause or Resume where the client can pause,
    then Remove. The icon buttons show on hover at desktop width. */
export function QueueActions({ entry, onRemove }: { entry: QueueEntry; onRemove: (e: QueueEntry) => void }) {
  const toast = useToast()
  const showError = useErrorToast()
  const retryImport = useRetryGrabImport()
  const pause = usePauseGrab()
  const resume = useResumeGrab()
  const paused = entry.live?.status === 'paused'
  return (
    <span className="dl-acts">
      {entry.state === 'import_failed' && (
        <button
          type="button"
          className="btn text dl-retry"
          aria-label={`Retry import of ${entry.release_title}`}
          disabled={retryImport.isPending}
          onClick={() => retryImport.mutate(entry.id, { onSuccess: () => toast('Trying the import again…'), onError: (err) => showError(err, "Couldn't retry the import") })}
        >
          Retry import
        </button>
      )}
      {entry.can_pause && (paused ? (
        <button
          type="button"
          className="icon-btn dl-ib"
          aria-label={`Resume ${entry.release_title}`}
          title="Resume"
          disabled={resume.isPending}
          onClick={() => resume.mutate(entry.id, { onSuccess: () => toast(`Resumed ${entry.release_title}.`), onError: (err) => showError(err, "Couldn't resume the download") })}
        >
          <PlayIcon />
        </button>
      ) : (
        <button
          type="button"
          className="icon-btn dl-ib"
          aria-label={`Pause ${entry.release_title}`}
          title="Pause"
          disabled={pause.isPending}
          onClick={() => pause.mutate(entry.id, { onSuccess: () => toast(`Paused ${entry.release_title}.`), onError: (err) => showError(err, "Couldn't pause the download") })}
        >
          <PauseIcon />
        </button>
      ))}
      <button type="button" className="icon-btn dl-ib" aria-label={`Remove ${entry.release_title}`} title="Remove" onClick={() => onRemove(entry)}>
        <TrashIcon />
      </button>
    </span>
  )
}

/** One part of a summary line: the number in the text colour, then its words (a rate needs none). */
export const Part = ({ n, children, tone }: { n: string | number; children?: string; tone?: 'negative' }) => (
  <span className="dl-part"><b className={tone ? `tone-${tone}` : undefined}>{n}</b>{children}</span>
)

/** The line over a table. The caller leaves out the parts at zero. */
export const Summary = ({ children }: { children: ReactNode }) => <p className="dl-summary">{children}</p>

// The columns the queue, the history and one request's downloads share. Title takes the slack. The fixed widths are
// sized so the queue (with Status and Actions) and the history fit the content area at the narrowest wide layout
// (1321 px with the side menu open, 990 px): Episode holds `3x12 (60)` and cuts the episode title short, Quality one
// pill, Formats its first chip; each cell's hover text has the rest.
export const TITLE_COLUMN = { id: 'title', header: 'Title', hideable: false, minWidth: 160, cellClassName: 'dl-title', label: false } as const

export const EPISODE_COLUMN = { id: 'episode', header: 'Episode', defaultWidth: 112, cellClassName: 'dl-episode', label: false } as const

export const QUALITY_COLUMN = { id: 'quality', header: 'Quality', defaultWidth: 136, cellClassName: 'dl-quality', label: false } as const

export const FORMATS_COLUMN = { id: 'formats', header: 'Formats', defaultWidth: 144, cellClassName: 'dl-formats', label: false } as const

/** The live Status cell: `Downloading  48.2 MB/s  72%` on its first line needs about 232 px with the padding. */
export const STATUS_WIDTH = 248

export const ACT_COLUMN = { id: 'act', header: 'Actions', headerHidden: true, hideable: false, resizable: false, label: false, cellClassName: 'act dl-act', pinned: 'right' } as const
