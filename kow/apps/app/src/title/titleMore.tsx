// A title's More menu (⋯): the admin title actions at the top, the general items below, and the dialogs they open.
// The title page and the library's poster cards show the same menu, so both build it here.
import { useEffect, useRef, useState, type ReactNode } from 'react'
import {
  CheckIcon, DownloadIcon, DownloadOverviewIcon, InfoIcon, RefreshIcon, UserIcon,
  mockMessage, useErrorToast, useToast, type components, type MenuEntry,
} from '@kow/shared'
import type { LoadedTitle } from './TitleDetail'
import { DemoError } from './demo'
import { downloadFile } from './playback'
import { fileRows } from './EpisodeFacts'
import { useTitleActionEntries, type TitleAction } from './TitleActions'
import { MovieMonitoringDialog, SeriesMonitoringDialog } from './MonitoringDialog'
import { ManageFilesDialog } from './ManageFilesDialog'
import { HistoryDialog } from './HistoryDialog'
import { EditTitleDialog } from './EditTitleDialog'
import { DeleteTitleDialog } from './DeleteTitleDialog'
import { movieTarget, searchMovieReleases, useTitleSearch, useWantedCount } from './searches'
import { ReleaseSearch } from './ReleaseSearch'
import { useOverviewSetting } from './acquisition'

type VideoFile = components['schemas']['VideoFile']

/** The file playback picks: the first playable one, else the first. */
export const mainFile = (files: VideoFile[] | undefined) => files?.find((f) => f.playable) ?? files?.[0]

/** Download for an item: saves `file` (the one playback picks). Undefined when there is no file, so the action is hidden. */
export function useDownload() {
  const toast = useToast()
  const showError = useErrorToast()
  return (itemId: string, file: VideoFile | undefined) => file && (() => {
    downloadFile(itemId, file.id).catch((err: unknown) => (err instanceof DemoError ? toast(err.message) : showError(err, "Couldn't start the download")))
  })
}

export function FileInfoDialog({ file, pending, label, what, onClose }: { file?: VideoFile; pending: boolean; label: string; what: string; onClose: () => void }) {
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

/** The More menu of one title and the dialogs it opens (render `dialogs` beside the menu).
    `title` is the loaded title. A poster card knows only the id, kind and name until it loads, so it may be undefined:
    the entries are all there, File info shows Loading…, and Manual Search and the Monitoring dialog wait for it, and Download (which
    needs the file) appears once it has loaded. `fileId` is the movie version to download (the Version menu's pick);
    without it, the one Play starts with. */
export function useTitleMore({ kind, id, name, title, fileId, onDeleted }: {
  kind: 'movie' | 'series'
  id: string
  name: string
  title?: LoadedTitle
  fileId?: string
  onDeleted: () => void
}): { more: MenuEntry[]; dialogs: ReactNode } {
  const toast = useToast()
  const download = useDownload()
  const movie = title?.kind === 'movie' ? title.movie : undefined
  const movieFile = movie ? movie.files.find((f) => f.id === fileId) ?? mainFile(movie.files) : undefined
  const downloadMovie = movie ? download(movie.id, movieFile) : undefined
  const [showInfo, setShowInfo] = useState(false)
  const startSearch = useTitleSearch()
  const onSearchMonitored = () => void startSearch(kind, id)
  const wanted = useWantedCount(kind === 'series' ? id : undefined)
  const [manualMovie, setManualMovie] = useState(false)
  // The title editing dialog that is open (Manage files, History, Monitoring, Edit, Delete).
  const [dialog, setDialog] = useState<TitleAction | null>(null)
  const closeDialog = () => setDialog(null)
  const openAction: Partial<Record<TitleAction, () => void>> = {
    files: () => setDialog('files'), history: () => setDialog('history'), monitoring: () => setDialog('monitoring'), edit: () => setDialog('edit'), delete: () => setDialog('delete'),
  }
  const ref = { kind, id, title: name }
  const overview = useOverviewSetting()
  const overviewEntry: MenuEntry[] = kind === 'series' && overview.userId
    ? [{ label: 'Download overview', icon: <DownloadOverviewIcon />, toggle: true, checked: overview.shown, onSelect: () => overview.setShown(!overview.shown) }]
    : []
  const baseMore: MenuEntry[] = kind === 'movie'
    ? [{ label: 'File info…', icon: <InfoIcon />, onSelect: () => setShowInfo(true) }, ...(downloadMovie ? [{ label: 'Download', icon: <DownloadIcon />, onSelect: downloadMovie }] : [])]
    : [{ label: 'Mark all watched', icon: <CheckIcon />, onSelect: () => toast(mockMessage('Mark all watched')) }, { label: 'Refresh metadata', icon: <RefreshIcon />, onSelect: () => toast(mockMessage('Refresh metadata')) }, ...overviewEntry]
  const manualMovieEntry: MenuEntry = { label: 'Manual Search…', icon: <UserIcon />, onSelect: () => setManualMovie(true) }
  // An administrator finds the title actions at the top, with the general items below them. Search Movie there is the
  // film's one automatic search, with Manual Search after it.
  const adminMenu = useTitleActionEntries({ kind, onSearchMonitored, wanted, open: openAction, searchExtras: kind === 'movie' ? [manualMovieEntry] : [] })
  const more = adminMenu.entries.length ? [...adminMenu.entries.slice(1), 'separator' as const, ...baseMore] : baseMore
  const movieName = movie ? (movie.year ? `${movie.title} (${movie.year})` : movie.title) : name

  const dialogs = <>
    {showInfo && <FileInfoDialog file={movieFile} pending={!title} label={movieName} what="movie" onClose={() => setShowInfo(false)} />}
    {manualMovie && movie && <ReleaseSearch what={movieName} queryKey={['movie', id]}
      load={(refresh) => searchMovieReleases(id, refresh)} target={movieTarget(movie)} onClose={() => setManualMovie(false)} />}
    {adminMenu.dialogs}
    {dialog === 'monitoring' && title && (title.kind === 'series'
      ? <SeriesMonitoringDialog series={title.series} onClose={closeDialog} />
      : <MovieMonitoringDialog movie={title.movie} onClose={closeDialog} />)}
    {dialog === 'files' && <ManageFilesDialog title={ref} onClose={closeDialog} />}
    {dialog === 'history' && <HistoryDialog title={ref} onClose={closeDialog} />}
    {dialog === 'edit' && <EditTitleDialog title={ref} onClose={closeDialog} />}
    {dialog === 'delete' && <DeleteTitleDialog title={ref} onClose={closeDialog} onDeleted={() => { closeDialog(); onDeleted() }} />}
  </>
  return { more, dialogs }
}
