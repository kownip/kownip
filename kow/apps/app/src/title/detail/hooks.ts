import { useCallback, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useAcquisition, useErrorToast, useServerInfo, useToast } from '@kow/shared'
import { useRoomPlay } from '../../lounge/roomPlay'
import { episodeQuery, itemSubtitleKeys, seasonQuery, itemSubtitleQuery, progressKeys, progressQuery, seriesEpisodesQuery, seriesProgressKeys } from '../../queries/titles'
import { saveSubtitle, setWatched, type Progress, type SavedPick, type SubtitlePick } from '../playback'
import { subtitleChoices, type SubtitleChoice } from '../specs'
import { mainFile } from '../titleMore'
import { watchChanged } from '../../changed'
import { type OwnedEpisode, type Play, type Series, heldOnly, isHeldSeason } from './model'

export function useProgress(id: string | undefined) {
  return useQuery(progressQuery(id))
}

/** The episode's files, for the playback line and the subtitle choices. Only fetched when `on`. */
export function useEpisode(id: string | undefined, on = true) {
  return useQuery({ ...episodeQuery(id), enabled: on })
}

/** One season's cast and crew, read when its details open. The data is null for a season only the guide lists. */
export function useSeason(seriesId: string, number: number) {
  return useQuery(seasonQuery(seriesId, number))
}

/** The seasons and episodes that a series page lists: all that the metadata provider knows or, without acquisition, only
    those the server holds. */
export function useSeriesGuide(seriesId: string) {
  const server = useServerInfo()
  const acquisition = useAcquisition()
  const guide = useQuery(seriesEpisodesQuery(seriesId))
  const data = useMemo(() => (server.isPending ? undefined : acquisition ? guide.data : guide.data && heldOnly(guide.data)), [server.isPending, acquisition, guide.data])
  return { data, isError: guide.isError }
}

/** The seasons of a series that its page counts, as `useSeriesGuide` lists them. */
export function useListedSeasons(series: Series | undefined): Series['seasons'] {
  const acquisition = useAcquisition()
  const seasons = series?.seasons ?? []
  return acquisition ? seasons : seasons.filter(isHeldSeason)
}

/* ---- playback ---- */

/** Playing is the player's: it opens the player page, or swaps the stream when one is already in the corner. */
export function usePlayer(movieId?: string) {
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

export function useWatchedToggle() {
  const client = useQueryClient()
  const showError = useErrorToast()
  return (itemId: string, progress: Progress | null | undefined, durationMs: number, seriesId?: string) => {
    setWatched(itemId, !progress?.watched, durationMs)
      .then(() => { watchChanged(client) })
      .then(() => Promise.all([client.invalidateQueries({ queryKey: progressKeys.item(itemId) }), ...(seriesId ? [client.invalidateQueries({ queryKey: seriesProgressKeys.series(seriesId) })] : [])]))
      .catch((err: unknown) => showError(err, "Couldn't save the watched state"))
  }
}

/** Folds a selected episode row's action labels into icons, one at a time, until the actions fit on one row: Details
    first, then Subtitles, then Play. It sets `data-fold` on the row (0, all labelled, to 3) and fits again when the row
    resizes or a label changes (`labels`). */
export function useFoldedLabels(active: boolean, labels: string) {
  const ref = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    const row = ref.current
    if (!row || !active) return
    const fit = () => {
      for (let fold = 0; fold <= 3; fold++) {
        row.dataset.fold = String(fold)
        if (row.scrollWidth <= row.clientWidth) return
      }
    }
    fit()
    const watch = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(fit)
    watch?.observe(row)
    return () => watch?.disconnect()
  }, [active, labels])
  return ref
}

/** Fits a heading to two lines: when its text would take a third line, the font steps down from the CSS size, but not
    below the `--fs-lg` size, so it stays easy to read. A title still too long at that size is cut at two lines with an
    ellipsis (the CSS line clamp). It refits when the heading's width changes; give the heading `key={text}` so a new
    text is a new heading, which fits afresh. */
export function useTwoLineTitle() {
  // A callback ref, because the heading appears only when the hero collapses, after the first render.
  return useCallback((h: HTMLHeadingElement | null) => {
    if (!h) return
    let width = -1
    const fit = () => {
      if (h.clientWidth === width) return
      width = h.clientWidth
      // Measure unclamped, from the CSS size.
      h.dataset.fitting = ''
      h.style.removeProperty('font-size')
      const style = getComputedStyle(h)
      const max = parseFloat(style.fontSize)
      const min = Math.min(max, parseFloat(style.getPropertyValue('--fs-lg')) || max)
      const ratio = parseFloat(style.lineHeight) / max || 1.25
      let size = max
      while (size > min && h.scrollHeight > 2 * size * ratio + 1) {
        size = Math.max(min, size - 1)
        h.style.fontSize = `${size}px`
      }
      delete h.dataset.fitting
    }
    fit()
    const watch = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(fit)
    watch?.observe(h)
    return () => watch?.disconnect()
  }, [])
}

/** The dialog behind "File info…": what is on disk, for the person who asks. */
/* ---- the episode list ---- */

/** An episode's saved subtitle choice and the way to change it (saved on moss per item). Asked only while `on`. */
export function useEpisodeSubtitle(ep: OwnedEpisode, on: boolean) {
  const toast = useToast()
  const client = useQueryClient()
  const file = mainFile(ep.files)
  const saved = useQuery({ ...itemSubtitleQuery(ep.id), enabled: on })
  const savedPick = saved.data && ('off' in saved.data.pick || saved.data.fileId === file?.id) ? saved.data.pick : undefined
  const subtitle = savedPick && ('track' in savedPick ? savedPick.track : 'burn' in savedPick ? savedPick.burn : undefined)
  const selectSubtitle = (n: number | undefined) => {
    const choice = subtitleChoices(file).find((c) => c.number === n)
    const pick: SavedPick = n === undefined ? { off: true } : choice?.picture ? { burn: n } : { track: n }
    void client.cancelQueries({ queryKey: itemSubtitleKeys.one(ep.id) })
    client.setQueryData(itemSubtitleKeys.one(ep.id), { pick, fileId: file?.id })
    void saveSubtitle(ep.id, pick, file?.id).catch(() => { toast("Couldn't save subtitle choice"); void client.invalidateQueries({ queryKey: itemSubtitleKeys.one(ep.id) }) })
  }
  return { choices: subtitleChoices(file), subtitle, selectSubtitle }
}
