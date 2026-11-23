import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { useTitleSnap } from './useTitleSnap'
import { useNavigate, useSearchParams } from 'react-router'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import {
  AddIcon, BackIcon, CheckIcon, ChevronIcon, DisclosureChevronIcon, DotsIcon, Hero, HeroActions, HeroButton, HeroDivider, HeroIconButton, HeroTitle, HeroMenu, HeroSelector, DownloadIcon, InfoIcon, Menu, PlayIcon, RefreshIcon, SkeletonBar, SubtitlesIcon,
  getConfig, isKeyboardInput, mockMessage, posterSrc, request, useErrorToast, useToast, type components, type MenuEntry,
  useOriginName,
} from '@kow/shared'
import { TopBar } from '../home/HomePage'
import { useHomeScopes } from '../home/homeScopes'
import { ChromeProvider } from '../home/chrome'
import { tokensChrome } from '../home/TokensChrome'
import { usePlay } from '../player/context'
import { TITLE_ART, arrivedByCard, closeTitle, toggleTitleHero } from './transition'
import { loadContinue, loadEpisode, loadLibrary, loadMore, loadSeriesEpisodes, loadSeriesProgress } from './api'
import { DemoError, isDemo } from './demo'
import { TitleLoungeAction } from '../lounge/TitleLounge'
import { clock, isPartial, loadProgress, loadSubtitle, saveSubtitle, resumeAt, setWatched, type Progress, type SubtitlePick } from './playback'
import { audioChoices, needsTranscode, specLine, subtitleChoices, videoLabel, type SubtitleChoice } from './specs'
import { SeriesLanguages } from './SeriesLanguages'
import './TitleDetail.css'

type Movie = components['schemas']['Movie']
type Series = components['schemas']['Series']
/** A season chip: the number is its key, since a season only the guide lists has no id. */
type Season = { number: number; title: string }
type EpisodeListItem = components['schemas']['SeriesEpisodeItem']
/** An episode the server holds: only these have an id to play, mark watched or ask about. */
type OwnedEpisode = EpisodeListItem & { id: string }
const isOwned = (e: EpisodeListItem): e is OwnedEpisode => e.availability === 'available' && !!e.id
type Episode = components['schemas']['Episode']
type VideoFile = components['schemas']['VideoFile']

/** `art` is a CSS background for the hero, for an invented title that has no backdrop image. */
export type LoadedTitle = ({ kind: 'movie'; movie: Movie } | { kind: 'series'; series: Series }) & { art?: string }

type Play = (itemId: string, from: number, label: string, sub?: string, onNavigate?: () => void) => void
let returningEpisode: { seriesId: string; season: number; episodeId: string } | undefined

/* ---- small helpers ---- */

const hue = (id: string) => [...id].reduce((h, c) => (h * 31 + c.charCodeAt(0)) % 360, 7)
const art = (id: string, url?: string) => (url ? `url("${url}") center / cover` : `linear-gradient(135deg, hsl(${hue(id)} 42% 24%), hsl(${(hue(id) + 40) % 360} 38% 12%))`)
/** "Series · S1 E2", or "Series · Special 2" for season 0. */
const episodeEyebrow = (series: string, s: Season, e: { number: number }) => `${series} · ${s.number === 0 ? `Special ${e.number}` : `S${s.number} E${e.number}`}`
const seasonName = (s: Season) => s.title || (s.number === 0 ? 'Specials' : `Season ${s.number}`)
const left = (p: Progress) => {
  const min = Math.max(1, Math.round((p.duration_ms - p.position_ms) / 60000))
  return `${min < 60 ? `${min} min` : clock(p.duration_ms - p.position_ms)} left`
}
const minutes = (s?: number) => (s ? `${Math.round(s / 60)} min` : '')
// A bare date (2025-04-18) is read as UTC midnight, so it is shown in UTC too: otherwise a western time zone shows the day before.
const airDate = (d?: string) => (d ? new Date(d).toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric', timeZone: d.length === 10 ? 'UTC' : undefined }) : '')

function useProgress(id: string | undefined) {
  return useQuery({ queryKey: ['progress', id], queryFn: () => loadProgress(id!), enabled: !!id, retry: false })
}

/** The episode's files, for the playback line and the subtitle choices. Only fetched when `on`. */
function useEpisode(id: string | undefined, on = true) {
  return useQuery({ queryKey: ['episode', id], queryFn: () => loadEpisode(id!), enabled: on && !!id, retry: false })
}

const mainFile = (files: VideoFile[] | undefined) => files?.find((f) => f.playable) ?? files?.[0]

/* ---- playback ---- */

/** Playing is the player's: it opens the player page, or swaps the stream when one is already in the corner. */
function usePlayer(movieId?: string) {
  const start = usePlay()
  const [burn, setBurn] = useState<number>()
  const [subtitlePick, setSubtitlePick] = useState<SubtitlePick>()
  const selectSubtitle = (n: number | undefined, choices: SubtitleChoice[]) => {
    setBurn(n)
    const choice = choices.find((c) => c.number === n)
    setSubtitlePick(n === undefined ? { off: true } : choice?.picture ? { burn: n } : { track: n })
  }
  const [fileId, setFileId] = useState<string>()
  const [audio, setAudio] = useState<string>()
  const play: Play = (itemId, from, label, sub, onNavigate) => start({ id: itemId, title: label, sub, startMs: from, onNavigate, subtitle: itemId === movieId ? subtitlePick : undefined })
  return { play, player: null, burn, setBurn: selectSubtitle, fileId, setFileId, audio, setAudio }
}

function useWatchedToggle() {
  const client = useQueryClient()
  const toast = useToast()
  const showError = useErrorToast()
  return (itemId: string, progress: Progress | null | undefined, durationMs: number, seriesId?: string) => {
    setWatched(itemId, !progress?.watched, durationMs)
      .then(() => Promise.all([client.invalidateQueries({ queryKey: ['progress', itemId] }), ...(seriesId ? [client.invalidateQueries({ queryKey: ['series-progress', seriesId] })] : [])]))
      .catch((err: unknown) => (err instanceof DemoError ? toast(err.message) : showError(err, "Couldn't save the watched state")))
  }
}

/* ---- pieces ---- */

/** A round icon button: quiet at rest, glass on hover, with a tip that is drawn outside any scroller. */
function IconBtn({ label, onClick, pressed, children }: { label: string; onClick: () => void; pressed?: boolean; children: ReactNode }) {
  return (
    <button type="button" className="td-ibtn quiet" data-material="control" data-tip={label} aria-label={label} aria-pressed={pressed} onClick={onClick}>{children}</button>
  )
}

/** The one tooltip for every `data-tip` on the page; fixed, so a scroller's clipping never cuts it. */
function Tip() {
  const ref = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const el = ref.current!
    const show = (t: EventTarget | null) => {
      const host = t instanceof Element ? t.closest<HTMLElement>('[data-tip]') : null
      if (!host) { el.hidden = true; return }
      const r = host.getBoundingClientRect()
      el.textContent = host.dataset.tip!
      el.hidden = false
      el.style.left = `${Math.min(Math.max(8, r.left + r.width / 2 - el.offsetWidth / 2), innerWidth - el.offsetWidth - 8)}px`
      el.style.top = `${r.bottom + 8}px`
    }
    const over = (e: Event) => show(e.target)
    const hide = () => { el.hidden = true }
    document.addEventListener('pointerover', over)
    document.addEventListener('focusin', over)
    document.addEventListener('pointerdown', hide)
    document.addEventListener('focusout', hide)
    addEventListener('scroll', hide, true)
    return () => {
      document.removeEventListener('pointerover', over)
      document.removeEventListener('focusin', over)
      document.removeEventListener('pointerdown', hide)
      document.removeEventListener('focusout', hide)
      removeEventListener('scroll', hide, true)
    }
  }, [])
  return <div ref={ref} className="td-tip" role="tooltip" data-material="tip" hidden />
}

/** The episode row's filled action: the time left sits beside it when the item is part way through. */
function PlayBtn({ label, progress, onClick }: { label: string; progress?: Progress | null; onClick: () => void }) {
  return (
    <button type="button" className="btn primary td-primary" onClick={onClick}>
      <PlayIcon />{label}{isPartial(progress) && <span className="td-left">{left(progress)}</span>}
    </button>
  )
}

function SubtitleMenu({ choices, current, onPick }: { choices: SubtitleChoice[]; current?: number; onPick: (n: number | undefined) => void }) {
  const items: MenuEntry[] = [
    { label: 'Off', checked: current === undefined, onSelect: () => onPick(undefined) },
    ...choices.map((c) => ({ label: c.label, checked: current === c.number, onSelect: () => onPick(c.number) })),
  ]
  const active = choices.find((c) => c.number === current)
  return (
    <Menu label="Subtitles" selection="single" items={items} triggerClassName="td-ibtn td-subs quiet" triggerMaterial="control" triggerLabel={`Subtitles: ${active?.label ?? 'Off'}`}>
      <SubtitlesIcon /><span>{active?.code ?? 'Off'}</span>
    </Menu>
  )
}

/** Video (which file), Audio (language) and Subtitles (burned in), for a movie. A choice with nothing to choose between is left out. */
function MovieSelectors({ movie, fileId, onFile, audio, onAudio, subtitle, onSubtitle }: {
  movie: Movie; fileId?: string; onFile: (id: string | undefined) => void; audio?: string; onAudio: (l: string | undefined) => void
  subtitle?: number; onSubtitle: (n: number | undefined, choices: SubtitleChoice[]) => void
}) {
  const files = movie.files
  const file = files.find((f) => f.id === fileId) ?? mainFile(movie.files)
  const audios = audioChoices(file)
  const subs = subtitleChoices(file)
  const activeAudio = audios.find((a) => a.language === audio) ?? audios.find((a) => a.language === file?.tracks.find((t) => t.type === 'audio' && t.default)?.language) ?? audios[0]
  const activeSub = subs.find((s) => s.number === subtitle)
  return (
    <div className="hero-sels">
      <HeroSelector name="Video" value={videoLabel(file)} items={files.map((f) => ({ label: [videoLabel(f), f.edition].filter(Boolean).join(' · '), checked: f.id === file?.id, onSelect: () => { onFile(f.id); onAudio(undefined); onSubtitle(undefined, subs) } }))} />
      {audios.length > 0 && <HeroSelector name="Audio" value={activeAudio?.short ?? ''} items={audios.map((a) => ({ label: a.label, checked: a.language === activeAudio?.language, onSelect: () => onAudio(a.language) }))} />}
      {subs.length > 0 && <HeroSelector name="Subtitles" value={activeSub?.label ?? 'Off'} items={[{ label: 'Off', checked: !activeSub, onSelect: () => onSubtitle(undefined, subs) }, ...subs.map((s) => ({ label: s.label, checked: s.number === subtitle, onSelect: () => onSubtitle(s.number, subs) }))]} />}
    </div>
  )
}

/** The dialog behind "File info…": what is on disk, for the person who asks. */
function FileInfoDialog({ file, pending, label, what, onClose }: { file?: VideoFile; pending: boolean; label: string; what: string; onClose: () => void }) {
  const ref = useRef<HTMLDialogElement>(null)
  useEffect(() => { const d = ref.current; if (d && !d.open) d.showModal() }, [])
  const rows: [string, string][] = file ? [
    ['Container', file.container ?? '—'],
    ['Duration', file.duration_ms ? clock(file.duration_ms) : '—'],
    ['Size', file.size ? `${(file.size / 1e9).toFixed(2)} GB` : '—'],
    ...file.tracks.map((t, i): [string, string] => [`${t.type[0]!.toUpperCase()}${t.type.slice(1)} ${i + 1}`, [t.codec, t.language, t.channels && `${t.channels}ch`, t.width && `${t.width}×${t.height}`, t.title].filter(Boolean).join(' · ') || '—']),
  ] : []
  return (
    <dialog ref={ref} className="td-info" data-material="sheet" onClose={onClose}>
      <h3>File info</h3>
      <p className="td-info-sub">{label}</p>
      {pending ? <p>Loading…</p> : !file ? <p>No file is attached to this {what}.</p> : (
        <dl className="td-kv">{rows.map(([k, v]) => <div key={k}><dt>{k}</dt><dd>{v}</dd></div>)}</dl>
      )}
      <form method="dialog"><button type="submit" className="btn sm">Close</button></form>
    </dialog>
  )
}

function FileInfo({ episodeId, files, label, onClose }: { episodeId: string; files?: VideoFile[]; label: string; onClose: () => void }) {
  const ep = useEpisode(episodeId, files === undefined)
  return <FileInfoDialog file={mainFile(files ?? ep.data?.files)} pending={files === undefined && ep.isPending} label={label} what="episode" onClose={onClose} />
}

/* ---- the episode list ---- */

const ANIMATES_TO_CONTENT_HEIGHT = typeof CSS !== 'undefined' && typeof CSS.supports === 'function' && CSS.supports('height', 'calc-size(auto, size)')

function EpisodeRow({ ep, progress, eyebrow, selected, descriptionOpen, onToggleDescription, onSelect, onFocus, play, onInfo, rememberReturn }: {
  ep: OwnedEpisode; progress: Progress | null | undefined; /** The series and the episode's place in it, for the player's loading screen. */ eyebrow: string; selected: boolean; onSelect: (ev: { currentTarget: Element }) => void; play: Play
  descriptionOpen: boolean; onToggleDescription: () => void
  onInfo: () => void; onFocus: () => void; rememberReturn: () => void
}) {
  const toast = useToast()
  const description = useRef<HTMLSpanElement>(null)
  const toggleDescription = () => {
    // Without calc-size() the CSS animates max-height, so it needs the measured height as its target.
    const el = description.current
    if (el && !ANIMATES_TO_CONTENT_HEIGHT) el.style.setProperty('--td-description-height', `${el.scrollHeight}px`)
    onToggleDescription()
  }
  const toggleWatched = useWatchedToggle()
  const file = mainFile(ep.files)
  const client = useQueryClient()
  const saved = useQuery({ queryKey: ['item-subtitle', ep.id], queryFn: () => loadSubtitle(ep.id), enabled: selected, retry: false })
  const savedPick = saved.data && ('off' in saved.data.pick || saved.data.fileId === file?.id) ? saved.data.pick : undefined
  const subtitle = savedPick && ('track' in savedPick ? savedPick.track : 'burn' in savedPick ? savedPick.burn : undefined)
  const selectSubtitle = (n: number | undefined) => {
    const choice = subtitleChoices(file).find((c) => c.number === n)
    const pick: SubtitlePick = n === undefined ? { off: true } : choice?.picture ? { burn: n } : { track: n }
    void client.cancelQueries({ queryKey: ['item-subtitle', ep.id] })
    client.setQueryData(['item-subtitle', ep.id], { pick, fileId: file?.id })
    void saveSubtitle(ep.id, pick, file?.id).catch(() => toast("Couldn't save subtitle choice"))
  }
  const label = ep.title || `episode ${ep.number}`
  // The player names an episode by its title (its number when it has none), under the series and the place in it.
  const playEp = (from: number) => play(ep.id, from, ep.title || `Episode ${ep.number}`, eyebrow)
  const partial = isPartial(progress)
  const watched = !!progress?.watched
  const durationMs = (ep.runtime_s ?? 0) * 1000
  const from = resumeAt(progress ?? null)
  const thumb = posterSrc(ep.thumb_url, getConfig().apiBase)
  const entries: MenuEntry[] = [
    { label: 'Play from beginning', icon: <RefreshIcon />, onSelect: () => playEp(0) },
    { label: watched ? 'Mark unwatched' : 'Mark watched', icon: <CheckIcon />, onSelect: () => toggleWatched(ep.id, progress, durationMs, ep.series_id) },
    'separator',
    { label: 'File info…', icon: <InfoIcon />, onSelect: onInfo },
    { label: 'Download', icon: <DownloadIcon />, onSelect: () => toast(mockMessage('Download')) },
  ]
  return (
    <li id={`episode-${ep.id}`} className={`td-ep${selected ? ' is-sel' : ''}${watched ? ' is-watched' : ''}${descriptionOpen ? ' is-description-open' : ''}`} data-ep={ep.id} data-episode-playable={ep.playable || undefined}>
      <span className="td-n">{ep.number}</span>
      {/* The picture selects the episode like the rest of the row; only the play button in its middle plays. */}
      {/* eslint-disable-next-line jsx-a11y/click-events-have-key-events, jsx-a11y/no-static-element-interactions -- the title button beside it is the keyboard way to select */}
      <div className="td-th" data-material="tile" style={{ background: art(ep.id, thumb) }} onClick={onSelect}>
        {partial && <i className="td-prog"><i style={{ width: `${(progress.position_ms / progress.duration_ms) * 100}%` }} /></i>}
        <button type="button" className="td-disc" data-material="control" aria-label={`Play ${label}`} onClick={(e) => { e.stopPropagation(); playEp(from) }}><PlayIcon /></button>
      </div>
      <div className="td-txt">
        <button type="button" className="td-pick" aria-expanded={selected} onClick={onSelect} onFocus={onFocus} onKeyDown={(event) => {
          if (event.key === ' ' && selected && ep.overview) {
            event.preventDefault()
            toggleDescription()
            return
          }
          if (event.key !== 'Enter' || !ep.playable) return
          event.preventDefault()
          play(ep.id, from, ep.title || `Episode ${ep.number}`, eyebrow, rememberReturn)
        }}>
          {airDate(ep.air_date) && <span className="td-eyebrow">Aired {airDate(ep.air_date)}</span>}
          <b>{ep.title || `Episode ${ep.number}`}</b>
          {ep.overview && <span ref={description} id={`description-${ep.id}`} className="td-d">{ep.overview}</span>}
        </button>
        <div className="td-more" inert={!selected}>
          <div className="td-more-in">
            <div className="td-acts">
              <PlayBtn label={partial ? 'Continue' : 'Play'} progress={progress} onClick={() => playEp(from)} />
              <span className="td-grp">
                <IconBtn label="Play from beginning" onClick={() => playEp(0)}><RefreshIcon /></IconBtn>
                <IconBtn label={watched ? 'Mark unwatched' : 'Mark watched'} pressed={watched} onClick={() => toggleWatched(ep.id, progress, durationMs, ep.series_id)}><CheckIcon /></IconBtn>
                <SubtitleMenu choices={subtitleChoices(file)} current={subtitle} onPick={selectSubtitle} />
              </span>
            </div>
            <div className="td-foot"><p className="td-specs">{specLine(file) || ' '}{needsTranscode(file) && <span className="td-transcode" title="This browser cannot play the file as it is, so kownip converts it while you watch. It starts a little slower and uses the server's CPU."> · Transcodes to play</span>}</p>{ep.overview && <button type="button" className="td-description-toggle" aria-label={descriptionOpen ? 'Show less description' : 'Show full description'} aria-expanded={descriptionOpen} aria-controls={`description-${ep.id}`} onClick={toggleDescription}><ChevronIcon /></button>}</div>
          </div>
        </div>
      </div>
      <span className="td-m">{minutes(ep.runtime_s)}{partial && <em>{left(progress)}</em>}</span>
      <Menu label={`Actions for ${label}`} items={entries} triggerClassName="td-kebab quiet" triggerMaterial="control" triggerLabel={`Actions for ${label}`}><DotsIcon /></Menu>
    </li>
  )
}

/** An episode the server does not hold, from the provider's guide: greyed, with nothing to play, but selectable like
    the others so its description and status can be read. */
function MissingRow({ ep, selected, onSelect, onFocus }: { ep: EpisodeListItem; selected: boolean; onSelect: () => void; onFocus: () => void }) {
  const aired = airDate(ep.air_date)
  const status = ep.availability === 'unaired' ? (aired ? `Airs ${aired}` : 'Not aired yet') : 'Not downloaded'
  const key = `${ep.season_number}-${ep.number}`
  return (
    <li id={`episode-${key}`} className={`td-ep is-missing${selected ? ' is-sel' : ''}`} data-ep={key}>
      <span className="td-n">{ep.number}</span>
      {/* eslint-disable-next-line jsx-a11y/click-events-have-key-events, jsx-a11y/no-static-element-interactions -- the title button beside it is the keyboard way to select */}
      <div className="td-th" data-material="tile" style={{ background: art(`${ep.season_number}-${ep.number}`, posterSrc(ep.thumb_url, getConfig().apiBase)) }} onClick={onSelect} />
      <div className="td-txt">
        <button type="button" className="td-pick" aria-expanded={selected} onClick={onSelect} onFocus={onFocus}>
          {aired && <span className="td-eyebrow">{ep.availability === 'unaired' ? 'Airs' : 'Aired'} {aired}</span>}
          <b>{ep.title || `Episode ${ep.number}`}</b>
          {ep.overview && <span className="td-d">{ep.overview}</span>}
        </button>
        <div className="td-more" inert={!selected}>
          <div className="td-more-in"><p className="td-specs">{status}</p></div>
        </div>
      </div>
      <span className="td-m">{status}</span>
      <span aria-hidden="true" />
    </li>
  )
}

/** Season chips directly above a scrolling episode list. The list opens with the episode to watch near the top
    and fades before its top and bottom edges. */
function SeasonList({ series, progress, progressPending, play, onCurrent, focus, reveal, fillViewport }: {
  series: Series; progress: Map<string, Progress>; progressPending: boolean; play: Play
  onCurrent: (ep: OwnedEpisode, season: Season) => void; focus?: Episode
  /** Scroll the page down to the episode once the list is ready (arriving from Continue watching or an episode link). */
  reveal?: boolean
  fillViewport: boolean
}) {
  const guide = useQuery({ queryKey: ['series-episodes', series.id], retry: false, queryFn: () => loadSeriesEpisodes(series.id) })
  // Until the guide arrives the chips come from the seasons the series itself lists; specials go last, as moss orders them.
  const seasons: Season[] = guide.data?.seasons ?? series.seasons.toSorted((a, b) => (a.number || Infinity) - (b.number || Infinity))
  const resume = useQuery({
    queryKey: ['continue-watching', series.id], retry: false,
    queryFn: () => loadContinue(series.id),
  })
  const numberOf = (seasonId: string | undefined) => series.seasons.find((s) => s.id === seasonId)?.number
  const resumeSeason = numberOf(resume.data?.items.find((i) => i.next_episode?.series_id === series.id)?.next_episode?.season_id)
  const [chosen, setChosen] = useState<number | undefined>(() => returningEpisode?.seriesId === series.id ? returningEpisode.season : undefined)
  const [seasonDirection, setSeasonDirection] = useState<-1 | 0 | 1>(0)
  const season = seasons.find((s) => s.number === (chosen ?? numberOf(focus?.season_id) ?? resumeSeason)) ?? seasons.find((s) => s.number > 0) ?? seasons[0]
  const items = (guide.data?.items ?? []).filter((e) => e.season_number === season?.number)
  const settled = !!guide.data && !progressPending
  // The episode to watch: one part way through, else the first not yet watched, else the first. One the server lacks cannot be it.
  const byId = progress
  const there = items.filter(isOwned)
  const current = there.find((e) => isPartial(byId.get(e.id))) ?? there.find((e) => !byId.get(e.id)?.watched) ?? there[0]
  const [picked, setPicked] = useState<{ season?: number; id: string }>()
  const [expandedDescription, setExpandedDescription] = useState<string>()
  const selectedId = picked && picked.season === season?.number ? picked.id : (numberOf(focus?.season_id) === season?.number ? focus?.id : undefined) ?? current?.id
  const [info, setInfo] = useState<OwnedEpisode>()
  const scroller = useRef<HTMLUListElement>(null)
  const stopFollowing = useRef<() => void>(() => {})
  const placed = useRef<number | undefined>(undefined)
  const revealed = useRef(false)
  // Switching season empties the list until the new episodes arrive; holding its last height keeps the page from
  // getting shorter, which would pull the scroll position up.
  const [held, setHeld] = useState(0)

  useEffect(() => () => stopFollowing.current(), [])

  // Reveal a restored episode after returning from playback.
  const keepFocusedVisible = () => {
    const list = scroller.current
    const active = document.activeElement
    const row = active instanceof Element ? active.closest<HTMLElement>('.td-ep') : null
    if (!list || !row || !list.contains(row)) return
    row.scrollIntoView?.({ block: 'nearest', inline: 'nearest', behavior: 'smooth' })
  }

  // Follow the expanding keyboard selection only while it crosses the list's visible edges.
  // One scroll loop follows the changing geometry instead of starting a second smooth scroll at transition end.
  const followFocused = () => {
    stopFollowing.current()
    const el = scroller.current
    const active = document.activeElement
    const row = active instanceof Element ? active.closest<HTMLElement>('.td-ep') : null
    if (!row || !el) return
    let frame = 0
    let started = 0
    let previous = 0
    const stop = () => {
      cancelAnimationFrame(frame)
      window.removeEventListener('wheel', stop)
      window.removeEventListener('touchstart', stop)
      window.removeEventListener('pointerdown', stop)
      stopFollowing.current = () => {}
    }
    stopFollowing.current = stop
    window.addEventListener('wheel', stop, { passive: true })
    window.addEventListener('touchstart', stop, { passive: true })
    window.addEventListener('pointerdown', stop, { passive: true })
    const listBox = el.getBoundingClientRect()
    const rowBox = row.getBoundingClientRect()
    const pageDelta = rowBox.top < 0 ? Math.min(0, Math.max(rowBox.top, listBox.top)) : rowBox.bottom > window.innerHeight ? Math.max(0, Math.min(rowBox.bottom, listBox.bottom) - window.innerHeight) : 0
    if (pageDelta) window.scrollBy({ top: pageDelta, behavior: 'smooth' })
    const follow = (time: number) => {
      if (!row.isConnected || !el.contains(document.activeElement)) return stop()
      if (!started) { started = time; previous = time }
      const bounds = el.getBoundingClientRect()
      const item = row.getBoundingClientRect()
      const top = bounds.top + 12
      const bottom = bounds.bottom - 12
      const delta = item.top < top ? item.top - top : item.bottom > bottom ? Math.min(item.bottom - bottom, item.top - top) : 0
      const fraction = 1 - Math.exp(-Math.max(1, time - previous) / 85)
      previous = time
      if (Math.abs(delta) > 0.5) el.scrollTop += delta * fraction
      if (time - started < 500 || (Math.abs(delta) > 1 && time - started < 1500)) frame = requestAnimationFrame(follow)
      else stop()
    }
    frame = requestAnimationFrame(follow)
  }

  const select = (id: string) => {
    if (!season) return
    stopFollowing.current()
    if (id !== selectedId) setExpandedDescription(undefined)
    setPicked({ season: season.number, id })
    const row = [...(scroller.current?.querySelectorAll<HTMLElement>('[data-ep]') ?? [])].find((item) => item.dataset.ep === id)
    row?.querySelector<HTMLElement>('.td-pick')?.focus({ preventScroll: true })
  }

  useEffect(() => { if (settled && current && season) onCurrent(current, season) }, [settled, current, season, onCurrent])

  useLayoutEffect(() => {
    const el = scroller.current
    if (!el || !settled) return
    if (returningEpisode?.seriesId === series.id && returningEpisode.season === season?.number) {
      const row = [...el.querySelectorAll<HTMLElement>('[data-ep]')].find((item) => item.dataset.ep === returningEpisode?.episodeId)
      const pick = row?.querySelector<HTMLElement>('.td-pick')
      if (pick) {
        const episodeId = returningEpisode.episodeId
        requestAnimationFrame(() => {
          const currentRow = [...(scroller.current?.querySelectorAll<HTMLElement>('[data-ep]') ?? [])].find((item) => item.dataset.ep === episodeId)
          const currentPick = currentRow?.querySelector<HTMLElement>('.td-pick')
          if (!currentPick?.isConnected || returningEpisode?.episodeId !== episodeId) return
          currentPick.focus({ preventScroll: true })
          returningEpisode = undefined
          keepFocusedVisible()
        })
      }
    }
    const row = selectedId ? el.querySelector<HTMLElement>(`[data-ep="${selectedId}"]`) : null
    if (placed.current !== season?.number) { // once per season: the row to watch sits near the top, with the episode before it showing above
      placed.current = season?.number
      const before = row?.previousElementSibling
      const top = before instanceof HTMLElement ? before.offsetTop : row?.offsetTop
      el.scrollTop = !before || top === undefined ? 0 : Math.max(0, top - 12)
    }
    if (reveal && row && !revealed.current) {
      revealed.current = true
      requestAnimationFrame(() => row.scrollIntoView({ block: 'nearest', behavior: 'smooth' }))
    }
    const set = () => {
      const first = el.querySelector<HTMLElement>('[data-ep]')
      el.toggleAttribute('data-top', el.scrollTop > (first?.offsetTop ?? 0) + 4)
      el.toggleAttribute('data-end', el.scrollTop + el.clientHeight < el.scrollHeight - 4)
    }
    set()
    el.addEventListener('scroll', set, { passive: true })
    const watch = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(set)
    watch?.observe(el)
    return () => { watch?.disconnect(); el.removeEventListener('scroll', set) }
  }, [settled, season?.number, selectedId, reveal, series.id])

  if (!season) return null
  return (
    <section className="td-list" aria-label="Episodes">
      <div className="td-lhead">
        <div className="td-chips" role="group" aria-label="Season">
          {seasons.map((s) => (
            <button key={s.number} type="button" className="td-chip quiet" data-material="control" aria-pressed={s.number === season.number} onClick={() => { if (s.number !== season.number) { setHeld(scroller.current?.offsetHeight ?? 0); setSeasonDirection(s.number < season.number ? -1 : 1); setChosen(s.number) } }}>{seasonName(s)}</button>
          ))}
        </div>
        <span className="td-count">{items.length} {items.length === 1 ? 'episode' : 'episodes'}</span>
      </div>
      {guide.isError && <p className="tp-error" role="alert">The episodes could not be loaded.</p>}
      <ul key={season.number} ref={scroller} className="td-scroll" data-season-transition={settled && seasonDirection ? (seasonDirection > 0 ? 'forward' : 'backward') : undefined} style={settled || fillViewport ? undefined : { minHeight: held }}>
        {items.map((e) => !isOwned(e) ? <MissingRow key={`${e.season_number}-${e.number}`} ep={e} selected={`${e.season_number}-${e.number}` === selectedId} onSelect={() => select(`${e.season_number}-${e.number}`)} onFocus={() => { stopFollowing.current(); if (`${e.season_number}-${e.number}` !== selectedId) setExpandedDescription(undefined); setPicked({ season: season.number, id: `${e.season_number}-${e.number}` }); if (isKeyboardInput()) followFocused() }} /> : (
          <EpisodeRow key={e.id} ep={e} progress={progress.get(e.id)} eyebrow={episodeEyebrow(series.title, season, e)} selected={e.id === selectedId} descriptionOpen={e.id === selectedId && e.id === expandedDescription} onToggleDescription={() => setExpandedDescription((id) => id === e.id ? undefined : e.id)} play={play}
            onSelect={() => select(e.id)} onFocus={() => { stopFollowing.current(); if (e.id !== selectedId) setExpandedDescription(undefined); setPicked({ season: season.number, id: e.id }); if (isKeyboardInput()) followFocused() }} onInfo={() => setInfo(e)} rememberReturn={() => { returningEpisode = { seriesId: series.id, season: season.number, episodeId: e.id } }} />
        ))}
      </ul>
      {info && <FileInfo episodeId={info.id} files={info.files} label={`${seasonName(season)} · ${info.number}. ${info.title}`} onClose={() => setInfo(undefined)} />}
    </section>
  )
}

/* ---- the movie's details and more from the library ---- */

const language = (code: string) => { try { return new Intl.DisplayNames(['en'], { type: 'language' }).of(code) ?? code } catch { return code } }

/** What moss knows about the film, as a quiet two-column list. Rows with nothing to say are left out. */
function MovieDetails({ movie }: { movie: Movie }) {
  const rows: [string, string][] = ([
    ['Released', airDate(movie.release_date)],
    ['Original title', movie.original_title && movie.original_title !== movie.title ? movie.original_title : ''],
    ['Language', movie.original_language ? language(movie.original_language) : ''],
    ['Spoken', movie.spoken_languages.map(language).join(', ')],
    ['Studios', movie.production_companies.join(', ')],
    ['Countries', movie.production_countries.join(', ')],
    ['Collection', movie.collection_name],
    ['Keywords', movie.keywords.slice(0, 8).join(', ')],
  ] as [string, string][]).filter(([, v]) => v)
  if (!rows.length) return null
  return (
    <section className="td-sec" aria-label="Details">
      <h2>Details</h2>
      <dl className="td-det">{rows.map(([k, v]) => <div key={k}><dt>{k}</dt><dd>{v}</dd></div>)}</dl>
    </section>
  )
}

/** A row of the other titles in the movie's library, with Home's cards. */
function MoreTitles({ libraryId, selfId, library }: { libraryId: string; selfId: string; library?: string }) {
  const navigate = useNavigate()
  const start = usePlay()
  const toast = useToast()
  const showError = useErrorToast()
  const more = useQuery({ queryKey: ['more-titles', libraryId], queryFn: () => loadMore(libraryId, isDemo(selfId)), retry: false })
  const items = (more.data ?? []).filter((t) => t.id !== selfId).slice(0, 20)
  if (!items.length) return null
  return (
    <section className="td-sec" aria-label="More from the library">
      <h2>{library ? `More from ${library}` : 'More from this library'}</h2>
      <div className="hm-row">
        {items.map((t) => (
          <div key={t.id} className="hm-card">
            <button type="button" className="hm-open" onKeyDown={(e) => {
              if (e.key !== 'Enter') return
              e.preventDefault()
              void (async () => {
                try {
                  const id = t.kind === 'movie' ? t.id : (await request<{ next_episode_id?: string }>(`/api/v1/series/${encodeURIComponent(t.id)}/progress`)).next_episode_id
                  if (id) start({ id, title: t.title })
                  else toast('Nothing to play in this series yet.')
                } catch (err) { showError(err, "Couldn't start this") }
              })()
            }} onClick={() => navigate(`/title/${t.id}`)}>
              <span className="hm-art" data-material="tile" style={{ background: t.art }}><b>{t.title}</b></span>
              <span className="hm-cap"><span className="hm-t">{t.title}</span><span className="hm-d">{t.year || ''}</span></span>
            </button>
          </div>
        ))}
      </div>
    </section>
  )
}

/* ---- the page ---- */

function CompactTitleHeader({ children, action }: { children: ReactNode; action?: ReactNode }) {
  const navigate = useNavigate()
  return (
    <header className="td-hero-summary">
      <div className="td-hero-summary-heading">
        <button type="button" className="td-back td-back-icon quiet" data-material="control" aria-label="Back" onClick={() => closeTitle(navigate)}><BackIcon /></button>
        <div className="td-hero-summary-copy">{children}</div>
      </div>
      {action}
    </header>
  )
}

function TitleHero({ info, kind, library, picture, collapsed, onToggle, children }: {
  info: Movie | Series; kind: 'movie' | 'series'; library?: string; picture?: string
  collapsed: boolean; onToggle: (animate: boolean) => void; children: (toggle: ReactNode) => ReactNode
}) {
  const navigate = useNavigate()
  const backdrop = posterSrc(info.backdrop_url ?? info.poster_url, getConfig().apiBase)
  const logo = posterSrc(info.logo_url, getConfig().apiBase)
  const rating = info.ratings[0]?.value
  const [open, setOpen] = useState(false)
  const disclosure = useRef<HTMLButtonElement>(null)
  const [changedLayout, setChangedLayout] = useState(false)
  const restoreDisclosureFocus = useRef<boolean | undefined>(undefined)
  useLayoutEffect(() => {
    if (restoreDisclosureFocus.current === undefined) return
    if (window.scrollY) window.scrollTo({ top: 0, behavior: 'instant' })
    if (restoreDisclosureFocus.current) disclosure.current?.focus({ preventScroll: true })
    restoreDisclosureFocus.current = undefined
  }, [collapsed])
  // The synopsis is clamped (3 lines, 2 on a phone): the toggle and the hero's keyboard stop exist only while it is cut off.
  const lede = useRef<HTMLParagraphElement>(null)
  const [cut, setCut] = useState(false)
  useLayoutEffect(() => {
    const el = lede.current
    if (!el) return
    const hero = el.closest<HTMLElement>('.hero')
    const measure = () => {
      el.style.setProperty('--lede-full-height', `${el.scrollHeight}px`)
      const style = getComputedStyle(el)
      const lineHeight = parseFloat(style.lineHeight) || parseFloat(style.getPropertyValue('--lh-base'))
      const collapsedHeight = lineHeight * parseFloat(style.getPropertyValue('--lede-lines'))
      hero?.style.setProperty('--lede-extra-height', `${Math.max(0, el.clientHeight - (collapsedHeight || el.clientHeight))}px`)
      setCut(el.scrollHeight > (collapsedHeight || el.clientHeight) + 1)
    }
    measure()
    const watch = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(measure)
    watch?.observe(el)
    return () => { watch?.disconnect(); hero?.style.removeProperty('--lede-extra-height') }
  }, [info.overview, collapsed])
  const seasonCount = kind === 'series' ? (info as Series).seasons.length : 0
  const seasons = `${seasonCount} ${seasonCount === 1 ? 'season' : 'seasons'}`
  const toggleLabel = collapsed ? 'Expand hero' : 'Collapse hero'
  const toggle = kind === 'series' && (
    <button ref={disclosure} type="button" className="td-hero-toggle" data-hero-ink={!collapsed || undefined}
      aria-expanded={!collapsed} aria-label={toggleLabel} title={toggleLabel} onClick={(event) => {
        restoreDisclosureFocus.current = document.activeElement === disclosure.current
        setChangedLayout(true)
        onToggle(event.detail > 0)
      }}>
      <span className="td-hero-toggle-glass" data-material="control" aria-hidden="true" />
      <DisclosureChevronIcon />
    </button>
  )
  if (collapsed) return (
    <CompactTitleHeader action={toggle}>
      <h1>{info.title}</h1>
      <p className="td-facts">{info.year ? <span>{info.year}</span> : null}<span>{seasons}</span></p>
    </CompactTitleHeader>
  )
  const facts: Array<[ReactNode, string?]> = [
    [info.year || undefined],
    [info.content_rating && <span className="td-rated">{info.content_rating}</span>],
    [info.genres.join(', ') || undefined, 'td-genre'],
    [kind === 'series' ? seasons : minutes((info as Movie).runtime_s)],
    [info.status || undefined, 'td-status'],
  ]
  const shown = facts.filter(([f]) => f)
  return (
    <Hero
      label={info.title} art={picture ?? art(info.id, backdrop)} hue={hue(info.id)} transitionName={arrivedByCard() ? TITLE_ART : undefined} still={arrivedByCard() || changedLayout}
      stop={cut || open ? { label: 'Summary', expanded: open, onToggle: () => setOpen((o) => !o) } : undefined}
      top={<>
        <button type="button" className="td-back quiet" data-material="control" onClick={() => closeTitle(navigate)}><BackIcon />Back</button>
        <span className="td-crumb">{library ?? (kind === 'series' ? 'Series' : 'Movies')} › {info.title}</span>
      </>}
    >
      <HeroTitle key={logo} title={info.title} src={logo} />
      {info.tagline && <p className="hero-eyebrow td-tagline">“{info.tagline}”</p>}
      <p className="hero-meta td-facts">
        {shown.map(([f, cls], i) => <span key={i} className={cls}>{f}</span>)}
        {rating !== undefined && rating <= 10 && <span>★ {rating.toFixed(1)}</span>}
      </p>
      {info.overview && (
        <div className="td-lede" data-open={open || undefined}>
          <p ref={lede} className="hero-lede">{info.overview}</p>
          {(cut || open) && <button type="button" className="td-lede-toggle" aria-expanded={open} onClick={() => setOpen(!open)}>{open ? 'Less' : 'More'}</button>}
        </div>
      )}
      {children(toggle)}
    </Hero>
  )
}

/** The page while its title is still loading: the real page's top bar and hero frame with bars where the words will be,
    so opening a title fills in rather than flashing a different page first. */
export function TitleLoading({ collapsed }: { collapsed: boolean }) {
  const navigate = useNavigate()
  return (
    <ChromeProvider value={tokensChrome}>
      <div className="hm td" data-skin="tokens" data-hero-collapsed={collapsed || undefined} aria-busy="true">
        <TopBar />
        <main>
          {collapsed ? <CompactTitleHeader>
            <h1 aria-label="Loading title"><SkeletonBar width="min(220px, 45vw)" /></h1>
            <p className="td-facts"><SkeletonBar width={112} /></p>
          </CompactTitleHeader> : <Hero
            label="Loading title" art={art('loading', undefined)} hue={0} transitionName={arrivedByCard() ? TITLE_ART : undefined} still={arrivedByCard()}
            top={<button type="button" className="td-back quiet" data-material="control" onClick={() => closeTitle(navigate)}><BackIcon />Back</button>}
          >
            <h1><SkeletonBar width="min(420px, 60%)" className="td-sk-title" /></h1>
            <p className="hero-meta td-facts"><SkeletonBar width={200} /></p>
          </Hero>}
        </main>
      </div>
    </ChromeProvider>
  )
}

/** Play, My list, watched and more, then (for a movie) the Video, Audio and Subtitles choices on the same row. */
export function TitleDetail({ title, startCollapsed }: { title: LoadedTitle; startCollapsed: boolean }) {
  const page = useRef<HTMLDivElement>(null)
  const [heroCollapsed, setHeroCollapsed] = useState(startCollapsed)
  useHomeScopes(page)
  useTitleSnap(title.kind === 'series' && !heroCollapsed)
  useOriginName(title.kind === 'movie' ? 'Movie' : 'Show')
  const info = title.kind === 'movie' ? title.movie : title.series
  const toast = useToast()
  const toggleWatched = useWatchedToggle()
  const { play, player, burn, setBurn, fileId, setFileId, audio, setAudio } = usePlayer(title.kind === 'movie' ? info.id : undefined)
  const [search] = useSearchParams()
  const focus = useEpisode(search.get('episode') ?? undefined).data
  // Only a series has an episode to reveal: Continue watching scrolls a series down to it, and a movie opens at the top.
  const reveal = !startCollapsed && title.kind === 'series' && (search.has('resume') || search.has('episode'))
  // Start at the top unless an expanded series needs to reveal a specific episode.
  useLayoutEffect(() => { if (!reveal) window.scrollTo(0, 0) }, [info.id, reveal])
  const lib = useQuery({ queryKey: ['library', info.library_id], queryFn: () => loadLibrary(info.library_id, isDemo(info.id)), retry: false })
  const [showInfo, setShowInfo] = useState(false)
  const navigate = useNavigate()
  // Escape leaves the page, which is Back. An open menu, dialog or text field can keep the key. The episode and
  // hero toggles also use aria-expanded for their inline layout and should still allow Back.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented || e.isComposing) return
      if (e.target instanceof Element && e.target.closest('input, textarea, select, video, [contenteditable]')) return
      if (document.querySelector('[aria-expanded="true"]:not(.td-pick, .td-hero-toggle), [role="menu"], [role="dialog"], dialog[open]')) return
      closeTitle(navigate)
    }
    document.addEventListener('keydown', onKey)
    return () => document.removeEventListener('keydown', onKey)
  }, [navigate])

  // The hero's action follows the episode to watch in the season the page opened on, and stays there.
  const [hero, setHero] = useState<{ ep: OwnedEpisode; season: Season }>()
  const onCurrent = useCallback((ep: OwnedEpisode, season: Season) => setHero((h) => h ?? { ep, season }), [])
  const itemId = title.kind === 'movie' ? title.movie.id : hero?.ep.id
  const movieProgress = useProgress(title.kind === 'movie' ? itemId : undefined).data
  const seriesProgress = useQuery({ queryKey: ['series-progress', title.kind === 'series' ? title.series.id : undefined], queryFn: () => loadSeriesProgress(info.id), enabled: title.kind === 'series', retry: false })
  const progressById = new Map(seriesProgress.data?.items.map((entry) => [entry.episode_id, entry]) ?? [])
  const progress = title.kind === 'movie' ? movieProgress : itemId ? progressById.get(itemId) : undefined
  const movieFile = title.kind === 'movie' ? mainFile(title.movie.files) : undefined
  // An un-probed file plays too: moss probes it when the stream starts.
  const playable = title.kind === 'movie' ? !!movieFile : !!hero
  const code = hero ? `S${hero.season.number}·E${hero.ep.number}` : ''
  const label = title.kind === 'movie' ? 'Play' : `${isPartial(progress) ? 'Resume' : 'Play'} ${code}`
  const watched = !!progress?.watched
  const durationMs = (title.kind === 'movie' ? title.movie.runtime_s : hero?.ep.runtime_s ?? 0) * 1000
  const watchedLabel = title.kind === 'movie' ? (watched ? 'Mark unwatched' : 'Mark watched') : `${watched ? 'Mark unwatched' : 'Mark watched'} ${code}`.trim()
  const more: MenuEntry[] = title.kind === 'movie'
    ? [{ label: 'File info…', icon: <InfoIcon />, onSelect: () => setShowInfo(true) }, { label: 'Download', icon: <DownloadIcon />, onSelect: () => toast(mockMessage('Download')) }]
    : [{ label: 'Mark all watched', icon: <CheckIcon />, onSelect: () => toast(mockMessage('Mark all watched')) }, { label: 'Refresh metadata', icon: <RefreshIcon />, onSelect: () => toast(mockMessage('Refresh metadata')) }]

  const actions = <>
    {playable && itemId && (
      <HeroButton primary aria-label={title.kind === 'series' ? label : undefined} title={title.kind === 'series' ? label : undefined}
        onClick={() => hero ? play(itemId, resumeAt(progress ?? null), hero.ep.title || `Episode ${hero.ep.number}`, episodeEyebrow(info.title, hero.season, hero.ep)) : play(itemId, resumeAt(progress ?? null), info.title, info.year ? String(info.year) : undefined)}>
        <PlayIcon /><span className="td-play-label">{label}</span>{title.kind === 'movie' && isPartial(progress) && <span className="td-left">{left(progress)}</span>}
      </HeroButton>
    )}
    <HeroButton aria-label="My list" title={title.kind === 'series' ? 'My list' : undefined} onClick={() => toast(mockMessage('My list'))}><AddIcon /><span className="td-lbl">My list</span></HeroButton>
    {playable && itemId && !isDemo(itemId) && (
      <TitleLoungeAction itemId={itemId} label={hero ? hero.ep.title || `Episode ${hero.ep.number}` : info.title} sub={hero ? episodeEyebrow(info.title, hero.season, hero.ep) : info.year ? String(info.year) : undefined} />
    )}
    {itemId && <HeroIconButton label={watchedLabel} tip aria-pressed={watched} onClick={() => toggleWatched(itemId, progress, durationMs, title.kind === 'series' ? title.series.id : undefined)}><CheckIcon /></HeroIconButton>}
  </>
  const moreAction = <HeroMenu label="More actions" items={more}><DotsIcon /></HeroMenu>

  return (
    <ChromeProvider value={tokensChrome}>
      <div ref={page} className="hm td" data-skin="tokens" data-hero-collapsed={heroCollapsed || undefined}>
        {title.kind === 'series' && !heroCollapsed && <span className="td-snap" aria-hidden />}
        <TopBar />
        <main>
          <TitleHero info={info} kind={title.kind} library={lib.data?.name} picture={title.art} collapsed={heroCollapsed}
            onToggle={(animate) => toggleTitleHero(() => setHeroCollapsed((value) => !value), animate)}>
            {(collapse) => title.kind === 'series' ? (
              <HeroActions className="td-series-actions">
                <div className="td-series-buttons">{actions}</div>
                {collapse}
                <div className="td-series-trailing">
                  {moreAction}
                  <SeriesLanguages id={title.series.id} />
                </div>
              </HeroActions>
            ) : (
              <HeroActions>
                {actions}
                {moreAction}
                <HeroDivider />
                <MovieSelectors movie={title.movie} fileId={fileId} onFile={setFileId} audio={audio} onAudio={setAudio} subtitle={burn} onSubtitle={setBurn} />
              </HeroActions>
            )}
          </TitleHero>
          {title.kind === 'movie' && (
            <>
              <MovieDetails movie={title.movie} />
              <MoreTitles libraryId={info.library_id} selfId={info.id} library={lib.data?.name} />
              {showInfo && <FileInfoDialog file={movieFile} pending={false} label={title.movie.title} what="movie" onClose={() => setShowInfo(false)} />}
            </>
          )}
          {title.kind === 'series' && <SeasonList series={title.series} progress={progressById} progressPending={seriesProgress.isPending} play={play} onCurrent={onCurrent} focus={focus} reveal={reveal} fillViewport={heroCollapsed} />}
        </main>
      </div>
      {player}
      <Tip />
    </ChromeProvider>
  )
}
