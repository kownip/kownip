import { useCallback, useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react'
import { useTitleSnap } from './useTitleSnap'
import { Link, useNavigate, useSearchParams } from 'react-router'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import {
  AddIcon, AudioIcon, BackIcon, CheckIcon, ChevronIcon, DisclosureChevronIcon, DotsIcon, Drawer, Hero, HeroActions, HeroButton, HeroDivider, HeroIconButton, HeroTitle, HeroMenu, HeroSelector, DownloadIcon, InfoIcon, Menu, PlayIcon, RefreshIcon, SearchIcon, SkeletonBar, SubtitlesIcon, UserIcon,
  getConfig, isKeyboardInput, mockMessage, posterSrc, request, useAuth, useErrorToast, useToast, type components, type MenuEntry,
  useOriginName,
} from '@kow/shared'
import { TopBar } from '../home/HomePage'
import { useHomeScopes } from '../home/homeScopes'
import { ChromeProvider } from '../home/chrome'
import { tokensChrome } from '../home/TokensChrome'
import { SetItemAnswers, useRoomPlay } from '../lounge/roomPlay'
import { TITLE_ART, arrivedByCard, closeTitle, titlePeek, toggleTitleHero } from './transition'
import { useInTitleSheet } from './TitleSheet'
import { ActionRow, LabelledAction, LabelledMenu, PlayLeft, PlayRow, PlaySide } from './LabelledActions'
import { loadContinue, loadEpisode, loadLibrary, loadMore, loadSeriesEpisodes, loadSeriesProgress } from './api'
import { DemoError, isDemo } from './demo'
import { useFastStart, warm } from '../fast-start/warm'
import { clock, downloadFile, isPartial, loadProgress, loadSubtitle, saveSubtitle, resumeAt, setWatched, type Progress, type SubtitlePick } from './playback'
import { audioChoices, needsTranscode, specLine, subtitleChoices, videoLabel, type SubtitleChoice } from './specs'
import { SeriesLanguages } from './SeriesLanguages'
import { TitleActions, useTitleActionEntries, type TitleAction } from './TitleActions'
import { useSeriesMonitoring, type Monitoring } from './Monitoring'
import { MovieMonitoringDialog, SeriesMonitoringDialog } from './MonitoringDialog'
import { ManageFilesDialog } from './ManageFilesDialog'
import { HistoryDialog } from './HistoryDialog'
import { EditTitleDialog } from './EditTitleDialog'
import { DeleteTitleDialog } from './DeleteTitleDialog'
import { episodeTarget, movieTarget, searchEpisodeReleases, searchMovieReleases, useEpisodeSearch, useTitleSearch, useWantedCount } from './searches'
import { ReleaseSearch } from './ReleaseSearch'
import { activityLabel, episodeActivity, useAcquisitionActions, useImportRefresh, useOverviewSetting, useTitleAcquisition, type AcquisitionActions, type EpisodeActivity } from './acquisition'
import { ChipCount, FilmAcquisition, FilmAcquisitionCard, OverviewStrip, PhoneStatus, RowAcquisition, SheetAcquisition, StatusLane, StillRing, AcquisitionCard, segmentLabel, segmentState, showsStillRing, type SeasonCount } from './AcquisitionStatus'
import { EpisodeFacts, fileRows } from './EpisodeFacts'
import { usePhoneLayout } from '../phone/PhoneChrome'
import { useBackdropScroll } from '../phone/backdropScroll'
import { SwipeRow, type SwipeChoice, type SwipeChoices } from './SwipeRow'
import { useSwipes, type SwipeAction, type SwipeSlot } from './swipeActions'
import './TitleDetail.css'

type Movie = components['schemas']['Movie']
type TitleActionHandlers = Partial<Record<TitleAction, () => void>>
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
// A picture, or the plain ground colour when there is none (no drawn placeholder).
const art = (_id: string, url?: string) => (url ? `url("${url}") center / cover` : 'var(--ground)')
/** "Series · S1 E2", or "Series · Special 2" for season 0. */
const episodeEyebrow = (series: string, s: Season, e: { number: number }) => `${series} · ${s.number === 0 ? `Special ${e.number}` : `S${s.number} E${e.number}`}`
const seasonName = (s: Season) => s.title || (s.number === 0 ? 'Specials' : `Season ${s.number}`)
const left = (p: Progress) => {
  const min = Math.max(1, Math.round((p.duration_ms - p.position_ms) / 60000))
  return `${min < 60 ? `${min} min` : clock(p.duration_ms - p.position_ms)} left`
}
/** How far in a saved position is, 0 to 1. */
const share = (p: Progress) => p.position_ms / p.duration_ms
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

/** Download for an item: saves `file` (the one playback picks). Undefined when there is no file, so the action is hidden. */
function useDownload() {
  const toast = useToast()
  const showError = useErrorToast()
  return (itemId: string, file: VideoFile | undefined) => file && (() => {
    downloadFile(itemId, file.id).catch((err: unknown) => (err instanceof DemoError ? toast(err.message) : showError(err, "Couldn't start the download")))
  })
}

/* ---- playback ---- */

/** Playing is the player's: it opens the player page, or swaps the stream when one is already in the corner. */
function usePlayer(movieId?: string) {
  const start = useRoomPlay()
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

/** The subtitle choices as menu rows: Off, then each track, the current one checked. */
const subtitleItems = (choices: SubtitleChoice[], current: number | undefined, onPick: (n: number | undefined) => void): MenuEntry[] => [
  { label: 'Off', checked: current === undefined, onSelect: () => onPick(undefined) },
  ...choices.map((c) => ({ label: c.label, checked: current === c.number, onSelect: () => onPick(c.number) })),
]

function SubtitleMenu({ choices, current, onPick }: { choices: SubtitleChoice[]; current?: number; onPick: (n: number | undefined) => void }) {
  const items = subtitleItems(choices, current, onPick)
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

/** A movie's choices as labelled phone actions: Subtitles and Audio (when there is more than one), and More, which also
    lists the video files when there are several. */
function MovieMenus({ movie, fileId, onFile, audio, onAudio, subtitle, onSubtitle, more }: {
  movie: Movie; fileId?: string; onFile: (id: string | undefined) => void; audio?: string; onAudio: (l: string | undefined) => void
  subtitle?: number; onSubtitle: (n: number | undefined, choices: SubtitleChoice[]) => void; more: MenuEntry[]
}) {
  const files = movie.files
  const file = files.find((f) => f.id === fileId) ?? mainFile(movie.files)
  const audios = audioChoices(file)
  const subs = subtitleChoices(file)
  const activeAudio = audios.find((a) => a.language === audio) ?? audios.find((a) => a.language === file?.tracks.find((t) => t.type === 'audio' && t.default)?.language) ?? audios[0]
  const activeSub = subs.find((s) => s.number === subtitle)
  const video: MenuEntry[] = files.length > 1
    ? [{ group: 'Video' }, ...files.map((f) => ({ label: [videoLabel(f), f.edition].filter(Boolean).join(' · '), checked: f.id === file?.id, onSelect: () => { onFile(f.id); onAudio(undefined); onSubtitle(undefined, subs) } })), 'separator' as const]
    : []
  return (
    <>
      {subs.length > 0 && <LabelledMenu label="Subtitles" selection="single" triggerLabel={`Subtitles: ${activeSub?.label ?? 'Off'}`} icon={<SubtitlesIcon />}
        items={[{ label: 'Off', checked: !activeSub, onSelect: () => onSubtitle(undefined, subs) }, ...subs.map((s) => ({ label: s.label, checked: s.number === subtitle, onSelect: () => onSubtitle(s.number, subs) }))]} />}
      {audios.length > 1 && <LabelledMenu label="Audio" selection="single" triggerLabel={`Audio: ${activeAudio?.label ?? ''}`} icon={<AudioIcon />}
        items={audios.map((a) => ({ label: a.label, checked: a.language === activeAudio?.language, onSelect: () => onAudio(a.language) }))} />}
      <LabelledMenu label="More" menuLabel="More actions" items={[...video, ...more]} icon={<DotsIcon />} />
    </>
  )
}

/** The dialog behind "File info…": what is on disk, for the person who asks. */
function FileInfoDialog({ file, pending, label, what, onClose }: { file?: VideoFile; pending: boolean; label: string; what: string; onClose: () => void }) {
  const ref = useRef<HTMLDialogElement>(null)
  useEffect(() => { const d = ref.current; if (d && !d.open) d.showModal() }, [])
  const rows = file ? fileRows(file) : []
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

/* ---- the episode list ---- */

/** An episode's saved subtitle choice and the way to change it (saved on moss per item). Asked only while `on`. */
function useEpisodeSubtitle(ep: OwnedEpisode, on: boolean) {
  const toast = useToast()
  const client = useQueryClient()
  const file = mainFile(ep.files)
  const saved = useQuery({ queryKey: ['item-subtitle', ep.id], queryFn: () => loadSubtitle(ep.id), enabled: on, retry: false })
  const savedPick = saved.data && ('off' in saved.data.pick || saved.data.fileId === file?.id) ? saved.data.pick : undefined
  const subtitle = savedPick && ('track' in savedPick ? savedPick.track : 'burn' in savedPick ? savedPick.burn : undefined)
  const selectSubtitle = (n: number | undefined) => {
    const choice = subtitleChoices(file).find((c) => c.number === n)
    const pick: SubtitlePick = n === undefined ? { off: true } : choice?.picture ? { burn: n } : { track: n }
    void client.cancelQueries({ queryKey: ['item-subtitle', ep.id] })
    client.setQueryData(['item-subtitle', ep.id], { pick, fileId: file?.id })
    void saveSubtitle(ep.id, pick, file?.id).catch(() => toast("Couldn't save subtitle choice"))
  }
  return { choices: subtitleChoices(file), subtitle, selectSubtitle }
}

/** The episode's "…" menu on a wide screen: Play from beginning, Mark watched or unwatched, Details and Download. The
    phone's episode sheet lists the same actions, except Details: the sheet shows the details itself. */
export function episodeMenu({ watched, playFromStart, toggleWatched, onDetails, download }: { watched: boolean; playFromStart: () => void; toggleWatched: () => void; onDetails: () => void; /** Left out when the episode has no file. */ download?: () => void }): MenuEntry[] {
  return [
    { label: 'Play from beginning', icon: <RefreshIcon />, onSelect: playFromStart },
    { label: watched ? 'Mark unwatched' : 'Mark watched', icon: <CheckIcon />, onSelect: toggleWatched },
    'separator',
    { label: 'Details…', icon: <InfoIcon />, onSelect: onDetails },
    ...(download ? [{ label: 'Download', icon: <DownloadIcon />, onSelect: download }] : []),
  ]
}

/** The button at the end of a selected row's foot that opens the episode details. */
function DetailsBtn({ label, onClick }: { label: string; onClick: () => void }) {
  return <button type="button" className="td-ibtn td-details quiet" data-material="control" aria-label={`Details for ${label}`} aria-haspopup="dialog" onClick={onClick}><InfoIcon /><span>Details</span></button>
}

/** Entries after a divider, or nothing when there are none. */
const withSeparator = (entries: MenuEntry[]): MenuEntry[] => (entries.length ? ['separator', ...entries] : [])

/** The two searches as menu entries. Manual Search opens a dialog, so it ends in an ellipsis. */
const searchEntries = (automatic: () => void, manual: () => void, searching = false): MenuEntry[] => [
  searching
    ? { key: 'Automatic Search', label: 'Searching…', icon: <SearchIcon />, onSelect: automatic, disabled: true }
    : { key: 'Automatic Search', label: 'Automatic Search', icon: <SearchIcon />, onSelect: automatic },
  { label: 'Manual Search…', icon: <UserIcon />, onSelect: manual },
]

/** An administrator's searches for one episode (Automatic Search and Manual Search), and the Manual Search dialog,
    which the caller renders. An episode moss has no id for (and anyone but an administrator) gets no entries. */
function useEpisodeSearches(series: Series, monitoring: Monitoring) {
  const search = useEpisodeSearch()
  const [manual, setManual] = useState<{ ep: EpisodeListItem; id: string }>()
  /** The episodes whose Automatic Search is running: their entry reads "Searching…" and cannot be chosen again. */
  const [running, setRunning] = useState<ReadonlySet<string>>(new Set())
  const automatic = (id: string, label: string) => {
    if (running.has(id)) return
    setRunning((now) => new Set(now).add(id))
    void search(id, label).finally(() => setRunning((now) => { const next = new Set(now); next.delete(id); return next }))
  }
  const place = (ep: EpisodeListItem) => (ep.season_number === 0 ? `Special ${ep.number}` : `S${ep.season_number} E${ep.number}`)
  const entries = (ep: EpisodeListItem): MenuEntry[] => {
    if (!monitoring.on) return []
    const id = ep.id ?? monitoring.episode(ep.season_number, ep.number)?.id
    if (!id) return []
    return searchEntries(() => automatic(id, place(ep)), () => setManual({ ep, id }), running.has(id))
  }
  /** Opens Manual Search for the episode, or undefined when it cannot (see `entries`). */
  const choose = (ep: EpisodeListItem) => {
    const id = monitoring.on ? ep.id ?? monitoring.episode(ep.season_number, ep.number)?.id : undefined
    return id ? () => setManual({ ep, id }) : undefined
  }
  const dialog = manual && (
    <ReleaseSearch what={`${series.title} · ${place(manual.ep)}${manual.ep.title ? ` · ${manual.ep.title}` : ''}`} queryKey={['episode', manual.id]}
      load={(refresh) => searchEpisodeReleases(manual.id, refresh)} target={episodeTarget(series, { ...manual.ep, id: manual.id })} onClose={() => setManual(undefined)} />
  )
  return { entries, choose, dialog }
}

/** What an administrator sees of an episode's monitoring: whether the row is dimmed (its series, season or episode is
    not monitored). The Monitoring dialog changes the flags. */
type RowMonitor = { unmonitored: boolean }

function EpisodeRow({ ep, progress, eyebrow, selected, onSelect, onFocus, play, onDetails, rememberReturn, monitor, searches = [], acq, justAdded }: {
  ep: OwnedEpisode; progress: Progress | null | undefined; /** The series and the episode's place in it, for the player's loading screen. */ eyebrow: string; selected: boolean; onSelect: (ev: { currentTarget: Element }) => void; play: Play
  onDetails: () => void; onFocus: () => void; rememberReturn: () => void; monitor?: RowMonitor
  /** An administrator's Automatic Search and Manual Search, at the end of the "…" menu. */
  searches?: MenuEntry[]
  /** A grab that replaces the file (an upgrade): the lane on the unselected row, the card on the selected one. */
  acq?: EpisodeActivity | null
  /** Added to the library while the page was open. */
  justAdded?: boolean
}) {
  const download = useDownload()
  const toggleWatched = useWatchedToggle()
  const file = mainFile(ep.files)
  const { subtitle, selectSubtitle } = useEpisodeSubtitle(ep, selected)
  const label = ep.title || `episode ${ep.number}`
  // The player names an episode by its title (its number when it has none), under the series and the place in it.
  const playEp = (from: number) => play(ep.id, from, ep.title || `Episode ${ep.number}`, eyebrow)
  const partial = isPartial(progress)
  const watched = !!progress?.watched
  const durationMs = (ep.runtime_s ?? 0) * 1000
  const from = resumeAt(progress ?? null)
  const thumb = posterSrc(ep.thumb_url, getConfig().apiBase)
  const entries = [
    ...episodeMenu({ watched, playFromStart: () => playEp(0), toggleWatched: () => toggleWatched(ep.id, progress, durationMs, ep.series_id), onDetails, download: download(ep.id, file) }),
    ...withSeparator(searches),
  ]
  return (
    <li id={`episode-${ep.id}`} className={`td-ep${selected ? ' is-sel' : ''}${watched ? ' is-watched' : ''}${monitor?.unmonitored ? ' is-unmonitored' : ''}${acq ? ' has-acq' : ''}`} data-ep={ep.id} data-episode-playable={ep.playable || undefined}>
      <span className="td-n">{ep.number}</span>
      {/* The picture selects the episode like the rest of the row; only the play button in its middle plays. */}
      {/* eslint-disable-next-line jsx-a11y/click-events-have-key-events, jsx-a11y/no-static-element-interactions -- the title button beside it is the keyboard way to select */}
      <div className="td-th" data-material="tile" style={{ background: art(ep.id, thumb) }} onClick={onSelect}>
        {partial && <i className="td-prog"><i style={{ width: `${(progress.position_ms / progress.duration_ms) * 100}%` }} /></i>}
        <button type="button" className="td-disc" data-material="control" aria-label={`Play ${label}`} onClick={(e) => { e.stopPropagation(); playEp(from) }}><PlayIcon /></button>
      </div>
      <div className="td-txt">
        <button type="button" className="td-pick" aria-expanded={selected} onClick={onSelect} onFocus={onFocus} onKeyDown={(event) => {
          if (event.key === ' ' && selected) {
            event.preventDefault()
            onDetails()
            return
          }
          if (event.key !== 'Enter' || !ep.playable) return
          event.preventDefault()
          play(ep.id, from, ep.title || `Episode ${ep.number}`, eyebrow, rememberReturn)
        }}>
          {airDate(ep.air_date) && <span className="td-eyebrow">Aired {airDate(ep.air_date)}</span>}
          <b>{ep.title || `Episode ${ep.number}`}</b>
          {ep.overview && <span className="td-d">{ep.overview}</span>}
        </button>
        <div className="td-more" inert={!selected}>
          <div className="td-more-in">
            <div className="td-acts">
              <PlayBtn label={partial ? 'Continue' : 'Play'} progress={progress} onClick={() => playEp(from)} />
              <span className="td-grp">
                <IconBtn label="Play from beginning" onClick={() => playEp(0)}><RefreshIcon /></IconBtn>
                <IconBtn label={watched ? 'Mark unwatched' : 'Mark watched'} pressed={watched} onClick={() => toggleWatched(ep.id, progress, durationMs, ep.series_id)}><CheckIcon /></IconBtn>
                <DetailsBtn label={label} onClick={onDetails} />
              </span>
              <span className="td-end"><SubtitleMenu choices={subtitleChoices(file)} current={subtitle} onPick={selectSubtitle} /></span>
            </div>
            {acq ? <div className="td-foot acq-foot"><AcquisitionCard a={acq} header={activityLabel(acq)} /></div> : <div className="td-foot"><p className="td-specs">{specLine(file) || ' '}{needsTranscode(file) && <span className="td-transcode" title="This browser cannot play the file as it is, so kownip converts it while you watch. It starts a little slower and uses the server's CPU."> · Transcodes to play</span>}</p></div>}
          </div>
        </div>
      </div>
      {acq && !selected
        ? <span className="td-m acq-m"><StatusLane a={acq} /></span>
        : <span className="td-m">{minutes(ep.runtime_s)}{partial ? <em>{left(progress)}</em> : justAdded && <em className="acq-added">Added just now</em>}</span>}
      <Menu label={`Actions for ${label}`} items={entries} triggerClassName="td-kebab quiet" triggerMaterial="control" triggerLabel={`Actions for ${label}`}><DotsIcon /></Menu>
    </li>
  )
}

/** The line under an episode's title in the details: the air date and length, then "Not downloaded" for a guide
    episode that has aired, or "Airs <date>" for one that has not. */
function episodeMeta(ep: EpisodeListItem, owned: boolean): string {
  const aired = airDate(ep.air_date)
  const parts = ep.availability === 'unaired'
    ? [aired ? `Airs ${aired}` : 'Not aired yet', minutes(ep.runtime_s)]
    : [aired, minutes(ep.runtime_s), owned ? '' : 'Not downloaded']
  return parts.filter(Boolean).join(' · ')
}

/** An episode the server does not hold, from the provider's guide: greyed, with nothing to play, but selectable like
    the others so its description and status can be read. */
function MissingRow({ ep, selected, onSelect, onFocus, onDetails, monitor, searches = [], acq, admin = false, actions, onChoose }: {
  ep: EpisodeListItem; selected: boolean; onSelect: () => void; onFocus: () => void; onDetails: () => void; monitor?: RowMonitor; searches?: MenuEntry[]
  /** What moss does to fetch the episode: a lane on the row, and the progress, the actions and the card when selected. */
  acq?: EpisodeActivity | null; admin?: boolean; actions?: AcquisitionActions; onChoose?: () => void
}) {
  const label = ep.title || `episode ${ep.number}`
  const aired = airDate(ep.air_date)
  const status = ep.availability === 'unaired' ? (aired ? `Airs ${aired}` : 'Not aired yet') : 'Not downloaded'
  const key = `${ep.season_number}-${ep.number}`
  return (
    <li id={`episode-${key}`} className={`td-ep is-missing${selected ? ' is-sel' : ''}${monitor?.unmonitored ? ' is-unmonitored' : ''}${acq ? ' has-acq' : ''}`} data-ep={key}>
      <span className="td-n">{ep.number}</span>
      {/* eslint-disable-next-line jsx-a11y/click-events-have-key-events, jsx-a11y/no-static-element-interactions -- the title button beside it is the keyboard way to select */}
      <div className="td-th" data-material="tile" style={{ background: art(`${ep.season_number}-${ep.number}`, posterSrc(ep.thumb_url, getConfig().apiBase)) }} onClick={onSelect} />
      <div className="td-txt">
        <button type="button" className="td-pick" aria-expanded={selected} onClick={onSelect} onFocus={onFocus} onKeyDown={(event) => { if (event.key === ' ' && selected) { event.preventDefault(); onDetails() } }}>
          {aired && <span className="td-eyebrow">{ep.availability === 'unaired' ? 'Airs' : 'Aired'} {aired}</span>}
          <b>{ep.title || `Episode ${ep.number}`}</b>
          {ep.overview && <span className="td-d">{ep.overview}</span>}
        </button>
        <div className="td-more" inert={!selected}>
          <div className="td-more-in">
            {acq && actions
              ? <RowAcquisition a={acq} admin={admin} actions={actions} onChoose={onChoose} details={<DetailsBtn label={label} onClick={onDetails} />} />
              : <div className="td-acts"><DetailsBtn label={label} onClick={onDetails} /></div>}
          </div>
        </div>
      </div>
      {acq && !selected
        ? <span className="td-m acq-m"><StatusLane a={acq} /></span>
        : <span className="td-m">{acq ? minutes(ep.runtime_s) : status}</span>}
      {searches.length > 0
        ? <Menu label={`Actions for ${label}`} items={searches} triggerClassName="td-kebab quiet" triggerMaterial="control" triggerLabel={`Actions for ${label}`}><DotsIcon /></Menu>
        : <span aria-hidden="true" />}
    </li>
  )
}

/** Scrolls an episode row into view. In the title sheet only the sheet's body moves: the page under the sheet keeps its
    place (scrollIntoView would also scroll the window). */
function revealRow(row: HTMLElement) {
  const box = row.closest<HTMLElement>('.drawer-body')
  if (!box) { row.scrollIntoView?.({ block: 'nearest', inline: 'nearest', behavior: 'smooth' }); return }
  const r = row.getBoundingClientRect()
  const b = box.getBoundingClientRect()
  const by = r.top < b.top ? r.top - b.top : r.bottom > b.bottom ? r.bottom - b.bottom : 0
  if (by) box.scrollBy?.({ top: by, behavior: 'smooth' })
}

/* ---- the phone's episode list: compact rows, and a bottom sheet for the one tapped ---- */

/** "S1 · E4", or "Special 2" for season 0. */
const episodePlace = (s: Season, n: number) => (s.number === 0 ? `Special ${n}` : `S${s.number} · E${n}`)

/** What one swipe setting does to an episode, or nothing when it cannot apply (Play on an episode that is not there,
    Automatic Search for anyone but an administrator). */
function episodeSwipe(action: SwipeAction, ep: EpisodeListItem, progress: Progress | null | undefined, act: { start: (at: number) => void; toggleWatched: () => void; search?: () => void }): SwipeChoice | undefined {
  const owned = isOwned(ep)
  switch (action) {
    case 'play': return owned ? { label: isPartial(progress) ? 'Resume' : 'Play', icon: <PlayIcon />, filled: true, tone: 'accent', run: () => act.start(resumeAt(progress ?? null)) } : undefined
    case 'restart': return owned ? { label: 'From start', icon: <RefreshIcon />, tone: 'accent', run: () => act.start(0) } : undefined
    case 'watched': return owned ? { label: progress?.watched ? 'Unwatched' : 'Watched', icon: <CheckIcon />, tone: 'positive', run: act.toggleWatched } : undefined
    case 'search': return act.search && { label: 'Search', icon: <SearchIcon />, tone: 'warning', run: act.search }
    case 'none': return undefined
  }
}

const SWIPE_KEYS: Record<SwipeSlot, keyof SwipeChoices> = { 'left-short': 'leftShort', 'left-long': 'leftLong', 'right-short': 'rightShort', 'right-long': 'rightLong' }

/** One line per episode at phone width: the still on the left (badge, progress, watched mark), then the title, the air
    date and two lines of the overview. The whole row opens the episode's sheet; a swipe runs the actions set in
    Preferences (SwipeRow). */
export function PhoneEpisodeRow({ ep, progress, onOpen, monitor, swipes = {}, acq, justAdded }: {
  ep: EpisodeListItem; progress?: Progress | null; onOpen: () => void; monitor?: RowMonitor; swipes?: SwipeChoices
  /** What moss does to fetch (or upgrade) the episode: a status line with a bar, and a ring on the still while it downloads. */
  acq?: EpisodeActivity | null; justAdded?: boolean
}) {
  const owned = isOwned(ep)
  const partial = owned && isPartial(progress)
  const watched = owned && !!progress?.watched
  const aired = airDate(ep.air_date)
  const status = ep.availability === 'unaired' ? (aired ? `Airs ${aired}` : 'Not aired yet') : 'Not downloaded'
  const key = owned ? ep.id : `${ep.season_number}-${ep.number}`
  const still = art(key, posterSrc(ep.thumb_url, getConfig().apiBase))
  return (
    <SwipeRow className={`td-pep${owned ? '' : ' is-missing'}${watched ? ' is-watched' : ''}${monitor?.unmonitored ? ' is-unmonitored' : ''}`} data-ep={key} choices={swipes}>
      <button type="button" className="td-pep-btn" aria-haspopup="dialog" onClick={onOpen}>
        <span className="td-pep-th" data-material="tile" style={{ background: still, '--pep-still': still } as CSSProperties}>
          <span className="td-pep-badge">E{ep.number}</span>
          {watched && <span className="td-pep-done" role="img" aria-label="Watched"><CheckIcon /></span>}
          {partial && <i className="td-prog"><i style={{ width: `${(progress.position_ms / progress.duration_ms) * 100}%` }} /></i>}
          {acq && !owned && showsStillRing(acq) && <StillRing a={acq} />}
        </span>
        <span className="td-pep-txt">
          <b>{ep.title || `Episode ${ep.number}`}</b>
          {acq ? <PhoneStatus a={acq} />
            : (owned ? aired : status) && <span className="td-pep-date">{owned ? aired : status}{justAdded && owned && <span className="acq-added"> · Added just now</span>}</span>}
          {ep.overview && <span className="td-pep-d">{ep.overview}</span>}
        </span>
      </button>
    </SwipeRow>
  )
}

/** The bottom sheet for one episode, tall (just under the top inset): the phone's episode details. Each fact appears
    once: the still at the top, running to the sheet's edge and fading out, with the season and episode, the title,
    "date · length" and the only progress bar over its foot, then Play or "Resume · time left"
    (the only time left) with Play from beginning beside it when part watched, round actions (Watched, Subtitles, More:
    the rest of the wide screen's "…" menu), the overview (four lines, a tap opens the rest), then the credits, the file
    and the links. Playing closes the sheet first, so the player is not under it. */
export function EpisodeSheet({ ep, season, links, progress, eyebrow, play, onClose, rememberReturn, searches = [], acq, admin = false, actions, onChoose }: {
  ep: EpisodeListItem; season: Season; links: (episode?: Episode) => Link[]; progress?: Progress | null; eyebrow: string; play: Play; onClose: () => void; rememberReturn?: () => void
  /** An administrator's Automatic Search and Manual Search: in More, or as round actions for an episode not held. */
  searches?: MenuEntry[]
  /** What moss does to fetch the episode, while it is not held: the progress, the actions and the card. */
  acq?: EpisodeActivity | null; admin?: boolean; actions?: AcquisitionActions; onChoose?: () => void
}) {
  const owned = isOwned(ep)
  const title = ep.title || `Episode ${ep.number}`
  const key = owned ? ep.id : `${ep.season_number}-${ep.number}`
  const [open, setOpen] = useState(false)
  const full = useEpisode(ep.id)
  const overview = ep.overview && (
    <button type="button" className="td-sheet-d" data-open={open || undefined} aria-expanded={open} onClick={() => setOpen(!open)}><span>{ep.overview}</span></button>
  )
  return (
    <Drawer variant="bottom" head="float" title={episodePlace(season, ep.number)} onClose={onClose} className="td-sheet">
      <div className="td-sheet-hero" data-drawer-grab>
        <div className="td-sheet-still" aria-hidden="true" style={{ background: art(key, posterSrc(ep.still_url ?? ep.thumb_url, getConfig().apiBase)) }} />
        <div className="td-sheet-copy">
          <p className="td-sheet-place" aria-hidden="true">{episodePlace(season, ep.number)}</p>
          <h3 className="td-sheet-title">{title}</h3>
          <p className="td-sheet-meta">{episodeMeta(ep, owned)}</p>
        </div>
      </div>
      {owned
        ? <SheetActions ep={ep} progress={progress} title={title} eyebrow={eyebrow} play={play} onClose={onClose} rememberReturn={rememberReturn} overview={overview} searches={searches} />
        : acq && actions
        ? <>
            <SheetAcquisition a={acq} admin={admin} actions={actions} onChoose={onChoose} searches={searches} />
            {overview}
          </>
        : <>
            {searches.length > 0 && (
              <ActionRow label="Episode actions">
                {searches.flatMap((entry) => (typeof entry === 'object' && 'onSelect' in entry
                  ? [<LabelledAction key={entry.key ?? entry.label} label={entry.disabled ? entry.label : entry.label.replace(/ Search…?$/, '')} name={entry.label.replace('…', '')} icon={entry.icon} busy={entry.disabled} onClick={entry.onSelect} />]
                  : []))}
              </ActionRow>
            )}
            {overview}
          </>}
      <EpisodeFacts episode={full.data} pending={!!ep.id && full.isPending} file={owned ? mainFile(ep.files) : undefined} links={links(full.data)} />
    </Drawer>
  )
}

function SheetActions({ ep, progress, title, eyebrow, play, onClose, rememberReturn, overview, searches }: {
  ep: OwnedEpisode; progress?: Progress | null; title: string; eyebrow: string; play: Play; onClose: () => void; rememberReturn?: () => void; overview: ReactNode; searches: MenuEntry[]
}) {
  const download = useDownload()
  const toggleWatched = useWatchedToggle()
  const { choices, subtitle, selectSubtitle } = useEpisodeSubtitle(ep, true)
  const partial = isPartial(progress)
  const watched = !!progress?.watched
  const start = (at: number) => { onClose(); play(ep.id, at, title, eyebrow, rememberReturn) }
  const entries = episodeMenu({
    watched,
    playFromStart: () => start(0),
    toggleWatched: () => toggleWatched(ep.id, progress, (ep.runtime_s ?? 0) * 1000, ep.series_id),
    onDetails: () => {},
    download: download(ep.id, mainFile(ep.files)),
  }).flatMap((entry) => (entry !== 'separator' && 'onSelect' in entry && entry.label !== 'Details…' ? [entry] : []))
  // Play from beginning sits beside Play (part watched only); Watched and Subtitles are round actions; the rest of the
  // menu is behind More.
  const [fromStart, markWatched, ...more] = entries
  const active = choices.find((c) => c.number === subtitle)
  return (
    <>
      <PlayRow>
        <button type="button" className="btn primary td-sheet-play" data-autofocus onClick={() => start(resumeAt(progress ?? null))}>
          <PlayIcon />{partial ? <><span className="td-play-label">Resume</span>{' '}<PlayLeft share={share(progress)} left={left(progress)} /></> : 'Play'}
        </button>
        {partial && <PlaySide label={fromStart!.label} icon={<RefreshIcon />} onClick={fromStart!.onSelect} />}
      </PlayRow>
      <ActionRow label="Episode actions">
        <LabelledAction label={watched ? 'Unwatched' : 'Watched'} name={markWatched!.label} icon={<CheckIcon />} pressed={watched} onClick={markWatched!.onSelect} />
        <LabelledMenu label="Subtitles" selection="single" items={subtitleItems(choices, subtitle, selectSubtitle)} triggerLabel={`Subtitles: ${active?.label ?? 'Off'}`} icon={<SubtitlesIcon />} />
        <LabelledMenu label="More" menuLabel="More for this episode" items={[...(partial ? [] : [fromStart!]), ...more, ...withSeparator(searches)]} icon={<DotsIcon />} />
      </ActionRow>
      {overview}
    </>
  )
}

/** A link out of kownip, for the details' foot. */
type Link = { label: string; href: string }
/** An episode's key in the list: its id, or "season-number" for one the server does not hold. */
const episodeKey = (e: EpisodeListItem) => (isOwned(e) ? e.id : `${e.season_number}-${e.number}`)
/** The episode on IMDb (its own id) and on TMDB (the series id and the episode's place). */
function episodeLinks(series: Series, ep: EpisodeListItem, full?: Episode): Link[] {
  const imdb = full?.external_ids?.imdb
  const tmdb = series.external_ids?.tmdb
  return [
    ...(imdb ? [{ label: 'IMDb', href: `https://www.imdb.com/title/${encodeURIComponent(imdb)}/` }] : []),
    ...(tmdb ? [{ label: 'TMDB', href: `https://www.themoviedb.org/tv/${encodeURIComponent(tmdb)}/season/${ep.season_number}/episode/${ep.number}` }] : []),
  ]
}

/** The episode details at a wide width: a modal in the middle of the window. The still runs edge to edge at the top
    and fades out; the title, "date · length", Play and Watched sit on it. Under it: the full overview, then the
    credits, the file and the links. Previous and Next in its header step through the season and
    select that row in the list. Playing closes the panel first, so the player is not under it. */
function EpisodeDetails({ items, current, onStep, series, season, progress, play, onClose, rememberReturn }: {
  items: EpisodeListItem[]; current: string; onStep: (key: string) => void; series: Series; season: Season
  progress: Map<string, Progress>; play: Play; onClose: () => void; rememberReturn: (id: string) => void
}) {
  const index = items.findIndex((e) => episodeKey(e) === current)
  const ep = items[index]!
  const owned = isOwned(ep)
  const full = useEpisode(ep.id)
  const p = owned ? progress.get(ep.id) : undefined
  const partial = isPartial(p)
  const watched = !!p?.watched
  const toggleWatched = useWatchedToggle()
  const title = ep.title || `Episode ${ep.number}`
  const before = items[index - 1]
  const after = items[index + 1]
  const start = () => { if (!owned) return; onClose(); play(ep.id, resumeAt(p ?? null), title, episodeEyebrow(series.title, season, ep), () => rememberReturn(ep.id)) }
  const actions = (
    <>
      <button type="button" className="icon-btn td-step td-step-back" aria-label="Previous episode" disabled={!before} onClick={() => before && onStep(episodeKey(before))}><ChevronIcon /></button>
      <button type="button" className="icon-btn td-step" aria-label="Next episode" disabled={!after} onClick={() => after && onStep(episodeKey(after))}><ChevronIcon /></button>
    </>
  )
  return (
    <Drawer variant="modal" title={episodePlace(season, ep.number)} onClose={onClose} actions={actions} className="td-details-panel">
      <div className="td-hero">
        <div className="td-hero-img" data-material="tile" style={{ background: art(episodeKey(ep), posterSrc(ep.still_url ?? ep.thumb_url, getConfig().apiBase)) }} />
        <div className="td-hero-txt">
          <h3 className="td-hero-title">{title}</h3>
          <p className="td-hero-meta">{episodeMeta(ep, owned)}</p>
          {owned && (
            <div className="td-hero-acts">
              {ep.playable && <PlayBtn label={partial ? 'Continue' : 'Play'} progress={p} onClick={start} />}
              <button type="button" className="btn td-hero-watched" data-material="control" aria-pressed={watched} onClick={() => toggleWatched(ep.id, p, (ep.runtime_s ?? 0) * 1000, ep.series_id)}>
                <CheckIcon />{watched ? 'Watched' : 'Mark watched'}
              </button>
            </div>
          )}
        </div>
      </div>
      {ep.overview && <p className="td-details-d">{ep.overview}</p>}
      <EpisodeFacts episode={full.data} pending={!!ep.id && full.isPending} file={owned ? mainFile(ep.files) : undefined} links={episodeLinks(series, ep, full.data)} />
    </Drawer>
  )
}

/** Season chips directly above a scrolling episode list. The list opens with the episode to watch near the top
    and fades before its top and bottom edges. */
function SeasonList({ series, progress, progressPending, play, onCurrent, focus, reveal, fillViewport, overview }: {
  series: Series; progress: Map<string, Progress>; progressPending: boolean; play: Play
  onCurrent: (ep: OwnedEpisode, season: Season) => void; focus?: Episode
  /** Scroll the page down to the episode once the list is ready (arriving from Continue watching or an episode link). */
  reveal?: boolean
  fillViewport: boolean
  /** The Download overview strip under the chips: shown or not, and the switch (its × turns it off). */
  overview?: { shown: boolean; setShown: (on: boolean) => void }
}) {
  const guide = useQuery({ queryKey: ['series-episodes', series.id], retry: false, queryFn: () => loadSeriesEpisodes(series.id) })
  const { state: auth } = useAuth()
  const admin = auth.status === 'signedIn' && auth.user.is_admin
  const acquisition = useTitleAcquisition(series.id)
  const justAdded = useImportRefresh(series.id, acquisition.data)
  const acqActions = useAcquisitionActions(series.id)
  const acqItems = acquisition.data?.items ?? []
  /** What moss does to fetch (or upgrade) an episode, or null. */
  const activityOf = (e: EpisodeListItem) => episodeActivity(acqItems, e.season_number, e.number, isOwned(e))
  /** A season's chip count: held, all aired ones, and on the way. Undefined until the guide arrives. */
  const countOf = (n: number): SeasonCount | undefined => {
    if (!guide.data) return undefined
    const eps = guide.data.items.filter((e) => e.season_number === n && e.availability !== 'unaired')
    return { owned: eps.filter(isOwned).length, total: eps.length, coming: eps.filter((e) => !isOwned(e) && activityOf(e)).length }
  }
  const monitoring = useSeriesMonitoring(series.id)
  const searches = useEpisodeSearches(series, monitoring)
  const swipeSettings = useSwipes()
  const toggleWatched = useWatchedToggle()
  /** An administrator's dimming for a row; nothing for anyone else. */
  const monitorOf = (e: EpisodeListItem): RowMonitor | undefined =>
    monitoring.on ? { unmonitored: !monitoring.wanted(e.season_number, e.number) } : undefined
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
  const selectedId = picked && picked.season === season?.number ? picked.id : (numberOf(focus?.season_id) === season?.number ? focus?.id : undefined) ?? current?.id
  /** The key of the episode whose details are open: its id, or "season-number" for one the server does not hold. */
  const [details, setDetails] = useState<string>()
  const phone = usePhoneLayout()
  const [sheet, setSheet] = useState<EpisodeListItem>()
  const scroller = useRef<HTMLUListElement>(null)
  const stopFollowing = useRef<() => void>(() => {})
  const placed = useRef<number | undefined>(undefined)
  const revealed = useRef(false)
  // Switching season empties the list until the new episodes arrive; holding its last height keeps the page from
  // getting shorter, which would pull the scroll position up.
  const [held, setHeld] = useState(0)

  useEffect(() => () => stopFollowing.current(), [])

  /** A phone row's swipes, from the settings: Play and Play from beginning play as the episode's sheet does. */
  const swipesOf = (e: EpisodeListItem): SwipeChoices => {
    const p = isOwned(e) ? progress.get(e.id) : undefined
    const auto = searches.entries(e)[0]
    const act = {
      start: (at: number) => {
        if (!isOwned(e) || !season) return
        play(e.id, at, e.title || `Episode ${e.number}`, episodeEyebrow(series.title, season, e), () => { returningEpisode = { seriesId: series.id, season: season.number, episodeId: e.id } })
      },
      toggleWatched: () => { if (isOwned(e)) toggleWatched(e.id, p, (e.runtime_s ?? 0) * 1000, e.series_id) },
      search: auto && auto !== 'separator' && 'onSelect' in auto ? auto.onSelect : undefined,
    }
    const out: SwipeChoices = {}
    for (const slot of Object.keys(SWIPE_KEYS) as SwipeSlot[]) out[SWIPE_KEYS[slot]] = episodeSwipe(swipeSettings[slot], e, p, act)
    return out
  }

  // Reveal a restored episode after returning from playback.
  const keepFocusedVisible = () => {
    const list = scroller.current
    const active = document.activeElement
    const row = active instanceof Element ? active.closest<HTMLElement>('.td-ep') : null
    if (!list || !row || !list.contains(row)) return
    revealRow(row)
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
      requestAnimationFrame(() => revealRow(row))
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
  // The sheet follows the list: an episode that arrives while its sheet is open turns into the owned one.
  const sheetEp = sheet && ((guide.data?.items ?? []).find((e) => e.season_number === sheet.season_number && e.number === sheet.number) ?? sheet)
  return (
    <section className="td-list" aria-label="Episodes">
      <div className="td-lhead">
        <div className="td-chips" role="group" aria-label="Season">
          {seasons.map((s) => {
            const count = countOf(s.number)
            return (
              <button key={s.number} type="button" className={`td-chip quiet${count ? ' acq-chip' : ''}`} data-material="control" aria-pressed={s.number === season.number}
                aria-label={count ? `${seasonName(s)}, ${count.owned} of ${count.total}` : undefined}
                onClick={() => { if (s.number !== season.number) { setHeld(scroller.current?.offsetHeight ?? 0); setSeasonDirection(s.number < season.number ? -1 : 1); setChosen(s.number) } }}>
                {seasonName(s)}{count && <ChipCount count={count} />}
              </button>
            )
          })}
        </div>
        <span className="td-count">{items.length} {items.length === 1 ? 'episode' : 'episodes'}</span>
      </div>
      {overview?.shown && countOf(season.number) && (
        <OverviewStrip name={seasonName(season)} count={countOf(season.number)!} compact={phone} onClose={() => overview.setShown(false)}
          segments={items.map((e) => {
            const { state, progress: share } = segmentState(isOwned(e), isOwned(e) ? null : activityOf(e))
            return { key: episodeKey(e), label: segmentLabel(e.number, e.title ?? '', state, share), state, progress: share }
          })} />
      )}
      {guide.isError && <p className="tp-error" role="alert">The episodes could not be loaded.</p>}
      <ul key={season.number} ref={scroller} className="td-scroll" data-season-transition={settled && seasonDirection ? (seasonDirection > 0 ? 'forward' : 'backward') : undefined} style={settled || fillViewport ? undefined : { minHeight: held }}>
        {phone ? items.map((e) => <PhoneEpisodeRow key={isOwned(e) ? e.id : `${e.season_number}-${e.number}`} ep={e} progress={isOwned(e) ? progress.get(e.id) : undefined} onOpen={() => setSheet(e)} monitor={monitorOf(e)} swipes={swipesOf(e)}
          acq={activityOf(e)} justAdded={justAdded(e.season_number, e.number)} />)
        : items.map((e) => !isOwned(e) ? <MissingRow key={episodeKey(e)} ep={e} monitor={monitorOf(e)} searches={searches.entries(e)} acq={activityOf(e)} admin={admin} actions={acqActions} onChoose={searches.choose(e)} selected={episodeKey(e) === selectedId} onSelect={() => select(episodeKey(e))} onFocus={() => { stopFollowing.current(); setPicked({ season: season.number, id: episodeKey(e) }); if (isKeyboardInput()) followFocused() }} onDetails={() => setDetails(episodeKey(e))} /> : (
          <EpisodeRow key={e.id} ep={e} monitor={monitorOf(e)} searches={searches.entries(e)} acq={activityOf(e)} justAdded={justAdded(e.season_number, e.number)} progress={progress.get(e.id)} eyebrow={episodeEyebrow(series.title, season, e)} selected={e.id === selectedId} play={play}
            onSelect={() => select(e.id)} onFocus={() => { stopFollowing.current(); setPicked({ season: season.number, id: e.id }); if (isKeyboardInput()) followFocused() }} onDetails={() => setDetails(e.id)} rememberReturn={() => { returningEpisode = { seriesId: series.id, season: season.number, episodeId: e.id } }} />
        ))}
      </ul>
      {phone && sheetEp && <EpisodeSheet ep={sheetEp} season={season} searches={searches.entries(sheetEp)} links={(full) => episodeLinks(series, sheetEp, full)} progress={isOwned(sheetEp) ? progress.get(sheetEp.id) : undefined} eyebrow={episodeEyebrow(series.title, season, sheetEp)} play={play} onClose={() => setSheet(undefined)}
        acq={activityOf(sheetEp)} admin={admin} actions={acqActions} onChoose={searches.choose(sheetEp)}
        rememberReturn={isOwned(sheetEp) ? () => { returningEpisode = { seriesId: series.id, season: season.number, episodeId: sheetEp.id } } : undefined} />}
      {!phone && details && items.some((e) => episodeKey(e) === details) && <EpisodeDetails items={items} current={details} onStep={(key) => { setDetails(key); select(key) }} series={series} season={season} progress={progress} play={play}
        onClose={() => setDetails(undefined)} rememberReturn={(id) => { returningEpisode = { seriesId: series.id, season: season.number, episodeId: id } }} />}
      {searches.dialog}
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
  const start = useRoomPlay()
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

function CompactTitleHeader({ children, action, trailing }: { children: ReactNode; action?: ReactNode; trailing?: ReactNode }) {
  const navigate = useNavigate()
  return (
    <header className="td-hero-summary">
      <div className="td-hero-summary-heading">
        <button type="button" className="td-back td-back-icon quiet" data-material="control" aria-label="Back" onClick={() => closeTitle(navigate)}><BackIcon /></button>
        <div className="td-hero-summary-copy">{children}</div>
      </div>
      {action}
      {trailing}
    </header>
  )
}

/** The library's name, linking to its page when known and the title is real; plain text otherwise. */
function LibraryLink({ info, library, fallback }: { info: Movie | Series; library?: string; fallback?: string }) {
  if (library && !isDemo(info.id)) return <Link className="td-crumb-link" to={`/library/${encodeURIComponent(info.library_id)}`}>{library}</Link>
  return <>{library ?? fallback}</>
}

function TitleHero({ info, kind, library, picture, collapsed, onToggle, onSearchMonitored, wanted, openAction, children }: {
  info: Movie | Series; kind: 'movie' | 'series'; library?: string; picture?: string
  collapsed: boolean; onToggle: (animate: boolean) => void; children: (toggle: ReactNode) => ReactNode
  /** Search Monitored (Search Movie) for the compact header's title actions, and the count its confirm shows. */
  onSearchMonitored: () => void; wanted?: number
  /** The title actions that open a dialog (TitleActions `open`). */
  openAction: TitleActionHandlers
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
    <CompactTitleHeader action={toggle} trailing={<TitleActions kind={kind} mode="compact" onSearchMonitored={onSearchMonitored} wanted={wanted} open={openAction} />}>
      <h1>{info.title}</h1>
      <p className="td-facts">{library ? <span><LibraryLink info={info} library={library} /></span> : null}{info.year ? <span>{info.year}</span> : null}<span>{seasons}</span></p>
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
        <span className="td-crumb"><LibraryLink info={info} library={library} fallback={kind === 'series' ? 'Series' : 'Movies'} /> › {info.title}</span>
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

/** The phone's title header, in place of the hero (as the Plex phone app): the backdrop across the top, blending into
    the ground, with the clear art (or the title) centred near its foot; then, centred, the facts, the genres and the
    actions; then the overview cut to three lines (a tap opens the rest). The backdrop lags and dims as the page scrolls,
    as Home's hero does (useBackdropScroll). There is no poster. */
export function PhoneTitleHeader({ info, kind, children }: { info: Movie | Series; kind: 'movie' | 'series'; children: ReactNode }) {
  const backdrop = posterSrc(info.backdrop_url ?? info.poster_url, getConfig().apiBase)
  const logo = posterSrc(info.logo_url, getConfig().apiBase)
  const rating = info.ratings[0]?.value
  const [open, setOpen] = useState(false)
  const [logoFailed, setLogoFailed] = useState(false)
  const top = useRef<HTMLDivElement>(null)
  const inSheet = useInTitleSheet()
  useBackdropScroll(top, true)
  const peekPoster = titlePeek(info.id)?.poster
  const backdropReady = useDecoded(peekPoster ? backdrop : undefined)
  const [peekDone, setPeekDone] = useState(false)
  const seasonCount = kind === 'series' ? (info as Series).seasons.length : 0
  const facts = [
    info.year ? String(info.year) : undefined,
    info.content_rating || undefined,
    kind === 'series' ? `${seasonCount} ${seasonCount === 1 ? 'season' : 'seasons'}` : minutes((info as Movie).runtime_s) || undefined,
    rating !== undefined && rating <= 10 ? `★ ${rating.toFixed(1)}` : undefined,
  ].filter(Boolean)
  return (
    <header className="td-ph" aria-label={info.title}>
      {/* In the sheet: the colour wash, the same backdrop heavily blurred and dimmed, fixed to the sheet behind the
          content. The sharp picture fades into it. */}
      {inSheet && <div className="td-wash" aria-hidden="true"><div className="td-wash-img" style={{ background: art(info.id, backdrop) }} /></div>}
      {/* A card opened on a phone grows into this picture (the shared name, title/transition.ts). */}
      <div ref={top} className="td-ph-top" style={{ viewTransitionName: arrivedByCard() ? TITLE_ART : undefined }}>
        {/* The frame stays put and carries the sheet's bottom fade; the picture inside it moves with the scroll. */}
        <div className="td-ph-art" aria-hidden="true">
          <div className="td-ph-back" style={{ background: art(info.id, backdrop) }} />
          {/* The skeleton's soft card poster stays on top until the backdrop has loaded, then fades into it. */}
          {peekPoster && !peekDone && <PeekPoster src={peekPoster} gone={backdropReady} onGone={() => setPeekDone(true)} />}
        </div>
        <div className="td-ph-shade" aria-hidden="true" />
        <h1 className="td-ph-title">{logo && !logoFailed ? <img src={logo} alt={info.title} onError={() => setLogoFailed(true)} /> : info.title}</h1>
      </div>
      <div className="td-ph-body">
        {facts.length > 0 && <p className="td-ph-facts">{facts.join(' · ')}</p>}
        {info.genres.length > 0 && <p className="td-ph-genres">{info.genres.join(', ')}</p>}
        <div className="td-ph-acts">{children}</div>
        {info.overview && (
          <button type="button" className="td-ph-lede" data-open={open || undefined} aria-expanded={open} onClick={() => setOpen(!open)}>
            <span>{info.overview}</span>
          </button>
        )}
      </div>
    </header>
  )
}

/** True once picture `src` is loaded and decoded (or failed: nothing better will come); false without `src`. */
function useDecoded(src: string | undefined) {
  const [done, setDone] = useState<string>()
  useEffect(() => {
    if (!src) return
    let live = true
    const img = new Image()
    img.src = src
    void img.decode().catch(() => undefined).then(() => { if (live) setDone(src) })
    return () => { live = false }
  }, [src])
  return !!src && done === src
}

/** The opening card's poster, soft and dimmed, in the phone header's picture area while the real backdrop is not
    there yet. With `gone` it fades out, then calls `onGone`. */
function PeekPoster({ src, gone = false, onGone }: { src: string; gone?: boolean; onGone?: () => void }) {
  return (
    <div className="td-ph-peek" data-gone={gone || undefined} onTransitionEnd={(e) => { if (gone && e.target === e.currentTarget) onGone?.() }}>
      <div className="td-ph-back" style={{ backgroundImage: `url("${src}")` }} />
    </div>
  )
}

/** PhoneTitleHeader's shape while the title loads, from the same classes, so the picture, the title, the facts, the
    Play row, the icon row and the overview fill in where they stand. A title opened from a card (`titlePeek`) shows
    what the card showed: its poster, soft, in the picture area, and its name and year. Bars stand for the rest. */
function PhoneTitleSkeleton({ id }: { id: string }) {
  const seen = titlePeek(id)
  return (
    <header className="td-ph" aria-label={seen ? `Loading ${seen.title}` : 'Loading title'}>
      <div className="td-ph-top" style={{ viewTransitionName: arrivedByCard() ? TITLE_ART : undefined }}>
        <div className="td-ph-art" aria-hidden="true">{seen?.poster && <PeekPoster src={seen.poster} />}</div>
        <div className="td-ph-shade" aria-hidden="true" />
        <div className="td-ph-title">{seen ? seen.title : <SkeletonBar width="min(220px, 55vw)" className="td-sk-ph-title" />}</div>
      </div>
      <div className="td-ph-body" aria-hidden="true">
        <p className="td-ph-facts">{seen?.year ? <>{seen.year} · <SkeletonBar width={100} /></> : <SkeletonBar width={150} />}</p>
        <p className="td-ph-genres"><SkeletonBar width={110} className="td-sk-ph-small" /></p>
        <div className="td-ph-acts">
          <div className="la-play"><SkeletonBar className="td-sk-ph-play" /></div>
          <div className="la-row">
            {[0, 1, 2].map((i) => (
              <span key={i} className="la-act"><SkeletonBar className="td-sk-ph-disc" /><SkeletonBar width={44} className="td-sk-ph-small" /></span>
            ))}
          </div>
        </div>
        <div className="td-sk-ph-lede"><SkeletonBar width="100%" /><SkeletonBar width="100%" /><SkeletonBar width="70%" /></div>
      </div>
    </header>
  )
}

/** The page while its title is still loading: the real page's top bar and hero frame with bars where the words will be,
    so opening a title fills in rather than flashing a different page first. */
export function TitleLoading({ id = '', collapsed }: { id?: string; collapsed: boolean }) {
  const navigate = useNavigate()
  const phone = usePhoneLayout()
  const inSheet = useInTitleSheet()
  const peekPoster = titlePeek(id)?.poster
  if (phone) return (
    <ChromeProvider value={tokensChrome}>
      <div className={`hm td td--phone${inSheet ? ' td--sheet' : ''}`} data-skin="tokens" aria-busy="true">
        {!inSheet && <TopBar onBack={() => closeTitle(navigate)} />}
        {/* In the sheet: the wash layer the loaded page puts its blurred backdrop in, here the card's poster (or the
            plain ground). */}
        {inSheet && <div className="td-wash" aria-hidden="true"><div className="td-wash-img" style={{ background: peekPoster ? `url("${peekPoster}")` : 'var(--ground)' }} /></div>}
        <main><PhoneTitleSkeleton id={id} /></main>
      </div>
    </ChromeProvider>
  )
  return (
    <ChromeProvider value={tokensChrome}>
      <div className="hm td" data-skin="tokens" data-hero-collapsed={collapsed || undefined} aria-busy="true">
        <TopBar onBack={() => closeTitle(navigate)} />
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
  const phone = usePhoneLayout()
  const [collapsedState, setHeroCollapsed] = useState(startCollapsed)
  // A phone has no hero to collapse: one page that scrolls, header first.
  const heroCollapsed = collapsedState && !phone
  useHomeScopes(page)
  useTitleSnap(title.kind === 'series' && !heroCollapsed && !phone)
  useOriginName(title.kind === 'movie' ? 'Movie' : 'Show')
  const info = title.kind === 'movie' ? title.movie : title.series
  const toast = useToast()
  const toggleWatched = useWatchedToggle()
  const { play, player, burn, setBurn, fileId, setFileId, audio, setAudio } = usePlayer(title.kind === 'movie' ? info.id : undefined)
  const [search] = useSearchParams()
  const focus = useEpisode(search.get('episode') ?? undefined).data
  // Only a series has an episode to reveal: Continue watching scrolls a series down to it, and a movie opens at the top.
  // A collapsed start shows the episode in the season list, so it does not scroll; a phone never starts collapsed.
  const reveal = !(startCollapsed && !phone) && title.kind === 'series' && (search.has('resume') || search.has('episode'))
  // Start at the top unless an expanded series needs to reveal a specific episode.
  const inSheet = useInTitleSheet()
  useLayoutEffect(() => { if (!reveal && !inSheet) window.scrollTo(0, 0) }, [info.id, reveal, inSheet])
  const lib = useQuery({ queryKey: ['library', info.library_id], queryFn: () => loadLibrary(info.library_id, isDemo(info.id)), retry: false })
  // Download ahead: opening the page warms the file Play would start.
  const warmOnOpen = useFastStart(!isDemo(info.id))?.title_open
  useEffect(() => { if (warmOnOpen) warm(info.id, 'title_open') }, [info.id, warmOnOpen])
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
  // Download saves the version picked in the Version menu, else the one Play starts with.
  const download = useDownload()
  const downloadMovie = download(info.id, title.kind === 'movie' ? title.movie.files.find((f) => f.id === fileId) ?? movieFile : undefined)
  // An un-probed file plays too: moss probes it when the stream starts.
  const playable = title.kind === 'movie' ? !!movieFile : !!hero
  // A film's download or request (a series shows one per episode, in SeasonList). When the grab goes, the film is
  // read again and Play comes back.
  const filmAcquisition = useTitleAcquisition(title.kind === 'movie' ? info.id : undefined)
  useImportRefresh(info.id, filmAcquisition.data)
  const acqActions = useAcquisitionActions(info.id)
  const filmAcq = title.kind === 'movie' ? episodeActivity(filmAcquisition.data?.items ?? [], null, null, playable) : null
  const code = hero ? `S${hero.season.number}·E${hero.ep.number}` : ''
  const label = title.kind === 'movie' ? 'Play' : `${isPartial(progress) ? 'Resume' : 'Play'} ${code}`
  const watched = !!progress?.watched
  const durationMs = (title.kind === 'movie' ? title.movie.runtime_s : hero?.ep.runtime_s ?? 0) * 1000
  const watchedLabel = title.kind === 'movie' ? (watched ? 'Mark unwatched' : 'Mark watched') : `${watched ? 'Mark unwatched' : 'Mark watched'} ${code}`.trim()
  const { state: auth } = useAuth()
  const admin = auth.status === 'signedIn' && auth.user.is_admin
  const startSearch = useTitleSearch()
  const onSearchMonitored = () => void startSearch(title.kind, info.id)
  const wanted = useWantedCount(title.kind === 'series' ? info.id : undefined)
  const [manualMovie, setManualMovie] = useState(false)
  // The title editing dialog that is open (TitleActions: Manage files, History, Monitoring, Edit, Delete).
  const [dialog, setDialog] = useState<TitleAction | null>(null)
  const openAction: TitleActionHandlers = {
    files: () => setDialog('files'), history: () => setDialog('history'), monitoring: () => setDialog('monitoring'), edit: () => setDialog('edit'), delete: () => setDialog('delete'),
  }
  const ref = { kind: title.kind, id: info.id, title: info.title }
  const closeDialog = () => setDialog(null)
  const overview = useOverviewSetting()
  const overviewEntry: MenuEntry[] = title.kind === 'series' && overview.userId
    ? [{ label: 'Download overview', toggle: true, checked: overview.shown, onSelect: () => overview.setShown(!overview.shown) }]
    : []
  const baseMore: MenuEntry[] = title.kind === 'movie'
    ? [{ label: 'File info…', icon: <InfoIcon />, onSelect: () => setShowInfo(true) }, ...(downloadMovie ? [{ label: 'Download', icon: <DownloadIcon />, onSelect: downloadMovie }] : [])]
    : [{ label: 'Mark all watched', icon: <CheckIcon />, onSelect: () => toast(mockMessage('Mark all watched')) }, { label: 'Refresh metadata', icon: <RefreshIcon />, onSelect: () => toast(mockMessage('Refresh metadata')) }, ...overviewEntry]
  const [automaticMovie, manualMovieEntry] = searchEntries(onSearchMonitored, () => setManualMovie(true))
  // An administrator's searches for the film: Automatic Search runs the movie search job, as Search Movie does.
  const more: MenuEntry[] = title.kind === 'movie' && admin ? [...baseMore, 'separator', automaticMovie!, manualMovieEntry!] : baseMore
  // The phone has no nine-dot button: an administrator finds its actions at the end of More. Search Movie there is the
  // film's one automatic search (no Automatic Search too), with Manual Search after it.
  const adminMenu = useTitleActionEntries({ kind: title.kind, onSearchMonitored, wanted, open: openAction, searchExtras: title.kind === 'movie' ? [manualMovieEntry!] : [] })
  const phoneMore = [...baseMore, ...adminMenu.entries]

  const playFrom = (at: number) => {
    if (!itemId) return
    if (hero) play(itemId, at, hero.ep.title || `Episode ${hero.ep.number}`, episodeEyebrow(info.title, hero.season, hero.ep))
    else play(itemId, at, info.title, info.year ? String(info.year) : undefined)
  }
  const actions = <>
    {filmAcq && !playable && <FilmAcquisition a={filmAcq} admin={admin} actions={acqActions} />}
    {playable && itemId && (
      <HeroButton primary aria-label={title.kind === 'series' ? label : undefined} title={title.kind === 'series' ? label : undefined}
        onClick={() => playFrom(resumeAt(progress ?? null))}>
        <PlayIcon /><span className="td-play-label">{label}</span>{title.kind === 'movie' && isPartial(progress) && <span className="td-left">{left(progress)}</span>}
      </HeroButton>
    )}
    <HeroButton aria-label="My list" title={title.kind === 'series' ? 'My list' : undefined} onClick={() => toast(mockMessage('My list'))}><AddIcon /><span className="td-lbl">My list</span></HeroButton>
    {itemId && <HeroIconButton label={watchedLabel} tip aria-pressed={watched} onClick={() => toggleWatched(itemId, progress, durationMs, title.kind === 'series' ? title.series.id : undefined)}><CheckIcon /></HeroIconButton>}
  </>
  const moreAction = <HeroMenu label="More actions" items={more}><DotsIcon /></HeroMenu>
  // The phone's header: the Play row, then the labelled icon row (Watchlist, Watched, a movie's Subtitles and Audio, More).
  const phoneActions = <>
    {filmAcq && !playable && <SheetAcquisition a={filmAcq} admin={admin} actions={acqActions} />}
    {playable && itemId && (
      <PlayRow>
        <button type="button" className="btn primary td-ph-play" onClick={() => playFrom(resumeAt(progress ?? null))}>
          <PlayIcon /><span className="td-play-label">{title.kind === 'movie' && isPartial(progress) ? 'Resume' : label}</span>{isPartial(progress) && <>{' '}<PlayLeft share={share(progress)} left={left(progress)} /></>}
        </button>
        {isPartial(progress) && <PlaySide label="Play from beginning" icon={<RefreshIcon />} onClick={() => playFrom(0)} />}
      </PlayRow>
    )}
    <ActionRow label="Title actions">
      <LabelledAction label="Watchlist" name="My list" icon={<AddIcon />} onClick={() => toast(mockMessage('My list'))} />
      {itemId && <LabelledAction label={watched ? 'Unwatched' : 'Watched'} name={watchedLabel} icon={<CheckIcon />} pressed={watched} onClick={() => toggleWatched(itemId, progress, durationMs, title.kind === 'series' ? title.series.id : undefined)} />}
      {title.kind === 'movie' && <MovieMenus movie={title.movie} fileId={fileId} onFile={setFileId} audio={audio} onAudio={setAudio} subtitle={burn} onSubtitle={setBurn} more={phoneMore} />}
      {title.kind === 'series' && <LabelledMenu label="More" menuLabel="More actions" items={phoneMore} icon={<DotsIcon />} />}
    </ActionRow>
    {filmAcq && playable && <AcquisitionCard a={filmAcq} header={activityLabel(filmAcq)} compact />}
    {adminMenu.dialogs}
  </>

  return (
    <ChromeProvider value={tokensChrome}>
      <div ref={page} className={`hm td${phone ? ' td--phone' : ''}${inSheet ? ' td--sheet' : ''}`} data-skin="tokens" data-hero-collapsed={heroCollapsed || undefined}>
        {title.kind === 'series' && !heroCollapsed && !phone && <span className="td-snap" aria-hidden />}
        {!inSheet && <TopBar onBack={() => closeTitle(navigate)} />}
        <main>
          {phone ? (
            <PhoneTitleHeader info={info} kind={title.kind}>{phoneActions}</PhoneTitleHeader>
          ) : <TitleHero info={info} kind={title.kind} library={lib.data?.name} picture={title.art} collapsed={heroCollapsed}
            onToggle={(animate) => toggleTitleHero(() => setHeroCollapsed((value) => !value), animate)} onSearchMonitored={onSearchMonitored} wanted={wanted} openAction={openAction}>
            {(collapse) => title.kind === 'series' ? (
              <HeroActions className="td-series-actions">
                <div className="td-series-buttons">{actions}</div>
                {collapse}
                <div className="td-series-trailing">
                  <TitleActions kind="series" mode="hero" onSearchMonitored={onSearchMonitored} wanted={wanted} open={openAction} />
                  {moreAction}
                  <SeriesLanguages id={title.series.id} />
                </div>
              </HeroActions>
            ) : (
              <HeroActions>
                {actions}
                <TitleActions kind="movie" mode="hero" onSearchMonitored={onSearchMonitored} open={openAction} />
                {moreAction}
                <HeroDivider />
                <MovieSelectors movie={title.movie} fileId={fileId} onFile={setFileId} audio={audio} onAudio={setAudio} subtitle={burn} onSubtitle={setBurn} />
              </HeroActions>
            )}
          </TitleHero>}
          {title.kind === 'movie' && (
            <>
              {filmAcq && !phone && <FilmAcquisitionCard a={filmAcq} />}
              <MovieDetails movie={title.movie} />
              <MoreTitles libraryId={info.library_id} selfId={info.id} library={lib.data?.name} />
              {showInfo && <FileInfoDialog file={movieFile} pending={false} label={title.movie.title} what="movie" onClose={() => setShowInfo(false)} />}
              {manualMovie && <ReleaseSearch what={title.movie.year ? `${title.movie.title} (${title.movie.year})` : title.movie.title} queryKey={['movie', title.movie.id]}
                load={(refresh) => searchMovieReleases(title.movie.id, refresh)} target={movieTarget(title.movie)} onClose={() => setManualMovie(false)} />}
            </>
          )}
          {dialog === 'monitoring' && (title.kind === 'series'
            ? <SeriesMonitoringDialog series={title.series} onClose={closeDialog} />
            : <MovieMonitoringDialog movie={title.movie} onClose={closeDialog} />)}
          {dialog === 'files' && <ManageFilesDialog title={ref} onClose={closeDialog} />}
          {dialog === 'history' && <HistoryDialog title={ref} onClose={closeDialog} />}
          {dialog === 'edit' && <EditTitleDialog title={ref} onClose={closeDialog} />}
          {dialog === 'delete' && <DeleteTitleDialog title={ref} onClose={closeDialog} onDeleted={() => { closeDialog(); closeTitle(navigate) }} />}
          {title.kind === 'series' && <SeasonList series={title.series} progress={progressById} progressPending={seriesProgress.isPending} play={play} onCurrent={onCurrent} focus={focus} reveal={reveal} fillViewport={heroCollapsed} overview={overview} />}
        </main>
      </div>
      {player}
      <Tip />
      <SetItemAnswers />
    </ChromeProvider>
  )
}
